//! Hand trading from the trade box: perps and spot; market, limit, stop
//! market, stop limit, scale and TWAP. Agents keep using `live::place`; this
//! module only serves orders a person places by hand.
//!
//! Safety rules kept from the agents' path: a new perp position always gets
//! a stop-loss on the exchange, leverage stays within the person's Account
//! setting (3x until changed, 50x at most), and the size is held
//! to the per-trade limit. Orders that only reduce (reduce-only, spot sells)
//! are not size-limited.

use super::live::{self, f, Net};
use super::sign::{self, CancelAction, CancelWire, LeverageAction, Limit, OrderAction, OrderType, OrderWire, Trigger, TwapAction, TwapCancelAction, TwapWire};
use alloy::signers::local::PrivateKeySigner;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

type LogF = dyn Fn(&str, &Value, &str) + Send + Sync;
use super::paper::Db;
use rusqlite::{params, Connection};

#[derive(Serialize, Clone, Debug)]
pub struct SpotMarket {
    /// "HYPE/USDC".
    pub name: String,
    pub base: String,
    /// The name Hyperliquid uses on the wire and in orders: "PURR/USDC" or "@107".
    pub coin: String,
    pub asset: u32,
    pub sz_decimals: u32,
    pub mid: f64,
    pub volume_24h: f64,
}

