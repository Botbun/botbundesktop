//! Agents trading for real (testnet in this build) through the user's
//! approved trading key.
//!
//! Kept apart from the paper engine on purpose: live trades live in their own
//! tables (`hl_live_pos`, `hl_live_fills`) and never touch paper balances.
//!
//! - Entry: IOC market order with the stop-loss (and take-profit) placed on
//!   Hyperliquid in the same action (`live::place`). The stop works even if
//!   this PC is off.
//! - Hyperliquid is the truth: every sweep reads the account. A trade whose
//!   position is gone was closed on the exchange (stop or target); it is
//!   recorded from the real fills.
//! - Exits the app decides (AI close, exit rules, time limit, Close button)
//!   close at market and cancel the leftover orders.
//! - Stops only move toward the price (AI tighten, trailing stop): a new
//!   exchange stop is placed first, then the old one is cancelled.
//! - One position per coin per account on Hyperliquid, so a live agent never
//!   opens a coin that is already held on the account.

use super::api::{now_ms, Client, Market};
use super::eval::{self, Order};
use super::live::{self, Net};
use super::paper::{self, Agent, Db};
use super::policy::{Mode, Side};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub fn ensure_schema(c: &Connection) {
    let _ = c.execute_batch(
        "CREATE TABLE IF NOT EXISTS hl_live_pos(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            grp TEXT NOT NULL,
            coin TEXT NOT NULL,
            side TEXT NOT NULL,
            size REAL NOT NULL,
            entry_px REAL NOT NULL,
            margin REAL NOT NULL,
            leverage REAL NOT NULL,
            stop_px REAL NOT NULL,
            target_px REAL,
            trail_pct REAL NOT NULL DEFAULT 0,
            max_h REAL NOT NULL DEFAULT 0,
            best_px REAL NOT NULL,
            opened_ts INTEGER NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            ai_review_ts INTEGER NOT NULL DEFAULT 0,
            ai_moves INTEGER NOT NULL DEFAULT 0,
            ai_note TEXT NOT NULL DEFAULT '',
            stop0_px REAL);
         CREATE TABLE IF NOT EXISTS hl_live_fills(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            setup_idx INTEGER NOT NULL,
            grp TEXT NOT NULL,
            coin TEXT NOT NULL,
            action TEXT NOT NULL,
            side TEXT NOT NULL,
            px REAL NOT NULL,
            size REAL NOT NULL,
            margin REAL NOT NULL DEFAULT 0,
            fee REAL NOT NULL DEFAULT 0,
            pnl REAL,
            reason TEXT NOT NULL,
            ts INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS hl_live_fills_agent ON hl_live_fills(agent_id, ts);",
    );
    let _ = c.execute("ALTER TABLE hl_agents ADD COLUMN live INTEGER NOT NULL DEFAULT 0", []);
    // Which network each live trade is on (rows from before mainnet: testnet).
    let _ = c.execute("ALTER TABLE hl_live_pos ADD COLUMN net TEXT NOT NULL DEFAULT 'testnet'", []);
    let _ = c.execute("ALTER TABLE hl_live_fills ADD COLUMN net TEXT NOT NULL DEFAULT 'testnet'", []);
}

// ------------------------------------------------------------------ limits

/// Limits for real money, separate from the paper limits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LiveLimits {
    /// Most margin one live trade may use.
    pub per_trade_usd: f64,
    /// All live agents stop opening trades for the day after losing this much.
    pub daily_loss_usd: f64,
    /// ... and for the week.
    pub weekly_loss_usd: f64,
}

impl Default for LiveLimits {
    fn default() -> Self {
        LiveLimits { per_trade_usd: 50.0, daily_loss_usd: 25.0, weekly_loss_usd: 75.0 }
    }
}

impl LiveLimits {
    /// Real money starts small: $20 a trade, $10 a day, $30 a week.
    pub fn mainnet_default() -> Self {
        LiveLimits { per_trade_usd: 20.0, daily_loss_usd: 10.0, weekly_loss_usd: 30.0 }
    }
}

fn limits_key(net: Net) -> &'static str {
    match net { Net::Testnet => "live_limits", Net::Mainnet => "live_limits_mainnet" }
}

/// Whether the person has saved this network's limits (else defaults apply).
pub fn limits_saved(db: &Connection, net: Net) -> bool {
    db.query_row("SELECT 1 FROM hl_settings WHERE key=?1", params![limits_key(net)], |_| Ok(())).is_ok()
}

