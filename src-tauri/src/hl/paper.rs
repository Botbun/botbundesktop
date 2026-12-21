//! Paper trading for Hyperliquid chart agents.
//!
//! Real prices, pretend money. Fills are taken at the mid price moved 0.05 %
//! against the trade, plus Hyperliquid's 0.045 % taker fee on both sides, so
//! paper results are a little worse than a real fill would usually be, never
//! better. Funding is charged hourly at the market's current rate.
//!
//! Everything lives in its own database file (`hyperliquid.db`), apart from
//! the copied app's tables, so this engine cannot disturb anything else.

use super::api::{now_ms, Client, Market};
use super::eval::{self, Order};
use super::policy::{self, Mode, Policy, Side};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const PAPER_START_USD: f64 = 10_000.0;
pub const TAKER_FEE: f64 = 0.00045;
pub const SLIPPAGE: f64 = 0.0005;

/// The latest evaluation of each agent, kept in memory for Mission control's
/// scan animation. `None` for a setup means it was not checked this pass
/// because it already holds as many trades as it may.
#[derive(Clone, Debug, Serialize)]
pub struct LiveEval {
    pub ts: i64,
    pub setups: Vec<Option<eval::SetupOut>>,
}
pub type Latest = Mutex<HashMap<i64, LiveEval>>;

