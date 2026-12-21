//! What a paired phone may ask the PC to do.
//!
//! Every `hl_` command has exactly one level. Anything not listed here,
//! including every command of the old swap app, is refused. A test reads
//! `commands.rs` and fails when a new `hl_` command is added without a level,
//! so nothing is exposed to phones by accident.
//!
//! Version 1 of the phone app runs agents and closes trades. Placing hand
//! orders from the phone is not allowed yet (decided 2026-11-28).

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Looking changes nothing.
    Read,
    /// Stops, closes or slows things down. Never needs approval, so the phone
    /// is fast in an emergency.
    Control,
    /// Can add risk or spend money: the user approves it with the phone's
    /// own lock (fingerprint, face, phone PIN), which signs the request with a
    /// key held in the phone's secure hardware; the PC checks the signature.
    Approve,
    /// Wallet, keys, the eligibility confirmation, AI keys: at the PC only.
    PcOnly,
}

const READ: &[&str] = &[
    "hl_status", "hl_list_agents", "hl_live", "hl_live_trades", "hl_fills", "hl_limits", "hl_live_limits",
    "hl_live_usage", "hl_live_limits_saved", "hl_live_status", "hl_live_saved", "hl_markets", "hl_live_markets",
    "hl_trade_markets", "hl_candles", "hl_chart", "hl_scans", "hl_scan_stats", "hl_events_all", "hl_ai_log",
    "hl_sources", "hl_spot_balances", "hl_hand_max_leverage", "hl_eligibility", "hl_check", "hl_builder_status",
];

const CONTROL: &[&str] = &[
    "hl_halt", "hl_set_running", "hl_close_group", "hl_live_trade_close", "hl_live_close", "hl_live_cancel",
    "hl_trade_cancel", "hl_twap_cancel", "hl_set_check_every", "hl_set_max_open",
];

const APPROVE: &[&str] = &[
    "hl_set_live", "hl_save_agent", "hl_delete_agent", "hl_set_limits", "hl_set_live_limits", "hl_set_hand_max_leverage",
];

const PC_ONLY: &[&str] = &[
    "hl_live_set_account", "hl_live_create_agent", "hl_live_import_agent", "hl_live_forget_agent",
    "hl_live_connect_approve", "hl_builder_approve", "hl_live_recheck", "hl_agent_wallet_renew", "hl_eligibility_confirm", "hl_eligibility_withdraw",
    "hl_ai_draft", "hl_ai_pick_now", "hl_ai_test", "hl_ai_sources",
    // Hand orders: not in phone version 1.
    "hl_live_order", "hl_trade_place",
];

/// The level a command has before looking at its arguments. `None` for a
/// command this table does not know, which the caller treats as PC only.
pub fn base(cmd: &str) -> Option<Level> {
    if READ.contains(&cmd) {
        Some(Level::Read)
    } else if CONTROL.contains(&cmd) {
        Some(Level::Control)
    } else if APPROVE.contains(&cmd) {
        Some(Level::Approve)
    } else if PC_ONLY.contains(&cmd) {
        Some(Level::PcOnly)
    } else {
        None
    }
}

/// The level for this call. A few commands are safe one way and risky the
/// other: stopping is Control, starting a live agent needs approval.
/// `agent_is_live(id)` says whether an agent trades on testnet or mainnet.
pub fn level(cmd: &str, args: &Value, agent_is_live: impl Fn(i64) -> bool) -> Level {
    let b = base(cmd).unwrap_or(Level::PcOnly);
    let flag = |k: &str| args.get(k).and_then(Value::as_bool);
    match cmd {
        // Starting a testnet or mainnet agent can open real orders.
        "hl_set_running" if flag("running") == Some(true) => {
            let id = args.get("id").and_then(Value::as_i64).unwrap_or(0);
            if agent_is_live(id) { Level::Approve } else { Level::Control }
        }
        // Tripping the stop is Control; lifting it lets agents trade again.
        "hl_halt" if flag("on") != Some(true) => Level::Approve,
        // Moving an agent back to paper takes risk away.
        "hl_set_live" if args.get("net").and_then(Value::as_str) == Some("paper") => Level::Control,
        _ => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn commands_in_source() -> Vec<String> {
        let src = include_str!("../commands.rs");
        let re = regex::Regex::new(r"pub (?:async )?fn (hl_[a-z_]+)\(").unwrap();
        re.captures_iter(src).map(|c| c[1].to_string()).collect()
    }

    #[test]
    fn every_hl_command_has_a_level() {
        let cmds = commands_in_source();
        assert!(cmds.len() >= 55, "found only {} hl_ commands", cmds.len());
        let missing: Vec<_> = cmds.iter().filter(|c| base(c).is_none()).collect();
        assert!(missing.is_empty(), "give these a phone level in phone/allow.rs: {missing:?}");
    }

    #[test]
    fn no_command_has_two_levels() {
        let all = [READ, CONTROL, APPROVE, PC_ONLY].concat();
        let mut seen = std::collections::HashSet::new();
        for c in &all {
            assert!(seen.insert(*c), "{c} is listed twice");
        }
    }

    #[test]
    fn unknown_and_swap_app_commands_are_pc_only() {
        assert_eq!(level("trader_send", &json!({}), |_| false), Level::PcOnly);
        assert_eq!(level("hl_something_new", &json!({}), |_| false), Level::PcOnly);
        assert_eq!(level("hl_live_order", &json!({}), |_| false), Level::PcOnly);
        assert_eq!(level("hl_live_create_agent", &json!({}), |_| false), Level::PcOnly);
    }

    #[test]
    fn levels_follow_the_direction_of_risk() {
        let live = |id: i64| id == 7;
        assert_eq!(level("hl_set_running", &json!({"id": 7, "running": false}), live), Level::Control);
        assert_eq!(level("hl_set_running", &json!({"id": 3, "running": true}), live), Level::Control);
        assert_eq!(level("hl_set_running", &json!({"id": 7, "running": true}), live), Level::Approve);
        assert_eq!(level("hl_halt", &json!({"on": true}), live), Level::Control);
        assert_eq!(level("hl_halt", &json!({"on": false}), live), Level::Approve);
        assert_eq!(level("hl_halt", &json!({}), live), Level::Approve);
        assert_eq!(level("hl_set_live", &json!({"id": 1, "net": "paper"}), live), Level::Control);
        assert_eq!(level("hl_set_live", &json!({"id": 1, "net": "mainnet"}), live), Level::Approve);
        assert_eq!(level("hl_status", &json!({}), live), Level::Read);
    }
}
