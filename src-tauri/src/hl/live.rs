//! Real Hyperliquid account: the user's own account, traded through an API
//! wallet ("trading key") that BotBun makes and keeps encrypted on this PC.
//!
//! - The user's own wallet owns the money. Only it can withdraw. BotBun
//!   never sees its key.
//! - The trading key can place and cancel orders once the user has approved it
//!   on Hyperliquid's own API page. It cannot withdraw.
//! - Two networks: **testnet** (mock USDC) and **mainnet** (real money). Each
//!   agent chooses one (Paper / Testnet / Mainnet); the same trading key is
//!   approved on each network separately.
//! - Every order carries its stop-loss and take-profit as exchange-side
//!   trigger orders, so they work even if this PC is off.

use super::api::now_ms;
use super::paper;
use super::sign::{self, Builder, CancelAction, CancelWire, Limit, LeverageAction, OrderAction, OrderType, OrderWire, Sig, Trigger};
use alloy::signers::local::PrivateKeySigner;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const TESTNET_API: &str = "https://api.hyperliquid-testnet.xyz";
pub const TESTNET_APP: &str = "https://app.hyperliquid-testnet.xyz";
pub const MAINNET_API: &str = "https://api.hyperliquid.xyz";
pub const MAINNET_APP: &str = "https://app.hyperliquid.xyz";

/// Which Hyperliquid network a live call goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Net {
    #[default]
    Testnet,
    Mainnet,
}

impl Net {
    pub fn api(self) -> &'static str {
        match self { Net::Testnet => TESTNET_API, Net::Mainnet => MAINNET_API }
    }
    pub fn app(self) -> &'static str {
        match self { Net::Testnet => TESTNET_APP, Net::Mainnet => MAINNET_APP }
    }
    pub fn word(self) -> &'static str {
        match self { Net::Testnet => "testnet", Net::Mainnet => "mainnet" }
    }
    /// The name Hyperliquid's signatures use.
    pub fn chain(self) -> &'static str {
        match self { Net::Testnet => "Testnet", Net::Mainnet => "Mainnet" }
    }
    pub fn is_mainnet(self) -> bool {
        self == Net::Mainnet
    }
    /// `hl_agents.live`: 0 paper, 1 testnet, 2 mainnet.
    pub fn code(self) -> i64 {
        match self { Net::Testnet => 1, Net::Mainnet => 2 }
    }
    pub fn from_code(c: i64) -> Option<Net> {
        match c { 1 => Some(Net::Testnet), 2 => Some(Net::Mainnet), _ => None }
    }
    pub fn parse(w: &str) -> Option<Net> {
        match w { "testnet" => Some(Net::Testnet), "mainnet" => Some(Net::Mainnet), _ => None }
    }
}
/// BotBun's builder fee (the owner's choice, 2026-11-30). Hyperliquid adds
/// it to every fill of an order that carries it and pays it to this wallet.
/// Fees are in tenths of a basis point: 40 = 0.04 %.
pub const BUILDER_ADDR: &str = "0x5ff9264c8d00931cc601815c77778d08e4a0df10";
pub const BUILDER_PERP: u32 = 40;
pub const BUILDER_SPOT: u32 = 400;
/// What a user approves, once per network: the larger of the two rates, so
/// one approval covers perps and spot. Hyperliquid's own percent format.
pub const BUILDER_MAX: &str = "0.4%";

/// The fee an order carries, on perps or spot.
pub fn builder(spot: bool) -> Option<Builder> {
    Some(Builder { b: BUILDER_ADDR.to_string(), f: if spot { BUILDER_SPOT } else { BUILDER_PERP } })
}

/// 40 -> "0.04%", 400 -> "0.4%".
pub fn fee_word(f: u32) -> String {
    let s = format!("{:.3}", f as f64 / 1000.0);
    format!("{}%", s.trim_end_matches('0').trim_end_matches('.'))
}

fn fee_memo() -> &'static std::sync::Mutex<std::collections::HashMap<String, (u32, i64)>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (u32, i64)>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// The most this account has approved for BotBun's fee, in tenths of a
/// basis point (0 = not approved). Asks Hyperliquid and remembers the answer.
pub async fn builder_approved(net: Net, user: &str) -> Result<u32, String> {
    let v = info(net, json!({"type": "maxBuilderFee", "user": user.to_lowercase(), "builder": BUILDER_ADDR})).await?;
    let r = v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0).min(u32::MAX as u64) as u32;
    fee_memo().lock().unwrap().insert(memo_key(net, user, BUILDER_ADDR), (r, now_ms()));
    Ok(r)
}

/// Forget the remembered approval, so the next check asks Hyperliquid.
pub fn builder_forget(net: Net, user: &str) {
    fee_memo().lock().unwrap().remove(&memo_key(net, user, BUILDER_ADDR));
}

/// New trades wait until the account has approved BotBun's fee (the
/// owner's rule, 2026-11-30). A fresh "approved" answer is trusted for 30
/// minutes; if Hyperliquid can't be asked, an earlier "approved" still counts
/// (an order whose fee is no longer approved is refused by Hyperliquid anyway).
pub async fn require_builder(net: Net, user: &str, spot: bool) -> Result<(), String> {
    let need = if spot { BUILDER_SPOT } else { BUILDER_PERP };
    let cached = fee_memo().lock().unwrap().get(&memo_key(net, user, BUILDER_ADDR)).cloned();
    if let Some((r, at)) = cached {
        if r >= need && now_ms() - at < 30 * 60_000 {
            return Ok(());
        }
    }
    match builder_approved(net, user).await {
        Ok(r) if r >= need => Ok(()),
        Ok(_) => Err(format!(
            "Approve BotBun's trading fee first ({} of each fill on perpetuals, {} on spot). Open the Account page and click \"Approve fee\" for {}. Closing and cancelling still work.",
            fee_word(BUILDER_PERP), fee_word(BUILDER_SPOT), net.word()
        )),
        Err(e) => match cached {
            Some((r, _)) if r >= need => Ok(()),
            _ => Err(format!("Could not check the trading-fee approval on Hyperliquid ({e}). Nothing was sent; try again in a minute.")),
        },
    }
}
/// Market orders are sent as an IOC limit this far through the mid price.
pub(crate) const SLIPPAGE: f64 = 0.01;
/// Hyperliquid's minimum order value.
/// The most the Account setting allows for hand trades (markets cap lower).
pub const MAX_LEVERAGE: u32 = 50;