pub fn open_db(app_data: &Path) -> rusqlite::Result<Connection> {
    std::fs::create_dir_all(app_data).ok();
    let c = Connection::open(app_data.join("hyperliquid.db"))?;
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS hl_agents(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            policy_json TEXT NOT NULL,
            running INTEGER NOT NULL DEFAULT 0,
            created_ts INTEGER NOT NULL,
            updated_ts INTEGER NOT NULL,
            start_usd REAL NOT NULL DEFAULT 10000,
            realised_pnl REAL NOT NULL DEFAULT 0,
            fees REAL NOT NULL DEFAULT 0,
            funding REAL NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS hl_positions(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            grp TEXT NOT NULL,
            coin TEXT NOT NULL,
            side TEXT NOT NULL,
            qty REAL NOT NULL,
            entry_px REAL NOT NULL,
            margin REAL NOT NULL,
            leverage REAL NOT NULL,
            stop_pct REAL NOT NULL,
            target_pct REAL NOT NULL,
            trail_pct REAL NOT NULL,
            max_h REAL NOT NULL,
            best_pnl_pct REAL NOT NULL DEFAULT 0,
            opened_ts INTEGER NOT NULL,
            fees REAL NOT NULL DEFAULT 0,
            funding REAL NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS hl_fills(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            grp TEXT NOT NULL,
            coin TEXT NOT NULL,
            action TEXT NOT NULL,
            side TEXT NOT NULL,
            px REAL NOT NULL,
            qty REAL NOT NULL,
            notional REAL NOT NULL,
            fee REAL NOT NULL,
            pnl REAL,
            reason TEXT NOT NULL,
            ts INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS hl_events(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            ts INTEGER NOT NULL,
            kind TEXT NOT NULL,
            text TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS hl_settings(
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS hl_scans(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            ts INTEGER NOT NULL,
            checked INTEGER NOT NULL,
            passed INTEGER NOT NULL,
            best TEXT NOT NULL,
            ms INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS hl_ai_log(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            ts INTEGER NOT NULL,
            kind TEXT NOT NULL,
            by_ai TEXT NOT NULL,
            coins TEXT NOT NULL,
            outcome TEXT NOT NULL,
            ok INTEGER NOT NULL,
            reply TEXT NOT NULL,
            prompt TEXT NOT NULL,
            ms INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS hl_ai_log_agent ON hl_ai_log(agent_id, id);
         CREATE INDEX IF NOT EXISTS hl_scans_agent ON hl_scans(agent_id, ts);
         CREATE INDEX IF NOT EXISTS hl_fills_agent ON hl_fills(agent_id, ts);
         CREATE INDEX IF NOT EXISTS hl_events_agent ON hl_events(agent_id, ts);",
    )?;
    // Added 2026-11-23 for AI reviews of open trades (old files get the columns).
    for sql in [
        "ALTER TABLE hl_positions ADD COLUMN ai_review_ts INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE hl_positions ADD COLUMN ai_moves INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE hl_positions ADD COLUMN ai_note TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE hl_positions ADD COLUMN stop0_pct REAL",
    ] {
        let _ = c.execute(sql, []);
    }
    super::livebot::ensure_schema(&c);
    super::live::ensure_schema(&c);
    Ok(c)
}

pub type Db = Arc<Mutex<Connection>>;

/// Spending and loss limits across all agents together (paper dollars).
/// A new trade that would break one is refused; stops are never blocked.
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct Limits {
    /// Most margin one trade may use.
    pub per_trade_usd: f64,
    /// Most margin opened in one day (UTC).
    pub daily_open_usd: f64,
    /// Most margin opened in one week (Monday to Sunday, UTC).
    pub weekly_open_usd: f64,
    /// Stop opening trades for the day once closed trades lost this much.
    pub daily_loss_usd: f64,
    /// Stop opening trades for the week once closed trades lost this much.
    pub weekly_loss_usd: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { per_trade_usd: 1_000.0, daily_open_usd: 5_000.0, weekly_open_usd: 20_000.0, daily_loss_usd: 500.0, weekly_loss_usd: 1_500.0 }
    }
}

pub fn limits(db: &Connection) -> Limits {
    db.query_row("SELECT value FROM hl_settings WHERE key='limits'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn set_limits(db: &Connection, l: &Limits) -> Result<(), String> {
    let ok = |x: f64, lo: f64| x.is_finite() && x >= lo && x <= 10_000_000.0;
    if !ok(l.per_trade_usd, 10.0) || !ok(l.daily_open_usd, 10.0) || !ok(l.weekly_open_usd, 10.0) || !ok(l.daily_loss_usd, 1.0) || !ok(l.weekly_loss_usd, 1.0) {
        return Err("Each limit must be a positive dollar amount (per trade and opening limits at least $10).".into());
    }
    if l.daily_open_usd < l.per_trade_usd || l.weekly_open_usd < l.daily_open_usd || l.weekly_loss_usd < l.daily_loss_usd {
        return Err("The daily limit must be at least one trade, and each weekly limit at least the daily one.".into());
    }
    let j = serde_json::to_string(l).map_err(|e| e.to_string())?;
    db.execute("INSERT INTO hl_settings(key,value) VALUES('limits',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![j])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Usage {
    pub opened_today: f64,
    pub opened_week: f64,
    /// Net result of trades closed today / this week (negative = loss).
    pub pnl_today: f64,
    pub pnl_week: f64,
    pub day_start_ms: i64,
    pub week_start_ms: i64,
}

pub fn usage(db: &Connection) -> Usage {
    let now = now_ms();
    let day = now - now.rem_euclid(86_400_000);
    // 1970-01-01 was a Thursday: shift so weeks start on Monday.
    let week = day - ((day / 86_400_000 + 3).rem_euclid(7)) * 86_400_000;
    let opened = |since: i64| -> f64 {
        db.query_row(
            "SELECT COALESCE(SUM(f.notional / COALESCE((SELECT json_extract(a.policy_json,'$.leverage') FROM hl_agents a WHERE a.id=f.agent_id),1)),0)
             FROM hl_fills f WHERE f.action='open' AND f.ts>=?1",
            params![since],
            |r| r.get(0),
        )
        .unwrap_or(0.0)
    };
    let pnl = |since: i64| -> f64 {
        db.query_row("SELECT COALESCE(SUM(pnl),0) FROM hl_fills WHERE action='close' AND ts>=?1", params![since], |r| r.get(0)).unwrap_or(0.0)
    };
    Usage { opened_today: opened(day), opened_week: opened(week), pnl_today: pnl(day), pnl_week: pnl(week), day_start_ms: day, week_start_ms: week }
}

/// Why a new trade of `margin` dollars may not open now, if it may not.
pub fn limit_block(db: &Connection, margin: f64) -> Option<String> {
    let l = limits(db);
    let u = usage(db);
    if margin > l.per_trade_usd + 1e-9 {
        return Some(format!("${margin:.0} is over your per-trade limit of ${:.0}", l.per_trade_usd));
    }
    if -u.pnl_today >= l.daily_loss_usd {
        return Some(format!("daily loss limit reached (lost ${:.2} today, limit ${:.0}); new trades resume tomorrow (UTC)", -u.pnl_today, l.daily_loss_usd));
    }
    if -u.pnl_week >= l.weekly_loss_usd {
        return Some(format!("weekly loss limit reached (lost ${:.2} this week, limit ${:.0}); new trades resume on Monday (UTC)", -u.pnl_week, l.weekly_loss_usd));
    }
    if u.opened_today + margin > l.daily_open_usd + 1e-9 {
        return Some(format!("daily limit: ${:.0} already opened today, limit ${:.0}", u.opened_today, l.daily_open_usd));
    }
    if u.opened_week + margin > l.weekly_open_usd + 1e-9 {
        return Some(format!("weekly limit: ${:.0} already opened this week, limit ${:.0}", u.opened_week, l.weekly_open_usd));
    }
    None
}

#[derive(Clone, Debug, Serialize)]
pub struct Agent {
    pub id: i64,
    pub name: String,
    pub policy: Policy,
    pub running: bool,
    pub created_ts: i64,
    pub start_usd: f64,
    pub realised_pnl: f64,
    pub fees: f64,
    pub funding: f64,
    /// Where its new trades go: 0 paper, 1 Hyperliquid testnet, 2 mainnet
    /// (livebot.rs).
    pub live: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Position {
    pub id: i64,
    pub agent_id: i64,
    pub setup_idx: i64,
    pub grp: String,
    pub coin: String,
    pub side: Side,
    pub qty: f64,
    pub entry_px: f64,
    pub margin: f64,
    pub leverage: f64,
    pub stop_pct: f64,
    pub target_pct: f64,
    pub trail_pct: f64,
    pub max_h: f64,
    pub best_pnl_pct: f64,
    pub opened_ts: i64,
    pub fees: f64,
    pub funding: f64,
    /// When the AI last reviewed this trade (ms), 0 = never.
    pub ai_review_ts: i64,
    /// How many times the AI tightened the stop, and its last reason.
    pub ai_moves: i64,
    pub ai_note: String,
    /// The stop before the AI first moved it.
    pub stop0_pct: Option<f64>,
}

impl Position {
    pub fn notional_at(&self, px: f64) -> f64 {
        self.qty * px
    }
    pub fn pnl_at(&self, px: f64) -> f64 {
        self.side.sign() * (px - self.entry_px) * self.qty
    }
}

fn side_of(s: &str) -> Side {
    if s == "short" { Side::Short } else { Side::Long }
}

pub fn agents(db: &Connection) -> Vec<Agent> {
    let mut st = db
        .prepare("SELECT id,name,policy_json,running,created_ts,start_usd,realised_pnl,fees,funding,live FROM hl_agents ORDER BY id")
        .unwrap();
    st.query_map([], |r| {
        let pj: String = r.get(2)?;
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, pj, r.get::<_, i64>(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get::<_, i64>(9)?))
    })
    .unwrap()
    .filter_map(|x| x.ok())
    .filter_map(|(id, name, pj, running, created_ts, start_usd, realised_pnl, fees, funding, live)| {
        let policy: Policy = serde_json::from_str(&pj).ok()?;
        Some(Agent { id, name, policy, running: running != 0, created_ts, start_usd, realised_pnl, fees, funding, live })
    })
    .collect()
}

pub fn agent(db: &Connection, id: i64) -> Option<Agent> {
    agents(db).into_iter().find(|a| a.id == id)
}

pub fn positions(db: &Connection, agent_id: Option<i64>) -> Vec<Position> {
    let sql = "SELECT id,agent_id,setup_idx,grp,coin,side,qty,entry_px,margin,leverage,stop_pct,target_pct,trail_pct,max_h,best_pnl_pct,opened_ts,fees,funding,ai_review_ts,ai_moves,ai_note,stop0_pct FROM hl_positions";
    let mut st = db.prepare(&format!("{sql} WHERE ?1 IS NULL OR agent_id=?1 ORDER BY id")).unwrap();
    st.query_map(params![agent_id], |r| {
        Ok(Position {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            setup_idx: r.get(2)?,
            grp: r.get(3)?,
            coin: r.get(4)?,
            side: side_of(&r.get::<_, String>(5)?),
            qty: r.get(6)?,
            entry_px: r.get(7)?,
            margin: r.get(8)?,
            leverage: r.get(9)?,
            stop_pct: r.get(10)?,
            target_pct: r.get(11)?,
            trail_pct: r.get(12)?,
            max_h: r.get(13)?,
            best_pnl_pct: r.get(14)?,
            opened_ts: r.get(15)?,
            fees: r.get(16)?,
            funding: r.get(17)?,
            ai_review_ts: r.get(18)?,
            ai_moves: r.get(19)?,
            ai_note: r.get(20)?,
            stop0_pct: r.get(21)?,
        })
    })
    .unwrap()
    .filter_map(|x| x.ok())
    .collect()
}

pub fn event(db: &Connection, agent_id: i64, kind: &str, text: &str) {
    // The same "waiting" line every sweep is noise: only write it when it changes.
    let last: Option<String> = db
        .query_row("SELECT kind||'|'||text FROM hl_events WHERE agent_id=?1 ORDER BY id DESC LIMIT 1", params![agent_id], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    if last.as_deref() == Some(&format!("{kind}|{text}")) {
        return;
    }
    let _ = db.execute("INSERT INTO hl_events(agent_id,ts,kind,text) VALUES(?1,?2,?3,?4)", params![agent_id, now_ms(), kind, text]);
}

/// Cash not tied up as margin: start + realised − margin of open positions.
/// How many AI replies are kept per agent (older ones are removed).
pub const AI_LOG_KEEP: i64 = 500;

/// One question to the AI and its reply, kept so the person can read every
/// answer. `kind` = "pick" (AI trader) or "check" (second opinion).
#[allow(clippy::too_many_arguments)]
pub fn ai_log(db: &Connection, agent_id: i64, setup_idx: usize, kind: &str, by: &str, coins: &str, outcome: &str, ok: bool, reply: &str, prompt: &str, ms: i64) {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let _ = db.execute(
        "INSERT INTO hl_ai_log(agent_id,setup_idx,ts,kind,by_ai,coins,outcome,ok,reply,prompt,ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![agent_id, setup_idx as i64, now_ms(), kind, by, coins, cut(outcome, 1000), ok as i64, cut(reply, 20_000), cut(prompt, 40_000), ms],
    );
    let _ = db.execute(
        "DELETE FROM hl_ai_log WHERE agent_id=?1 AND id <= (SELECT id FROM hl_ai_log WHERE agent_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![agent_id, AI_LOG_KEEP],
    );
}

pub fn free_cash(db: &Connection, a: &Agent) -> f64 {
    let used: f64 = positions(db, Some(a.id)).iter().map(|p| p.margin).sum();
    a.start_usd + a.realised_pnl - used
}

fn fill_px(mid: f64, side: Side, opening: bool) -> f64 {
    // Buying (open long / close short) pays up; selling gets less.
    let buying = (side == Side::Long) == opening;
    if buying { mid * (1.0 + SLIPPAGE) } else { mid * (1.0 - SLIPPAGE) }
}

/// Open one group of orders (one coin, or every leg of a pair) on paper.
pub fn open_group(db: &Connection, a: &Agent, setup_idx: usize, orders: &[Order], stop_pct: f64, target_pct: f64, markets: &[Market], reason: &str) -> Result<(), String> {
    let s = &a.policy.setups[setup_idx];
    let lev = a.policy.leverage;
    let total_margin = a.policy.size_usd;
    if let Some(why) = limit_block(db, total_margin) {
        return Err(format!("limit: {why}"));
    }
    if free_cash(db, a) < total_margin {
        return Err(format!("not enough paper balance for a ${total_margin:.0} trade"));
    }
    let grp = format!("{}-{}-{}", a.id, setup_idx, now_ms());
    for o in orders {
        let m = markets.iter().find(|m| m.coin == o.coin).ok_or_else(|| format!("{} has no price", o.coin))?;
        let margin = total_margin * o.weight_pct / 100.0;
        let notional = margin * lev;
        if notional > m.max_trade_usd {
            return Err(format!("{} is too thin for ${notional:.0} (max ${:.0})", o.coin, m.max_trade_usd));
        }
        let px = fill_px(m.mid, o.side, true);
        let qty = notional / px;
        let fee = notional * TAKER_FEE;
        db.execute(
            "INSERT INTO hl_positions(agent_id,setup_idx,grp,coin,side,qty,entry_px,margin,leverage,stop_pct,target_pct,trail_pct,max_h,opened_ts,fees)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![a.id, setup_idx as i64, grp, o.coin, o.side.word(), qty, px, margin, lev, stop_pct, target_pct, s.exit.trail, s.exit.max_h, now_ms(), fee],
        )
        .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO hl_fills(agent_id,setup_idx,grp,coin,action,side,px,qty,notional,fee,pnl,reason,ts) VALUES(?1,?2,?3,?4,'open',?5,?6,?7,?8,?9,NULL,?10,?11)",
            params![a.id, setup_idx as i64, grp, o.coin, o.side.word(), px, qty, notional, fee, reason, now_ms()],
        )
        .map_err(|e| e.to_string())?;
        db.execute("UPDATE hl_agents SET fees=fees+?1, realised_pnl=realised_pnl-?1 WHERE id=?2", params![fee, a.id]).map_err(|e| e.to_string())?;
    }
    event(db, a.id, "open", &format!("Opened {} on paper: {}", orders.iter().map(|o| format!("{} {}", o.side.word(), o.coin)).collect::<Vec<_>>().join(" + "), reason));
    Ok(())
}

/// Close every position of a group at the current price.
pub fn close_group(db: &Connection, grp: &str, markets: &[Market], reason: &str) -> Result<f64, String> {
    let ps: Vec<Position> = positions(db, None).into_iter().filter(|p| p.grp == grp).collect();
    close_these(db, ps, markets, reason)
}

/// Close one leg of a trade. A pair's legs each keep their own stop and
/// target, so one leg can end while the other runs on.
pub fn close_leg(db: &Connection, id: i64, markets: &[Market], reason: &str) -> Result<f64, String> {
    let ps: Vec<Position> = positions(db, None).into_iter().filter(|p| p.id == id).collect();
    close_these(db, ps, markets, reason)
}

fn close_these(db: &Connection, ps: Vec<Position>, markets: &[Market], reason: &str) -> Result<f64, String> {
    let mut total = 0.0;
    for p in &ps {
        let m = markets.iter().find(|m| m.coin == p.coin).ok_or_else(|| format!("{} has no price", p.coin))?;
        let px = fill_px(m.mid, p.side, false);
        let notional = p.qty * px;
        let fee = notional * TAKER_FEE;
        let pnl = p.pnl_at(px) - fee - p.funding;
        total += pnl - p.fees + 0.0;
        db.execute(
            "INSERT INTO hl_fills(agent_id,setup_idx,grp,coin,action,side,px,qty,notional,fee,pnl,reason,ts) VALUES(?1,?2,?3,?4,'close',?5,?6,?7,?8,?9,?10,?11,?12)",
            params![p.agent_id, p.setup_idx, p.grp, p.coin, p.side.word(), px, p.qty, notional, fee, pnl - p.fees, reason, now_ms()],
        )
        .map_err(|e| e.to_string())?;
        // Opening fee was already taken from realised P&L when it was paid.
        db.execute("UPDATE hl_agents SET realised_pnl=realised_pnl+?1, fees=fees+?2 WHERE id=?3", params![pnl, fee, p.agent_id]).map_err(|e| e.to_string())?;
        db.execute("DELETE FROM hl_positions WHERE id=?1", params![p.id]).map_err(|e| e.to_string())?;
    }
    if let Some(p) = ps.first() {
        event(db, p.agent_id, "close", &format!("Closed {} on paper: {reason} (net {}{:.2} USD)", ps.iter().map(|p| format!("{} {}", p.side.word(), p.coin)).collect::<Vec<_>>().join(" + "), if total >= 0.0 { "+" } else { "" }, total));
    }
    Ok(total)
}

/// The last `n` closed trades of one agent's setup, newest first, as plain
/// lines for the AI: what it opened and why, how and when it ended, and a
/// short tally. Empty when `n` is 0.
pub fn trade_history(db: &Connection, agent_id: i64, setup_idx: usize, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    struct F {
        grp: String,
        coin: String,
        action: String,
        side: String,
        px: f64,
        notional: f64,
        pnl: Option<f64>,
        reason: String,
        ts: i64,
    }
    let Ok(mut st) = db.prepare(
        "SELECT grp,coin,action,side,px,notional,pnl,reason,ts FROM hl_fills WHERE agent_id=?1 AND setup_idx=?2 ORDER BY id DESC LIMIT 600",
    ) else {
        return String::new();
    };
    let fills: Vec<F> = st
        .query_map(params![agent_id, setup_idx as i64], |r| {
            Ok(F { grp: r.get(0)?, coin: r.get(1)?, action: r.get(2)?, side: r.get(3)?, px: r.get(4)?, notional: r.get(5)?, pnl: r.get(6)?, reason: r.get(7)?, ts: r.get(8)? })
        })
        .map(|it| it.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    let mut order: Vec<String> = Vec::new();
    for f in &fills {
        if f.action == "close" && !order.contains(&f.grp) {
            order.push(f.grp.clone());
        }
    }
    let when = |ts: i64| chrono::DateTime::from_timestamp_millis(ts).map(|d| d.format("%m-%d %H:%M").to_string()).unwrap_or_default();
    let cut = |s: &str, k: usize| { let t: String = s.chars().take(k).collect(); if s.chars().count() > k { t + "…" } else { t } };
    let mut lines = Vec::new();
    let (mut won, mut lost, mut net, mut stops) = (0, 0, 0.0, 0);
    let (mut sum_w, mut sum_l) = (0.0, 0.0);
    for g in order.iter().take(n) {
        let (Some(o), Some(c)) = (fills.iter().find(|f| &f.grp == g && f.action == "open"), fills.iter().find(|f| &f.grp == g && f.action == "close")) else { continue };
        let pnl: f64 = fills.iter().filter(|f| &f.grp == g && f.action == "close").filter_map(|f| f.pnl).sum();
        let mv = if o.side == "long" { (c.px / o.px - 1.0) * 100.0 } else { (1.0 - c.px / o.px) * 100.0 };
        net += pnl;
        if pnl > 0.0 { won += 1; sum_w += pnl; } else { lost += 1; sum_l += pnl; }
        if c.reason.contains("stop-loss") { stops += 1; }
        lines.push(format!(
            "- {} {} {} {} -> {}, {}{:.2} USD ({:+.2}% price move, ${:.0} position), held {} min, ended: {}. Opened because: {}",
            when(c.ts), o.side.to_uppercase(), o.coin, super::ai::px(o.px), super::ai::px(c.px),
            if pnl >= 0.0 { "+" } else { "-" }, pnl.abs(), mv, o.notional, (c.ts - o.ts).max(0) / 60_000,
            cut(&c.reason, 140), if o.reason.is_empty() { "-".to_string() } else { cut(&o.reason, 140) }
        ));
    }
    if lines.is_empty() {
        return "This agent's past trades: none closed yet.\n\n".into();
    }
    format!(
        "This agent's last {} closed trades, newest first (learn from how they ended; the user's instructions and limits still apply):\n{}\nTally: {won} won, {lost} lost, net {}{:.2} USD, {stops} ended at the stop-loss, average win +{:.2} USD, average loss {:.2} USD.\n\n",
        lines.len(), lines.join("\n"), if net >= 0.0 { "+" } else { "-" }, net.abs(),
        if won > 0 { sum_w / won as f64 } else { 0.0 }, if lost > 0 { sum_l / lost as f64 } else { 0.0 }
    )
}

/// The tightest stop the AI may set: this far (price move, percent) from the
/// current price, so a new stop does not fire at once on normal noise.
pub const AI_STOP_GAP_PCT: f64 = 0.3;

/// Where a stop at `want` (as "price move locked in", percent) may go, given
/// the current stop and the current price move. `None` = not tighter: refused.
/// Stops only move toward the price; never closer than AI_STOP_GAP_PCT.
pub fn tightened_lock(cur_lock: f64, move_now: f64, want: f64) -> Option<(f64, bool)> {
    let max_lock = move_now - AI_STOP_GAP_PCT;
    let (l, clamped) = if want > max_lock { (max_lock, true) } else { (want, false) };
    (l > cur_lock + 1e-9).then_some((l, clamped))
}

/// Review the most overdue open trade of an AI trader that asked for reviews.
async fn review_one(api: &Client, db: &Db, app_data: &Path, all: &[Agent], markets: &[Market]) {
    let now = now_ms();
    let open = positions(&db.lock().unwrap(), None);
    let mut due: Vec<(i64, Position, policy::AiPick)> = Vec::new();
    for p in &open {
        let Some(a) = all.iter().find(|a| a.id == p.agent_id) else { continue };
        let Some(ap) = a.policy.setups.get(p.setup_idx as usize).and_then(|s| s.ai_pick.as_ref()) else { continue };
        if !ap.review || open.iter().filter(|x| x.grp == p.grp).count() != 1 {
            continue;
        }
        let every = ap.review_every_min.max(5) as i64 * 60_000;
        let since = now - p.ai_review_ts.max(p.opened_ts);
        if since >= every {
            due.push((since - every, p.clone(), ap.clone()));
        }
    }
    due.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((_, p, ap)) = due.into_iter().next() else { return };
    let Some(m) = markets.iter().find(|m| m.coin == p.coin).cloned() else { return };
    // Marked first: a failing AI is asked again next interval, not every sweep.
    let _ = db.lock().unwrap().execute("UPDATE hl_positions SET ai_review_ts=?1 WHERE grp=?2", params![now, p.grp]);
    let dir = p.side.sign();
    let move_now = dir * (m.mark / p.entry_px - 1.0) * 100.0;
    let stop_px = p.entry_px * (1.0 - dir * p.stop_pct / 100.0);
    let facts = super::ai::TradeFacts {
        coin: p.coin.clone(),
        side: p.side,
        lev: p.leverage,
        entry: p.entry_px,
        mark: m.mark,
        stop_px,
        target_px: (p.target_pct > 0.0).then(|| p.entry_px * (1.0 + dir * p.target_pct / 100.0)),
        move_pct: move_now,
        best_move_pct: p.best_pnl_pct.max(move_now),
        held_min: (now - p.opened_ts) / 60_000,
    };
    let history = trade_history(&db.lock().unwrap(), p.agent_id, p.setup_idx as usize, ap.history_n as usize);
    let res = super::ai::review(app_data, api, &ap, &facts, Some(&m), &history).await;
    let c = db.lock().unwrap();
    // The trade may have closed (stop or target) while the AI was thinking.
    let Some(p) = positions(&c, Some(p.agent_id)).into_iter().find(|x| x.grp == p.grp) else { return };
    let what = format!("{} {}", p.side.word(), p.coin);
    let px = super::ai::px;
    match res {
        Err(e) => ai_log(&c, p.agent_id, p.setup_idx as usize, "review", "", &p.coin, &format!("{what}: no review ({e}); nothing changed"), false, "", "", 0),
        Ok(r) => {
            let (outcome, ok) = match r.action {
                super::ai::ReviewAction::Hold => (format!("HOLD {what}: {}", r.reason), true),
                super::ai::ReviewAction::Close => match close_group(&c, &p.grp, markets, &format!("AI closed: {}", r.reason)) {
                    Ok(net) => (format!("CLOSE {what} ({}{:.2} USD): {}", if net >= 0.0 { "+" } else { "" }, net, r.reason), true),
                    Err(e) => (format!("CLOSE {what} failed: {e}"), false),
                },
                super::ai::ReviewAction::Tighten(want_px) => {
                    let want = dir * (want_px / p.entry_px - 1.0) * 100.0;
                    let cur = p.entry_px * (1.0 - dir * p.stop_pct / 100.0);
                    match tightened_lock(-p.stop_pct, move_now, want) {
                        None => (format!("REFUSED {what}: stop {} is not tighter than {} (stops only move toward the price); unchanged", px(want_px), px(cur)), false),
                        Some((lock, clamped)) => {
                            let new_stop = -lock;
                            let new_px = p.entry_px * (1.0 - dir * new_stop / 100.0);
                            let note = if clamped { format!(" (kept {AI_STOP_GAP_PCT}% from the price)") } else { String::new() };
                            let _ = c.execute(
                                "UPDATE hl_positions SET stop0_pct=COALESCE(stop0_pct, stop_pct), stop_pct=?1, ai_moves=ai_moves+1, ai_note=?2 WHERE grp=?3",
                                params![new_stop, r.reason.chars().take(200).collect::<String>(), p.grp],
                            );
                            event(&c, p.agent_id, "edit", &format!("AI moved the stop of {what}: {} -> {}{note}. {}", px(cur), px(new_px), r.reason));
                            (format!("TIGHTEN_STOP {what}: {} -> {}{note}: {}", px(cur), px(new_px), r.reason), true)
                        }
                    }
                }
            };
            ai_log(&c, p.agent_id, p.setup_idx as usize, "review", &r.by, &p.coin, &outcome, ok, &r.raw, &r.prompt, r.ms);
        }
    }
}

/// One pass of the engine: protect open positions, then look for entries.
/// Keep the coin list on this computer (at most once an hour), so an agent
/// can still be saved when Hyperliquid cannot be reached.
pub fn remember_coins(db: &Connection, markets: &[Market], force: bool) {
    if markets.is_empty() {
        return;
    }
    if !force {
        let at: i64 = db
            .query_row("SELECT value FROM hl_settings WHERE key='coins_last'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["at"].as_i64())
            .unwrap_or(0);
        if now_ms() - at < 3_600_000 {
            return;
        }
    }
    let coins: Vec<&str> = markets.iter().map(|m| m.coin.as_str()).collect();
    let tradable: Vec<&str> = markets.iter().filter(|m| m.tradable).map(|m| m.coin.as_str()).collect();
    let j = serde_json::json!({"coins": coins, "tradable": tradable, "at": now_ms()}).to_string();
    let _ = db.execute("INSERT OR REPLACE INTO hl_settings(key,value) VALUES('coins_last',?1)", params![j]);
}

pub async fn sweep(api: &Client, db: &Db, app_data: &Path, funding_hour: &Mutex<i64>, last_entry: &Mutex<HashMap<String, i64>>, latest: &Latest, last_check: &Mutex<HashMap<i64, i64>>) {
    let markets = match api.markets().await {
        Ok(m) => m,
        Err(_) => return,
    };
    remember_coins(&db.lock().unwrap(), &markets, false);
    let halted = crate::halt::is_halted(app_data);
    let all = agents(&db.lock().unwrap());
    // Rules run on each agent's own schedule; prices (stops) every sweep.
    let now = now_ms();
    let due: HashSet<i64> = {
        let mut last = last_check.lock().unwrap();
        all.iter()
            .filter(|a| {
                let every = a.policy.check_every_min.max(1) as i64 * 60_000;
                let ok = last.get(&a.id).map(|t| now - t >= every - 2_000).unwrap_or(true);
                if ok {
                    last.insert(a.id, now);
                }
                ok
            })
            .map(|a| a.id)
            .collect()
    };

    // Hourly funding on every open position.
    let hour = now_ms() / 3_600_000;
    let charge = {
        let mut h = funding_hour.lock().unwrap();
        let due = *h != 0 && *h != hour;
        *h = hour;
        due
    };
    if charge {
        let c = db.lock().unwrap();
        for p in positions(&c, None) {
            if let Some(m) = markets.iter().find(|m| m.coin == p.coin) {
                let pay = p.side.sign() * p.qty * m.mark * m.funding_hourly;
                let _ = c.execute("UPDATE hl_positions SET funding=funding+?1 WHERE id=?2", params![pay, p.id]);
                let _ = c.execute("UPDATE hl_agents SET funding=funding+?1 WHERE id=?2", params![pay, p.agent_id]);
            }
        }
    }

    // Exits run even while halted or switched off: a stop-loss that stops
    // working because someone pressed pause is not a stop-loss.
    let open = positions(&db.lock().unwrap(), None);
    let mut groups: HashMap<String, Vec<&Position>> = HashMap::new();
    for p in &open {
        groups.entry(p.grp.clone()).or_default().push(p);
    }
    // Stop, target, trailing stop and time limit work per leg: each leg of a
    // pair has its own, so one leg can close while the other runs on.
    let mut closed: Vec<i64> = Vec::new();
    for p in &open {
        let Some(m) = markets.iter().find(|m| m.coin == p.coin) else { continue };
        let base = p.qty * p.entry_px;
        if base <= 0.0 {
            continue;
        }
        let pnl = p.pnl_at(m.mark) / base * 100.0;
        let lev = p.leverage;
        let mut reason: Option<String> = None;
        if pnl <= -(policy::liq_move_pct(lev)) {
            reason = Some(format!("liquidated at {lev}x"));
        } else if pnl <= -p.stop_pct {
            reason = Some(format!("stop-loss hit ({pnl:.2}%)"));
        } else if p.target_pct > 0.0 && pnl >= p.target_pct {
            reason = Some(format!("take-profit hit (+{pnl:.2}%)"));
        } else if p.trail_pct > 0.0 && p.best_pnl_pct > 0.0 && pnl <= p.best_pnl_pct - p.trail_pct {
            reason = Some(format!("trailing stop hit ({pnl:.2}%, best {:.2}%)", p.best_pnl_pct));
        } else if p.max_h > 0.0 && (now_ms() - p.opened_ts) as f64 >= p.max_h * 3_600_000.0 {
            reason = Some(format!("time limit of {} h reached", p.max_h));
        }
        let c = db.lock().unwrap();
        match reason {
            Some(why) => {
                if close_leg(&c, p.id, &markets, &why).is_ok() {
                    closed.push(p.id);
                }
            }
            None if pnl > p.best_pnl_pct => {
                let _ = c.execute("UPDATE hl_positions SET best_pnl_pct=?1 WHERE id=?2", params![pnl, p.id]);
            }
            None => {}
        }
    }
    // Exit rules end the whole trade (both legs of a pair).
    for (grp, ps) in &groups {
        let ps: Vec<&Position> = ps.iter().copied().filter(|p| !closed.contains(&p.id)).collect();
        let Some(&p0) = ps.first() else { continue };
        let mut reason: Option<String> = None;
        if due.contains(&p0.agent_id) {
            if let Some(a) = all.iter().find(|a| a.id == p0.agent_id) {
                if let Some(s) = a.policy.setups.get(p0.setup_idx as usize) {
                    let lead = if s.mode == Mode::Pair { s.legs[0].coin.clone() } else { p0.coin.clone() };
                    for r in &s.exit.rules {
                        let x = eval::eval_rule(api, r, &lead).await;
                        if x.pass {
                            reason = Some(format!("exit rule: {}", x.val));
                            break;
                        }
                    }
                }
            }
        }
        if let Some(why) = reason {
            let _ = close_group(&db.lock().unwrap(), grp, &markets, &why);
        }
    }

    // AI reviews of open AI-trader trades (hold, tighten the stop, or close).
    // They only protect, so they run while halted too. At most one per sweep,
    // so a slow AI never holds up the stop checks for long.
    review_one(api, db, app_data, &all, &markets).await;
    // Live trades: reconcile with Hyperliquid, trailing stops, exits, AI review.
    super::livebot::sweep(api, db, app_data, &all, &markets, &due).await;
    super::trade::protect_pending(db).await;

    if halted {
        return;
    }
    for a in all.iter().filter(|a| a.running && due.contains(&a.id)) {
        let notional = a.policy.size_usd * a.policy.leverage;
        let mut wanted: Vec<(usize, Vec<Order>, f64, f64, String)> = Vec::new();
        let mut seen: Vec<Option<eval::SetupOut>> = vec![None; a.policy.setups.len()];
        for (i, s) in a.policy.setups.iter().enumerate() {
            let held: Vec<Position> = positions(&db.lock().unwrap(), Some(a.id)).into_iter().filter(|p| p.setup_idx == i as i64).collect();
            // A live agent's slots are its live trades.
            let groups_open: HashSet<String> = if a.live != 0 {
                super::livebot::rows(&db.lock().unwrap()).into_iter().filter(|r| r.agent_id == a.id && r.setup_idx == i as i64).map(|r| r.grp).collect()
            } else {
                held.iter().map(|p| p.grp.clone()).collect()
            };
            let cap = match s.mode {
                Mode::Screen => if s.max_open == 0 { usize::MAX } else { s.max_open as usize },
                _ => 1,
            };
            if groups_open.len() >= cap {
                continue;
            }
            let t0 = std::time::Instant::now();
            let out = eval::evaluate_setup(api, s, notional, &markets, false).await;
            seen[i] = Some(out.clone());
            {
                // A record of every scan, so people can see the work is being done.
                let passed: Vec<&eval::PerCoin> = out.per.iter().filter(|p| p.hit).collect();
                let dir = s.side().sign();
                let best = passed.iter().max_by(|a, b| (dir * a.strength).partial_cmp(&(dir * b.strength)).unwrap_or(std::cmp::Ordering::Equal)).map(|p| p.coin.clone()).unwrap_or_default();
                let _ = db.lock().unwrap().execute(
                    "INSERT INTO hl_scans(agent_id,setup_idx,ts,checked,passed,best,ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![a.id, i as i64, now_ms(), out.per.len() as i64, passed.len() as i64, best, t0.elapsed().as_millis() as i64],
                );
            }
            latest.lock().unwrap().insert(a.id, LiveEval { ts: now_ms(), setups: seen.clone() });
            if out.orders.is_empty() {
                let why = if s.mode == Mode::Screen {
                    let n = out.per.iter().filter(|x| x.hit).count();
                    if !out.filt_ok && n > 0 { format!("Setup {}: {n} coin(s) pass, market filter says wait", i + 1) } else { format!("Setup {}: no coin passes yet", i + 1) }
                } else {
                    let p = &out.per[0];
                    format!("Setup {}: {} of {} rules true (needs {})", i + 1, p.passed, p.total, p.need)
                };
                event(&db.lock().unwrap(), a.id, "wait", &why);
                continue;
            }
            // Stop distance fixed at entry: a percent, or ATR measured now.
            let stop = if s.exit.stop_kind == "atr" {
                let lead = &out.orders[0].coin;
                let (len, ma) = (s.exit.atr_len as usize, s.exit.atr_ma.as_str());
                match api.candles(lead, s.exit.atr_tf, eval::atr_need(len, ma), false).await.ok().and_then(|c| eval::atr_pct_with(&c, s.exit.atr_k, len, ma)) {
                    Some(x) => x,
                    None => {
                        event(&db.lock().unwrap(), a.id, "skip", &format!("Setup {}: could not measure ATR for the stop", i + 1));
                        continue;
                    }
                }
            } else {
                s.exit.stop
            };
            if stop >= policy::liq_move_pct(a.policy.leverage) * 0.6 {
                event(&db.lock().unwrap(), a.id, "skip", &format!("Setup {}: a {stop:.1}% stop is too close to liquidation", i + 1));
                continue;
            }
            let held_coins: HashSet<String> = positions(&db.lock().unwrap(), Some(a.id)).iter().map(|p| p.coin.clone()).collect();
            let pool = if s.mode == Mode::Screen { out.ranked } else { out.orders };
            let mut orders: Vec<Order> = pool.into_iter().filter(|o| !held_coins.contains(&o.coin)).collect();
            // Never open a trade that its own exit rules would close at once:
            // that is two fees and a certain small loss, over and over.
            if !s.exit.rules.is_empty() && !orders.is_empty() {
                let leads: Vec<String> = if s.mode == Mode::Screen { orders.iter().map(|o| o.coin.clone()).collect() } else { vec![s.legs[0].coin.clone()] };
                let mut blocked: HashSet<String> = HashSet::new();
                let mut why = String::new();
                for lead in &leads {
                    for (k, r) in s.exit.rules.iter().enumerate() {
                        let x = eval::eval_rule(api, r, lead).await;
                        if x.pass {
                            blocked.insert(lead.clone());
                            why = format!("exit rule X{} is already true ({}: {})", k + 1, x.chart.trim_end_matches("/USD"), x.val);
                            break;
                        }
                    }
                }
                if !blocked.is_empty() {
                    let before = orders.len();
                    orders = if s.mode == Mode::Screen { orders.into_iter().filter(|o| !blocked.contains(&o.coin)).collect() } else { Vec::new() };
                    if orders.len() < before {
                        event(&db.lock().unwrap(), a.id, "skip", &format!("Setup {}: entry rules are true, but {why}; not opening", i + 1));
                    }
                }
            }
            if orders.is_empty() {
                continue;
            }
            // AI screener: one question per check over the coins that got
            // through; the AI's picks are held to the person's ranges.
            if let Some(ap) = s.ai_pick.as_ref() {
                let room = cap.saturating_sub(groups_open.len());
                let cands: Vec<(String, Option<eval::PerCoin>)> = orders
                    .iter()
                    .take(ap.max_coins.clamp(1, 20) as usize)
                    .map(|o| (o.coin.clone(), seen[i].as_ref().and_then(|x| x.per.iter().find(|p| p.coin == o.coin).cloned())))
                    .collect();
                let history = trade_history(&db.lock().unwrap(), a.id, i, ap.history_n as usize);
                match super::ai::pick(app_data, api, ap, room, &cands, &markets, a.policy.size_usd, a.policy.leverage, &history).await {
                    Ok(po) => {
                        let c = db.lock().unwrap();
                        let picked = if po.picks.is_empty() { "no trade".to_string() } else { po.picks.iter().map(|p| format!("{} {} (stop {:.2}%, target {})", p.side.word(), p.coin, p.stop_pct, if p.target_pct > 0.0 { format!("{:.1}%", p.target_pct) } else { "none".into() })).collect::<Vec<_>>().join(", ") };
                        event(&c, a.id, "ai", &format!("Setup {} · AI screener ({}) looked at {}: {picked}. {}", i + 1, po.by, po.shown.join(", "), po.note));
                        if !po.prompt.is_empty() {
                            let mut outcome = format!("{picked}. {}", po.note);
                            for f in &po.fixed {
                                outcome += &format!(" · held to your ranges: {f}");
                            }
                            ai_log(&c, a.id, i, "pick", &po.by, &po.shown.join(", "), &outcome, true, &po.raw, &po.prompt, po.ms);
                        }
                        for f in &po.fixed {
                            event(&c, a.id, "ai", &format!("Setup {} · held to your ranges: {f}", i + 1));
                        }
                        drop(c);
                        for p in po.picks {
                            let why = format!("AI screener: {}", if p.reason.is_empty() { "picked".to_string() } else { p.reason.clone() });
                            wanted.push((i, vec![Order { coin: p.coin, side: p.side, weight_pct: 100.0 }], p.stop_pct, p.target_pct, why));
                        }
                    }
                    Err(e) => {
                        let c = db.lock().unwrap();
                        event(&c, a.id, "ai", &format!("Setup {} · AI screener: {e}; no trade this check", i + 1));
                        let coins = cands.iter().map(|x| x.0.clone()).collect::<Vec<_>>().join(", ");
                        ai_log(&c, a.id, i, "pick", "", &coins, &format!("{e}; no trade this check"), false, "", "", 0);
                    }
                }
                continue;
            }
            if let Some(gate) = a.policy.ai.as_ref() {
                let room = if s.mode == Mode::Screen { cap.saturating_sub(groups_open.len()) } else { 1 };
                let leads: Vec<String> = if s.mode == Mode::Screen { orders.iter().map(|o| o.coin.clone()).collect() } else { vec![s.legs[0].coin.clone()] };
                let mut ok: HashSet<String> = HashSet::new();
                let mut asked = 0usize;
                for lead in &leads {
                    // At most a few fresh questions per check, and never more
                    // approvals than free slots.
                    if ok.len() >= room || asked >= 3 {
                        break;
                    }
                    let per = seen[i].as_ref().and_then(|o| o.per.iter().find(|p| &p.coin == lead || s.mode != Mode::Screen));
                    let filt = seen[i].as_ref().map(|o| o.filt.clone()).unwrap_or_default();
                    let mk = markets.iter().find(|m| &m.coin == lead);
                    let side = s.side();
                    let prompt = super::ai::check_prompt(api, lead, side, per, &filt, mk, stop, s.exit.target, a.policy.leverage).await;
                    let (v, cached) = super::ai::second_opinion(app_data, gate, a.id, lead, side, &prompt, super::ai::memo_ms(a.policy.check_every_min)).await;
                    if !cached {
                        asked += 1;
                        let c = db.lock().unwrap();
                        event(&c, a.id, "ai", &format!("Setup {} · {} {lead}: {}", i + 1, side.word(), v.reason));
                        ai_log(&c, a.id, i, "check", &v.by, lead, &v.reason, v.answered, &v.raw, &prompt, v.ms);
                    }
                    if v.trade {
                        ok.insert(lead.clone());
                    }
                }
                orders = if s.mode == Mode::Screen { orders.into_iter().filter(|o| ok.contains(&o.coin)).collect() } else if ok.is_empty() { Vec::new() } else { orders };
                if orders.is_empty() {
                    continue;
                }
            }
            if s.mode == Mode::Screen {
                let room = cap.saturating_sub(groups_open.len());
                for o in orders.into_iter().take(room) {
                    wanted.push((i, vec![o], stop, s.exit.target, format!("setup {} signals true", i + 1)));
                }
            } else {
                wanted.push((i, orders, stop, s.exit.target, format!("setup {} signals true", i + 1)));
            }
        }
        latest.lock().unwrap().insert(a.id, LiveEval { ts: now_ms(), setups: seen.clone() });
        // Opposite sides of one coin on the same pass: neither trades.
        let mut sides: HashMap<String, HashSet<Side>> = HashMap::new();
        for (_, os, _, _, _) in &wanted {
            for o in os {
                sides.entry(o.coin.clone()).or_default().insert(o.side);
            }
        }
        let clash: HashSet<String> = sides.into_iter().filter(|(_, s)| s.len() > 1).map(|(c, _)| c).collect();
        let mut go_live: Vec<(Agent, usize, Vec<Order>, f64, f64, String, String, i64)> = Vec::new();
        for (i, os, stop, target, why) in wanted {
            let c = db.lock().unwrap();
            if os.iter().any(|o| clash.contains(&o.coin)) {
                event(&c, a.id, "skip", &format!("Setup {}: another setup wants the opposite side of {}; neither trades", i + 1, os.iter().map(|o| o.coin.clone()).collect::<Vec<_>>().join(", ")));
                continue;
            }
            // Re-entering on the very candle a trade just closed on is a churn
            // loop, not a signal: wait for the next close of the fastest rule.
            let tf = a.policy.setups[i].rules.iter().map(|r| r.tf).min().unwrap_or(60) as i64 * 60_000;
            let key = format!("{}:{}:{}", a.id, i, os.iter().map(|o| o.coin.clone()).collect::<Vec<_>>().join("+"));
            let candle = now_ms() / tf;
            if last_entry.lock().unwrap().get(&key) == Some(&candle) {
                continue;
            }
            // The same guard from the database, so a restart cannot undo it:
            // nothing reopens on the candle this setup last closed on.
            let closed_here: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM hl_fills WHERE agent_id=?1 AND setup_idx=?2 AND action='close' AND ts>=?3",
                    params![a.id, i as i64, candle * tf],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if closed_here > 0 {
                event(&c, a.id, "wait", &format!("Setup {}: closed a trade on this candle; waits for the next one before reopening", i + 1));
                continue;
            }
            let fresh = match agent(&c, a.id) { Some(x) => x, None => continue };
            if fresh.live != 0 {
                let live_closed: i64 = c
                    .query_row("SELECT COUNT(*) FROM hl_live_fills WHERE agent_id=?1 AND setup_idx=?2 AND action='close' AND ts>=?3", params![a.id, i as i64, candle * tf], |r| r.get(0))
                    .unwrap_or(0);
                if live_closed == 0 {
                    go_live.push((fresh, i, os, stop, target, why, key, candle));
                }
                continue;
            }
            match open_group(&c, &fresh, i, &os, stop, target, &markets, &why) {
                Ok(()) => {
                    last_entry.lock().unwrap().insert(key, candle);
                }
                Err(e) => event(&c, a.id, "skip", &format!("Setup {}: {e}", i + 1)),
            }
        }
        // Live entries, outside the database lock (they talk to Hyperliquid).
        for (fresh, i, os, stop, target, why, key, candle) in go_live {
            for o in &os {
                match super::livebot::open_trade(db, &fresh, i, o, stop, target, &why).await {
                    Ok(_) => {
                        last_entry.lock().unwrap().insert(key.clone(), candle);
                    }
                    Err(e) => event(&db.lock().unwrap(), fresh.id, "skip", &format!("Setup {} LIVE: {e}", i + 1)),
                }
            }
        }
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn the_ai_may_only_tighten_a_stop() {
        // Long up 3%: stop at -2% (lock -2). AI wants to lock +1%: allowed.
        assert_eq!(tightened_lock(-2.0, 3.0, 1.0), Some((1.0, false)));
        // Wants a looser stop (lock -4%): refused.
        assert_eq!(tightened_lock(-2.0, 3.0, -4.0), None);
        // Wants the stop at the price: kept 0.3% away.
        assert_eq!(tightened_lock(-2.0, 3.0, 3.0), Some((2.7, true)));
        // Price already near the stop: no room to tighten, refused.
        assert_eq!(tightened_lock(-2.0, -1.8, -1.0), None);
    }

    #[test]
    fn the_ai_sees_how_past_trades_ended() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE hl_fills(id INTEGER PRIMARY KEY AUTOINCREMENT, agent_id INTEGER, setup_idx INTEGER, grp TEXT, coin TEXT, action TEXT, side TEXT, px REAL, qty REAL, notional REAL, fee REAL, pnl REAL, reason TEXT, ts INTEGER);").unwrap();
        let ins = |grp: &str, coin: &str, action: &str, side: &str, px: f64, pnl: Option<f64>, reason: &str, ts: i64| {
            db.execute("INSERT INTO hl_fills(agent_id,setup_idx,grp,coin,action,side,px,qty,notional,fee,pnl,reason,ts) VALUES(1,0,?1,?2,?3,?4,?5,1,100,0,?6,?7,?8)", params![grp, coin, action, side, px, pnl, reason, ts]).unwrap();
        };
        ins("g1", "SOL", "open", "long", 100.0, None, "AI: breakout", 0);
        ins("g1", "SOL", "close", "long", 98.0, Some(-2.0), "stop-loss hit (-2.00%)", 600_000);
        ins("g2", "ETH", "open", "short", 2000.0, None, "AI: weak vs BTC", 700_000);
        ins("g2", "ETH", "close", "short", 1900.0, Some(5.0), "take-profit hit (+5.00%)", 1_300_000);
        ins("g3", "BTC", "open", "long", 60000.0, None, "AI: trend", 1_400_000); // still open: not listed
        let h = trade_history(&db, 1, 0, 10);
        assert!(h.contains("last 2 closed trades"), "{h}");
        assert!(h.find("SHORT ETH").unwrap() < h.find("LONG SOL").unwrap(), "newest first: {h}");
        assert!(h.contains("+5.00% price move") && h.contains("-2.00% price move"), "{h}");
        assert!(h.contains("ended: stop-loss hit") && h.contains("Opened because: AI: breakout"), "{h}");
        assert!(h.contains("1 won, 1 lost, net +3.00 USD, 1 ended at the stop-loss"), "{h}");
        assert!(!h.contains("LONG BTC"), "open trades are not history: {h}");
        assert_eq!(trade_history(&db, 1, 0, 0), "");
        assert!(trade_history(&db, 1, 0, 1).contains("last 1 closed trades"));
    }
}