/// USDC-quoted spot pairs with a price, busiest first.
pub async fn spot_markets(net: Net) -> Result<Vec<SpotMarket>, String> {
    let v = live::info(net, json!({"type": "spotMetaAndAssetCtxs"})).await?;
    let meta = &v[0];
    let ctxs = v[1].as_array().cloned().unwrap_or_default();
    let tokens = meta["tokens"].as_array().cloned().unwrap_or_default();
    let tok = |i: u64| tokens.iter().find(|t| t["index"].as_u64() == Some(i));
    let mut out = Vec::new();
    for u in meta["universe"].as_array().cloned().unwrap_or_default() {
        let ids: Vec<u64> = u["tokens"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| x.as_u64()).collect();
        if ids.len() != 2 {
            continue;
        }
        let (Some(b), Some(q)) = (tok(ids[0]), tok(ids[1])) else { continue };
        if q["name"].as_str() != Some("USDC") {
            continue;
        }
        let idx = u["index"].as_u64().unwrap_or(0);
        let ctx = ctxs.iter().find(|c| c["coin"].as_str() == u["name"].as_str());
        let mid = ctx.map(|c| { let m = f(&c["midPx"]); if m > 0.0 { m } else { f(&c["markPx"]) } }).unwrap_or(0.0);
        if mid <= 0.0 {
            continue;
        }
        let base = b["name"].as_str().unwrap_or("").to_string();
        out.push(SpotMarket {
            name: format!("{base}/USDC"),
            base,
            coin: u["name"].as_str().unwrap_or("").to_string(),
            asset: 10_000 + idx as u32,
            sz_decimals: b["szDecimals"].as_u64().unwrap_or(0) as u32,
            mid,
            volume_24h: ctx.map(|c| f(&c["dayNtlVlm"])).unwrap_or(0.0),
        });
    }
    out.sort_by(|a, b| b.volume_24h.partial_cmp(&a.volume_24h).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

#[derive(Serialize, Clone, Debug)]
pub struct SpotBal {
    pub coin: String,
    pub total: f64,
    pub hold: f64,
}

pub async fn spot_balances(net: Net, user: &str) -> Result<Vec<SpotBal>, String> {
    let v = live::info(net, json!({"type": "spotClearinghouseState", "user": user})).await?;
    Ok(v["balances"].as_array().cloned().unwrap_or_default().iter().map(|b| SpotBal { coin: b["coin"].as_str().unwrap_or("").into(), total: f(&b["total"]), hold: f(&b["hold"]) }).filter(|b| b.total > 0.0).collect())
}

fn one() -> u32 {
    1
}

#[derive(Deserialize, Clone, Debug)]
pub struct TradeReq {
    /// "perp" or "spot".
    pub market: String,
    /// Perp coin ("BTC") or spot pair ("HYPE/USDC" or its wire name "@107").
    pub coin: String,
    /// "buy" (long) or "sell" (short).
    pub side: String,
    /// Perps: margin in USD. Spot: USDC value.
    pub size_usd: Option<f64>,
    /// Size in the coin itself; used instead of `size_usd` when given.
    pub size_coin: Option<f64>,
    #[serde(default = "one")]
    pub leverage: u32,
    #[serde(default)]
    pub cross: bool,
    /// market | limit | stop_market | stop_limit | scale | twap
    pub kind: String,
    pub limit_px: Option<f64>,
    pub trigger_px: Option<f64>,
    /// Gtc | Ioc | Alo (limit orders).
    pub tif: Option<String>,
    #[serde(default)]
    pub reduce_only: bool,
    /// Stop-loss distance from the entry price, percent (perps).
    pub stop_pct: Option<f64>,
    /// Take-profit distance from the entry price, percent (perps).
    pub target_pct: Option<f64>,
    pub scale_from: Option<f64>,
    pub scale_to: Option<f64>,
    pub scale_n: Option<u32>,
    pub twap_minutes: Option<u32>,
    #[serde(default)]
    pub twap_random: bool,
}

struct Mk {
    asset: u32,
    szd: u32,
    mid: f64,
    label: String,
    max_lev: u32,
}

async fn resolve(net: Net, spot: bool, coin: &str) -> Result<Mk, String> {
    if spot {
        let m = spot_markets(net).await?.into_iter().find(|m| m.name.eq_ignore_ascii_case(coin) || m.coin == coin || m.base.eq_ignore_ascii_case(coin)).ok_or_else(|| format!("{coin} is not a spot market on Hyperliquid {}.", net.word()))?;
        Ok(Mk { asset: m.asset, szd: m.sz_decimals, mid: m.mid, label: m.name, max_lev: 1 })
    } else {
        let m = live::markets(net).await?.into_iter().find(|m| m.coin == coin).ok_or_else(|| format!("{coin} is not a perp market on Hyperliquid {}.", net.word()))?;
        Ok(Mk { asset: m.asset, szd: m.sz_decimals, mid: m.mid, label: format!("{}-USD", m.coin), max_lev: m.max_leverage.max(1) })
    }
}

fn tif_of(t: Option<&str>) -> Result<String, String> {
    match t.unwrap_or("Gtc").to_ascii_lowercase().as_str() {
        "gtc" => Ok("Gtc".into()),
        "ioc" => Ok("Ioc".into()),
        "alo" => Ok("Alo".into()),
        _ => Err("Time in force must be GTC, IOC or ALO.".into()),
    }
}

/// Which way a trigger fires: a buy above the market or a sell below it is a
/// stop ("sl"); the other way round is a take-profit style trigger ("tp").
fn trigger_kind(buy: bool, trigger: f64, mid: f64) -> &'static str {
    if (buy && trigger >= mid) || (!buy && trigger <= mid) {
        "sl"
    } else {
        "tp"
    }
}

/// Place one hand order. `per_trade` is the most margin (perps) or USDC
/// (spot buys) one order may use.
pub async fn place(db: &Db, net: Net, key: &PrivateKeySigner, req: &TradeReq, per_trade: f64, max_lev: u32, logf: &LogF) -> Result<Vec<String>, String> {
    let buy = match req.side.as_str() {
        "buy" | "long" => true,
        "sell" | "short" => false,
        _ => return Err("Choose buy or sell.".into()),
    };
    let spot = match req.market.as_str() {
        "spot" => true,
        "perp" | "perps" => false,
        _ => return Err("Choose perps or spot.".into()),
    };
    let kind = req.kind.as_str();
    if spot && !matches!(kind, "market" | "limit" | "twap") {
        return Err("Spot supports market, limit and TWAP orders.".into());
    }
    let mk = resolve(net, spot, &req.coin).await?;
    let rp = |p: f64| if spot { sign::round_px_spot(p, mk.szd) } else { sign::round_px(p, mk.szd) };
    let w = |x: f64| sign::float_to_wire(x);
    let lev = if spot { 1 } else { req.leverage.clamp(1, max_lev.clamp(1, live::MAX_LEVERAGE)).min(mk.max_lev) };
    if !spot && req.leverage > lev {
        return Err(format!("{}x is above your max leverage ({}x on the Account page) or this market's ({}x).", req.leverage, max_lev, mk.max_lev));
    }
    let pos = |x: Option<f64>, what: &str| x.filter(|p| *p > 0.0 && p.is_finite()).ok_or_else(|| format!("Enter the {what}."));

    // The price the size is worked out at.
    let (ref_px, trigger) = match kind {
        "market" | "twap" => (mk.mid, None),
        "limit" => (pos(req.limit_px, "limit price")?, None),
        "stop_market" => {
            let t = pos(req.trigger_px, "trigger price")?;
            (t, Some(t))
        }
        "stop_limit" => (pos(req.limit_px, "limit price")?, Some(pos(req.trigger_px, "trigger price")?)),
        "scale" => {
            let (a, b) = (pos(req.scale_from, "first price")?, pos(req.scale_to, "last price")?);
            ((a + b) / 2.0, None)
        }
        _ => return Err("Unknown order type.".into()),
    };
    let reduce = req.reduce_only && !spot;
    let (sz, notional) = match req.size_coin.filter(|c| *c > 0.0) {
        Some(c) => (sign::round_sz(c, mk.szd), c * ref_px),
        None => {
            let usd = pos(req.size_usd, "size")?;
            let n = usd * lev as f64;
            (sign::round_sz(n / ref_px, mk.szd), n)
        }
    };
    let margin = notional / lev as f64;
    let opens = !reduce && (!spot || buy);
    if opens && margin > per_trade + 1e-9 {
        return Err(format!("${margin:.2} is over your per-trade limit of ${per_trade:.0}."));
    }
    let n_orders = if kind == "scale" { req.scale_n.unwrap_or(5).clamp(2, 20) } else { 1 };
    if sz <= 0.0 || sz * ref_px / (n_orders as f64) < live::MIN_ORDER_USD - 1e-9 {
        return Err(if n_orders > 1 { format!("Each of the {n_orders} orders must be at least ${:.0}; use fewer orders or a bigger size.", live::MIN_ORDER_USD) } else { format!("Hyperliquid's smallest order is ${:.0}.", live::MIN_ORDER_USD) });
    }

    // New perp positions always carry a stop on the exchange.
    let dir = if buy { 1.0 } else { -1.0 };
    let (stop_px, target_px) = if !spot && !reduce {
        let sl = req.stop_pct.filter(|p| *p > 0.0).ok_or("A stop-loss is required for a new perp position.")?;
        if !(0.3..=50.0).contains(&sl) {
            return Err("Keep the stop-loss between 0.3% and 50% from the entry.".into());
        }
        if sl >= (1.0 / lev as f64 - 0.01) * 100.0 * 0.6 {
            return Err(format!("A {sl:.1}% stop is too close to liquidation at {lev}x."));
        }
        (Some(rp(ref_px * (1.0 - dir * sl / 100.0))), req.target_pct.filter(|t| *t > 0.0).map(|t| rp(ref_px * (1.0 + dir * t / 100.0))))
    } else {
        (None, None)
    };

    // Nothing is sent before this point. Opening needs the live-trading
    // confirmation; reduce-only orders and spot sells never do.
    if opens {
        live::require_eligible(&db.lock().unwrap())?;
        // And BotBun's trading fee approved (the owner's rule).
        let user = live::account(&db.lock().unwrap()).ok_or("Connect your Hyperliquid account on the Account page first.")?;
        live::require_builder(net, &user, spot).await?;
    }
    if !spot && !reduce {
        live::exchange(net, logf, "leverage", key, &LeverageAction { kind: "updateLeverage".into(), asset: mk.asset, is_cross: req.cross, leverage: lev }).await?;
    }

    let side_word = if reduce { if buy { "Buy (reduce only)" } else { "Sell (reduce only)" } } else if spot { if buy { "Buy" } else { "Sell" } } else if buy { "Long" } else { "Short" };
    // Entries that fill later or in pieces (stop entries, scale, TWAP) get
    // their stop when the position shows up, sized to the whole position.
    let later = !spot && !reduce && matches!(kind, "stop_market" | "stop_limit" | "scale" | "twap");
    let guard_line = |sl: f64| format!("stop {sl}%{} goes on as soon as it fills (BotBun checks every 20 s while it is open)", req.target_pct.filter(|t| *t > 0.0).map(|t| format!(" and target {t}%")).unwrap_or_default());
    let mut head = format!("{side_word} {} {}{}", w(sz)?, mk.label, if spot { String::new() } else { format!(" at {lev}x{}", if req.cross { " cross" } else { "" }) });
    if !later {
        if let Some(s) = stop_px {
            head += &format!(" · stop {}", w(s)?);
        }
        if let Some(t) = target_px {
            head += &format!(" · target {}", w(t)?);
        }
    }

    // TWAP: its own action; the stop goes on afterwards.
    if kind == "twap" {
        let m = req.twap_minutes.unwrap_or(30);
        if !(5..=1440).contains(&m) {
            return Err("A TWAP runs for 5 minutes to 24 hours.".into());
        }
        let v = live::exchange(net, logf, "twap", key, &TwapAction { kind: "twapOrder".into(), twap: TwapWire { a: mk.asset, b: buy, s: w(sz)?, r: reduce, m, t: req.twap_random } }).await?;
        let st = &v["response"]["data"]["status"];
        if let Some(e) = st["error"].as_str() {
            return Err(format!("refused: {e}"));
        }
        let mut lines = vec![head, format!("TWAP running for {m} min (id {})", st["running"]["twapId"])];
        if let (true, Some(sl)) = (later, req.stop_pct) {
            add_guard(&db.lock().unwrap(), net, &req.coin, buy, sl, req.target_pct);
            lines.push(guard_line(sl));
        }
        return Ok(lines);
    }

    let limit = |tif: &str| OrderType { limit: Some(Limit { tif: tif.into() }), trigger: None };
    let mut orders: Vec<OrderWire> = Vec::new();
    match kind {
        "market" => {
            let px = rp(mk.mid * if buy { 1.0 + live::SLIPPAGE } else { 1.0 - live::SLIPPAGE });
            orders.push(OrderWire { a: mk.asset, b: buy, p: w(px)?, s: w(sz)?, r: reduce, t: limit("Ioc"), c: None });
        }
        "limit" => {
            let tif = tif_of(req.tif.as_deref())?;
            orders.push(OrderWire { a: mk.asset, b: buy, p: w(rp(ref_px))?, s: w(sz)?, r: reduce, t: limit(&tif), c: None });
        }
        "stop_market" | "stop_limit" => {
            let t = rp(trigger.unwrap_or(ref_px));
            let market = kind == "stop_market";
            // A stop market still sends a worst price: the trigger ± slippage.
            let px = if market { rp(t * if buy { 1.0 + live::SLIPPAGE * 3.0 } else { 1.0 - live::SLIPPAGE * 3.0 }) } else { rp(ref_px) };
            orders.push(OrderWire { a: mk.asset, b: buy, p: w(px)?, s: w(sz)?, r: reduce, t: OrderType { limit: None, trigger: Some(Trigger { is_market: market, trigger_px: w(t)?, tpsl: trigger_kind(buy, t, mk.mid).into() }) }, c: None });
        }
        "scale" => {
            let tif = tif_of(req.tif.as_deref())?;
            let (a, b) = (req.scale_from.unwrap_or(0.0), req.scale_to.unwrap_or(0.0));
            let each = sign::round_sz(sz / n_orders as f64, mk.szd);
            if each <= 0.0 {
                return Err("The size is too small to split.".into());
            }
            for i in 0..n_orders {
                let px = rp(a + (b - a) * i as f64 / (n_orders - 1) as f64);
                orders.push(OrderWire { a: mk.asset, b: buy, p: w(px)?, s: w(each)?, r: reduce, t: limit(&tif), c: None });
            }
        }
        _ => unreachable!(),
    }

    // One entry: stop/target ride with it (normalTpsl). Scale: stop after.
    let single = orders.len() == 1 && !later;
    if single {
        if let Some(s) = stop_px {
            orders.push(OrderWire { a: mk.asset, b: !buy, p: w(s)?, s: w(sz)?, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(s)?, tpsl: "sl".into() }) }, c: None });
            if let Some(t) = target_px {
                orders.push(OrderWire { a: mk.asset, b: !buy, p: w(t)?, s: w(sz)?, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(t)?, tpsl: "tp".into() }) }, c: None });
            }
        }
    }
    let grouping = if single && stop_px.is_some() { "normalTpsl" } else { "na" };
    let action = OrderAction { kind: "order".into(), orders, grouping: grouping.into(), builder: live::builder(spot) };
    // Opening orders were checked above; closing ones must never fail over the fee.
    let v = if opens { live::exchange(net, logf, "order", key, &action).await? } else { live::exchange_keep_safe(net, logf, "order", key, &action).await? };
    let (mut lines, bad) = live::statuses(&v);
    lines.insert(0, head);
    if bad {
        return Err(lines.join(" · "));
    }
    if let (true, Some(sl)) = (later, req.stop_pct) {
        add_guard(&db.lock().unwrap(), net, &req.coin, buy, sl, req.target_pct);
        lines.push(guard_line(sl));
    }
    Ok(lines)
}