/// Max leverage (Account setting), 1x–50x; 3x until changed. Caps the
/// person's own trades and what an agent may be saved with.
pub fn hand_max_leverage(db: &Connection) -> u32 {
    get(db, "hand_max_leverage").and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, MAX_LEVERAGE)
}

pub fn set_hand_max_leverage(db: &Connection, v: u32) -> Result<u32, String> {
    if !(1..=MAX_LEVERAGE).contains(&v) {
        return Err(format!("Choose 1x to {MAX_LEVERAGE}x."));
    }
    put(db, "hand_max_leverage", &v.to_string())?;
    Ok(v)
}

pub(crate) const MIN_ORDER_USD: f64 = 10.0;

static LAST_NONCE: AtomicU64 = AtomicU64::new(0);

/// Millisecond nonces, strictly increasing even within one millisecond.
fn nonce() -> u64 {
    let now = now_ms() as u64;
    let mut cur = LAST_NONCE.load(Ordering::SeqCst);
    loop {
        let next = now.max(cur + 1);
        match LAST_NONCE.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return next,
            Err(x) => cur = x,
        }
    }
}

/// One client for every call, so the connection to Hyperliquid is reused
/// instead of set up again for each request.
fn http() -> reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    // Short idle life and TCP keepalive, so a connection left over from a
    // sleeping PC or a changed network is not reused for long.
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .pool_idle_timeout(Duration::from_secs(20))
            .tcp_keepalive(Duration::from_secs(15))
            .user_agent("BotBun/1.0")
            .build()
            .expect("http")
    })
    .clone()
}

/// A small rolling log of Hyperliquid requests (hl_net.log next to the
/// database): when, which, how long, and the outcome. For finding why the
/// app cannot reach Hyperliquid on a given PC; no keys or signatures.
pub(crate) fn netlog(line: &str) {
    use std::io::Write;
    let Ok(base) = std::env::var("APPDATA") else { return };
    let p = std::path::Path::new(&base).join(crate::migrate::NEW_ID).join("hl_net.log");
    if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {line}", now_ms());
    }
}

/// Hyperliquid requests run on their own two threads. On the app's shared
/// threads they stalled for the first minute after start (a 20 s timeout fired
/// after 40 s), crowded out by everything else the app starts; here nothing
/// else runs, so the network work and its timeouts always make progress.
fn net_rt() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("hl-net").enable_all().build().expect("hl-net runtime"))
}

/// A failure that means Hyperliquid or the line is not answering (as opposed
/// to Hyperliquid refusing one request): these start the shared pause.
fn is_outage(e: &str) -> bool {
    e.contains("did not answer") || e.contains("request stopped") || e.contains("answered 429") || e.contains("answered 5")
}

async fn post(net: Net, path: &str, body: &Value) -> Result<Value, String> {
    let t0 = std::time::Instant::now();
    // Reads wait out the pause; orders and closes always go.
    if path == "/info" {
        if let Err(e) = super::backoff::check(net.word(), t0) {
            return Err(e);
        }
    }
    let kind = body["type"].as_str().or_else(|| body["action"]["type"].as_str()).unwrap_or("?").to_string();
    let (p, b) = (path.to_string(), body.clone());
    let r = match net_rt().spawn(async move { post_inner(net, &p, &b).await }).await {
        Ok(r) => r,
        Err(e) => Err(format!("Hyperliquid {} request stopped: {e}", net.word())),
    };
    netlog(&format!("{} {path} {kind} {}ms {}", net.word(), t0.elapsed().as_millis(), match &r { Ok(_) => "ok".to_string(), Err(e) => format!("ERR {}", e.chars().take(200).collect::<String>()) }));
    match &r {
        Ok(_) => super::backoff::succeeded(net.word()),
        Err(e) if is_outage(e) => {
            let w = super::backoff::failed(net.word(), std::time::Instant::now());
            netlog(&format!("{} pausing reads for {} s", net.word(), w.as_secs()));
        }
        Err(_) => {}
    }
    r
}

/// An error with every cause behind it (DNS, refused, TLS, timeout...).
fn chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(c) = src {
        s.push_str(" <- ");
        s.push_str(&c.to_string());
        src = c.source();
    }
    s
}

async fn post_inner(net: Net, path: &str, body: &Value) -> Result<Value, String> {
    let w = net.word();
    let url = format!("{}{path}", net.api());
    let started = std::time::Instant::now();
    let r = match http().post(&url).json(body).send().await {
        Ok(r) => r,
        // A stale pooled connection fails at once: try once more on a
        // brand-new connection. Only when it failed fast; after a timeout
        // the line itself is the problem and a second connection only adds
        // to the router's load. Info reads only; an order is never sent twice.
        Err(e) if path == "/info" && started.elapsed() < Duration::from_millis(1500) => { netlog(&format!("{} first try failed: {}", net.word(), chain(&e))); reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .pool_max_idle_per_host(0)
            .user_agent("BotBun/1.0")
            .build()
            .map_err(|e| e.to_string())?
            .post(&url)
            .json(body)
            .send()
            .await
            .map_err(|e| format!("Hyperliquid {w} did not answer: {}", chain(&e)))? }
        Err(e) => return Err(format!("Hyperliquid {w} did not answer: {}", chain(&e))),
    };
    let status = r.status();
    let text = r.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("Hyperliquid {w} answered {status}: {text}"));
    }
    serde_json::from_str(&text).map_err(|_| format!("Hyperliquid {w} sent something unreadable: {text}"))
}