/// Each network has its own limits and its own loss count.
pub fn limits(db: &Connection, net: Net) -> LiveLimits {
    db.query_row("SELECT value FROM hl_settings WHERE key=?1", params![limits_key(net)], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| if net.is_mainnet() { LiveLimits::mainnet_default() } else { LiveLimits::default() })
}

pub fn set_limits(db: &Connection, net: Net, l: &LiveLimits) -> Result<(), String> {
    for (v, name) in [(l.per_trade_usd, "per trade"), (l.daily_loss_usd, "daily loss"), (l.weekly_loss_usd, "weekly loss")] {
        if !(v > 0.0 && v <= 1_000_000.0) {
            return Err(format!("The live {name} limit must be above $0."));
        }
    }
    db.execute("INSERT OR REPLACE INTO hl_settings(key,value) VALUES(?1,?2)", params![limits_key(net), serde_json::to_string(l).unwrap()]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Closed live P&L since `since` (ms), net of fees.
fn pnl_since(db: &Connection, net: Net, since: i64) -> f64 {
    db.query_row("SELECT COALESCE(SUM(pnl),0) FROM hl_live_fills WHERE action='close' AND ts>=?1 AND net=?2", params![since, net.word()], |r| r.get(0)).unwrap_or(0.0)
}

/// Live P&L on `net` today and this week (UTC), for the limits view.
pub fn usage(db: &Connection, net: Net) -> (f64, f64) {
    let now = now_ms();
    (pnl_since(db, net, day_start(now)), pnl_since(db, net, week_start(now)))
}

fn day_start(now: i64) -> i64 {
    now - now.rem_euclid(86_400_000)
}
/// Monday 00:00 UTC (1970-01-01 was a Thursday).
fn week_start(now: i64) -> i64 {
    let d = now.div_euclid(86_400_000);
    (d - (d + 3).rem_euclid(7)) * 86_400_000
}

/// Why a new live trade of `margin` may not open, or None.
pub fn limit_block(l: &LiveLimits, margin: f64, pnl_today: f64, pnl_week: f64) -> Option<String> {
    if margin > l.per_trade_usd + 1e-9 {
        return Some(format!("${margin:.0} is over the live per-trade limit of ${:.0}", l.per_trade_usd));
    }
    if -pnl_today >= l.daily_loss_usd {
        return Some(format!("live daily loss limit reached (lost ${:.2} today, limit ${:.0})", -pnl_today, l.daily_loss_usd));
    }
    if -pnl_week >= l.weekly_loss_usd {
        return Some(format!("live weekly loss limit reached (lost ${:.2} this week, limit ${:.0})", -pnl_week, l.weekly_loss_usd));
    }
    None
}

// ------------------------------------------------------------------ rows

#[derive(Clone, Debug, Serialize)]
pub struct LivePosRow {
    pub id: i64,
    pub agent_id: i64,
    pub setup_idx: i64,
    pub grp: String,
    pub coin: String,
    pub side: String,
    pub size: f64,
    pub entry_px: f64,
    pub margin: f64,
    pub leverage: f64,
    pub stop_px: f64,
    pub target_px: Option<f64>,
    pub trail_pct: f64,
    pub max_h: f64,
    pub best_px: f64,
    pub opened_ts: i64,
    pub reason: String,
    pub ai_review_ts: i64,
    pub ai_moves: i64,
    pub ai_note: String,
    pub stop0_px: Option<f64>,
    pub net: Net,
}

impl LivePosRow {
    pub fn long(&self) -> bool {
        self.side == "long"
    }
    pub fn dir(&self) -> f64 {
        if self.long() { 1.0 } else { -1.0 }
    }
    /// Price move from entry in the trade's favour, percent.
    pub fn move_pct(&self, px: f64) -> f64 {
        self.dir() * (px / self.entry_px - 1.0) * 100.0
    }
}

pub fn rows(db: &Connection) -> Vec<LivePosRow> {
    let Ok(mut st) = db.prepare(
        "SELECT id,agent_id,setup_idx,grp,coin,side,size,entry_px,margin,leverage,stop_px,target_px,trail_pct,max_h,best_px,opened_ts,reason,ai_review_ts,ai_moves,ai_note,stop0_px,net FROM hl_live_pos ORDER BY id",
    ) else {
        return vec![];
    };
    st.query_map([], |r| {
        Ok(LivePosRow {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            setup_idx: r.get(2)?,
            grp: r.get(3)?,
            coin: r.get(4)?,
            side: r.get(5)?,
            size: r.get(6)?,
            entry_px: r.get(7)?,
            margin: r.get(8)?,
            leverage: r.get(9)?,
            stop_px: r.get(10)?,
            target_px: r.get(11)?,
            trail_pct: r.get(12)?,
            max_h: r.get(13)?,
            best_px: r.get(14)?,
            opened_ts: r.get(15)?,
            reason: r.get(16)?,
            ai_review_ts: r.get(17)?,
            ai_moves: r.get(18)?,
            ai_note: r.get(19)?,
            stop0_px: r.get(20)?,
            net: Net::parse(&r.get::<_, String>(21)?).unwrap_or_default(),
        })
    })
    .map(|it| it.filter_map(|x| x.ok()).collect())
    .unwrap_or_default()
}

pub fn agent_live(db: &Connection, id: i64) -> bool {
    db.query_row("SELECT live FROM hl_agents WHERE id=?1", params![id], |r| r.get::<_, i64>(0)).map(|v| v != 0).unwrap_or(false)
}

/// "LIVE (testnet)" / "LIVE (mainnet, real money)" for event texts.
pub fn live_word(net: Net) -> &'static str {
    match net { Net::Testnet => "LIVE (testnet)", Net::Mainnet => "LIVE (MAINNET, real money)" }
}

/// The account and key, or why live trading cannot run.
pub fn creds(db: &Connection) -> Result<(String, alloy::signers::local::PrivateKeySigner), String> {
    let user = live::account(db).ok_or("No Hyperliquid account is connected (Account page).")?;
    let key = live::key_for(db).map_err(|e| format!("No trading key: {e}"))?;
    Ok((user, key))
}

// ------------------------------------------------------------------ fills

/// Closing fills of `coin` at or after `since` (ms) from a `userFillsByTime`
/// answer: (average price, size, closed P&L, fees, last time). None when
/// there is no closing fill.
pub fn summarise_closes(fills: &Value, coin: &str, since: i64) -> Option<(f64, f64, f64, f64, i64)> {
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0);
    let (mut sz, mut pxsz, mut pnl, mut fee, mut last) = (0.0, 0.0, 0.0, 0.0, 0i64);
    for f in fills.as_array().cloned().unwrap_or_default() {
        if f["coin"].as_str() != Some(coin) || f["time"].as_i64().unwrap_or(0) < since {
            continue;
        }
        if !f["dir"].as_str().unwrap_or("").starts_with("Close") {
            continue;
        }
        let s = num(&f["sz"]);
        sz += s;
        pxsz += num(&f["px"]) * s;
        pnl += num(&f["closedPnl"]);
        fee += num(&f["fee"]);
        last = last.max(f["time"].as_i64().unwrap_or(0));
    }
    (sz > 0.0).then(|| (pxsz / sz, sz, pnl, fee, last))
}

