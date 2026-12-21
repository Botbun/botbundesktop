//! Hyperliquid market data: the free, keyless `info` endpoint.
//!
//! Everything here is read-only. Nothing in this file can place an order;
//! paper fills are simulated in `paper.rs` against these prices.
//!
//! Requests are throttled. Hyperliquid limits each IP by request weight, and
//! a screener over many coins would otherwise burn through it in seconds.
//! Candle series are cached and refreshed only when a new candle has closed
//! (or about once a minute for rules checked live), so a running agent costs
//! a handful of requests per candle, not per sweep.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const INFO_URL: &str = "https://api.hyperliquid.xyz/info";
/// A market must trade at least this much a day to be offered for trading.
/// Smaller ones can still be read as a chart in a rule.
pub const TRADE_FLOOR_USD: f64 = 20_000_000.0;
/// One trade may be at most this share of the market's 24 h volume.
pub const MAX_SHARE_OF_VOLUME: f64 = 0.001;
/// Scans (agents, screeners) ask for at most one chart per second.
const CANDLE_GAP: Duration = Duration::from_millis(1000);
/// Hyperliquid allows 1200 request weight per minute per IP. BotBun
/// spends at most this much, so it never trips the limit.
pub const BUDGET_PER_MIN: f64 = 1000.0;
/// Part of the budget scans may never use: kept for the chart on screen and
/// the price checks behind stop-losses, so they stay quick during a big scan.
pub const RESERVE: f64 = 200.0;

/// Weight Hyperliquid charges for an info request (its published table:
/// 2 for prices and account state, 20 for most others, candles a little more
/// for long answers).
fn weight(body: &Value) -> f64 {
    match body["type"].as_str().unwrap_or("") {
        "allMids" | "l2Book" | "clearinghouseState" | "orderStatus" | "spotClearinghouseState" | "exchangeStatus" => 2.0,
        "candleSnapshot" => 26.0,
        _ => 20.0,
    }
}
const MARKETS_TTL: Duration = Duration::from_secs(15);
const SUPPLY_TTL: Duration = Duration::from_secs(6 * 3600);

/// Rule timeframes in minutes: 1m 5m 15m 30m 1h 2h 4h 12h 1D 1W.
pub const TIMEFRAMES: [u32; 10] = [1, 5, 15, 30, 60, 120, 240, 720, 1440, 10080];