// ------------------------------------------------------------------ stops that wait for the fill

fn guard_schema(c: &Connection) {
    let _ = c.execute_batch(
        "CREATE TABLE IF NOT EXISTS hl_trade_guard (
            id INTEGER PRIMARY KEY, net TEXT NOT NULL, coin TEXT NOT NULL, long INTEGER NOT NULL,
            stop_pct REAL NOT NULL, target_pct REAL, created_ms INTEGER NOT NULL, seen INTEGER NOT NULL DEFAULT 0)",
    );
}

fn add_guard(c: &Connection, net: Net, coin: &str, long: bool, stop_pct: f64, target_pct: Option<f64>) {
    guard_schema(c);
    let _ = c.execute("DELETE FROM hl_trade_guard WHERE net=?1 AND coin=?2", params![net.word(), coin]);
    let _ = c.execute(
        "INSERT INTO hl_trade_guard (net, coin, long, stop_pct, target_pct, created_ms) VALUES (?1,?2,?3,?4,?5,?6)",
        params![net.word(), coin, long as i64, stop_pct, target_pct.filter(|t| *t > 0.0), super::api::now_ms()],
    );
}

struct Guard {
    id: i64,
    net: Net,
    coin: String,
    long: bool,
    stop: f64,
    target: Option<f64>,
    created: i64,
    seen: bool,
}