/// How an exchange-side close happened, judged by its price.
pub fn exit_reason(r: &LivePosRow, px: f64) -> String {
    let to_stop = (px - r.stop_px).abs();
    let to_tp = r.target_px.map(|t| (px - t).abs()).unwrap_or(f64::MAX);
    if to_stop <= to_tp && to_stop <= r.entry_px * 0.01 {
        format!("stop-loss hit on Hyperliquid ({:+.2}%)", r.move_pct(px))
    } else if to_tp < to_stop && to_tp <= r.entry_px * 0.01 {
        format!("take-profit hit on Hyperliquid ({:+.2}%)", r.move_pct(px))
    } else {
        format!("closed on Hyperliquid ({:+.2}%)", r.move_pct(px))
    }
}

fn record_close(c: &Connection, r: &LivePosRow, px: f64, size: f64, pnl: f64, fee: f64, ts: i64, reason: &str) {
    let net = pnl - fee;
    let _ = c.execute(
        "INSERT INTO hl_live_fills(agent_id,setup_idx,grp,coin,action,side,px,size,margin,fee,pnl,reason,ts,net) VALUES(?1,?2,?3,?4,'close',?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![r.agent_id, r.setup_idx, r.grp, r.coin, r.side, px, size, r.margin, fee, net, reason, ts, r.net.word()],
    );
    let _ = c.execute("DELETE FROM hl_live_pos WHERE id=?1", params![r.id]);
    paper::event(c, r.agent_id, "close", &format!("{}: closed {} {} at {}: {reason} (net {}{:.2} USD)", live_word(r.net), r.side, r.coin, super::ai::px(px), if net >= 0.0 { "+" } else { "-" }, net.abs()));
}