#[derive(Clone, Debug, Serialize)]
pub struct Market {
    pub coin: String,
    pub mark: f64,
    pub mid: f64,
    pub oracle: f64,
    pub prev_day: f64,
    pub change_24h_pct: f64,
    pub volume_24h: f64,
    pub open_interest_usd: f64,
    /// Hourly funding rate (0.0001 = 0.01 % per hour). Positive: longs pay.
    pub funding_hourly: f64,
    pub max_leverage: u32,
    pub tradable: bool,
    /// Largest position notional allowed, from the share-of-volume cap.
    pub max_trade_usd: f64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Candle {
    /// Open time, unix milliseconds.
    pub t: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Supply {
    /// Uppercase symbol -> circulating supply.
    pub supply: HashMap<String, f64>,
    /// Symbols in market-cap order (top first).
    pub order: Vec<String>,
    pub total_cap: f64,
    pub usdt_cap: f64,
}

/// What each source has done this session, for the Data sources page.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SourceStats {
    pub requests: u64,
    pub errors: u64,
    pub last_ok_ms: i64,
    pub last_error: String,
    pub last_error_ms: i64,
    pub last_latency_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Stats {
    pub hyperliquid: SourceStats,
    pub coingecko: SourceStats,
    pub candle_series_cached: usize,
    pub supply_age_secs: Option<u64>,
    pub total_cap: Option<f64>,
    pub supply_coins: usize,
    pub budget_left: f64,
    pub budget_per_min: f64,
}

fn note(s: &Mutex<SourceStats>, started: Instant, r: &Result<Value, String>) {
    let mut x = s.lock().unwrap();
    x.requests += 1;
    x.last_latency_ms = started.elapsed().as_millis() as u64;
    match r {
        Ok(_) => x.last_ok_ms = now_ms(),
        Err(e) => {
            x.errors += 1;
            x.last_error = e.clone();
            x.last_error_ms = now_ms();
        }
    }
}

struct Series {
    fetched: Instant,
    candles: Vec<Candle>,
}

pub struct Client {
    http: reqwest::Client,
    markets: Mutex<Option<(Instant, Vec<Market>)>>,
    series: Mutex<HashMap<(String, u32), Series>>,
    supply: Mutex<Option<(Instant, Supply)>>,
    gate: tokio::sync::Mutex<Instant>,
    /// (weight left, last refill) of the shared per-minute budget.
    budget: Mutex<(f64, Instant)>,
    hl_stats: Mutex<SourceStats>,
    cg_stats: Mutex<SourceStats>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn interval(tf: u32) -> Option<&'static str> {
    Some(match tf {
        1 => "1m",
        5 => "5m",
        15 => "15m",
        30 => "30m",
        60 => "1h",
        120 => "2h",
        240 => "4h",
        720 => "12h",
        1440 => "1d",
        10080 => "1w",
        _ => return None,
    })
}

fn f(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        Client {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent("BotBun/0.1")
                .build()
                .expect("http client"),
            markets: Mutex::new(None),
            series: Mutex::new(HashMap::new()),
            supply: Mutex::new(None),
            gate: tokio::sync::Mutex::new(Instant::now() - Duration::from_secs(5)),
            budget: Mutex::new((BUDGET_PER_MIN, Instant::now())),
            hl_stats: Mutex::new(SourceStats::default()),
            cg_stats: Mutex::new(SourceStats::default()),
        }
    }

    async fn info(&self, body: Value, throttle: bool) -> Result<Value, String> {
        let started = Instant::now();
        let r = self.info_raw(body, throttle).await;
        note(&self.hl_stats, started, &r);
        r
    }

    async fn info_raw(&self, body: Value, throttle: bool) -> Result<Value, String> {
        // Hyperliquid answers 429 when the per-IP budget is spent: wait and
        // try again rather than reporting the rule as failed.
        let mut wait = Duration::from_secs(2);
        for _ in 0..3 {
            match self.info_once(body.clone(), throttle).await {
                Err(e) if e.contains("429") => {
                    tokio::time::sleep(wait).await;
                    wait *= 2;
                }
                r => return r,
            }
        }
        self.info_once(body, throttle).await
    }

    /// Wait until the shared budget can pay for `w`. Scans (`low`) must leave
    /// the reserve untouched; on-screen requests may use it.
    async fn spend(&self, w: f64, low: bool) {
        let refill = BUDGET_PER_MIN / 60.0;
        loop {
            let wait = {
                let mut b = self.budget.lock().unwrap();
                let now = Instant::now();
                b.0 = (b.0 + now.duration_since(b.1).as_secs_f64() * refill).min(BUDGET_PER_MIN);
                b.1 = now;
                let floor = if low { RESERVE } else { 0.0 };
                if b.0 - w >= floor {
                    b.0 -= w;
                    None
                } else {
                    Some((w + floor - b.0) / refill)
                }
            };
            match wait {
                None => return,
                Some(secs) => tokio::time::sleep(Duration::from_secs_f64(secs.max(0.05))).await,
            }
        }
    }

    /// Weight left in this minute's budget (for the Data sources page).
    pub fn budget_left(&self) -> f64 {
        let b = self.budget.lock().unwrap();
        (b.0 + b.1.elapsed().as_secs_f64() * BUDGET_PER_MIN / 60.0).min(BUDGET_PER_MIN)
    }

    async fn info_once(&self, body: Value, throttle: bool) -> Result<Value, String> {
        if throttle {
            let mut last = self.gate.lock().await;
            let wait = CANDLE_GAP.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            *last = Instant::now();
        }
        // Market data comes from mainnet: it shares mainnet's pause.
        super::backoff::check("mainnet", Instant::now())?;
        self.spend(weight(&body), throttle).await;
        let r = match self.http.post(INFO_URL).json(&body).send().await {
            Ok(r) => r,
            Err(e) => {
                super::backoff::failed("mainnet", Instant::now());
                return Err(format!("Hyperliquid did not answer: {e}"));
            }
        };
        if !r.status().is_success() {
            if r.status().as_u16() == 429 || r.status().is_server_error() {
                super::backoff::failed("mainnet", Instant::now());
            }
            return Err(format!("Hyperliquid answered {}", r.status()));
        }
        super::backoff::succeeded("mainnet");
        r.json::<Value>().await.map_err(|e| format!("Hyperliquid sent something unreadable: {e}"))
    }

    /// Every live perp with its current context. Cached for a few seconds.
    /// For actions a person is waiting on (closing a paper trade): a fresh
    /// list if Hyperliquid answers within 5 s, else the last one the app has
    /// if it is under 10 minutes old.
    pub async fn markets_now(&self) -> Result<Vec<Market>, String> {
        match tokio::time::timeout(std::time::Duration::from_secs(5), self.markets()).await {
            Ok(Ok(m)) => Ok(m),
            other => {
                if let Some((at, m)) = self.markets.lock().unwrap().as_ref() {
                    if at.elapsed() < std::time::Duration::from_secs(600) {
                        return Ok(m.clone());
                    }
                }
                match other {
                    Ok(Err(e)) => Err(e),
                    _ => Err("Hyperliquid is answering slowly; try again in a moment.".into()),
                }
            }
        }
    }

    /// For screens: the last market list even if a little old (the sweep
    /// keeps it fresh); on a cold start, wait at most 4 s for one.
    /// The last market list read in this run, however old (None if none yet).
    pub fn markets_stale(&self) -> Option<Vec<Market>> {
        self.markets.lock().unwrap().as_ref().map(|(_, m)| m.clone())
    }

    pub async fn markets_quick(&self) -> Vec<Market> {
        if let Some((_, m)) = self.markets.lock().unwrap().as_ref() {
            return m.clone();
        }
        tokio::time::timeout(std::time::Duration::from_secs(4), self.markets()).await.ok().and_then(|r| r.ok()).unwrap_or_default()
    }

    pub async fn markets(&self) -> Result<Vec<Market>, String> {
        if let Some((at, m)) = self.markets.lock().unwrap().as_ref() {
            if at.elapsed() < MARKETS_TTL {
                return Ok(m.clone());
            }
        }
        let v = self.info(json!({"type": "metaAndAssetCtxs"}), false).await?;
        let uni = v.get(0).and_then(|x| x.get("universe")).and_then(|x| x.as_array()).ok_or("no market list")?;
        let ctx = v.get(1).and_then(|x| x.as_array()).ok_or("no market data")?;
        let mut out = Vec::new();
        for (m, c) in uni.iter().zip(ctx.iter()) {
            if m.get("isDelisted").and_then(|x| x.as_bool()).unwrap_or(false) {
                continue;
            }
            let coin = m.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let mark = f(&c["markPx"]);
            if coin.is_empty() || mark <= 0.0 {
                continue;
            }
            let mid = { let x = f(&c["midPx"]); if x > 0.0 { x } else { mark } };
            let prev = f(&c["prevDayPx"]);
            let vol = f(&c["dayNtlVlm"]);
            out.push(Market {
                change_24h_pct: if prev > 0.0 { (mark / prev - 1.0) * 100.0 } else { 0.0 },
                open_interest_usd: f(&c["openInterest"]) * mark,
                funding_hourly: f(&c["funding"]),
                oracle: f(&c["oraclePx"]),
                max_leverage: m.get("maxLeverage").and_then(|x| x.as_u64()).unwrap_or(1) as u32,
                tradable: vol >= TRADE_FLOOR_USD,
                max_trade_usd: vol * MAX_SHARE_OF_VOLUME,
                volume_24h: vol,
                prev_day: prev,
                coin,
                mark,
                mid,
            });
        }
        out.sort_by(|a, b| b.volume_24h.partial_cmp(&a.volume_24h).unwrap_or(std::cmp::Ordering::Equal));
        *self.markets.lock().unwrap() = Some((Instant::now(), out.clone()));
        Ok(out)
    }

    pub async fn market(&self, coin: &str) -> Result<Market, String> {
        self.markets()
            .await?
            .into_iter()
            .find(|m| m.coin == coin)
            .ok_or_else(|| format!("{coin} is not a live Hyperliquid market"))
    }

    /// Candles for one coin, oldest first, including the one still forming
    /// as the last element when it exists. `need` is how many closed candles
    /// the caller wants at least. With `live`, the forming candle is no more
    /// than about a minute old; otherwise the cache is kept until the next
    /// candle closes.
    pub async fn candles(&self, coin: &str, tf: u32, need: usize, live: bool) -> Result<Vec<Candle>, String> {
        let iv = interval(tf).ok_or_else(|| format!("unsupported timeframe {tf} min"))?;
        let tf_ms = tf as i64 * 60_000;
        let now = now_ms();
        let key = (coin.to_string(), tf);
        let mut start = now - (need as i64 + 3) * tf_ms;
        let mut have: Vec<Candle> = Vec::new();
        if let Some(s) = self.series.lock().unwrap().get(&key) {
            let last = s.candles.last().copied();
            let enough = s.candles.len() > need;
            if let (Some(last), true) = (last, enough) {
                let closes_at = last.t + tf_ms;
                let fresh = if live { s.fetched.elapsed() < Duration::from_secs(50) } else { now < closes_at + 2_000 };
                if fresh {
                    return Ok(s.candles.clone());
                }
                have = s.candles.clone();
                start = have[have.len().saturating_sub(3)].t;
            }
        }
        let v = self
            .info(json!({"type": "candleSnapshot", "req": {"coin": coin, "interval": iv, "startTime": start, "endTime": now}}), true)
            .await?;
        let arr = v.as_array().ok_or_else(|| format!("no candles for {coin}"))?;
        let fresh: Vec<Candle> = arr
            .iter()
            .map(|c| Candle { t: c["t"].as_i64().unwrap_or(0), o: f(&c["o"]), h: f(&c["h"]), l: f(&c["l"]), c: f(&c["c"]), v: f(&c["v"]) })
            .filter(|c| c.t > 0 && c.c > 0.0)
            .collect();
        if fresh.is_empty() && have.is_empty() {
            return Err(format!("Hyperliquid has no {iv} candles for {coin}"));
        }
        let mut merged = have;
        for c in fresh {
            match merged.iter().position(|x| x.t == c.t) {
                Some(i) => merged[i] = c,
                None => merged.push(c),
            }
        }
        merged.sort_by_key(|c| c.t);
        let keep = (need + 50).max(400);
        if merged.len() > keep {
            merged.drain(..merged.len() - keep);
        }
        self.series.lock().unwrap().insert(key, Series { fetched: Instant::now(), candles: merged.clone() });
        Ok(merged)
    }

    /// Circulating supply of the top coins and the whole-market cap, from
    /// CoinGecko's free endpoints. Used only to build TOTAL / dominance.
    pub async fn supply(&self) -> Result<Supply, String> {
        if let Some((at, s)) = self.supply.lock().unwrap().as_ref() {
            if at.elapsed() < SUPPLY_TTL {
                return Ok(s.clone());
            }
        }
        let get = |url: &'static str| {
            let http = self.http.clone();
            async move {
                let started = Instant::now();
                let r: Result<Value, String> = async {
                    let r = http.get(url).send().await.map_err(|e| format!("CoinGecko did not answer: {e}"))?;
                    if !r.status().is_success() {
                        return Err(format!("CoinGecko answered {}", r.status()));
                    }
                    r.json::<Value>().await.map_err(|e| e.to_string())
                }
                .await;
                note(&self.cg_stats, started, &r);
                r
            }
        };
        let list = get("https://api.coingecko.com/api/v3/coins/markets?vs_currency=usd&order=market_cap_desc&per_page=60&page=1").await?;
        let global = get("https://api.coingecko.com/api/v3/global").await?;
        let mut supply = HashMap::new();
        let mut order = Vec::new();
        let mut usdt_cap = 0.0;
        for c in list.as_array().cloned().unwrap_or_default() {
            let sym = c["symbol"].as_str().unwrap_or("").to_uppercase();
            if sym == "USDT" {
                usdt_cap = f(&c["market_cap"]);
            }
            let s = f(&c["circulating_supply"]);
            if !sym.is_empty() && s > 0.0 && !supply.contains_key(&sym) {
                supply.insert(sym.clone(), s);
                order.push(sym);
            }
        }
        let total_cap = f(&global["data"]["total_market_cap"]["usd"]);
        if total_cap <= 0.0 || order.is_empty() {
            return Err("CoinGecko sent no market totals".into());
        }
        let s = Supply { supply, order, total_cap, usdt_cap };
        *self.supply.lock().unwrap() = Some((Instant::now(), s.clone()));
        Ok(s)
    }
}