/// Run from the sweep: a hand position waiting for its stop gets one (stop
/// + target, reduce-only, whole position size) once it exists, and a new one
/// whenever it grows past the stop's size. Forgotten when the position
/// closes, or after a day if it never opened.
pub async fn protect_pending(db: &Db) {
    let gs: Vec<Guard> = {
        let c = db.lock().unwrap();
        guard_schema(&c);
        let Ok(mut q) = c.prepare("SELECT id, net, coin, long, stop_pct, target_pct, created_ms, seen FROM hl_trade_guard") else { return };
        let rows = q.query_map([], |r| {
            Ok(Guard {
                id: r.get(0)?,
                net: Net::parse(&r.get::<_, String>(1)?).unwrap_or(Net::Testnet),
                coin: r.get(2)?,
                long: r.get::<_, i64>(3)? != 0,
                stop: r.get(4)?,
                target: r.get(5)?,
                created: r.get(6)?,
                seen: r.get::<_, i64>(7)? != 0,
            })
        });
        match rows {
            Ok(it) => it.flatten().collect(),
            Err(_) => Vec::new(),
        }
    };
    if gs.is_empty() {
        return;
    }
    let (user, key) = {
        let c = db.lock().unwrap();
        match (live::account(&c), live::key_for(&c)) {
            (Some(u), Ok(k)) => (u, k),
            _ => return,
        }
    };
    let logf = live::logger(db.clone());
    let mut sts: Vec<(Net, live::Status)> = Vec::new();
    for g in gs {
        if !sts.iter().any(|(n, _)| *n == g.net) {
            sts.push((g.net, live::status(g.net, Some(user.clone()), None).await));
        }
        let Some((_, st)) = sts.iter().find(|(n, _)| *n == g.net) else { continue };
        if st.error.is_some() {
            continue;
        }
        let drop_it = || {
            let _ = db.lock().unwrap().execute("DELETE FROM hl_trade_guard WHERE id=?1", params![g.id]);
        };
        let Some(p) = st.positions.iter().find(|p| p.coin == g.coin) else {
            let waiting = st.orders.iter().any(|o| o.coin == g.coin && !o.reduce_only);
            if g.seen || (!waiting && super::api::now_ms() - g.created > 24 * 3_600_000) {
                drop_it();
            }
            continue;
        };
        if (p.side == "long") != g.long {
            drop_it();
            continue;
        }
        let _ = db.lock().unwrap().execute("UPDATE hl_trade_guard SET seen=1 WHERE id=?1", params![g.id]);
        let covered: f64 = st.orders.iter().filter(|o| o.coin == g.coin && o.reduce_only && o.trigger_px.is_some() && o.kind.to_lowercase().contains("stop")).map(|o| o.sz).sum();
        if covered >= p.size * 0.999 {
            continue;
        }
        let Ok(mk) = resolve(g.net, false, &g.coin).await else { continue };
        let dir = if g.long { 1.0 } else { -1.0 };
        let stop = sign::round_px(p.entry_px * (1.0 - dir * g.stop / 100.0), mk.szd);
        let target = g.target.map(|t| sign::round_px(p.entry_px * (1.0 + dir * t / 100.0), mk.szd));
        let old: Vec<u64> = st.orders.iter().filter(|o| o.coin == g.coin && o.reduce_only && o.trigger_px.is_some()).map(|o| o.oid).collect();
        if position_stop(g.net, &key, mk.asset, g.long, p.size, stop, target, &logf).await.is_ok() && !old.is_empty() {
            let cancels = old.into_iter().map(|o| CancelWire { a: mk.asset, o }).collect();
            let _ = live::exchange(g.net, &logf, "cancel", &key, &CancelAction { kind: "cancel".into(), cancels }).await;
        }
    }
}

