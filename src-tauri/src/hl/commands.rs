//! Commands the BotBun screens call.

use super::api::{now_ms, Candle, Market};
use super::eval::{self, SetupOut};
use super::paper::{self, Agent, Position};
use super::policy::{self, Policy};
use super::HlState;
use rusqlite::params;
use serde::Serialize;
use tauri::State;

async fn coin_lists(st: &HlState) -> Result<(Vec<Market>, Vec<String>, Vec<String>), String> {
    let m = st.api.markets().await?;
    let coins = m.iter().map(|x| x.coin.clone()).collect();
    let tradable = m.iter().filter(|x| x.tradable).map(|x| x.coin.clone()).collect();
    Ok((m, coins, tradable))
}

/// Coin lists for saving an agent. Saving must not depend on Hyperliquid
/// answering right now (a slow network or security software can hold the
/// connection): it falls back to the list from earlier in this run, then to
/// the last list saved on this computer. The engine checks every coin again
/// against live data before it trades.
async fn coin_lists_for_save(st: &HlState) -> Result<(Vec<String>, Vec<String>), String> {
    const KEY: &str = "coins_last";
    let split = |m: &[Market]| -> (Vec<String>, Vec<String>) {
        (m.iter().map(|x| x.coin.clone()).collect(), m.iter().filter(|x| x.tradable).map(|x| x.coin.clone()).collect())
    };
    let fresh = tokio::time::timeout(std::time::Duration::from_secs(8), st.api.markets()).await;
    match fresh {
        Ok(Ok(m)) => {
            paper::remember_coins(&st.db.lock().unwrap(), &m, true);
            Ok(split(&m))
        }
        other => {
            let why = match other { Ok(Err(e)) => e, _ => "Hyperliquid did not answer in time".to_string() };
            if let Some(m) = st.api.markets_stale().filter(|m| !m.is_empty()) {
                return Ok(split(&m));
            }
            let saved: Option<String> = st.db.lock().unwrap().query_row("SELECT value FROM hl_settings WHERE key=?1", params![KEY], |r| r.get(0)).ok();
            let v: Option<serde_json::Value> = saved.and_then(|s| serde_json::from_str(&s).ok());
            let list = |v: &serde_json::Value, k: &str| -> Vec<String> { v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
            match v {
                Some(v) if !list(&v, "coins").is_empty() => Ok((list(&v, "coins"), list(&v, "tradable"))),
                _ => Err(format!("{why}. The agent was not saved: BotBun needs Hyperliquid's coin list once. Check your internet connection, and that security software is not blocking BotBun.")),
            }
        }
    }
}

#[tauri::command]
pub async fn hl_markets(state: State<'_, HlState>) -> Result<Vec<Market>, String> {
    state.api.markets().await
}

/// Candles for any chart a rule can read ("ETH/USD", "ETH/BTC", "TOTAL"…).
#[tauri::command]
pub async fn hl_candles(state: State<'_, HlState>, src: String, tf: u32, limit: usize) -> Result<Vec<Candle>, String> {
    let mut c = eval::chart(&state.api, &src, tf, limit.clamp(20, 1000), false).await?;
    if c.len() > limit {
        c.drain(..c.len() - limit);
    }
    Ok(c)
}

#[derive(Serialize)]
pub struct CheckOut {
    pub errors: Vec<String>,
    pub setups: Vec<SetupOut>,
    pub halted: bool,
}

/// Validate a policy and evaluate every rule against live data, so the form
/// can show which rules are true right now.
#[tauri::command]
pub async fn hl_check(state: State<'_, HlState>, policy: Policy) -> Result<CheckOut, String> {
    let (markets, coins, tradable) = coin_lists(&state).await?;
    let errors = policy::validate_with(&policy, &coins, &tradable, live::hand_max_leverage(&state.db.lock().unwrap()) as f64);
    let notional = policy.size_usd * policy.leverage;
    let mut setups = Vec::new();
    for s in &policy.setups {
        let usable = !s.legs.is_empty() && (s.mode != policy::Mode::Screen || !s.markets.is_empty());
        if usable {
            setups.push(eval::evaluate_setup(&state.api, s, notional, &markets, true).await);
        } else {
            setups.push(SetupOut { per: vec![], filt: vec![], filt_ok: true, orders: vec![], ranked: vec![] });
        }
    }
    Ok(CheckOut { errors, setups, halted: crate::halt::is_halted(&state.app_data) })
}

/// Save a new agent (id = None) or replace an existing one's rules.
/// Open positions keep the stop they were opened with.
#[tauri::command]
pub async fn hl_save_agent(state: State<'_, HlState>, policy: Policy, id: Option<i64>, start: bool) -> Result<i64, String> {
    let (coins, tradable) = coin_lists_for_save(&state).await?;
    let errors = policy::validate_with(&policy, &coins, &tradable, live::hand_max_leverage(&state.db.lock().unwrap()) as f64);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let json = serde_json::to_string(&policy).map_err(|e| e.to_string())?;
    let db = state.db.lock().unwrap();
    let now = now_ms();
    match id {
        Some(id) => {
            let n = db
                .execute("UPDATE hl_agents SET name=?1, policy_json=?2, updated_ts=?3 WHERE id=?4", params![policy.name, json, now, id])
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("That agent no longer exists.".into());
            }
            paper::event(&db, id, "edit", "Rules updated");
            Ok(id)
        }
        None => {
            db.execute(
                "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES(?1,?2,?3,?4,?4,?5)",
                params![policy.name, json, start as i64, now, paper::PAPER_START_USD],
            )
            .map_err(|e| e.to_string())?;
            let id = db.last_insert_rowid();
            paper::event(&db, id, "create", if start { "Created and started on paper" } else { "Created (paused)" });
            Ok(id)
        }
    }
}

#[derive(Serialize)]
pub struct PosView {
    #[serde(flatten)]
    pub pos: Position,
    pub mark: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
    pub stop_px: f64,
    pub target_px: Option<f64>,
}

#[derive(Serialize)]
pub struct EventView {
    pub ts: i64,
    pub kind: String,
    pub text: String,
}

#[derive(Serialize)]
pub struct AgentView {
    #[serde(flatten)]
    pub agent: Agent,
    pub open: Vec<PosView>,
    pub unrealised: f64,
    pub equity: f64,
    pub trades: i64,
    pub wins: i64,
    pub events: Vec<EventView>,
}