async fn fills_since(net: Net, user: &str, since: i64) -> Value {
    live::info(net, json!({"type": "userFillsByTime", "user": user, "startTime": since})).await.unwrap_or(Value::Null)
}

// ------------------------------------------------------------------ open

/// Open one live trade for `a` (the agent is switched to Live). The stop and
/// target given here are the engine's own, already capped values.
#[allow(clippy::too_many_arguments)]
pub async fn open_trade(db: &Db, a: &Agent, setup_idx: usize, o: &Order, stop_pct: f64, target_pct: f64, reason: &str) -> Result<String, String> {
    let s = &a.policy.setups[setup_idx];
    if s.mode == Mode::Pair {
        return Err("pair agents trade on paper only for now".into());
    }
    let net = Net::from_code(a.live).ok_or("this agent is on paper")?;
    live::require_eligible(&db.lock().unwrap())?;
    let margin = a.policy.size_usd * (o.weight_pct / 100.0).clamp(0.0, 1.0).max(0.0);
    let margin = if margin > 0.0 { margin } else { a.policy.size_usd };
    let (user, key, l) = {
        let c = db.lock().unwrap();
        let (user, key) = creds(&c)?;
        let now = now_ms();
        let l = limits(&c, net);
        if let Some(why) = limit_block(&l, margin, pnl_since(&c, net, day_start(now)), pnl_since(&c, net, week_start(now))) {
            return Err(why);
        }
        if rows(&c).iter().any(|r| r.coin == o.coin && r.net == net) {
            return Err(format!("{} is already held live by an agent (one position per coin on Hyperliquid)", o.coin));
        }
        (user, key, l)
    };
    // BotBun's trading fee must be approved on this network (the owner's rule).
    live::require_builder(net, &user, false).await?;
    // The account itself: a manual position in this coin blocks it too.
    let st = live::status(net, Some(user.clone()), None).await;
    if let Some(e) = &st.error {
        return Err(format!("could not read the account: {e}"));
    }
    if st.positions.iter().any(|p| p.coin == o.coin) {
        return Err(format!("{} already has a position on the account (opened by hand?)", o.coin));
    }
    if st.trade_free < margin {
        let spot = if !st.unified && st.spot_usdc >= margin { format!("; ${:.2} is in Spot: move it to Perps on Hyperliquid", st.spot_usdc) } else { String::new() };
        return Err(format!("not enough free USDC on {} (${:.2} free to trade, ${margin:.0} needed{spot})", net.word(), st.trade_free));
    }
    let req = live::OrderReq {
        coin: o.coin.clone(),
        side: o.side.word().to_string(),
        size_usd: margin,
        leverage: a.policy.leverage.round().clamp(1.0, live::MAX_LEVERAGE as f64) as u32,
        kind: "market".into(),
        limit_px: None,
        stop_pct: stop_pct.max(0.3),
        target_pct: (target_pct > 0.0).then_some(target_pct),
        // The agent's own leverage, as saved (checked against the Account max
        // when saved); the market's cap still applies in live::place.
        max_leverage: Some(a.policy.leverage.round().clamp(1.0, live::MAX_LEVERAGE as f64) as u32),
    };
    let pl = paper::Limits { per_trade_usd: l.per_trade_usd, ..paper::Limits::default() };
    let logf = live::logger(db.clone());
    let lines = live::place(net, &key, &req, &pl, &logf).await?;
    // Read back what Hyperliquid actually holds: entry, size, and the stop/target orders.
    let st = live::status(net, Some(user.clone()), None).await;
    let Some(p) = st.positions.iter().find(|p| p.coin == o.coin).cloned() else {
        return Err(format!("the order was sent but no {} position is on the account ({})", o.coin, lines.join(" · ")));
    };
    let mut stop_px = None;
    let mut tp_px = None;
    for x in st.orders.iter().filter(|x| x.coin == o.coin && x.reduce_only) {
        if let Some(t) = x.trigger_px {
            if x.kind.to_lowercase().contains("stop") {
                stop_px = Some(t);
            } else if x.kind.to_lowercase().contains("take") {
                tp_px = Some(t);
            }
        }
    }
    let dir = if o.side == Side::Long { 1.0 } else { -1.0 };
    let stop_px = stop_px.unwrap_or(p.entry_px * (1.0 - dir * req.stop_pct / 100.0));
    let tp_px = tp_px.or_else(|| req.target_pct.map(|t| p.entry_px * (1.0 + dir * t / 100.0)));
    let now = now_ms();
    let grp = format!("L{}-{}-{}", a.id, setup_idx, now);
    let c = db.lock().unwrap();
    let _ = c.execute(
        "INSERT INTO hl_live_pos(agent_id,setup_idx,grp,coin,side,size,entry_px,margin,leverage,stop_px,target_px,trail_pct,max_h,best_px,opened_ts,reason,net) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![a.id, setup_idx as i64, grp, o.coin, o.side.word(), p.size, p.entry_px, margin, req.leverage as f64, stop_px, tp_px, s.exit.trail, s.exit.max_h, p.entry_px, now, reason, net.word()],
    );
    let fee = p.size * p.entry_px * 0.00045;
    let _ = c.execute(
        "INSERT INTO hl_live_fills(agent_id,setup_idx,grp,coin,action,side,px,size,margin,fee,pnl,reason,ts,net) VALUES(?1,?2,?3,?4,'open',?5,?6,?7,?8,?9,NULL,?10,?11,?12)",
        params![a.id, setup_idx as i64, grp, o.coin, o.side.word(), p.entry_px, p.size, margin, fee, reason, now, net.word()],
    );
    let msg = format!("{}: opened {} {} at {} · stop {} on Hyperliquid{} · {reason}", live_word(net), o.side.word(), o.coin, super::ai::px(p.entry_px), super::ai::px(stop_px), tp_px.map(|t| format!(" · target {}", super::ai::px(t))).unwrap_or_default());
    paper::event(&c, a.id, "open", &msg);
    Ok(msg)
}

