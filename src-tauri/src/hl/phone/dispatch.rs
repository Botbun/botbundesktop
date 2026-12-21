//! Runs a phone's request with the same Rust functions the desktop screens
//! call. Arguments arrive exactly as the screens send them to Tauri (camelCase
//! keys), so the phone's `invoke` needs no translation.

use super::super::commands as c;
use super::super::HlState;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager};

fn arg<T: DeserializeOwned>(a: &Value, k: &str) -> Result<T, String> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| format!("Argument {k}: {e}"))
}

fn out<T: Serialize>(r: Result<T, String>) -> Result<Value, String> {
    r.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

/// Run `cmd`. The caller has already checked the phone may run it.
pub async fn call(app: &AppHandle, cmd: &str, a: &Value) -> Result<Value, String> {
    let s = || app.state::<HlState>();
    match cmd {
        // Read
        "hl_status" => out(c::hl_status(s()).await),
        "hl_list_agents" => out(c::hl_list_agents(s()).await),
        "hl_live" => out(c::hl_live(s()).await),
        "hl_live_trades" => out(c::hl_live_trades(s()).await),
        "hl_fills" => out(c::hl_fills(s(), arg(a, "agentId")?, arg(a, "limit")?).await),
        "hl_limits" => out(c::hl_limits(s()).await),
        "hl_live_limits" => out(c::hl_live_limits(s(), arg(a, "net")?).await),
        "hl_live_usage" => out(c::hl_live_usage(s(), arg(a, "net")?).await),
        "hl_builder_status" => out(c::hl_builder_status(s(), arg(a, "net")?).await),
        "hl_live_limits_saved" => out(c::hl_live_limits_saved(s()).await),
        "hl_live_status" => out(c::hl_live_status(s(), arg(a, "net")?).await),
        "hl_live_saved" => out(Ok(c::hl_live_saved(s()))),
        "hl_markets" => out(c::hl_markets(s()).await),
        "hl_live_markets" => out(c::hl_live_markets(arg(a, "net")?).await),
        "hl_trade_markets" => out(c::hl_trade_markets(arg(a, "net")?, arg(a, "withSpot")?).await),
        "hl_candles" => out(c::hl_candles(s(), arg(a, "src")?, arg(a, "tf")?, arg(a, "limit")?).await),
        "hl_chart" => out(c::hl_chart(s(), arg(a, "coin")?, arg(a, "tf")?, arg(a, "limit")?).await),
        "hl_scans" => out(c::hl_scans(s(), arg(a, "agentId")?, arg(a, "limit")?).await),
        "hl_scan_stats" => out(c::hl_scan_stats(s()).await),
        "hl_events_all" => out(c::hl_events_all(s(), arg(a, "limit")?).await),
        "hl_ai_log" => out(c::hl_ai_log(s(), arg(a, "agentId")?, arg(a, "limit")?).await),
        "hl_sources" => out(c::hl_sources(s(), arg::<Option<bool>>(a, "probe")?.unwrap_or(false)).await),
        "hl_spot_balances" => out(c::hl_spot_balances(s(), arg(a, "net")?).await),
        "hl_hand_max_leverage" => out(c::hl_hand_max_leverage(s()).await),
        "hl_eligibility" => out(c::hl_eligibility(s())),
        "hl_check" => out(c::hl_check(s(), arg(a, "policy")?).await),
        // Control
        "hl_halt" => out(c::halt(s(), arg(a, "on")?).await),
        "hl_set_running" => out(c::hl_set_running(s(), arg(a, "id")?, arg(a, "running")?).await),
        "hl_close_group" => out(c::hl_close_group(s(), arg(a, "grp")?).await),
        "hl_live_trade_close" => out(c::hl_live_trade_close(s(), arg(a, "grp")?).await),
        "hl_live_close" => out(c::hl_live_close(s(), arg(a, "coin")?, arg(a, "net")?).await),
        "hl_live_cancel" => out(c::hl_live_cancel(s(), arg(a, "coin")?, arg(a, "oid")?, arg(a, "net")?).await),
        "hl_trade_cancel" => out(c::hl_trade_cancel(s(), arg(a, "coin")?, arg(a, "oid")?, arg(a, "net")?).await),
        "hl_twap_cancel" => out(c::hl_twap_cancel(s(), arg(a, "coin")?, arg(a, "twapId")?, arg(a, "net")?).await),
        "hl_set_check_every" => out(c::hl_set_check_every(s(), arg(a, "id")?, arg(a, "minutes")?).await),
        "hl_set_max_open" => out(c::hl_set_max_open(s(), arg(a, "id")?, arg(a, "setup")?, arg(a, "n")?).await),
        // Approve (phone lock)
        "hl_set_live" => out(c::set_live(s(), arg(a, "id")?, arg(a, "net")?, arg(a, "confirm")?).await),
        "hl_save_agent" => out(c::hl_save_agent(s(), arg(a, "policy")?, arg(a, "id")?, arg::<Option<bool>>(a, "start")?.unwrap_or(false)).await),
        "hl_delete_agent" => out(c::hl_delete_agent(s(), arg(a, "id")?).await),
        "hl_set_limits" => out(c::hl_set_limits(s(), arg(a, "limits")?).await),
        "hl_set_live_limits" => out(c::set_live_limits(s(), arg(a, "limits")?, arg(a, "net")?).await),
        "hl_set_hand_max_leverage" => out(c::set_hand_max_leverage(s(), arg(a, "value")?).await),
        _ => Err("This can only be done on the PC.".into()),
    }
}

#[cfg(test)]
mod tests {
    /// Every command the allow-list lets a phone run has a line here, and
    /// nothing PC-only does.
    #[test]
    fn dispatch_covers_exactly_the_phone_commands() {
        use super::super::allow::{base, Level};
        let src = include_str!("dispatch.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let re = regex::Regex::new(r#""(hl_[a-z_]+)" =>"#).unwrap();
        let here: std::collections::HashSet<String> = re.captures_iter(body).map(|c| c[1].to_string()).collect();
        let all = regex::Regex::new(r"pub (?:async )?fn (hl_[a-z_]+)\(").unwrap();
        for cap in all.captures_iter(include_str!("../commands.rs")) {
            let cmd = &cap[1];
            let phone = matches!(base(cmd), Some(Level::Read | Level::Control | Level::Approve));
            assert_eq!(here.contains(cmd), phone, "{cmd}: dispatch and allow-list disagree");
        }
    }
}