pub async fn info(net: Net, body: Value) -> Result<Value, String> {
    post(net, "/info", &body).await
}

pub(crate) fn f(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

// ------------------------------------------------------------------ settings

// ------------------------------------------------------------------ eligibility
//
// Live trading (testnet and mainnet) is BotBun's own policy-restricted
// feature: before the first live order the person confirms, on the Account
// page, that they are not in or connected to the places below. Accepting the
// Terms does not count. Only the confirmation is kept (list version, time,
// hash of the exact text shown); never the person's country. Closing,
// reducing and cancelling are never blocked, so nobody is stuck in a trade.

/// Bump when the list or the statements change: everyone confirms again.
pub const REGIONS_VERSION: &str = "R1";
/// Places where live trading may not be used (Terms of Use, section 6).
pub const RESTRICTED: [&str; 7] = [
    "United States of America",
    "Ontario, Canada",
    "Cuba",
    "Iran",
    "North Korea (DPRK)",
    "The Crimea region of Ukraine",
    "The so-called Donetsk and Luhansk People's Republics (Ukraine)",
];
/// Sanctioned places whose citizens may not use live trading wherever they live.
pub const SANCTIONED: [&str; 5] = ["Cuba", "Iran", "North Korea", "Crimea", "the Donetsk and Luhansk regions"];
pub fn confirm_lines() -> Vec<String> {
    vec![
        "I do not live in, and I am not currently in, any of these places.".into(),
        "No company I trade for is incorporated or registered in any of these places.".into(),
        format!("I am not a citizen of {}.", SANCTIONED.join(", ").replacen(", the Donetsk", " or the Donetsk", 1)),
        "I am not using a VPN, proxy or anything else to hide my location.".into(),
    ]
}
/// The exact text the person confirms; its hash goes in the record.
pub fn eligibility_text() -> String {
    format!("{REGIONS_VERSION}\n{}\n{}", RESTRICTED.join("\n"), confirm_lines().join("\n"))
}
/// When the current list was confirmed (ms), if it was.
pub fn eligible_at(db: &Connection) -> Option<i64> {
    let v: Value = serde_json::from_str(&get(db, "eligibility")?).ok()?;
    (v["version"].as_str() == Some(REGIONS_VERSION) && v["hash"].as_str() == Some(crate::legal::digest(&eligibility_text()).as_str())).then(|| v["at"].as_i64().unwrap_or(0))
}
pub fn confirm_eligibility(db: &Connection, version: &str) -> Result<(), String> {
    if version != REGIONS_VERSION {
        return Err("The list changed while you were reading it. Please review it again.".into());
    }
    put(db, "eligibility", &json!({"version": REGIONS_VERSION, "hash": crate::legal::digest(&eligibility_text()), "at": now_ms()}).to_string())
}
pub fn withdraw_eligibility(db: &Connection) {
    del(db, "eligibility");
}
/// Refuse a new live position until the current list is confirmed.
pub fn require_eligible(db: &Connection) -> Result<(), String> {
    match eligible_at(db) {
        Some(_) => Ok(()),
        None => Err("Live trading is off until you confirm where you may use it. Open the Account page and review \"Where live trading is not allowed\". Closing and cancelling still work.".into()),
    }
}

pub(crate) fn get(db: &Connection, k: &str) -> Option<String> {
    db.query_row("SELECT value FROM hl_settings WHERE key=?1", params![k], |r| r.get(0)).optional().ok().flatten()
}
pub(crate) fn put(db: &Connection, k: &str, v: &str) -> Result<(), String> {
    db.execute("INSERT INTO hl_settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![k, v])
        .map(|_| ())
        .map_err(|e| e.to_string())
}
fn del(db: &Connection, k: &str) {
    let _ = db.execute("DELETE FROM hl_settings WHERE key=?1", params![k]);
}

pub fn ensure_schema(db: &Connection) {
    let _ = db.execute_batch(
        "CREATE TABLE IF NOT EXISTS hl_live_log(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts INTEGER NOT NULL,
            kind TEXT NOT NULL,
            request TEXT NOT NULL,
            response TEXT NOT NULL);",
    );
}

fn log(db: &Connection, kind: &str, req: &Value, resp: &str) {
    let _ = db.execute("INSERT INTO hl_live_log(ts,kind,request,response) VALUES(?1,?2,?3,?4)", params![now_ms(), kind, req.to_string(), resp]);
}

pub fn valid_address(a: &str) -> bool {
    a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn account(db: &Connection) -> Option<String> {
    get(db, "live_account")
}

pub fn set_account(db: &Connection, addr: &str) -> Result<(), String> {
    let a = addr.trim();
    if !valid_address(a) {
        return Err("That is not an address. It starts with 0x and has 40 more letters and digits.".into());
    }
    put(db, "live_account", &a.to_lowercase())
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AgentRec {
    pub address: String,
    pub created_ms: i64,
    /// "made here" or "imported".
    pub origin: String,
    sealed: String,
}

pub fn agent(db: &Connection) -> Option<AgentRec> {
    get(db, "live_agent").and_then(|s| serde_json::from_str(&s).ok())
}

fn store_agent(db: &Connection, key: &PrivateKeySigner, origin: &str) -> Result<AgentRec, String> {
    let hex = format!("0x{}", alloy::hex::encode(key.to_bytes()));
    let sealed = crate::crypto::seal(&hex);
    if sealed.is_empty() {
        return Err("Windows could not encrypt the trading key, so it was not saved.".into());
    }
    let rec = AgentRec { address: format!("{}", key.address()).to_lowercase(), created_ms: now_ms(), origin: origin.into(), sealed };
    put(db, "live_agent", &serde_json::to_string(&rec).map_err(|e| e.to_string())?)?;
    Ok(rec)
}

/// Make a new trading key on this PC (replacing any old one).
pub fn create_agent(db: &Connection) -> Result<AgentRec, String> {
    store_agent(db, &PrivateKeySigner::random(), "made here")
}

/// Use an API wallet key generated on Hyperliquid's API page instead.
pub fn import_agent(db: &Connection, key_hex: &str) -> Result<AgentRec, String> {
    let k = key_hex.trim();
    let key: PrivateKeySigner = k.parse().map_err(|_| "That is not an API wallet private key (0x followed by 64 letters and digits).".to_string())?;
    store_agent(db, &key, "imported")
}

pub fn forget_agent(db: &Connection) {
    del(db, "live_agent");
}

fn signer(db: &Connection) -> Result<PrivateKeySigner, String> {
    let rec = agent(db).ok_or("Create the trading key first.")?;
    let hex = crate::crypto::open(&rec.sealed);
    if hex.is_empty() {
        return Err("The trading key could not be read on this Windows account. Create a new one.".into());
    }
    hex.parse().map_err(|_| "The stored trading key is damaged. Create a new one.".to_string())
}

// ------------------------------------------------------------------ status

#[derive(Serialize, Clone, Debug)]
pub struct Approval {
    pub name: String,
    pub valid_until_ms: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct LivePos {
    pub coin: String,
    pub side: String,
    pub size: f64,
    pub entry_px: f64,
    pub mark_px: f64,
    pub value: f64,
    pub pnl: f64,
    pub roe_pct: f64,
    pub liq_px: Option<f64>,
    pub leverage: f64,
    pub margin: f64,
}

#[derive(Serialize, Clone, Debug)]
pub struct LiveOrder {
    pub coin: String,
    pub side: String,
    pub px: f64,
    pub sz: f64,
    pub oid: u64,
    pub kind: String,
    pub trigger_px: Option<f64>,
    pub reduce_only: bool,
    pub ts: i64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub network: String,
    pub account: Option<String>,
    pub agent: Option<String>,
    pub agent_created_ms: Option<i64>,
    pub agent_origin: Option<String>,
    pub approval: Option<Approval>,
    pub account_value: f64,
    pub withdrawable: f64,
    pub margin_used: f64,
    pub positions: Vec<LivePos>,
    pub orders: Vec<LiveOrder>,
    pub error: Option<String>,
    pub api_page: String,
    pub faucet: String,
    pub builder_fee: Option<String>,
    /// USDC in the Spot balance. Perp trades use the Perps balance, so money
    /// sitting in Spot has to be moved first.
    pub spot_usdc: f64,
    /// Hyperliquid "unified account" (or portfolio margin): Spot USDC is
    /// perp margin too, so the Perps balance alone reads $0.
    pub unified: bool,
    /// USDC a new perp trade can use: Perps free, plus free Spot USDC on a
    /// unified account.
    pub trade_free: f64,
    /// The approval could not be checked this time and nothing is known
    /// yet; `approval` being empty then does not mean "not approved".
    pub approval_unchecked: bool,
    /// The account has approved BotBun's trading fee (up to the spot rate)
    /// on this network. None = not asked yet (no approved Agent Wallet) or
    /// Hyperliquid could not be asked and nothing is known. The app counts the
    /// connection as finished only when this is Some(true).
    pub fee_ok: Option<bool>,
}

/// `status` for screens: several screens poll at once, so a reading under
/// 5 s old is shared. Trading code calls `status` directly, never this.
pub async fn status_cached(net: Net, account: Option<String>, agent: Option<AgentRec>) -> Status {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (std::time::Instant, Status)>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{}|{}|{}", net.word(), account.as_deref().unwrap_or(""), agent.as_ref().map(|a| a.address.as_str()).unwrap_or(""));
    if let Some((t, st)) = cache.lock().unwrap().get(&key) {
        if t.elapsed() < Duration::from_secs(5) {
            return st.clone();
        }
    }
    let st = status(net, account, agent).await;
    // A failed reading is shared too (for the same 5 s): several screens
    // polling at once must not multiply requests while Hyperliquid is slow.
    cache.lock().unwrap().insert(key, (std::time::Instant::now(), st.clone()));
    st
}

// ------------------------------------------------------------------ remembered approval
//
// Whether the Agent Wallet is approved changes only when the person approves
// or revokes, so it is not asked on every reading: a confirmed approval is
// trusted for 10 minutes (a "not approved" answer for 30 s, so a fresh
// approval shows quickly), and kept on disk so the app knows it at start.
// A refused or failed check keeps the last answer instead of turning into
// "not approved" - Hyperliquid's per-minute limit is shared with the agents'
// chart scans, and the approval check is one of the heavier requests.

type Memo<T> = std::sync::Mutex<std::collections::HashMap<String, (T, std::time::Instant)>>;
fn approvals() -> &'static Memo<Option<Approval>> {
    static M: std::sync::OnceLock<Memo<Option<Approval>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}
fn modes() -> &'static Memo<bool> {
    static M: std::sync::OnceLock<Memo<bool>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}
fn memo_key(net: Net, user: &str, agent: &str) -> String {
    format!("{}|{}|{}", net.word(), user.to_lowercase(), agent.to_lowercase())
}

/// Forget remembered approvals (after approving, revoking or a new Agent Wallet).
pub fn forget_approvals() {
    approvals().lock().unwrap().clear();
}

/// Forget what is remembered about one account's approvals on one network
/// (Agent Wallet and fee), so the next reading asks Hyperliquid.
pub fn forget_approval(net: Net, user: &str, agent: &str) {
    approvals().lock().unwrap().remove(&memo_key(net, user, agent));
    builder_forget(net, user);
}

/// Seed the memory from disk at start, so the first screen knows at once.
pub fn seed_approval(db: &Connection, net: Net, account: &Option<String>, agent: &Option<AgentRec>) {
    let (Some(user), Some(a)) = (account, agent) else { return };
    let key = memo_key(net, user, &a.address);
    if approvals().lock().unwrap().contains_key(&key) {
        return;
    }
    let Some(v) = get(db, &format!("approval_{}", net.word())).and_then(|j| serde_json::from_str::<Value>(&j).ok()) else { return };
    if v["account"].as_str().map(str::to_lowercase) != Some(user.to_lowercase()) || v["agent"].as_str().map(str::to_lowercase) != Some(a.address.to_lowercase()) {
        return;
    }
    let until = v["valid_until_ms"].as_i64().unwrap_or(0);
    if until != 0 && until <= now_ms() {
        return;
    }
    // Shown at once, checked again within a minute.
    let checked = std::time::Instant::now().checked_sub(Duration::from_secs(120)).unwrap_or_else(std::time::Instant::now);
    approvals().lock().unwrap().insert(key, (Some(Approval { name: v["name"].as_str().unwrap_or("").into(), valid_until_ms: until }), checked));
}

/// Keep a confirmed approval on disk (or clear it when confirmed gone).
pub fn persist_approval(db: &Connection, net: Net, s: &Status) {
    if s.approval_unchecked {
        return;
    }
    let k = format!("approval_{}", net.word());
    match (&s.approval, &s.account, &s.agent) {
        (Some(a), Some(user), Some(agent)) => {
            let _ = put(db, &k, &json!({"account": user, "agent": agent, "name": a.name, "valid_until_ms": a.valid_until_ms}).to_string());
        }
        _ => {
            let _ = db.execute("DELETE FROM hl_settings WHERE key=?1", params![k]);
        }
    }
}

pub async fn status(net: Net, account: Option<String>, agent: Option<AgentRec>) -> Status {
    let mut s = Status {
        network: net.word().into(),
        account: account.clone(),
        agent: agent.as_ref().map(|a| a.address.clone()),
        agent_created_ms: agent.as_ref().map(|a| a.created_ms),
        agent_origin: agent.as_ref().map(|a| a.origin.clone()),
        api_page: format!("{}/API", net.app()),
        faucet: if net.is_mainnet() { String::new() } else { format!("{TESTNET_APP}/drip") },
        builder_fee: Some(format!("{} perps · {} spot", fee_word(BUILDER_PERP), fee_word(BUILDER_SPOT))),
        ..Default::default()
    };
    let Some(user) = account else { return s };
    let akey = agent.as_ref().map(|a| memo_key(net, &user, &a.address));
    let mkey = memo_key(net, &user, "");
    let known_appr = akey.as_ref().and_then(|k| approvals().lock().unwrap().get(k).cloned());
    let appr_due = match &known_appr {
        None => agent.is_some(),
        // A revoke on Hyperliquid shows within 3 minutes (one small request).
        Some((Some(_), at)) => at.elapsed() > Duration::from_secs(180),
        Some((None, at)) => at.elapsed() > Duration::from_secs(30),
    };
    let known_mode = modes().lock().unwrap().get(&mkey).cloned();
    let mode_due = known_mode.as_ref().map(|(_, at)| at.elapsed() > Duration::from_secs(600)).unwrap_or(true);
    let (ch, oo, sp, ab, ex) = tokio::join!(
        info(net, json!({"type": "clearinghouseState", "user": user})),
        info(net, json!({"type": "frontendOpenOrders", "user": user})),
        info(net, json!({"type": "spotClearinghouseState", "user": user})),
        async {
            if mode_due {
                info(net, json!({"type": "userAbstraction", "user": user})).await
            } else {
                Err("not due".to_string())
            }
        },
        async {
            if appr_due {
                info(net, json!({"type": "extraAgents", "user": user})).await
            } else {
                Ok(Value::Null)
            }
        }
    );
    match ch {
        Ok(v) => {
            s.account_value = f(&v["marginSummary"]["accountValue"]);
            s.margin_used = f(&v["marginSummary"]["totalMarginUsed"]);
            s.withdrawable = f(&v["withdrawable"]);
            for p in v["assetPositions"].as_array().cloned().unwrap_or_default() {
                let p = &p["position"];
                let szi = f(&p["szi"]);
                if szi == 0.0 {
                    continue;
                }
                let value = f(&p["positionValue"]);
                s.positions.push(LivePos {
                    coin: p["coin"].as_str().unwrap_or("").into(),
                    side: if szi > 0.0 { "long".into() } else { "short".into() },
                    size: szi.abs(),
                    entry_px: f(&p["entryPx"]),
                    mark_px: if szi != 0.0 { value / szi.abs() } else { 0.0 },
                    value,
                    pnl: f(&p["unrealizedPnl"]),
                    roe_pct: f(&p["returnOnEquity"]) * 100.0,
                    liq_px: p["liquidationPx"].as_str().and_then(|x| x.parse().ok()),
                    leverage: f(&p["leverage"]["value"]),
                    margin: f(&p["marginUsed"]),
                });
            }
        }
        Err(e) => s.error = Some(e),
    }
    if let Ok(v) = oo {
        for o in v.as_array().cloned().unwrap_or_default() {
            s.orders.push(LiveOrder {
                coin: o["coin"].as_str().unwrap_or("").into(),
                side: if o["side"].as_str() == Some("B") { "buy".into() } else { "sell".into() },
                px: f(&o["limitPx"]),
                sz: f(&o["sz"]),
                oid: o["oid"].as_u64().unwrap_or(0),
                kind: o["orderType"].as_str().unwrap_or("Limit").into(),
                trigger_px: o["isTrigger"].as_bool().filter(|x| *x).map(|_| f(&o["triggerPx"])),
                reduce_only: o["reduceOnly"].as_bool().unwrap_or(false),
                ts: o["timestamp"].as_i64().unwrap_or(0),
            });
        }
    }
    if let Ok(v) = sp {
        let usdc: Vec<serde_json::Value> = v["balances"].as_array().cloned().unwrap_or_default().into_iter().filter(|b| b["coin"].as_str() == Some("USDC")).collect();
        s.spot_usdc = usdc.iter().map(|b| f(&b["total"])).sum();
        let spot_free: f64 = usdc.iter().map(|b| (f(&b["total"]) - f(&b["hold"])).max(0.0)).sum();
        match &ab {
            Ok(m) => {
                s.unified = matches!(m.as_str(), Some("unifiedAccount") | Some("portfolioMargin"));
                modes().lock().unwrap().insert(mkey.clone(), (s.unified, std::time::Instant::now()));
            }
            Err(_) => s.unified = known_mode.as_ref().map(|(u, _)| *u).unwrap_or(false),
        }
        if s.unified {
            s.trade_free = s.withdrawable + spot_free;
        }
    }
    if !s.unified {
        s.trade_free = s.withdrawable;
    }
    if let (Some(a), Some(key)) = (&agent, &akey) {
        match (&ex, appr_due) {
            (Ok(v), true) => {
                for x in v.as_array().cloned().unwrap_or_default() {
                    if x["address"].as_str().map(|s| s.to_lowercase()) == Some(a.address.to_lowercase()) {
                        let until = x["validUntil"].as_i64().unwrap_or(0);
                        if until == 0 || until > now_ms() {
                            s.approval = Some(Approval { name: x["name"].as_str().unwrap_or("").into(), valid_until_ms: until });
                        }
                    }
                }
                approvals().lock().unwrap().insert(key.clone(), (s.approval.clone(), std::time::Instant::now()));
            }
            // Not due, or the check failed: the last known answer stands.
            _ => match &known_appr {
                Some((appr, _)) => s.approval = appr.clone().filter(|x| x.valid_until_ms == 0 || x.valid_until_ms > now_ms()),
                None => s.approval_unchecked = true,
            },
        }
    }
    if s.approval.is_some() {
        // Asked at most once a minute while not approved (10 min once it is);
        // approving in the app forgets the memo, so it turns green at once.
        let key = memo_key(net, &user, BUILDER_ADDR);
        let cached = fee_memo().lock().unwrap().get(&key).cloned();
        let fresh = cached.map(|(r, at)| now_ms() - at < if r >= BUILDER_SPOT { 600_000 } else { 60_000 }).unwrap_or(false);
        s.fee_ok = if fresh {
            cached.map(|(r, _)| r >= BUILDER_SPOT)
        } else {
            match builder_approved(net, &user).await {
                Ok(r) => Some(r >= BUILDER_SPOT),
                Err(_) => cached.map(|(r, _)| r >= BUILDER_SPOT),
            }
        };
    }
    s
}

// ------------------------------------------------------------------ markets

#[derive(Serialize, Clone, Debug)]
pub struct LiveMarket {
    pub coin: String,
    pub asset: u32,
    pub sz_decimals: u32,
    pub max_leverage: u32,
    pub mid: f64,
}

pub async fn markets(net: Net) -> Result<Vec<LiveMarket>, String> {
    let meta = info(net, json!({"type": "meta"})).await?;
    let mids = info(net, json!({"type": "allMids"})).await?;
    let mut out = Vec::new();
    for (i, u) in meta["universe"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        if u["isDelisted"].as_bool().unwrap_or(false) {
            continue;
        }
        let coin = u["name"].as_str().unwrap_or("").to_string();
        let mid = f(&mids[&coin]);
        if coin.is_empty() || mid <= 0.0 {
            continue;
        }
        out.push(LiveMarket { asset: i as u32, sz_decimals: u["szDecimals"].as_u64().unwrap_or(0) as u32, max_leverage: u["maxLeverage"].as_u64().unwrap_or(1) as u32, mid, coin });
    }
    Ok(out)
}

// ------------------------------------------------------------------ orders

#[derive(Deserialize, Clone, Debug)]
pub struct OrderReq {
    pub coin: String,
    /// "long" or "short".
    pub side: String,
    /// Margin in USD.
    pub size_usd: f64,
    pub leverage: u32,
    /// "market" or "limit".
    pub kind: String,
    pub limit_px: Option<f64>,
    /// Stop-loss distance from the entry price, percent. Required.
    pub stop_pct: f64,
    /// Take-profit distance, percent (optional).
    pub target_pct: Option<f64>,
    /// Highest leverage allowed for this order. Hand orders pass the
    /// person's Account setting; agents leave it empty and stay at 1x–3x.
    #[serde(default)]
    pub max_leverage: Option<u32>,
}

pub(crate) async fn exchange<T: Serialize>(net: Net, db_log: &(dyn Fn(&str, &Value, &str) + Send + Sync), kind: &str, key: &PrivateKeySigner, action: &T) -> Result<Value, String> {
    let n = nonce();
    let sig: Sig = sign::sign_l1(key, action, n, net.is_mainnet())?;
    let body = json!({"action": action, "nonce": n, "signature": sig, "vaultAddress": Value::Null, "expiresAfter": Value::Null});
    let r = post(net, "/exchange", &body).await;
    db_log(kind, &body["action"], &match &r { Ok(v) => v.to_string(), Err(e) => e.clone() });
    let v = r?;
    if v["status"].as_str() != Some("ok") {
        return Err(format!("Hyperliquid refused it: {}", v["response"].as_str().map(String::from).unwrap_or_else(|| v["response"].to_string())));
    }
    Ok(v)
}

/// Orders that close or protect a position carry the fee too, but must never
/// fail because of it: if Hyperliquid refuses the fee (approval revoked or
/// lowered), the same orders go again without it.
pub(crate) async fn exchange_keep_safe(net: Net, db_log: &(dyn Fn(&str, &Value, &str) + Send + Sync), kind: &str, key: &PrivateKeySigner, action: &OrderAction) -> Result<Value, String> {
    let fee_refused = |s: &str| s.to_ascii_lowercase().contains("builder");
    let first = exchange(net, db_log, kind, key, action).await;
    let retry = action.builder.is_some()
        && match &first {
            Err(e) => fee_refused(e),
            Ok(v) => statuses(v).1 && fee_refused(&v.to_string()),
        };
    if !retry {
        return first;
    }
    let mut plain = action.clone();
    plain.builder = None;
    exchange(net, db_log, &format!("{kind}-nofee"), key, &plain).await
}

/// Statuses of an order action in plain words, and whether any failed.
pub(crate) fn statuses(v: &Value) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut bad = false;
    for s in v["response"]["data"]["statuses"].as_array().cloned().unwrap_or_default() {
        if let Some(e) = s["error"].as_str() {
            bad = true;
            out.push(format!("refused: {e}"));
        } else if s.get("filled").is_some() {
            out.push(format!("filled {} at {}", s["filled"]["totalSz"].as_str().unwrap_or("?"), s["filled"]["avgPx"].as_str().unwrap_or("?")));
        } else if s.get("resting").is_some() {
            out.push(format!("on the book (order {})", s["resting"]["oid"]));
        } else if s.as_str() == Some("waitingForFill") {
            out.push("stop/target waiting for the entry to fill".into());
        } else if s.as_str() == Some("waitingForTrigger") {
            out.push("stop/target set on the exchange".into());
        } else {
            out.push(s.to_string());
        }
    }
    (out, bad)
}

/// Place an order with its stop-loss (and optional take-profit) on the
/// exchange, in one action, after setting isolated leverage.
pub async fn place(net: Net, key: &PrivateKeySigner, req: &OrderReq, limits: &paper::Limits, logf: &(dyn Fn(&str, &Value, &str) + Send + Sync)) -> Result<Vec<String>, String> {
    let long = match req.side.as_str() {
        "long" => true,
        "short" => false,
        _ => return Err("Choose long or short.".into()),
    };
    if !(req.size_usd > 0.0) || req.size_usd > limits.per_trade_usd + 1e-9 {
        return Err(format!("Size must be above $0 and at most your per-trade limit of ${:.0}.", limits.per_trade_usd));
    }
    if !(0.3..=50.0).contains(&req.stop_pct) {
        return Err("A stop-loss between 0.3% and 50% is required.".into());
    }
    let mk = markets(net).await?.into_iter().find(|m| m.coin == req.coin).ok_or_else(|| format!("{} is not a market on Hyperliquid {}.", req.coin, net.word()))?;
    let lev = req.leverage.clamp(1, req.max_leverage.unwrap_or(3).clamp(1, MAX_LEVERAGE)).min(mk.max_leverage.max(1));
    if req.stop_pct >= (1.0 / lev as f64 - 0.01) * 100.0 * 0.6 {
        return Err(format!("A {:.1}% stop is too close to liquidation at {lev}x.", req.stop_pct));
    }
    let ref_px = match req.kind.as_str() {
        "market" => mk.mid,
        "limit" => req.limit_px.filter(|p| *p > 0.0).ok_or("Enter a limit price.")?,
        _ => return Err("Choose market or limit.".into()),
    };
    let entry_px = if req.kind == "market" { sign::round_px(ref_px * if long { 1.0 + SLIPPAGE } else { 1.0 - SLIPPAGE }, mk.sz_decimals) } else { sign::round_px(ref_px, mk.sz_decimals) };
    let sz = sign::round_sz(req.size_usd * lev as f64 / ref_px, mk.sz_decimals);
    if sz <= 0.0 || sz * ref_px < MIN_ORDER_USD {
        return Err(format!("That is below Hyperliquid's minimum order of ${MIN_ORDER_USD:.0} (size × leverage)."));
    }
    let dir = if long { 1.0 } else { -1.0 };
    let stop_px = sign::round_px(ref_px * (1.0 - dir * req.stop_pct / 100.0), mk.sz_decimals);
    let target_px = req.target_pct.filter(|t| *t > 0.0).map(|t| sign::round_px(ref_px * (1.0 + dir * t / 100.0), mk.sz_decimals));

    // 1. Isolated leverage for this coin.
    exchange(net, logf, "leverage", key, &LeverageAction { kind: "updateLeverage".into(), asset: mk.asset, is_cross: false, leverage: lev }).await?;

    // 2. Entry + exchange-side stop (+ target), one action.
    let w = |x: f64| sign::float_to_wire(x);
    let mut orders = vec![OrderWire {
        a: mk.asset,
        b: long,
        p: w(entry_px)?,
        s: w(sz)?,
        r: false,
        t: OrderType { limit: Some(Limit { tif: if req.kind == "market" { "Ioc".into() } else { "Gtc".into() } }), trigger: None },
        c: None,
    }];
    orders.push(OrderWire { a: mk.asset, b: !long, p: w(stop_px)?, s: w(sz)?, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(stop_px)?, tpsl: "sl".into() }) }, c: None });
    if let Some(tp) = target_px {
        orders.push(OrderWire { a: mk.asset, b: !long, p: w(tp)?, s: w(sz)?, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(tp)?, tpsl: "tp".into() }) }, c: None });
    }
    let action = OrderAction {
        kind: "order".into(),
        orders,
        grouping: "normalTpsl".into(),
        builder: builder(false),
    };
    let v = exchange(net, logf, "order", key, &action).await?;
    let (mut lines, bad) = statuses(&v);
    lines.insert(0, format!("{} {} {} at {}x · stop {}{}", if long { "Long" } else { "Short" }, w(sz)?, mk.coin, lev, w(stop_px)?, target_px.map(|t| format!(" · target {t}")).unwrap_or_default()));
    if bad {
        return Err(lines.join(" · "));
    }
    Ok(lines)
}