// ------------------------------------------------------------------ close / stop

/// Close a live trade at market (the app decided: AI, exit rule, time, you).
pub async fn close_trade(db: &Db, grp: &str, reason: &str) -> Result<String, String> {
    let (r, user, key) = {
        let c = db.lock().unwrap();
        let r = rows(&c).into_iter().find(|x| x.grp == grp).ok_or("That live trade is no longer open.")?;
        let (user, key) = creds(&c)?;
        (r, user, key)
    };
    let logf = live::logger(db.clone());
    live::close(r.net, &key, &user, &r.coin, &logf).await?;
    let f = fills_since(r.net, &user, r.opened_ts).await;
    let c = db.lock().unwrap();
    match summarise_closes(&f, &r.coin, r.opened_ts) {
        Some((px, sz, pnl, fee, ts)) => record_close(&c, &r, px, sz, pnl, fee, ts, reason),
        // The close went through but the fill is not listed yet: record it
        // at the entry price; the reconcile below never double-counts (row is gone).
        None => record_close(&c, &r, r.entry_px, r.size, 0.0, 0.0, now_ms(), &format!("{reason} (fill price not read yet)")),
    }
    Ok(format!("Closed {} {}", r.side, r.coin))
}

/// Move a live stop to `new_px` on the exchange: the new stop first, then the
/// old one is cancelled, so the trade is never without a stop.
pub(crate) async fn move_stop(db: &Db, r: &LivePosRow, new_px: f64, why: &str) -> Result<(), String> {
    let (user, key) = {
        let c = db.lock().unwrap();
        creds(&c)?
    };
    let logf = live::logger(db.clone());
    live::replace_stop(r.net, &key, &user, &r.coin, r.long(), new_px, &logf).await?;
    let c = db.lock().unwrap();
    let _ = c.execute("UPDATE hl_live_pos SET stop0_px=COALESCE(stop0_px, stop_px), stop_px=?1 WHERE id=?2", params![new_px, r.id]);
    paper::event(&c, r.agent_id, "edit", &format!("{}: stop of {} {} moved {} -> {} on Hyperliquid: {why}", live_word(r.net), r.side, r.coin, super::ai::px(r.stop_px), super::ai::px(new_px)));
    Ok(())
}

/// A trailing stop's price for `best`, or None when it is not tighter than
/// the current stop by at least 0.15% of the price (fewer exchange calls).
pub fn trail_stop(r: &LivePosRow, best: f64) -> Option<f64> {
    if r.trail_pct <= 0.0 {
        return None;
    }
    let want = best * (1.0 - r.dir() * r.trail_pct / 100.0);
    let gain = r.dir() * (want - r.stop_px);
    (gain >= best * 0.0015).then_some(want)
}

// ------------------------------------------------------------------ the live sweep