fn pos_view(p: Position, markets: &[Market]) -> PosView {
    let mark = markets.iter().find(|m| m.coin == p.coin).map(|m| m.mark).unwrap_or(p.entry_px);
    let pnl = p.pnl_at(mark) - p.fees - p.funding;
    let base = p.qty * p.entry_px;
    let dir = p.side.sign();
    PosView {
        stop_px: p.entry_px * (1.0 - dir * p.stop_pct / 100.0),
        target_px: (p.target_pct > 0.0).then(|| p.entry_px * (1.0 + dir * p.target_pct / 100.0)),
        pnl_pct: if base > 0.0 { p.pnl_at(mark) / base * 100.0 } else { 0.0 },
        mark,
        pnl,
        pos: p,
    }
}

#[tauri::command]
pub async fn hl_list_agents(state: State<'_, HlState>) -> Result<Vec<AgentView>, String> {
    let markets = state.api.markets_quick().await;
    let db = state.db.lock().unwrap();
    let mut out = Vec::new();
    for a in paper::agents(&db) {
        let open: Vec<PosView> = paper::positions(&db, Some(a.id)).into_iter().map(|p| pos_view(p, &markets)).collect();
        // Open fees are already in realised P&L, so add back for unrealised.
        let unrealised: f64 = open.iter().map(|p| p.pnl + p.pos.fees).sum();
        let (trades, wins): (i64, i64) = db
            .query_row(
                "SELECT COUNT(DISTINCT grp), COUNT(DISTINCT CASE WHEN g.net > 0 THEN grp END) FROM
                   (SELECT grp, SUM(pnl) AS net FROM hl_fills WHERE agent_id=?1 AND action='close' GROUP BY grp) g",
                params![a.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let mut st = db.prepare("SELECT ts,kind,text FROM hl_events WHERE agent_id=?1 ORDER BY id DESC LIMIT 8").map_err(|e| e.to_string())?;
        let events = st
            .query_map(params![a.id], |r| Ok(EventView { ts: r.get(0)?, kind: r.get(1)?, text: r.get(2)? }))
            .map_err(|e| e.to_string())?
            .filter_map(|x| x.ok())
            .collect();
        let equity = a.start_usd + a.realised_pnl + unrealised;
        out.push(AgentView { agent: a, open, unrealised, equity, trades, wins, events });
    }
    Ok(out)
}

#[tauri::command]
pub async fn hl_set_running(state: State<'_, HlState>, id: i64, running: bool) -> Result<(), String> {
    let db = state.db.lock().unwrap();
    db.execute("UPDATE hl_agents SET running=?1 WHERE id=?2", params![running as i64, id]).map_err(|e| e.to_string())?;
    paper::event(&db, id, "switch", if running { "Started on paper" } else { "Paused: no new trades; open trades keep their stop-loss" });
    Ok(())
}

#[tauri::command]
pub async fn hl_delete_agent(state: State<'_, HlState>, id: i64) -> Result<(), String> {
    let db = state.db.lock().unwrap();
    if !paper::positions(&db, Some(id)).is_empty() || super::livebot::rows(&db).iter().any(|r| r.agent_id == id) {
        return Err("Close this agent's open trades first.".into());
    }
    db.execute("DELETE FROM hl_agents WHERE id=?1", params![id]).map_err(|e| e.to_string())?;
    db.execute("DELETE FROM hl_events WHERE agent_id=?1", params![id]).map_err(|e| e.to_string())?;
    db.execute("DELETE FROM hl_scans WHERE agent_id=?1", params![id]).map_err(|e| e.to_string())?;
    db.execute("DELETE FROM hl_ai_log WHERE agent_id=?1", params![id]).map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Serialize)]
pub struct AiLogRow {
    pub id: i64,
    pub setup_idx: i64,
    pub ts: i64,
    pub kind: String,
    pub by: String,
    pub coins: String,
    pub outcome: String,
    pub ok: bool,
    pub reply: String,
    pub prompt: String,
    pub ms: i64,
}

/// Every AI question an agent asked and the reply it got, newest first.
#[tauri::command]
pub async fn hl_ai_log(state: State<'_, HlState>, agent_id: i64, limit: Option<i64>) -> Result<Vec<AiLogRow>, String> {
    let db = state.db.lock().unwrap();
    let n = limit.unwrap_or(30).clamp(1, paper::AI_LOG_KEEP);
    let mut st = db
        .prepare("SELECT id,setup_idx,ts,kind,by_ai,coins,outcome,ok,reply,prompt,ms FROM hl_ai_log WHERE agent_id=?1 ORDER BY id DESC LIMIT ?2")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![agent_id, n], |r| {
            Ok(AiLogRow {
                id: r.get(0)?,
                setup_idx: r.get(1)?,
                ts: r.get(2)?,
                kind: r.get(3)?,
                by: r.get(4)?,
                coins: r.get(5)?,
                outcome: r.get(6)?,
                ok: r.get::<_, i64>(7)? != 0,
                reply: r.get(8)?,
                prompt: r.get(9)?,
                ms: r.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?
        .filter_map(|x| x.ok())
        .collect();
    Ok(rows)
}

#[tauri::command]
pub async fn hl_close_group(state: State<'_, HlState>, grp: String) -> Result<f64, String> {
    let markets = state.api.markets_now().await?;
    let db = state.db.lock().unwrap();
    paper::close_group(&db, &grp, &markets, "closed by you")
}

#[derive(Serialize)]
pub struct Fill {
    pub id: i64,
    pub agent_id: i64,
    pub agent: String,
    pub grp: String,
    pub coin: String,
    pub action: String,
    pub side: String,
    pub px: f64,
    pub qty: f64,
    pub notional: f64,
    pub fee: f64,
    pub pnl: Option<f64>,
    pub reason: String,
    pub ts: i64,
}

#[tauri::command]
pub async fn hl_fills(state: State<'_, HlState>, agent_id: Option<i64>, limit: Option<i64>) -> Result<Vec<Fill>, String> {
    let db = state.db.lock().unwrap();
    let mut st = db
        .prepare(
            "SELECT f.id,f.agent_id,COALESCE(a.name,'(deleted)'),f.grp,f.coin,f.action,f.side,f.px,f.qty,f.notional,f.fee,f.pnl,f.reason,f.ts
             FROM hl_fills f LEFT JOIN hl_agents a ON a.id=f.agent_id
             WHERE ?1 IS NULL OR f.agent_id=?1 ORDER BY f.id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![agent_id, limit.unwrap_or(500)], |r| {
            Ok(Fill {
                id: r.get(0)?,
                agent_id: r.get(1)?,
                agent: r.get(2)?,
                grp: r.get(3)?,
                coin: r.get(4)?,
                action: r.get(5)?,
                side: r.get(6)?,
                px: r.get(7)?,
                qty: r.get(8)?,
                notional: r.get(9)?,
                fee: r.get(10)?,
                pnl: r.get(11)?,
                reason: r.get(12)?,
                ts: r.get(13)?,
            })
        })
        .map_err(|e| e.to_string())?
        .filter_map(|x| x.ok())
        .collect();
    Ok(rows)
}

#[derive(Serialize)]
pub struct Status {
    pub halted: bool,
    pub paper_start_usd: f64,
    pub sweep_secs: u64,
}

#[tauri::command]
pub async fn hl_status(state: State<'_, HlState>) -> Result<Status, String> {
    Ok(Status { halted: crate::halt::is_halted(&state.app_data), paper_start_usd: paper::PAPER_START_USD, sweep_secs: super::SWEEP_SECS })
}

#[derive(Serialize)]
pub struct Sources {
    pub stats: super::api::Stats,
    pub markets: usize,
    pub tradable: usize,
    pub hyperliquid_ok: bool,
    pub hyperliquid_error: String,
    pub hyperliquid_ms: u64,
    pub coingecko_ok: bool,
    pub coingecko_error: String,
}

/// Status of the two data sources. With `probe`, ask Hyperliquid afresh and
/// make sure CoinGecko's supply data has been loaded.
#[tauri::command]
pub async fn hl_sources(state: State<'_, HlState>, probe: bool) -> Result<Sources, String> {
    if probe {
        state.api.forget_markets();
    }
    let t = std::time::Instant::now();
    let m = state.api.markets().await;
    let hyperliquid_ms = t.elapsed().as_millis() as u64;
    let cg = if probe || state.api.stats().supply_age_secs.is_some() { state.api.supply().await.map(|_| ()) } else { Ok(()) };
    let (markets, tradable) = m.as_ref().map(|m| (m.len(), m.iter().filter(|x| x.tradable).count())).unwrap_or((0, 0));
    Ok(Sources {
        stats: state.api.stats(),
        markets,
        tradable,
        hyperliquid_ok: m.is_ok(),
        hyperliquid_error: m.err().unwrap_or_default(),
        hyperliquid_ms,
        coingecko_ok: cg.is_ok(),
        coingecko_error: cg.err().unwrap_or_default(),
    })
}

#[derive(Serialize)]
pub struct LogLine {
    pub agent_id: i64,
    pub agent: String,
    pub ts: i64,
    pub kind: String,
    pub text: String,
}

/// The newest decisions of every agent, for Mission control's log.
#[tauri::command]
pub async fn hl_events_all(state: State<'_, HlState>, limit: Option<i64>) -> Result<Vec<LogLine>, String> {
    let db = state.db.lock().unwrap();
    let mut st = db
        .prepare("SELECT e.agent_id, COALESCE(a.name,'(deleted)'), e.ts, e.kind, e.text FROM hl_events e LEFT JOIN hl_agents a ON a.id=e.agent_id ORDER BY e.id DESC LIMIT ?1")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![limit.unwrap_or(200)], |r| Ok(LogLine { agent_id: r.get(0)?, agent: r.get(1)?, ts: r.get(2)?, kind: r.get(3)?, text: r.get(4)? }))
        .map_err(|e| e.to_string())?
        .filter_map(|x| x.ok())
        .collect();
    Ok(rows)
}

/// The kill switch. On: no agent opens anything (stops still work). Off: back to normal.
#[tauri::command]
pub async fn hl_halt(app: tauri::AppHandle, state: State<'_, HlState>, on: bool, app_password: Option<String>) -> Result<bool, String> {
    if !on {
        crate::hl_require_password(&app, app_password.as_deref(), "Lifting the kill switch lets every agent open trades again.")?;
    }
    halt(state, on).await
}

/// `hl_halt` without the password (the phone link approves on the phone).
pub async fn halt(state: State<'_, HlState>, on: bool) -> Result<bool, String> {
    if on {
        crate::halt::trip(&state.app_data, "you", "Stop button in Mission control")?;
    } else {
        crate::halt::clear(&state.app_data)?;
    }
    Ok(crate::halt::is_halted(&state.app_data))
}

#[derive(Serialize)]
pub struct Live {
    pub sweeps: u64,
    pub last_sweep_ms: i64,
    pub sweep_secs: u64,
    pub agents: std::collections::HashMap<i64, super::paper::LiveEval>,
}

/// What the engine saw on its latest pass, per agent: every rule's result.
#[tauri::command]
pub async fn hl_live(state: State<'_, HlState>) -> Result<Live, String> {
    use std::sync::atomic::Ordering;
    Ok(Live {
        sweeps: state.sweeps.load(Ordering::Relaxed),
        last_sweep_ms: state.last_sweep.load(Ordering::Relaxed),
        sweep_secs: super::SWEEP_SECS,
        agents: state.latest.lock().unwrap().clone(),
    })
}

/// Change only how often an agent checks its rules (1, 5, 15 or 60 minutes).
#[tauri::command]
pub async fn hl_set_check_every(state: State<'_, HlState>, id: i64, minutes: u32) -> Result<(), String> {
    if !policy::CHECK_CHOICES.contains(&minutes) {
        return Err("Pick 1, 5, 15 or 60 minutes.".into());
    }
    let db = state.db.lock().unwrap();
    let mut a = paper::agent(&db, id).ok_or("That agent no longer exists.")?;
    a.policy.check_every_min = minutes;
    let json = serde_json::to_string(&a.policy).map_err(|e| e.to_string())?;
    db.execute("UPDATE hl_agents SET policy_json=?1, updated_ts=?2 WHERE id=?3", params![json, now_ms(), id]).map_err(|e| e.to_string())?;
    paper::event(&db, id, "edit", &format!("Rules now checked every {}", if minutes >= 60 { "hour".to_string() } else { format!("{minutes} min") }));
    Ok(())
}

/// How many coins a screener setup may hold at once (0 = every coin that passes).
#[tauri::command]
pub async fn hl_set_max_open(state: State<'_, HlState>, id: i64, setup: usize, n: u32) -> Result<(), String> {
    if n > 20 {
        return Err("Pick up to 20 coins, or every coin that passes.".into());
    }
    let db = state.db.lock().unwrap();
    let mut a = paper::agent(&db, id).ok_or("That agent no longer exists.")?;
    let s = a.policy.setups.get_mut(setup).ok_or("That setup no longer exists.")?;
    if s.mode != policy::Mode::Screen {
        return Err("Only a screener can hold several coins.".into());
    }
    s.max_open = n;
    let json = serde_json::to_string(&a.policy).map_err(|e| e.to_string())?;
    db.execute("UPDATE hl_agents SET policy_json=?1, updated_ts=?2 WHERE id=?3", params![json, now_ms(), id]).map_err(|e| e.to_string())?;
    let what = if n == 0 { "every coin that passes".to_string() } else if n == 1 { "1 coin".to_string() } else { format!("up to {n} coins") };
    paper::event(&db, id, "edit", &format!("Setup {} screener now holds {what} at once", setup + 1));
    Ok(())
}

#[derive(Serialize)]
pub struct ScanRow {
    pub ts: i64,
    pub setup_idx: i64,
    pub checked: i64,
    pub passed: i64,
    pub best: String,
    pub ms: i64,
}

#[derive(Serialize)]
pub struct ScanStats {
    pub agent_id: i64,
    pub scans: i64,
    pub coins_checked: i64,
    pub scans_24h: i64,
    pub coins_checked_24h: i64,
    pub passed_24h: i64,
    pub recent: Vec<ScanRow>,
}

// ------------------------------------------------------------- live agents

/// Choose where an agent's new trades go: "paper", "testnet" or "mainnet".
/// A network needs the trading key approved on it and a size Hyperliquid
/// accepts; mainnet also needs `confirm` = "MAINNET", typed by the person.
/// Going back to paper stops new live trades; open ones stay on the exchange
/// with their stops and keep being managed until they close.
#[tauri::command]
pub async fn hl_set_live(app: tauri::AppHandle, state: State<'_, HlState>, id: i64, net: String, confirm: Option<String>, app_password: Option<String>) -> Result<(), String> {
    match net.as_str() {
        "paper" => {}
        "mainnet" => crate::hl_require_password(&app, app_password.as_deref(), "Switching an agent to MAINNET trades real money.")?,
        _ => crate::hl_require_unlocked(&app)?,
    }
    set_live(state, id, net, confirm).await
}

/// `hl_set_live` without the app's password check (phone link).
pub async fn set_live(state: State<'_, HlState>, id: i64, net: String, confirm: Option<String>) -> Result<(), String> {
    let to = match net.as_str() {
        "paper" => None,
        w => Some(live::Net::parse(w).ok_or("Choose paper, testnet or mainnet.")?),
    };
    if let Some(n) = to {
        if n.is_mainnet() && confirm.as_deref() != Some("MAINNET") {
            return Err("Type MAINNET to confirm real-money trading.".into());
        }
        let (a, l, acct, agent) = {
            let db = state.db.lock().unwrap();
            let a = paper::agent(&db, id).ok_or("That agent no longer exists.")?;
            (a, super::livebot::limits(&db, n), live::account(&db), live::agent(&db))
        };
        if let Some(why) = super::livebot::cannot_go_live(&a, &l) {
            return Err(why);
        }
        if acct.is_none() || agent.is_none() {
            return Err("Connect your Hyperliquid account and create the trading key first (Account page).".into());
        }
        let st = live::status(n, acct, agent).await;
        if let Some(e) = st.error {
            return Err(format!("Could not read your Hyperliquid {} account: {e}", n.word()));
        }
        if st.approval.is_none() {
            return Err(format!("Approve the trading key on Hyperliquid {} first (Account page → {} → Connect wallet & approve).", n.word(), if n.is_mainnet() { "Mainnet" } else { "Testnet" }));
        }
    }
    let db = state.db.lock().unwrap();
    db.execute("UPDATE hl_agents SET live=?1 WHERE id=?2", params![to.map(|n| n.code()).unwrap_or(0), id]).map_err(|e| e.to_string())?;
    let msg = match to {
        Some(live::Net::Mainnet) => "Switched to MAINNET: new trades are real orders with real money, stops on Hyperliquid",
        Some(live::Net::Testnet) => "Switched to Hyperliquid TESTNET: new trades are real orders with test USDC, stops on Hyperliquid",
        None => "Back to paper: no new live trades; open live trades keep their exchange stops until they close",
    };
    paper::event(&db, id, "switch", msg);
    Ok(())
}

#[derive(Serialize)]
pub struct LiveTradeView {
    #[serde(flatten)]
    pub row: super::livebot::LivePosRow,
    pub agent: String,
    pub mark: f64,
    pub pnl: f64,
    pub network: String,
}

/// Open live trades with their current price and P&L from Hyperliquid.
#[tauri::command]
pub async fn hl_live_trades(state: State<'_, HlState>) -> Result<Vec<LiveTradeView>, String> {
    let (rows, names, acct) = {
        let db = state.db.lock().unwrap();
        let names: Vec<(i64, String)> = paper::agents(&db).into_iter().map(|a| (a.id, a.name)).collect();
        (super::livebot::rows(&db), names, live::account(&db))
    };
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let mut sts: Vec<(live::Net, live::Status)> = Vec::new();
    for n in [live::Net::Testnet, live::Net::Mainnet] {
        if rows.iter().any(|r| r.net == n) {
            sts.push((n, live::status(n, acct.clone(), None).await));
        }
    }
    Ok(rows
        .into_iter()
        .map(|r| {
            let p = sts.iter().find(|(n, _)| *n == r.net).and_then(|(_, st)| st.positions.iter().find(|p| p.coin == r.coin));
            LiveTradeView {
                agent: names.iter().find(|(i, _)| *i == r.agent_id).map(|(_, n)| n.clone()).unwrap_or_else(|| "(deleted)".into()),
                mark: p.map(|p| p.mark_px).unwrap_or(r.entry_px),
                pnl: p.map(|p| p.pnl).unwrap_or(0.0),
                network: r.net.word().into(),
                row: r,
            }
        })
        .collect())
}

/// Close one live trade at market, now.
#[tauri::command]
pub async fn hl_live_trade_close(state: State<'_, HlState>, grp: String) -> Result<String, String> {
    super::livebot::close_trade(&state.db, &grp, "closed by you").await
}

#[tauri::command]
pub async fn hl_live_limits(state: State<'_, HlState>, net: Option<String>) -> Result<super::livebot::LiveLimits, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    Ok(super::livebot::limits(&state.db.lock().unwrap(), n))
}

#[tauri::command]
pub async fn hl_set_live_limits(app: tauri::AppHandle, state: State<'_, HlState>, limits: super::livebot::LiveLimits, net: Option<String>, app_password: Option<String>) -> Result<super::livebot::LiveLimits, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let cur = super::livebot::limits(&state.db.lock().unwrap(), n);
    let looser = limits.per_trade_usd > cur.per_trade_usd || limits.daily_loss_usd > cur.daily_loss_usd || limits.weekly_loss_usd > cur.weekly_loss_usd;
    if looser && n.is_mainnet() {
        crate::hl_require_password(&app, app_password.as_deref(), "Raising a mainnet limit lets agents risk more real money.")?;
    } else if looser {
        crate::hl_require_unlocked(&app)?;
    }
    set_live_limits(state, limits, net).await
}

/// `hl_set_live_limits` without the app's password check (phone link).
pub async fn set_live_limits(state: State<'_, HlState>, limits: super::livebot::LiveLimits, net: Option<String>) -> Result<super::livebot::LiveLimits, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let db = state.db.lock().unwrap();
    super::livebot::set_limits(&db, n, &limits)?;
    Ok(super::livebot::limits(&db, n))
}

/// One agent's scan records, newest first (the History page). Read only.
#[tauri::command]
pub async fn hl_scans(state: State<'_, HlState>, agent_id: i64, limit: Option<i64>) -> Result<Vec<ScanRow>, String> {
    let db = state.db.lock().unwrap();
    let mut st = db.prepare("SELECT ts,setup_idx,checked,passed,best,ms FROM hl_scans WHERE agent_id=?1 ORDER BY id DESC LIMIT ?2").map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![agent_id, limit.unwrap_or(500).clamp(1, 5000)], |r| Ok(ScanRow { ts: r.get(0)?, setup_idx: r.get(1)?, checked: r.get(2)?, passed: r.get(3)?, best: r.get(4)?, ms: r.get(5)? }))
        .map_err(|e| e.to_string())?
        .filter_map(|x| x.ok())
        .collect();
    Ok(rows)
}

/// How much scanning each agent has done: totals, the last 24 h, and the
/// latest scan records.
#[tauri::command]
pub async fn hl_scan_stats(state: State<'_, HlState>) -> Result<Vec<ScanStats>, String> {
    let db = state.db.lock().unwrap();
    let since = now_ms() - 86_400_000;
    let ids: Vec<i64> = paper::agents(&db).iter().map(|a| a.id).collect();
    let mut out = Vec::new();
    for id in ids {
        let (scans, coins): (i64, i64) = db
            .query_row("SELECT COUNT(*), COALESCE(SUM(checked),0) FROM hl_scans WHERE agent_id=?1", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap_or((0, 0));
        let (s24, c24, p24): (i64, i64, i64) = db
            .query_row("SELECT COUNT(*), COALESCE(SUM(checked),0), COALESCE(SUM(passed),0) FROM hl_scans WHERE agent_id=?1 AND ts>=?2", params![id, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap_or((0, 0, 0));
        let mut st = db.prepare("SELECT ts,setup_idx,checked,passed,best,ms FROM hl_scans WHERE agent_id=?1 ORDER BY id DESC LIMIT 8").map_err(|e| e.to_string())?;
        let recent = st
            .query_map(params![id], |r| Ok(ScanRow { ts: r.get(0)?, setup_idx: r.get(1)?, checked: r.get(2)?, passed: r.get(3)?, best: r.get(4)?, ms: r.get(5)? }))
            .map_err(|e| e.to_string())?
            .filter_map(|x| x.ok())
            .collect();
        out.push(ScanStats { agent_id: id, scans, coins_checked: coins, scans_24h: s24, coins_checked_24h: c24, passed_24h: p24, recent });
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct LimitsView {
    pub limits: paper::Limits,
    pub usage: paper::Usage,
}

#[tauri::command]
pub async fn hl_limits(state: State<'_, HlState>) -> Result<LimitsView, String> {
    let db = state.db.lock().unwrap();
    Ok(LimitsView { limits: paper::limits(&db), usage: paper::usage(&db) })
}

#[tauri::command]
pub async fn hl_set_limits(state: State<'_, HlState>, limits: paper::Limits) -> Result<LimitsView, String> {
    let db = state.db.lock().unwrap();
    paper::set_limits(&db, &limits)?;
    Ok(LimitsView { limits: paper::limits(&db), usage: paper::usage(&db) })
}

// ------------------------------------------------------------------ live (testnet)

use super::live;

/// Where live trading is not allowed, and whether the person confirmed it.
#[tauri::command]
pub fn hl_eligibility(state: State<'_, HlState>) -> Result<serde_json::Value, String> {
    let db = state.db.lock().unwrap();
    Ok(serde_json::json!({
        "version": live::REGIONS_VERSION,
        "restricted": live::RESTRICTED,
        "confirms": live::confirm_lines(),
        "confirmed_at": live::eligible_at(&db),
    }))
}

#[tauri::command]
pub fn hl_eligibility_confirm(state: State<'_, HlState>, version: String) -> Result<(), String> {
    live::confirm_eligibility(&state.db.lock().unwrap(), &version)
}

#[tauri::command]
pub fn hl_eligibility_withdraw(state: State<'_, HlState>) -> Result<(), String> {
    live::withdraw_eligibility(&state.db.lock().unwrap());
    Ok(())
}

#[tauri::command]
pub async fn hl_live_status(state: State<'_, HlState>, net: Option<String>) -> Result<live::Status, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let t0 = std::time::Instant::now();
    live::netlog(&format!("{} status asked", n.word()));
    let (acct, agent) = {
        let db = state.db.lock().unwrap();
        live::netlog(&format!("{} status db after {}ms", n.word(), t0.elapsed().as_millis()));
        let (acct, agent) = (live::account(&db), live::agent(&db));
        live::seed_approval(&db, n, &acct, &agent);
        (acct, agent)
    };
    let st = live::status_cached(n, acct, agent).await;
    live::persist_approval(&state.db.lock().unwrap(), n, &st);
    live::netlog(&format!("{} status done {}ms approval {:?} error {:?}", n.word(), t0.elapsed().as_millis(), st.approval.as_ref().map(|a| &a.name), st.error));
    Ok(st)
}

/// Ask Hyperliquid now (no remembered answer, no shared reading) whether the
/// Agent Wallet and the fee are still approved on this network. Used by
/// Manage, so a key revoked on Hyperliquid shows as revoked at once.
#[tauri::command]
pub async fn hl_live_recheck(state: State<'_, HlState>, net: Option<String>) -> Result<live::Status, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let (acct, agent) = {
        let db = state.db.lock().unwrap();
        (live::account(&db), live::agent(&db))
    };
    if let (Some(u), Some(a)) = (&acct, &agent) {
        live::forget_approval(n, u, &a.address);
    }
    let st = live::status(n, acct, agent).await;
    if st.error.is_none() {
        live::persist_approval(&state.db.lock().unwrap(), n, &st);
    }
    live::netlog(&format!("{} recheck approval {:?} fee {:?} error {:?}", n.word(), st.approval.as_ref().map(|a| &a.name), st.fee_ok, st.error));
    Ok(st)
}

/// What is saved on this computer about the Hyperliquid connection, read
/// without asking Hyperliquid: shown at once, so a slow or blocked network
/// never makes a connected account look "not connected".
#[derive(Serialize)]
pub struct LiveSaved {
    pub account: Option<String>,
    pub agent: Option<String>,
    pub mainnet: Option<live::Approval>,
    pub testnet: Option<live::Approval>,
}

#[tauri::command]
pub fn hl_live_saved(state: State<'_, HlState>) -> LiveSaved {
    let db = state.db.lock().unwrap();
    let (account, agent) = (live::account(&db), live::agent(&db).map(|a| a.address));
    let approval = |net: &str| -> Option<live::Approval> {
        let (Some(user), Some(ag)) = (&account, &agent) else { return None };
        let v: serde_json::Value = db
            .query_row("SELECT value FROM hl_settings WHERE key=?1", params![format!("approval_{net}")], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())?;
        let same = |k: &str, want: &str| v[k].as_str().map(|x| x.eq_ignore_ascii_case(want)).unwrap_or(false);
        if !same("account", user) || !same("agent", ag) {
            return None;
        }
        let until = v["valid_until_ms"].as_i64().unwrap_or(0);
        if until != 0 && until <= now_ms() {
            return None;
        }
        Some(live::Approval { name: v["name"].as_str().unwrap_or("").to_string(), valid_until_ms: until })
    };
    let (mainnet, testnet) = (approval("mainnet"), approval("testnet"));
    LiveSaved { account, agent, mainnet, testnet }
}

#[tauri::command]
pub async fn hl_live_set_account(app: tauri::AppHandle, state: State<'_, HlState>, address: String, app_password: Option<String>) -> Result<(), String> {
    let cur = live::account(&state.db.lock().unwrap());
    if cur.is_some_and(|c| !c.eq_ignore_ascii_case(address.trim())) {
        crate::hl_require_password(&app, app_password.as_deref(), "Changing the Hyperliquid account BotBun trades for.")?;
    } else {
        crate::hl_require_unlocked(&app)?;
    }
    live::set_account(&state.db.lock().unwrap(), &address)
}

/// Replacing a trading key that exists takes the password; making the first one
/// only needs the app unlocked.
fn key_gate(app: &tauri::AppHandle, state: &State<'_, HlState>, password: Option<&str>) -> Result<(), String> {
    if live::agent(&state.db.lock().unwrap()).is_some() {
        crate::hl_require_password(app, password, "Replacing the trading key.")
    } else {
        crate::hl_require_unlocked(app)
    }
}

#[tauri::command]
pub async fn hl_live_create_agent(app: tauri::AppHandle, state: State<'_, HlState>, app_password: Option<String>) -> Result<String, String> {
    key_gate(&app, &state, app_password.as_deref())?;
    live::create_agent(&state.db.lock().unwrap()).map(|a| a.address)
}

#[tauri::command]
pub async fn hl_live_import_agent(app: tauri::AppHandle, state: State<'_, HlState>, key: String, app_password: Option<String>) -> Result<String, String> {
    key_gate(&app, &state, app_password.as_deref())?;
    live::import_agent(&state.db.lock().unwrap(), &key).map(|a| a.address)
}

#[tauri::command]
pub async fn hl_live_forget_agent(app: tauri::AppHandle, state: State<'_, HlState>) -> Result<(), String> {
    crate::hl_require_unlocked(&app)?;
    live::forget_agent(&state.db.lock().unwrap());
    Ok(())
}

#[tauri::command]
pub async fn hl_live_markets(net: Option<String>) -> Result<Vec<live::LiveMarket>, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    live::markets(n).await
}

#[tauri::command]
pub async fn hl_live_order(app: tauri::AppHandle, state: State<'_, HlState>, mut req: live::OrderReq, net: Option<String>) -> Result<Vec<String>, String> {
    crate::hl_require_unlocked(&app)?;
    req.max_leverage = Some(live::hand_max_leverage(&state.db.lock().unwrap()));
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    if crate::halt::is_halted(&state.app_data) {
        return Err("The kill switch is on: no new orders. Turn it off on Mission control first.".into());
    }
    let (key, limits) = {
        let db = state.db.lock().unwrap();
        let mut l = paper::limits(&db);
        // A hand-placed mainnet order is held to the mainnet per-trade limit.
        if n.is_mainnet() {
            l.per_trade_usd = l.per_trade_usd.min(super::livebot::limits(&db, n).per_trade_usd);
        }
        (live::key_for(&db)?, l)
    };
    let user = live::account(&state.db.lock().unwrap()).ok_or("Connect your Hyperliquid account on the Account page first.")?;
    live::require_builder(n, &user, false).await?;
    let logf = live::logger(state.db.clone());
    live::place(n, &key, &req, &limits, &logf).await
}

/// BotBun's trading fee on one network: the wallet it goes to, the rates,
/// and how much this account has approved (tenths of a basis point).
#[tauri::command]
pub async fn hl_builder_status(state: State<'_, HlState>, net: Option<String>) -> Result<serde_json::Value, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let account = live::account(&state.db.lock().unwrap());
    let mut out = serde_json::json!({
        "builder": live::BUILDER_ADDR,
        "perp": live::fee_word(live::BUILDER_PERP),
        "spot": live::fee_word(live::BUILDER_SPOT),
        "max": live::BUILDER_MAX,
        "need": live::BUILDER_SPOT,
        "account": account,
        "approved": serde_json::Value::Null,
        "error": serde_json::Value::Null,
    });
    if let Some(user) = account {
        match live::builder_approved(n, &user).await {
            Ok(r) => out["approved"] = r.into(),
            Err(e) => out["error"] = e.into(),
        }
    }
    Ok(out)
}

/// One click: the account's own browser wallet approves BotBun's trading
/// fee (up to live::BUILDER_MAX) on this network. Only the account's wallet
/// can sign it; the Agent Wallet cannot.
#[tauri::command]
pub async fn hl_builder_approve(app: tauri::AppHandle, state: State<'_, HlState>, net: Option<String>) -> Result<u32, String> {
    crate::hl_require_unlocked(&app)?;
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let user = live::account(&state.db.lock().unwrap()).ok_or("Connect your Hyperliquid account first.")?;
    super::bridge::approve_builder_via_browser(n, user.clone()).await?;
    live::builder_forget(n, &user);
    // Hyperliquid can take a moment to show it; the answer is remembered either way.
    live::builder_approved(n, &user).await
}

#[tauri::command]
pub async fn hl_live_close(state: State<'_, HlState>, coin: String, net: Option<String>) -> Result<Vec<String>, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let (key, user) = {
        let db = state.db.lock().unwrap();
        (live::key_for(&db)?, live::account(&db).ok_or("Set your Hyperliquid account first.")?)
    };
    let logf = live::logger(state.db.clone());
    live::close(n, &key, &user, &coin, &logf).await
}

#[tauri::command]
pub async fn hl_live_cancel(state: State<'_, HlState>, coin: String, oid: u64, net: Option<String>) -> Result<(), String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let key = live::key_for(&state.db.lock().unwrap())?;
    let logf = live::logger(state.db.clone());
    live::cancel(n, &key, &coin, oid, &logf).await
}

/// One click: open the user's browser wallet, have it approve BotBun's
/// trading key (made now if there is none), and use the wallet's address as
/// the account. Nothing to paste.
#[tauri::command]
pub async fn hl_live_connect_approve(app: tauri::AppHandle, state: State<'_, HlState>, net: Option<String>) -> Result<String, String> {
    crate::hl_require_unlocked(&app)?;
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    live::require_eligible(&state.db.lock().unwrap())?;
    let agent = {
        let db = state.db.lock().unwrap();
        match live::agent(&db) {
            Some(a) => a.address,
            None => live::create_agent(&db)?.address,
        }
    };
    // After "Create a new Agent Wallet", approve under the old wallet's name
    // on this network so Hyperliquid drops the old one.
    let name_key = format!("replace_name_{}", n.word());
    let name = live::get(&state.db.lock().unwrap(), &name_key).unwrap_or_else(|| super::bridge::AGENT_NAME.to_string());
    let ok = super::bridge::approve_named(n, agent, name).await?;
    live::forget_approvals();
    {
        let db = state.db.lock().unwrap();
        live::set_account(&db, &ok.account)?;
        let _ = db.execute("DELETE FROM hl_settings WHERE key=?1", params![name_key]);
    }
    Ok(ok.account)
}

/// Candles for the trading view chart (direct, uncached).
#[tauri::command]
pub async fn hl_chart(state: State<'_, HlState>, coin: String, tf: u32, limit: usize) -> Result<Vec<Candle>, String> {
    state.api.chart_candles(&coin, tf, limit.clamp(50, 2000)).await
}

// ------------------------------------------------------------------ AI

/// The AIs the person connected in Settings (local model and cloud keys).
#[tauri::command]
pub async fn hl_ai_sources(state: State<'_, HlState>) -> Result<super::ai::Sources, String> {
    Ok(super::ai::sources(&state.app_data).await)
}

/// Draft an agent from the person's own words. Returns a filled-in form for
/// them to check and save; nothing is saved or started here.
#[tauri::command]
pub async fn hl_ai_draft(state: State<'_, HlState>, text: String) -> Result<super::draft::DraftOut, String> {
    super::draft::draft(&state.app_data, &state.api, &text).await
}

/// Run an AI screener once, now, without trading: what would it pick?
#[tauri::command]
pub async fn hl_ai_pick_now(state: State<'_, HlState>, policy: Policy, setup: usize) -> Result<super::ai::PickOut, String> {
    let (markets, coins, tradable) = coin_lists(&state).await?;
    let errors = policy::validate_with(&policy, &coins, &tradable, live::hand_max_leverage(&state.db.lock().unwrap()) as f64);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let s = policy.setups.get(setup).ok_or("That setup does not exist.")?;
    let ap = s.ai_pick.as_ref().ok_or("This setup is not an AI screener.")?;
    let out = eval::evaluate_setup(&state.api, s, policy.size_usd * policy.leverage, &markets, false).await;
    if !out.filt_ok {
        return Err("The market filter is not true now, so the AI would not be asked.".into());
    }
    let cands: Vec<(String, Option<eval::PerCoin>)> = out
        .ranked
        .iter()
        .take(ap.max_coins.clamp(1, 20) as usize)
        .map(|o| (o.coin.clone(), out.per.iter().find(|p| p.coin == o.coin).cloned()))
        .collect();
    if cands.is_empty() {
        return Err("No coin got through the rules right now, so the AI would not be asked.".into());
    }
    let room = if s.max_open == 0 { 20 } else { s.max_open as usize };
    // "Try now" runs on the form's policy, which may not be saved yet: no trade history.
    super::ai::pick(&state.app_data, &state.api, ap, room, &cands, &markets, policy.size_usd, policy.leverage, "").await
}

/// A quick hello to the chosen AI, so the person knows it answers.
#[tauri::command]
pub async fn hl_ai_test(state: State<'_, HlState>, source: String) -> Result<String, String> {
    let t = std::time::Instant::now();
    let fut = super::ai::ask(&state.app_data, &source, "Answer with one short line.", "Reply with the word READY.");
    match tokio::time::timeout(std::time::Duration::from_secs(120), fut).await {
        Err(_) => Err("No answer within 120 s.".into()),
        Ok(Err(e)) => Err(e),
        Ok(Ok((_, by))) => Ok(format!("{by} answered in {:.1} s", t.elapsed().as_secs_f64())),
    }
}

// ------------------------------------------------------------------ trade box (perps + spot)

#[derive(Serialize)]
pub struct TradeMarkets {
    pub perps: Vec<live::LiveMarket>,
    pub spot: Vec<super::trade::SpotMarket>,
}

#[tauri::command]
pub async fn hl_trade_markets(net: Option<String>, with_spot: Option<bool>) -> Result<TradeMarkets, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    // The spot list is large (about 1 MB on testnet): only when asked for.
    if !with_spot.unwrap_or(true) {
        return Ok(TradeMarkets { perps: live::markets(n).await?, spot: Vec::new() });
    }
    let (perps, spot) = tokio::join!(live::markets(n), super::trade::spot_markets(n));
    Ok(TradeMarkets { perps: perps?, spot: spot.unwrap_or_default() })
}

#[tauri::command]
pub async fn hl_spot_balances(state: State<'_, HlState>, net: Option<String>) -> Result<Vec<super::trade::SpotBal>, String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let user = live::account(&state.db.lock().unwrap()).ok_or("Connect your Hyperliquid account first.")?;
    super::trade::spot_balances(n, &user).await
}

/// One hand order from the trade box. Same guards as the old ticket: the
/// kill switch, the per-trade limit (the mainnet one on mainnet), a stop on
/// every new perp position, 1x–3x.
#[tauri::command]
pub async fn hl_trade_place(app: tauri::AppHandle, state: State<'_, HlState>, req: super::trade::TradeReq, net: Option<String>) -> Result<Vec<String>, String> {
    if !req.reduce_only {
        crate::hl_require_unlocked(&app)?;
    }
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    if crate::halt::is_halted(&state.app_data) && !req.reduce_only {
        return Err("The kill switch is on: no new orders. Turn it off on Mission control first.".into());
    }
    let (key, per_trade, max_lev) = {
        let db = state.db.lock().unwrap();
        let mut p = paper::limits(&db).per_trade_usd;
        if n.is_mainnet() {
            p = p.min(super::livebot::limits(&db, n).per_trade_usd);
        }
        (live::key_for(&db)?, p, live::hand_max_leverage(&db))
    };
    let logf = live::logger(state.db.clone());
    super::trade::place(&state.db, n, &key, &req, per_trade, max_lev, &logf).await
}

#[tauri::command]
pub async fn hl_trade_cancel(state: State<'_, HlState>, coin: String, oid: u64, net: Option<String>) -> Result<(), String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let key = live::key_for(&state.db.lock().unwrap())?;
    let logf = live::logger(state.db.clone());
    super::trade::cancel(n, &key, &coin, oid, &logf).await
}

#[tauri::command]
pub async fn hl_twap_cancel(state: State<'_, HlState>, coin: String, twap_id: u64, net: Option<String>) -> Result<(), String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    let key = live::key_for(&state.db.lock().unwrap())?;
    let logf = live::logger(state.db.clone());
    super::trade::twap_cancel(&state.db, n, &key, &coin, twap_id, &logf).await
}

/// Max leverage for the person's own trades (Account setting).
#[tauri::command]
pub async fn hl_hand_max_leverage(state: State<'_, HlState>) -> Result<u32, String> {
    Ok(live::hand_max_leverage(&state.db.lock().unwrap()))
}

#[tauri::command]
pub async fn hl_set_hand_max_leverage(app: tauri::AppHandle, state: State<'_, HlState>, value: u32, app_password: Option<String>) -> Result<u32, String> {
    if value > live::hand_max_leverage(&state.db.lock().unwrap()) {
        crate::hl_require_password(&app, app_password.as_deref(), "Raising the leverage cap allows bigger positions.")?;
    }
    set_hand_max_leverage(state, value).await
}

/// `hl_set_hand_max_leverage` without the app's password check (phone link).
pub async fn set_hand_max_leverage(state: State<'_, HlState>, value: u32) -> Result<u32, String> {
    live::set_hand_max_leverage(&state.db.lock().unwrap(), value)
}

/// Which networks' live limits were set by the person (for Get started).
#[tauri::command]
pub async fn hl_live_limits_saved(state: State<'_, HlState>) -> Result<std::collections::HashMap<String, bool>, String> {
    let db = state.db.lock().unwrap();
    Ok([live::Net::Testnet, live::Net::Mainnet].into_iter().map(|n| (n.word().to_string(), super::livebot::limits_saved(&db, n))).collect())
}

/// Make a new local Agent Wallet in place of the old one. The names the old
/// wallet is approved under (per network) are remembered, so approving the
/// new wallet under the same name on Hyperliquid revokes the old one there.
/// Returns the networks the old wallet was approved on.
#[tauri::command]
pub async fn hl_agent_wallet_renew(app: tauri::AppHandle, state: State<'_, HlState>, app_password: Option<String>) -> Result<Vec<String>, String> {
    crate::hl_require_password(&app, app_password.as_deref(), "Replacing the trading key.")?;
    let (acct, agent) = {
        let db = state.db.lock().unwrap();
        (live::account(&db), live::agent(&db))
    };
    let mut was = Vec::new();
    if agent.is_some() {
        for n in [live::Net::Mainnet, live::Net::Testnet] {
            let st = live::status(n, acct.clone(), agent.clone()).await;
            if let Some(a) = st.approval {
                let name = if a.name.is_empty() { super::bridge::AGENT_NAME.to_string() } else { a.name };
                let _ = live::put(&state.db.lock().unwrap(), &format!("replace_name_{}", n.word()), &name);
                was.push(n.word().to_string());
            }
        }
    }
    let db = state.db.lock().unwrap();
    live::forget_agent(&db);
    live::create_agent(&db)?;
    live::forget_approvals();
    Ok(was)
}

/// Live P&L on a network today and this week, for the limits view.
#[tauri::command]
pub async fn hl_live_usage(state: State<'_, HlState>, net: Option<String>) -> Result<(f64, f64), String> {
    let n = live::Net::parse(net.as_deref().unwrap_or("testnet")).ok_or("Unknown network.")?;
    Ok(super::livebot::usage(&state.db.lock().unwrap(), n))
}