/// Close a whole position at market (reduce-only IOC), then cancel that
/// coin's leftover stop/target orders.
pub async fn close(net: Net, key: &PrivateKeySigner, user: &str, coin: &str, logf: &(dyn Fn(&str, &Value, &str) + Send + Sync)) -> Result<Vec<String>, String> {
    let mk = markets(net).await?.into_iter().find(|m| m.coin == coin).ok_or_else(|| format!("{coin} is not a market on Hyperliquid {}.", net.word()))?;
    let st = info(net, json!({"type": "clearinghouseState", "user": user})).await?;
    let szi = st["assetPositions"].as_array().cloned().unwrap_or_default().iter().map(|p| &p["position"]).find(|p| p["coin"].as_str() == Some(coin)).map(|p| f(&p["szi"])).unwrap_or(0.0);
    let mut out = Vec::new();
    if szi != 0.0 {
        let buy = szi < 0.0;
        let px = sign::round_px(mk.mid * if buy { 1.0 + SLIPPAGE } else { 1.0 - SLIPPAGE }, mk.sz_decimals);
        let action = OrderAction {
            kind: "order".into(),
            orders: vec![OrderWire { a: mk.asset, b: buy, p: sign::float_to_wire(px)?, s: sign::float_to_wire(sign::round_sz(szi.abs(), mk.sz_decimals))?, r: true, t: OrderType { limit: Some(Limit { tif: "Ioc".into() }), trigger: None }, c: None }],
            grouping: "na".into(),
            builder: builder(false),
        };
        let v = exchange_keep_safe(net, logf, "close", key, &action).await?;
        let (lines, bad) = statuses(&v);
        if bad {
            return Err(lines.join(" · "));
        }
        out.extend(lines);
    }
    let open = info(net, json!({"type": "frontendOpenOrders", "user": user})).await?;
    let cancels: Vec<CancelWire> = open.as_array().cloned().unwrap_or_default().iter().filter(|o| o["coin"].as_str() == Some(coin)).filter_map(|o| o["oid"].as_u64()).map(|o| CancelWire { a: mk.asset, o }).collect();
    if !cancels.is_empty() {
        let n = cancels.len();
        exchange(net, logf, "cancel", key, &CancelAction { kind: "cancel".into(), cancels }).await?;
        out.push(format!("cancelled {n} leftover stop/target order{}", if n > 1 { "s" } else { "" }));
    }
    if out.is_empty() {
        out.push(format!("no open {coin} position"));
    }
    Ok(out)
}