/// Every sweep: read the account, record trades closed on the exchange, run
/// trailing stops, time limits and exit rules, and one AI review.
pub async fn sweep(api: &Client, db: &Db, app_data: &Path, all: &[Agent], markets: &[Market], rules_due: &std::collections::HashSet<i64>) {
    let open = rows(&db.lock().unwrap());
    if open.is_empty() {
        return;
    }
    let Ok((user, _)) = creds(&db.lock().unwrap()) else { return };
    // Each network's account is read once per sweep.
    let mut sts: Vec<(Net, live::Status)> = Vec::new();
    for net in [Net::Testnet, Net::Mainnet] {
        if open.iter().any(|r| r.net == net) {
            sts.push((net, live::status(net, Some(user.clone()), None).await));
        }
    }
    let mut still: Vec<LivePosRow> = Vec::new();
    for r in open {
        let Some((_, st)) = sts.iter().find(|(n, _)| *n == r.net) else { continue };
        if st.error.is_some() {
            continue; // try again next sweep; the exchange stops protect meanwhile
        }
        match st.positions.iter().find(|p| p.coin == r.coin) {
            None => {
                let f = fills_since(r.net, &user, r.opened_ts).await;
                let c = db.lock().unwrap();
                match summarise_closes(&f, &r.coin, r.opened_ts) {
                    Some((px, sz, pnl, fee, ts)) => {
                        let why = exit_reason(&r, px);
                        record_close(&c, &r, px, sz, pnl, fee, ts, &why);
                    }
                    None => record_close(&c, &r, r.entry_px, r.size, 0.0, 0.0, now_ms(), "position gone from Hyperliquid (no fill found)"),
                }
            }
            Some(p) => {
                let better = r.dir() * (p.mark_px - r.best_px) > 0.0;
                let mut r = r;
                if better {
                    r.best_px = p.mark_px;
                    let _ = db.lock().unwrap().execute("UPDATE hl_live_pos SET best_px=?1 WHERE id=?2", params![p.mark_px, r.id]);
                }
                still.push(r);
            }
        }
    }
    for r in &still {
        // Trailing stop: moved on the exchange as the best price improves.
        if let Some(px) = trail_stop(r, r.best_px) {
            if let Err(e) = move_stop(db, r, px, &format!("trailing stop {}%", r.trail_pct)).await {
                paper::event(&db.lock().unwrap(), r.agent_id, "skip", &format!("{}: could not move the trailing stop of {}: {e}", live_word(r.net), r.coin));
            }
        }
        // Time limit and exit rules (on the agent's own schedule).
        let mut why: Option<String> = None;
        if r.max_h > 0.0 && (now_ms() - r.opened_ts) as f64 >= r.max_h * 3_600_000.0 {
            why = Some(format!("time limit of {} h reached", r.max_h));
        }
        if why.is_none() && rules_due.contains(&r.agent_id) {
            if let Some(s) = all.iter().find(|a| a.id == r.agent_id).and_then(|a| a.policy.setups.get(r.setup_idx as usize)) {
                for rule in &s.exit.rules {
                    let x = eval::eval_rule(api, rule, &r.coin).await;
                    if x.pass {
                        why = Some(format!("exit rule: {}", x.val));
                        break;
                    }
                }
            }
        }
        if let Some(w) = why {
            if let Err(e) = close_trade(db, &r.grp, &w).await {
                paper::event(&db.lock().unwrap(), r.agent_id, "skip", &format!("{}: could not close {}: {e}", live_word(r.net), r.coin));
            }
        }
    }
    review_one(api, db, app_data, all, markets).await;
}