impl Client {
    /// Drop the cached market list so the next call asks Hyperliquid again.
    pub fn forget_markets(&self) {
        *self.markets.lock().unwrap() = None;
    }

    pub fn stats(&self) -> Stats {
        let sup = self.supply.lock().unwrap();
        Stats {
            hyperliquid: self.hl_stats.lock().unwrap().clone(),
            coingecko: self.cg_stats.lock().unwrap().clone(),
            candle_series_cached: self.series.lock().unwrap().len(),
            supply_age_secs: sup.as_ref().map(|(at, _)| at.elapsed().as_secs()),
            total_cap: sup.as_ref().map(|(_, s)| s.total_cap),
            supply_coins: sup.as_ref().map(|(_, s)| s.order.len()).unwrap_or(0),
            budget_left: self.budget_left(),
            budget_per_min: BUDGET_PER_MIN,
        }
    }
}

impl Client {
    /// Candles for a chart on screen: asked directly, not queued behind the
    /// agents' scans, and not cached (the chart polls every few seconds).
    pub async fn chart_candles(&self, coin: &str, tf: u32, limit: usize) -> Result<Vec<Candle>, String> {
        let iv = interval(tf).ok_or_else(|| format!("unsupported timeframe {tf} min"))?;
        let now = now_ms();
        let start = now - (limit as i64 + 2) * tf as i64 * 60_000;
        let v = self.info(json!({"type": "candleSnapshot", "req": {"coin": coin, "interval": iv, "startTime": start, "endTime": now}}), false).await?;
        Ok(v.as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|c| Candle { t: c["t"].as_i64().unwrap_or(0), o: f(&c["o"]), h: f(&c["h"]), l: f(&c["l"]), c: f(&c["c"]), v: f(&c["v"]) })
            .filter(|c| c.t > 0 && c.c > 0.0)
            .collect())
    }
}