/// Replace the stop-loss of `coin` with one at `new_px`: the new reduce-only
/// stop is placed first, then the old stop orders are cancelled, so the
/// position is never without a stop. Errors leave the old stop in place.
pub async fn replace_stop(net: Net, key: &PrivateKeySigner, user: &str, coin: &str, long: bool, new_px: f64, logf: &(dyn Fn(&str, &Value, &str) + Send + Sync)) -> Result<(), String> {
    let mk = markets(net).await?.into_iter().find(|m| m.coin == coin).ok_or_else(|| format!("{coin} is not a market on Hyperliquid {}.", net.word()))?;
    let st = info(net, json!({"type": "clearinghouseState", "user": user})).await?;
    let szi = st["assetPositions"].as_array().cloned().unwrap_or_default().iter().map(|p| &p["position"]).find(|p| p["coin"].as_str() == Some(coin)).map(|p| f(&p["szi"])).unwrap_or(0.0);
    if szi == 0.0 {
        return Err(format!("no open {coin} position"));
    }
    if (szi > 0.0) != long {
        return Err(format!("the {coin} position is on the other side"));
    }
    let open = info(net, json!({"type": "frontendOpenOrders", "user": user})).await?;
    let old: Vec<u64> = open
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|o| o["coin"].as_str() == Some(coin) && o["isTrigger"].as_bool() == Some(true) && o["reduceOnly"].as_bool() == Some(true) && o["orderType"].as_str().unwrap_or("").to_lowercase().contains("stop"))
        .filter_map(|o| o["oid"].as_u64())
        .collect();
    let px = sign::round_px(new_px, mk.sz_decimals);
    let w = |x: f64| sign::float_to_wire(x);
    let action = OrderAction {
        kind: "order".into(),
        orders: vec![OrderWire { a: mk.asset, b: !long, p: w(px)?, s: w(sign::round_sz(szi.abs(), mk.sz_decimals))?, r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(px)?, tpsl: "sl".into() }) }, c: None }],
        grouping: "na".into(),
        builder: builder(false),
    };
    let v = exchange_keep_safe(net, logf, "move-stop", key, &action).await?;
    let (lines, bad) = statuses(&v);
    if bad {
        return Err(lines.join(" · "));
    }
    if !old.is_empty() {
        let cancels = old.into_iter().map(|o| CancelWire { a: mk.asset, o }).collect();
        exchange(net, logf, "cancel", key, &CancelAction { kind: "cancel".into(), cancels }).await?;
    }
    Ok(())
}

pub async fn cancel(net: Net, key: &PrivateKeySigner, coin: &str, oid: u64, logf: &(dyn Fn(&str, &Value, &str) + Send + Sync)) -> Result<(), String> {
    let mk = markets(net).await?.into_iter().find(|m| m.coin == coin).ok_or_else(|| format!("{coin} is not a market on Hyperliquid {}.", net.word()))?;
    exchange(net, logf, "cancel", key, &CancelAction { kind: "cancel".into(), cancels: vec![CancelWire { a: mk.asset, o: oid }] }).await.map(|_| ())
}

pub fn key_for(db: &Connection) -> Result<PrivateKeySigner, String> {
    signer(db)
}

pub fn logger(db: std::sync::Arc<std::sync::Mutex<Connection>>) -> impl Fn(&str, &Value, &str) + Send + Sync {
    move |kind: &str, req: &Value, resp: &str| {
        if let Ok(c) = db.lock() {
            log(&c, kind, req, resp);
        }
    }
}