/// The AI's review of the most overdue live trade of an AI trader: hold,
/// tighten the stop (on the exchange), or close.
async fn review_one(api: &Client, db: &Db, app_data: &Path, all: &[Agent], markets: &[Market]) {
    let now = now_ms();
    let open = rows(&db.lock().unwrap());
    let mut due: Vec<(i64, LivePosRow, super::policy::AiPick)> = Vec::new();
    for r in open {
        let Some(ap) = all.iter().find(|a| a.id == r.agent_id).and_then(|a| a.policy.setups.get(r.setup_idx as usize)).and_then(|s| s.ai_pick.clone()) else { continue };
        if !ap.review {
            continue;
        }
        let every = ap.review_every_min.max(5) as i64 * 60_000;
        let since = now - r.ai_review_ts.max(r.opened_ts);
        if since >= every {
            due.push((since - every, r, ap));
        }
    }
    due.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((_, r, ap)) = due.into_iter().next() else { return };
    let Some(m) = markets.iter().find(|m| m.coin == r.coin).cloned() else { return };
    let _ = db.lock().unwrap().execute("UPDATE hl_live_pos SET ai_review_ts=?1 WHERE id=?2", params![now, r.id]);
    let move_now = r.move_pct(m.mark);
    let facts = super::ai::TradeFacts {
        coin: r.coin.clone(),
        side: if r.long() { Side::Long } else { Side::Short },
        lev: r.leverage,
        entry: r.entry_px,
        mark: m.mark,
        stop_px: r.stop_px,
        target_px: r.target_px,
        move_pct: move_now,
        best_move_pct: r.move_pct(r.best_px).max(move_now),
        held_min: (now - r.opened_ts) / 60_000,
    };
    let history = paper::trade_history(&db.lock().unwrap(), r.agent_id, r.setup_idx as usize, ap.history_n as usize);
    let res = super::ai::review(app_data, api, &ap, &facts, Some(&m), &history).await;
    let what = format!("LIVE {} {}", r.side, r.coin);
    let px = super::ai::px;
    let (outcome, ok, by, raw, prompt, ms) = match res {
        Err(e) => (format!("{what}: no review ({e}); nothing changed"), false, String::new(), String::new(), String::new(), 0),
        Ok(rv) => {
            let (o, ok) = match rv.action {
                super::ai::ReviewAction::Hold => (format!("HOLD {what}: {}", rv.reason), true),
                super::ai::ReviewAction::Close => match close_trade(db, &r.grp, &format!("AI closed: {}", rv.reason)).await {
                    Ok(_) => (format!("CLOSE {what}: {}", rv.reason), true),
                    Err(e) => (format!("CLOSE {what} failed: {e}"), false),
                },
                super::ai::ReviewAction::Tighten(want_px) => {
                    let want = r.move_pct(want_px);
                    match paper::tightened_lock(r.move_pct(r.stop_px), move_now, want) {
                        None => (format!("REFUSED {what}: stop {} is not tighter than {} (stops only move toward the price); unchanged", px(want_px), px(r.stop_px)), false),
                        Some((lock, clamped)) => {
                            let new_px = r.entry_px * (1.0 + r.dir() * lock / 100.0);
                            match move_stop(db, &r, new_px, &format!("AI: {}", rv.reason)).await {
                                Ok(()) => {
                                    let _ = db.lock().unwrap().execute("UPDATE hl_live_pos SET ai_moves=ai_moves+1, ai_note=?1 WHERE id=?2", params![rv.reason.chars().take(200).collect::<String>(), r.id]);
                                    (format!("TIGHTEN_STOP {what}: {} -> {}{}: {}", px(r.stop_px), px(new_px), if clamped { " (kept 0.3% from the price)" } else { "" }, rv.reason), true)
                                }
                                Err(e) => (format!("TIGHTEN_STOP {what} failed on Hyperliquid ({e}); the old stop stays"), false),
                            }
                        }
                    }
                }
            };
            (o, ok, rv.by, rv.raw, rv.prompt, rv.ms)
        }
    };
    paper::ai_log(&db.lock().unwrap(), r.agent_id, r.setup_idx as usize, "review", &by, &r.coin, &outcome, ok, &raw, &prompt, ms);
}

// ------------------------------------------------------------------ switch