/// Stop (and target) on a position: reduce-only triggers for its size.
async fn position_stop(net: Net, key: &PrivateKeySigner, asset: u32, long: bool, sz: f64, stop: f64, target: Option<f64>, logf: &LogF) -> Result<(), String> {
    let w = |x: f64| sign::float_to_wire(x);
    let sz = w(sz)?;
    let mut orders = vec![OrderWire { a: asset, b: !long, p: w(stop)?, s: sz.clone(), r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(stop)?, tpsl: "sl".into() }) }, c: None }];
    if let Some(t) = target {
        orders.push(OrderWire { a: asset, b: !long, p: w(t)?, s: sz, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(t)?, tpsl: "tp".into() }) }, c: None });
    }
    let v = live::exchange_keep_safe(net, logf, "auto-stop", key, &OrderAction { kind: "order".into(), orders, grouping: "positionTpsl".into(), builder: live::builder(false) }).await?;
    let (lines, bad) = live::statuses(&v);
    if bad {
        return Err(lines.join(" · "));
    }
    Ok(())
}

/// Cancel any open order, perp or spot (`coin` as Hyperliquid lists it).
pub async fn cancel(net: Net, key: &PrivateKeySigner, coin: &str, oid: u64, logf: &LogF) -> Result<(), String> {
    let asset = asset_of(net, coin).await?;
    live::exchange(net, logf, "cancel", key, &CancelAction { kind: "cancel".into(), cancels: vec![CancelWire { a: asset, o: oid }] }).await.map(|_| ())
}

