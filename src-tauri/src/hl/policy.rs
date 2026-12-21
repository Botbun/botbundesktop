//! What a Hyperliquid chart agent is allowed to do, as saved.
//!
//! The shape mirrors the setup form one to one, so what the person saw on
//! the Check step is exactly what runs. Everything is a closed set of
//! choices: rules are indicator conditions with numbers, never code.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Long,
    Short,
}

impl Side {
    pub fn sign(self) -> f64 {
        match self {
            Side::Long => 1.0,
            Side::Short => -1.0,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Side::Long => "long",
            Side::Short => "short",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Leg {
    pub side: Side,
    pub coin: String,
    /// Share of the trade size, percent. Ignored for one-coin setups.
    #[serde(default = "hundred")]
    pub weight_pct: f64,
}

fn hundred() -> f64 {
    100.0
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    One,
    Pair,
    Screen,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Close,
    Live,
    Within,
}

impl Default for When {
    fn default() -> Self {
        When::Close
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rule {
    /// The form's own id for the rule, echoed back with results.
    #[serde(default)]
    pub id: i64,
    /// "self" (the traded coin / each screened coin), "ETH/USD", "ETH/BTC",
    /// or a market index: TOTAL, TOTAL2, BTC.D, USDT.D.
    pub src: String,
    /// Timeframe in minutes: 5, 15, 60, 240, 1440.
    pub tf: u32,
    /// Indicator or pattern: rsi, ema_cross, price_ema, macd, bollinger,
    /// volume, breakout, breakdown, higher_lows, lower_highs, double_bottom,
    /// double_top, bull_flag, bear_flag, engulfing, bear_engulfing, hammer,
    /// shooting_star.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub p: Map<String, Value>,
    #[serde(default)]
    pub when: When,
    #[serde(default = "three")]
    pub within: u32,
}

fn three() -> u32 {
    3
}

impl Rule {
    pub fn num(&self, k: &str, d: f64) -> f64 {
        self.p.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(d)
    }
    pub fn int(&self, k: &str, d: usize) -> usize {
        self.num(k, d as f64).round().max(1.0) as usize
    }
    pub fn s(&self, k: &str, d: &str) -> String {
        self.p.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exit {
    /// "pct" or "atr".
    #[serde(default = "pct")]
    pub stop_kind: String,
    #[serde(default)]
    pub stop: f64,
    #[serde(default = "two")]
    pub atr_k: f64,
    #[serde(default = "sixty")]
    pub atr_tf: u32,
    /// ATR length in candles (TradingView default 14).
    #[serde(default = "fourteen")]
    pub atr_len: u32,
    /// ATR smoothing: rma (TradingView's default), sma, ema or wma. Agents
    /// saved before this setting existed keep the simple average they used.
    #[serde(default = "sma_word")]
    pub atr_ma: String,
    /// Take-profit percent; 0 = none.
    #[serde(default)]
    pub target: f64,
    /// Trailing stop percent; 0 = off.
    #[serde(default)]
    pub trail: f64,
    /// Close after this many hours; 0 = no limit.
    #[serde(default)]
    pub max_h: f64,
    /// Close early when any of these is true.
    #[serde(default)]
    pub rules: Vec<Rule>,
}

fn pct() -> String {
    "pct".into()
}
fn two() -> f64 {
    2.0
}
fn sixty() -> u32 {
    60
}
fn fourteen() -> u32 {
    14
}
fn sma_word() -> String {
    "sma".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub mode: Mode,
    pub legs: Vec<Leg>,
    /// Screener: coins to check.
    #[serde(default)]
    pub markets: Vec<String>,
    /// Screener: open at most this many at once; 0 = every coin that passes.
    #[serde(default = "one")]
    pub max_open: u32,
    pub rules: Vec<Rule>,
    /// Screener: market filter on fixed charts; all must pass.
    #[serde(default)]
    pub filters: Vec<Rule>,
    /// "all" or "atleast".
    #[serde(default = "all")]
    pub require: String,
    #[serde(default = "two_u")]
    pub at_least: u32,
    pub exit: Exit,
    /// AI screener: the AI makes the whole decision, by the person's own
    /// instructions. Screener only; no entry rules or market filter with it.
    #[serde(default)]
    pub ai_pick: Option<AiPick>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiPick {
    /// The person's instructions to the AI.
    pub brief: String,
    /// "auto", "local" or a provider id.
    #[serde(default = "auto")]
    pub source: String,
    /// The AI chooses the stop inside [stop_min, stop_max] percent.
    #[serde(default = "stop_lo")]
    pub stop_min: f64,
    #[serde(default = "stop_hi")]
    pub stop_max: f64,
    /// The AI chooses the target between the stop and this; 0 = no target.
    #[serde(default = "target_hi")]
    pub target_max: f64,
    #[serde(default = "sixty_u")]
    pub timeout_secs: u32,
    /// Most coins shown to the AI per check (best by strength first).
    #[serde(default = "twelve")]
    pub max_coins: u32,
    /// The one limit the person sets: the most one trade may lose, USD.
    /// The AI chooses each stop up to this; 0 = use `stop_max`.
    #[serde(default)]
    pub max_loss_usd: f64,
    /// The chart the AI trades on: its candles are listed in each question
    /// (5, 15, 60 or 240 minutes).
    #[serde(default = "fifteen_u")]
    pub main_tf: u32,
    /// Timeframes of each coin's own chart that are summarised for the AI.
    #[serde(default = "coin_tfs")]
    pub coin_tfs: Vec<u32>,
    /// Recent candles of the main chart listed for the AI (20, 40 or 80).
    #[serde(default = "forty")]
    pub rows: u32,
    /// Send market charts (BTC, TOTAL, dominance...) with every question.
    #[serde(default = "yes")]
    pub market: bool,
    /// Up to four market charts, each with its own timeframe.
    #[serde(default = "market_charts")]
    pub market_charts: Vec<ChartPick>,
    /// Also list the last 24 candles of each market chart (longer questions).
    #[serde(default)]
    pub market_full: bool,
    /// The AI reviews each open trade: hold, tighten the stop, or close.
    #[serde(default = "yes")]
    pub review: bool,
    /// Minutes between reviews of one open trade (5, 15, 30 or 60).
    #[serde(default = "fifteen_u")]
    pub review_every_min: u32,
    /// How many of this agent's last closed trades the AI sees (0 = none),
    /// so it can learn from how they ended.
    #[serde(default = "ten_u")]
    pub history_n: u32,
}

fn ten_u() -> u32 {
    10
}

/// One chart sent to the AI as market context: "BTC/USD", "TOTAL", "BTC.D",
/// "ETH/BTC"..., and its timeframe in minutes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChartPick {
    pub src: String,
    pub tf: u32,
}

fn coin_tfs() -> Vec<u32> {
    vec![15, 60, 240]
}
fn forty() -> u32 {
    40
}
fn yes() -> bool {
    true
}
fn market_charts() -> Vec<ChartPick> {
    [("BTC/USD", 240), ("TOTAL", 1440), ("BTC.D", 240), ("USDT.D", 240)].iter().map(|(s, t)| ChartPick { src: s.to_string(), tf: *t }).collect()
}

/// Is `src` a chart the app can build (a coin, a pair or a market index)?
fn chart_ok(src: &str, coins: &[String]) -> bool {
    if INDEXES.contains(&src) {
        return true;
    }
    if let Some(c) = src.strip_suffix("/USD") {
        return coins.iter().any(|x| x == c);
    }
    if let Some((a, b)) = src.split_once('/') {
        return a != b && coins.iter().any(|x| x == a) && coins.iter().any(|x| x == b);
    }
    false
}

impl AiPick {
    /// Widest stop the AI may use, percent of price: the person's max loss
    /// on this size and leverage, and never near liquidation.
    pub fn stop_cap(&self, size_usd: f64, lev: f64) -> f64 {
        let by_loss = if self.max_loss_usd > 0.0 { self.max_loss_usd / (size_usd * lev).max(1e-9) * 100.0 } else { self.stop_max };
        by_loss.min(liq_move_pct(lev) * 0.6 * 0.95)
    }
}

fn stop_lo() -> f64 {
    1.0
}
fn stop_hi() -> f64 {
    5.0
}
fn target_hi() -> f64 {
    15.0
}
fn sixty_u() -> u32 {
    60
}
fn twelve() -> u32 {
    12
}
fn fifteen_u() -> u32 {
    15
}

fn one() -> u32 {
    1
}
fn two_u() -> u32 {
    2
}
fn all() -> String {
    "all".into()
}

impl Setup {
    pub fn need(&self) -> usize {
        let n = self.rules.len();
        if self.require == "all" {
            n
        } else {
            (self.at_least as usize).clamp(1, n.max(1))
        }
    }
    pub fn side(&self) -> Side {
        self.legs.first().map(|l| l.side).unwrap_or(Side::Long)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Policy {
    pub name: String,
    pub setups: Vec<Setup>,
    /// Margin per trade, USD (paper).
    pub size_usd: f64,
    /// 1x to 3x.
    #[serde(default = "lev1")]
    pub leverage: f64,
    /// How often the rules are checked, in minutes (1, 5, 15 or 60).
    /// Stop-loss, take-profit, trailing stop and time limit are watched every
    /// sweep regardless.
    #[serde(default = "one")]
    pub check_every_min: u32,
    /// AI second opinion before each trade; None = off.
    #[serde(default)]
    pub ai: Option<AiGate>,
}

/// The AI's say before a trade. It can only stop a trade the rules allowed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiGate {
    /// "auto" (the AI chosen in Settings), "local", or a provider id.
    #[serde(default = "auto")]
    pub source: String,
    /// Seconds to wait for an answer (5 to 120).
    #[serde(default = "thirty")]
    pub timeout_secs: u32,
    /// "skip" (default) or "trade" on the rules alone when there is no answer.
    #[serde(default = "skip")]
    pub on_no_answer: String,
}

fn auto() -> String {
    "auto".into()
}
fn thirty() -> u32 {
    30
}
fn skip() -> String {
    "skip".into()
}

pub const CHECK_CHOICES: [u32; 4] = [1, 5, 15, 60];

fn lev1() -> f64 {
    1.0
}

pub const KINDS: [&str; 20] = [
    "rsi", "ema_cross", "price_ema", "macd", "bollinger", "adx", "ma_slope", "volume", "breakout", "breakdown", "higher_lows", "lower_highs",
    "double_bottom", "double_top", "bull_flag", "bear_flag", "engulfing", "bear_engulfing", "hammer", "shooting_star",
];
pub const INDEXES: [&str; 4] = ["TOTAL", "TOTAL2", "BTC.D", "USDT.D"];

/// Liquidation distance at a leverage, as a percent move against the position
/// (isolated margin, about 1 % kept back for maintenance).
pub fn liq_move_pct(lev: f64) -> f64 {
    (1.0 / lev.max(1.0) - 0.01) * 100.0
}

fn check_rule(r: &Rule, coins: &[String], allow_self: bool, what: &str, errs: &mut Vec<String>) {
    if !KINDS.contains(&r.kind.as_str()) {
        errs.push(format!("{what}: unknown signal \"{}\"", r.kind));
    }
    if !crate::hl::api::TIMEFRAMES.contains(&r.tf) {
        errs.push(format!("{what}: timeframe {} min is not offered", r.tf));
    }
    let src = r.src.as_str();
    if src == "self" {
        if !allow_self {
            errs.push(format!("{what}: a market filter must use a fixed chart"));
        }
    } else if INDEXES.contains(&src) {
    } else if let Some(c) = src.strip_suffix("/USD") {
        if !coins.iter().any(|x| x == c) {
            errs.push(format!("{what}: {c} is not a Hyperliquid market"));
        }
    } else if let Some((a, b)) = src.split_once('/') {
        for c in [a, b] {
            if !coins.iter().any(|x| x == c) {
                errs.push(format!("{what}: {c} is not a Hyperliquid market"));
            }
        }
        if a == b {
            errs.push(format!("{what}: a pair needs two different coins"));
        }
    } else {
        errs.push(format!("{what}: unknown chart \"{src}\""));
    }
    if r.when == When::Within && !(2..=20).contains(&r.within) {
        errs.push(format!("{what}: \"any of the last\" must be 2 to 20 closes"));
    }
}

/// Everything wrong with a policy, in plain words. Empty means it can run.
/// `coins` is the list of live Hyperliquid markets; `tradable` the ones
/// liquid enough to trade.
pub fn validate(p: &Policy, coins: &[String], tradable: &[String]) -> Vec<String> {
    validate_with(p, coins, tradable, 3.0)
}

/// `validate` with the person's max leverage (Account setting, up to 50x).
pub fn validate_with(p: &Policy, coins: &[String], tradable: &[String], max_lev: f64) -> Vec<String> {
    let mut e = Vec::new();
    if p.name.trim().is_empty() {
        e.push("Give the agent a name.".into());
    }
    if p.setups.is_empty() {
        e.push("Add at least one setup.".into());
    }
    if !(10.0..=100_000.0).contains(&p.size_usd) {
        e.push("Trade size must be between $10 and $100,000.".into());
    }
    if !CHECK_CHOICES.contains(&p.check_every_min) {
        e.push("Check the rules every 1, 5, 15 or 60 minutes.".into());
    }
    let max_lev = max_lev.clamp(1.0, 50.0);
    if !(1.0..=max_lev).contains(&p.leverage) || p.leverage.fract() != 0.0 {
        e.push(format!("Leverage must be a whole number from 1x to {max_lev}x (your max on the Account page)."));
    }
    for (i, s) in p.setups.iter().enumerate() {
        let w = format!("Setup {}", i + 1);
        match s.mode {
            Mode::One => {
                if s.legs.len() != 1 {
                    e.push(format!("{w}: pick one coin."));
                }
            }
            Mode::Pair => {
                let longs = s.legs.iter().filter(|l| l.side == Side::Long).count();
                let shorts = s.legs.len() - longs;
                if s.legs.len() < 2 || s.legs.len() > 4 || longs == 0 || shorts == 0 {
                    e.push(format!("{w}: a pair needs a long leg and a short leg (2 to 4 legs)."));
                }
                let mut seen = std::collections::HashSet::new();
                if !s.legs.iter().all(|l| seen.insert(l.coin.clone())) {
                    e.push(format!("{w}: each coin can be in only one leg."));
                }
                if s.legs.iter().any(|l| !(5.0..=100.0).contains(&l.weight_pct)) {
                    e.push(format!("{w}: each leg needs 5% to 100% of the size."));
                }
            }
            Mode::Screen => {
                if s.legs.is_empty() {
                    e.push(format!("{w}: choose long or short."));
                }
                if s.markets.is_empty() {
                    e.push(format!("{w}: choose at least one coin to check."));
                }
                for c in &s.markets {
                    if !coins.contains(c) {
                        e.push(format!("{w}: {c} is not a Hyperliquid market."));
                    }
                }
            }
        }
        if s.mode != Mode::Screen {
            for l in &s.legs {
                if !tradable.contains(&l.coin) {
                    e.push(format!("{w}: {} does not trade enough on Hyperliquid to trade safely.", l.coin));
                }
            }
        }
        if let Some(ap) = &s.ai_pick {
            if s.mode != Mode::Screen {
                e.push(format!("{w}: the AI screener needs Screener mode."));
            }
            let n = ap.brief.trim().chars().count();
            if !(10..=2000).contains(&n) {
                e.push(format!("{w}: write the AI's instructions (10 to 2,000 characters)."));
            }
            if !(ap.max_loss_usd > 0.0) {
                e.push(format!("{w}: set the most one AI trade may lose."));
            } else if ap.stop_cap(p.size_usd, p.leverage) < 0.5 {
                e.push(format!("{w}: a ${:.0} max loss on a ${:.0} trade at {}x leaves the AI less than a 0.5% stop; raise the max loss or lower the size.", ap.max_loss_usd, p.size_usd, p.leverage));
            }
            if s.exit.trail > 0.0 || s.exit.max_h > 0.0 || !s.exit.rules.is_empty() {
                e.push(format!("{w}: an AI trader's trades close only at the AI's stop and target (or by you); remove the trailing stop, time limit and exit rules."));
            }
            if ![5, 15, 60, 240].contains(&ap.main_tf) {
                e.push(format!("{w}: pick the AI's main chart: 5m, 15m, 1h or 4h."));
            }
            if !(1..=20).contains(&ap.max_coins) {
                e.push(format!("{w}: show the AI 1 to 20 coins per check."));
            }
            if ap.coin_tfs.is_empty() || ap.coin_tfs.iter().any(|t| !crate::hl::api::TIMEFRAMES.contains(t)) {
                e.push(format!("{w}: pick at least one timeframe of each coin's chart for the AI (5m, 15m, 1h, 4h or 1D)."));
            }
            if !(10..=100).contains(&ap.rows) {
                e.push(format!("{w}: show the AI 10 to 100 recent candles."));
            }
            if ap.market {
                if ap.market_charts.is_empty() || ap.market_charts.len() > 4 {
                    e.push(format!("{w}: market data needs 1 to 4 charts (or switch it off)."));
                }
                for c in &ap.market_charts {
                    if !crate::hl::api::TIMEFRAMES.contains(&c.tf) {
                        e.push(format!("{w}: market chart {} has a timeframe that is not offered.", c.src));
                    }
                    if !chart_ok(&c.src, coins) {
                        e.push(format!("{w}: market chart \"{}\" is not a chart the app can build.", c.src));
                    }
                }
            }
            if ![0, 5, 10, 20].contains(&ap.history_n) {
                e.push(format!("{w}: show the AI 0, 5, 10 or 20 past trades."));
            }
            if ap.review && ![5, 15, 30, 60].contains(&ap.review_every_min) {
                e.push(format!("{w}: open trades are reviewed every 5, 15, 30 or 60 minutes."));
            }
            if p.check_every_min < 5 {
                e.push(format!("{w}: an AI screener checks every 5, 15 or 60 minutes (each check is one AI question)."));
            }
            if !s.rules.is_empty() || !s.filters.is_empty() {
                e.push(format!("{w}: an AI screener trades on your instructions only; remove its indicator rules and market filter so they cannot contradict the AI."));
            }
        } else if s.rules.is_empty() {
            e.push(format!("{w}: add at least one entry rule."));
        }
        for r in &s.rules {
            check_rule(r, coins, true, &w, &mut e);
            if s.mode == Mode::Screen && r.src != "self" {
                e.push(format!("{w}: screener conditions run on each coin's own chart."));
            }
        }
        for r in &s.filters {
            check_rule(r, coins, false, &format!("{w} market filter"), &mut e);
        }
        for r in &s.exit.rules {
            check_rule(r, coins, true, &format!("{w} exit rule"), &mut e);
        }
        let x = &s.exit;
        match x.stop_kind.as_str() {
            "pct" => {
                // `stop` is the price move; the form shows it as a share of the
                // trade (price move × leverage).
                if !(0.2..=50.0).contains(&x.stop) {
                    e.push(format!("{w}: a stop-loss is required (at least {:.1}% of the trade at {}x).", 0.2 * p.leverage, p.leverage));
                } else if x.stop >= liq_move_pct(p.leverage) * 0.6 {
                    e.push(format!(
                        "{w}: a {:.1}% stop (of the trade) is too close to liquidation at {}x.",
                        x.stop * p.leverage,
                        p.leverage
                    ));
                }
            }
            "atr" => {
                if !(0.5..=6.0).contains(&x.atr_k) || !crate::hl::api::TIMEFRAMES.contains(&x.atr_tf) {
                    e.push(format!("{w}: the automatic stop needs 0.5 to 6 × ATR on a listed timeframe."));
                }
                if !(2..=100).contains(&x.atr_len) || !["rma", "sma", "ema", "wma"].contains(&x.atr_ma.as_str()) {
                    e.push(format!("{w}: ATR length must be 2 to 100 with RMA, SMA, EMA or WMA smoothing."));
                }
            }
            _ => e.push(format!("{w}: a stop-loss is required.")),
        }
        if x.target < 0.0 || x.target > 500.0 || x.trail < 0.0 || x.trail > 50.0 || x.max_h < 0.0 || x.max_h > 24.0 * 90.0 {
            e.push(format!("{w}: take-profit, trailing stop or time limit is out of range."));
        }
    }
    e
}