/// Why `a` cannot trade live, or None. Checked when the switch is turned on.
pub fn cannot_go_live(a: &Agent, l: &LiveLimits) -> Option<String> {
    if a.policy.setups.iter().any(|s| s.mode == Mode::Pair) {
        return Some("Pair agents trade on paper only for now (Hyperliquid holds one position per coin per account).".into());
    }
    if a.policy.size_usd * a.policy.leverage < 11.0 {
        return Some(format!("Size × leverage is ${:.0}; Hyperliquid's minimum order is $10 (use $11 or more).", a.policy.size_usd * a.policy.leverage));
    }
    if a.policy.size_usd > l.per_trade_usd {
        return Some(format!("Its ${:.0} size is over the live per-trade limit of ${:.0}; lower the size or raise the limit on the Account page.", a.policy.size_usd, l.per_trade_usd));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(side: &str, entry: f64, stop: f64, tp: Option<f64>, trail: f64) -> LivePosRow {
        LivePosRow {
            id: 1, agent_id: 1, setup_idx: 0, grp: "g".into(), coin: "SOL".into(), side: side.into(), size: 1.0, entry_px: entry, margin: 50.0, leverage: 1.0,
            stop_px: stop, target_px: tp, trail_pct: trail, max_h: 0.0, best_px: entry, opened_ts: 0, reason: String::new(), ai_review_ts: 0, ai_moves: 0, ai_note: String::new(), stop0_px: None,
            net: Net::Testnet,
        }
    }

    #[test]
    fn exchange_closes_are_read_from_fills() {
        let fills = json!([
            {"coin": "SOL", "px": "100.0", "sz": "1.0", "dir": "Open Long", "closedPnl": "0", "fee": "0.04", "time": 1000},
            {"coin": "SOL", "px": "98.0", "sz": "0.5", "dir": "Close Long", "closedPnl": "-1.0", "fee": "0.02", "time": 5000},
            {"coin": "SOL", "px": "97.0", "sz": "0.5", "dir": "Close Long", "closedPnl": "-1.5", "fee": "0.02", "time": 6000},
            {"coin": "ETH", "px": "2000", "sz": "1", "dir": "Close Short", "closedPnl": "5", "fee": "0.9", "time": 6000}
        ]);
        let (px, sz, pnl, fee, ts) = summarise_closes(&fills, "SOL", 900).unwrap();
        assert!((px - 97.5).abs() < 1e-9 && (sz - 1.0).abs() < 1e-9 && (pnl + 2.5).abs() < 1e-9 && (fee - 0.04).abs() < 1e-9 && ts == 6000);
        assert!(summarise_closes(&fills, "SOL", 7000).is_none(), "older fills belong to another trade");
        let r = row("long", 100.0, 97.5, Some(105.0), 0.0);
        assert!(exit_reason(&r, 97.5).starts_with("stop-loss hit"));
        assert!(exit_reason(&r, 105.0).starts_with("take-profit hit"));
        assert!(exit_reason(&r, 101.0).starts_with("closed on Hyperliquid"));
    }

    #[test]
    fn each_network_has_its_own_limits_and_losses() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE hl_settings(key TEXT PRIMARY KEY, value TEXT); CREATE TABLE hl_agents(id INTEGER PRIMARY KEY);").unwrap();
        ensure_schema(&c);
        assert_eq!(limits(&c, Net::Mainnet), LiveLimits::mainnet_default());
        assert_eq!(limits(&c, Net::Testnet), LiveLimits::default());
        set_limits(&c, Net::Mainnet, &LiveLimits { per_trade_usd: 15.0, daily_loss_usd: 5.0, weekly_loss_usd: 20.0 }).unwrap();
        assert_eq!(limits(&c, Net::Mainnet).per_trade_usd, 15.0);
        assert_eq!(limits(&c, Net::Testnet).per_trade_usd, 50.0);
        // A testnet loss does not count against mainnet, and the other way round.
        c.execute("INSERT INTO hl_live_fills(agent_id,setup_idx,grp,coin,action,side,px,size,pnl,reason,ts,net) VALUES(1,0,'g','BTC','close','long',1,1,-40,'t',?1,'testnet')", params![now_ms()]).unwrap();
        assert_eq!(pnl_since(&c, Net::Mainnet, 0), 0.0);
        assert_eq!(pnl_since(&c, Net::Testnet, 0), -40.0);
        assert_eq!(Net::from_code(2), Some(Net::Mainnet));
        assert_eq!(Net::from_code(0), None);
    }

    #[test]
    fn live_limits_and_trailing_stops() {
        let l = LiveLimits::default();
        assert!(limit_block(&l, 50.0, 0.0, 0.0).is_none());
        assert!(limit_block(&l, 60.0, 0.0, 0.0).is_some());
        assert!(limit_block(&l, 10.0, -25.0, -25.0).is_some(), "daily loss reached");
        assert!(limit_block(&l, 10.0, 0.0, -80.0).is_some(), "weekly loss reached");
        // Long, 2% trail, stop 97: best 102 -> 99.96, tighter by > 0.15%: move.
        let r = row("long", 100.0, 97.0, None, 2.0);
        assert!((trail_stop(&r, 102.0).unwrap() - 99.96).abs() < 1e-9);
        // Best 99 -> 97.02: only 0.02 tighter, not worth an exchange call.
        assert!(trail_stop(&r, 99.0).is_none());
        // Short mirrors it.
        let s = row("short", 100.0, 103.0, None, 2.0);
        assert!((trail_stop(&s, 98.0).unwrap() - 99.96).abs() < 1e-9);
        assert!(trail_stop(&row("long", 100.0, 97.0, None, 0.0), 120.0).is_none(), "no trail set");
        // Week starts on Monday: 1970-01-05 00:00 UTC was a Monday.
        assert_eq!(week_start(4 * 86_400_000 + 5), 4 * 86_400_000);
        assert_eq!(week_start(10 * 86_400_000), 4 * 86_400_000);
    }
}