pub async fn twap_cancel(db: &Db, net: Net, key: &PrivateKeySigner, coin: &str, twap_id: u64, logf: &LogF) -> Result<(), String> {
    let asset = asset_of(net, coin).await?;
    // The guard stays: whatever already filled still gets its stop.
    let _ = db;
    let v = live::exchange(net, logf, "twap-cancel", key, &TwapCancelAction { kind: "twapCancel".into(), a: asset, t: twap_id }).await?;
    if let Some(e) = v["response"]["data"]["status"]["error"].as_str() {
        return Err(e.into());
    }
    Ok(())
}

async fn asset_of(net: Net, coin: &str) -> Result<u32, String> {
    if let Some(m) = live::markets(net).await?.into_iter().find(|m| m.coin == coin) {
        return Ok(m.asset);
    }
    spot_markets(net).await?.into_iter().find(|m| m.coin == coin || m.name == coin).map(|m| m.asset).ok_or_else(|| format!("{coin} is not a market on Hyperliquid {}.", net.word()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spot_prices_keep_more_decimals_than_perps() {
        assert_eq!(sign::round_px_spot(0.0713134, 0), 0.071313);
        assert_eq!(sign::round_px(0.0713134, 0), 0.071313);
        assert_eq!(sign::round_px_spot(0.000123456, 0), 0.00012346);
        assert_eq!(sign::round_px_spot(62.51357, 2), 62.514);
    }

    #[test]
    fn triggers_fire_the_right_way() {
        assert_eq!(trigger_kind(true, 110.0, 100.0), "sl");
        assert_eq!(trigger_kind(false, 90.0, 100.0), "sl");
        assert_eq!(trigger_kind(true, 90.0, 100.0), "tp");
        assert_eq!(trigger_kind(false, 110.0, 100.0), "tp");
    }

    #[test]
    fn twap_action_encodes_in_sdk_field_order() {
        let a = TwapAction { kind: "twapOrder".into(), twap: TwapWire { a: 0, b: true, s: "0.001".into(), r: false, m: 30, t: false } };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"type":"twapOrder","twap":{"a":0,"b":true,"s":"0.001","r":false,"m":30,"t":false}}"#);
    }
}
