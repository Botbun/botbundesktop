//! "Describe it in words": the AI drafts an agent from the person's own
//! description. The draft is only a filled-in form. Nothing is saved or
//! started here; the person checks every step in the setup form and saves it
//! themselves. Whatever the AI returns is cleaned to the app's closed set of
//! choices and run through the same validation as a hand-made agent.

use super::api::{Client, TIMEFRAMES};
use super::policy::{self, Policy, KINDS};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::path::Path;

#[derive(Serialize, Debug)]
pub struct DraftOut {
    /// The drafted agent, ready for the setup form.
    pub policy: Option<Policy>,
    /// The AI's short explanation of what it built and why.
    pub explain: String,
    /// What is still wrong, in the form's own words (empty = ready to save).
    pub errors: Vec<String>,
    /// Which AI answered.
    pub by: String,
}

const SYSTEM: &str = r#"You turn a trader's description into a Hyperliquid perpetuals agent for a paper-trading app.
Reply with ONE JSON object and nothing else: {"explain": "...", "policy": {...}}.
"explain": 2-4 short plain sentences: what the agent does, and anything from the description you could not do or had to choose yourself.

POLICY
{"name": short name (max 40 chars),
 "size_usd": margin per trade in USD (10-100000; if not given use 100),
 "leverage": 1, 2 or 3 (if not given use 1; never above 3),
 "check_every_min": 1, 5, 15 or 60 (how often rules are checked; AI traders: 5, 15 or 60),
 "setups": [SETUP] (usually exactly one)}

SETUP
{"mode": "one" | "pair" | "screen",
 "legs": [{"side": "long"|"short", "coin": "ETH", "weight_pct": 100}],
 "markets": [coins to check, screen mode only],
 "max_open": screen mode: most trades open at once (1-10),
 "rules": [RULE] entry conditions,
 "filters": [RULE] screen mode only: market conditions on fixed charts (not "self"),
 "require": "all" or "atleast", "at_least": n (with "atleast"),
 "exit": {"stop_kind": "pct", "stop": stop-loss as % of the trade (required, 0.5-50),
          "target": take-profit as % of the trade (0 = none), "trail": trailing stop % price move (0 = off),
          "max_h": close after hours (0 = no limit), "rules": [RULE] close early when any is true},
 "ai_pick": null or AI_PICK}

PERCENTAGES: stop and target are percent of the trade (profit or loss on the margin), exactly as the trader says them: "stop 4%" at 2x is "stop": 4. Do not divide or multiply by leverage; the app does that. If not given, use stop 3 and target 6 (times leverage is NOT needed).

MODES
- "one": one coin; legs has exactly one leg.
- "pair": 2-4 legs, at least one long and one short, weight_pct 5-100 each (e.g. 50/50). Each leg has its own stop and target.
- "screen": check many coins, trade the ones that pass. legs = [{"side": "long" or "short", "coin": "BTC", "weight_pct": 100}] (only side matters), markets = coins to check. Rules must use src "self".
- AI trader: mode "screen" with "ai_pick" set; then rules and filters MUST be [] and exit trail/max_h 0 and exit rules []. Use this when the person wants the AI itself to decide trades.

AI_PICK
{"brief": the person's trading instructions for the AI, written clearly (20-1500 chars),
 "max_loss_usd": most one trade may lose in USD (if not given: 15% of size_usd),
 "main_tf": 5, 15, 60 or 240, "max_coins": 1-20 (coins shown per check, default 12),
 "target_max": 0 or highest take-profit %, "review": true, "review_every_min": 15, "history_n": 10}

RULE
{"src": "self" (the traded/screened coin) | "BTC/USD" (a coin's chart) | "ETH/BTC" (ratio of two coins) | "TOTAL" | "TOTAL2" | "BTC.D" | "USDT.D",
 "tf": 1, 5, 15, 30, 60, 120, 240, 720, 1440 or 10080 (minutes; 10080 = weekly),
 "type": one of the types below, "p": parameters,
 "when": "close" (at candle close, default) | "live" | "within" (any of the last "within" closes, 2-20)}
In "one" and "pair" mode use "self" only for the first leg's coin; prefer explicit "ETH/USD" charts in pair mode.

RULE TYPES and parameters (omit a parameter to use its default):
MA = ema|sma|wma|hma|vwma|rma (rma = SMMA/Wilder). SOURCE = close|open|high|low|hl2|hlc3|ohlc4 (default close).
- rsi: op above|below|crosses_above|crosses_below, value 1-99, period 2-100 (14), source
- ema_cross: fast MA vs slow MA. ma MA (ema), fast 2-499 (20), slow 3-500 (50), op above|below|crosses_above|crosses_below|within, source, gap % 0-50 (0): with above/below the lines must be at least gap % apart; with within at most gap % apart (e.g. "EMA50 within 8% of EMA200": fast 50, slow 200, op within, gap 8)
- price_ema: price vs MA. ma MA (ema), op above|below, period 2-500 (50), source, gap % 0-50 (0) = at least this far above/below
- adx: ADX / DMI. op adx_above|adx_below|di_bull (+DI above -DI)|di_bear (-DI above +DI), value level 5-80 (25), len DI length 2-100 (14), smooth ADX smoothing 2-100 (14)
- ma_slope: MA change over n candles. ma MA (ema), period 2-500 (21), n 1-100 (10), op rising|falling, value % 0-50 (1): rising = up more than value %, falling = down more than value % (value 0 = simply rising/falling), source
- macd: fast (12), slow (26), signal (9), osc_ma ema|sma, sig_ma ema|sma, source, op hist_turns_up|hist_turns_down|above_signal|below_signal
- bollinger: period 5-200 (20), mult 0.5-5 (2), basis MA (sma), source, op below_lower|above_upper|squeeze, sq_n squeeze lookback 10-200 (50)
- volume: value = at least this % of average (50-1000, 150), period (20)
- breakout / breakdown: n = last candles (5-100, 20)
- higher_lows / lower_highs: n window (30), count 2-5 (3)
- double_bottom / double_top: n window (40), tol match % (3)
- bull_flag / bear_flag: pole candles (8), gain pole % (6), flag candles (6)
- engulfing, bear_engulfing: no parameters
- hammer / shooting_star: drop = falling/rising candles before (5)

Only use coins from the given list. Shorts are allowed. Never invent rule types or fields. If the description is vague, choose sensible, conservative values and say so in "explain"."#;

/// Numeric parameter ranges and option lists per rule type, mirroring the
/// form's catalogue, so an AI's out-of-range number cannot reach the engine.
fn spec(kind: &str) -> Vec<(&'static str, Result<(f64, f64, f64), (&'static [&'static str], &'static str)>)> {
    const OP4: &[&str] = &["above", "below", "crosses_above", "crosses_below"];
    const OP2: &[&str] = &["above", "below"];
    const OP5: &[&str] = &["above", "below", "crosses_above", "crosses_below", "within"];
    const ADX: &[&str] = &["adx_above", "adx_below", "di_bull", "di_bear"];
    const SLOPE: &[&str] = &["rising", "falling"];
    const MA: &[&str] = &["ema", "sma", "wma", "hma", "vwma", "rma"];
    const MA2: &[&str] = &["ema", "sma"];
    const SRC: &[&str] = &["close", "open", "high", "low", "hl2", "hlc3", "ohlc4"];
    const MACD: &[&str] = &["hist_turns_up", "hist_turns_down", "above_signal", "below_signal"];
    const BB: &[&str] = &["below_lower", "above_upper", "squeeze"];
    match kind {
        "rsi" => vec![("op", Err((OP4, "above"))), ("value", Ok((1.0, 99.0, 50.0))), ("period", Ok((2.0, 100.0, 14.0))), ("source", Err((SRC, "close")))],
        "ema_cross" => vec![("ma", Err((MA, "ema"))), ("fast", Ok((2.0, 499.0, 20.0))), ("slow", Ok((3.0, 500.0, 50.0))), ("op", Err((OP5, "above"))), ("source", Err((SRC, "close"))), ("gap", Ok((0.0, 50.0, 0.0)))],
        "price_ema" => vec![("ma", Err((MA, "ema"))), ("op", Err((OP2, "above"))), ("period", Ok((2.0, 500.0, 50.0))), ("source", Err((SRC, "close"))), ("gap", Ok((0.0, 50.0, 0.0)))],
        "adx" => vec![("op", Err((ADX, "adx_above"))), ("value", Ok((5.0, 80.0, 25.0))), ("len", Ok((2.0, 100.0, 14.0))), ("smooth", Ok((2.0, 100.0, 14.0)))],
        "ma_slope" => vec![("ma", Err((MA, "ema"))), ("period", Ok((2.0, 500.0, 21.0))), ("n", Ok((1.0, 100.0, 10.0))), ("op", Err((SLOPE, "rising"))), ("value", Ok((0.0, 50.0, 1.0))), ("source", Err((SRC, "close")))],
        "macd" => vec![("fast", Ok((2.0, 50.0, 12.0))), ("slow", Ok((3.0, 100.0, 26.0))), ("signal", Ok((2.0, 50.0, 9.0))), ("osc_ma", Err((MA2, "ema"))), ("sig_ma", Err((MA2, "ema"))), ("source", Err((SRC, "close"))), ("op", Err((MACD, "hist_turns_up")))],
        "bollinger" => vec![("period", Ok((5.0, 200.0, 20.0))), ("mult", Ok((0.5, 5.0, 2.0))), ("basis", Err((MA, "sma"))), ("source", Err((SRC, "close"))), ("sq_n", Ok((10.0, 200.0, 50.0))), ("op", Err((BB, "below_lower")))],
        "volume" => vec![("value", Ok((50.0, 1000.0, 150.0))), ("period", Ok((3.0, 100.0, 20.0)))],
        "breakout" | "breakdown" => vec![("n", Ok((5.0, 100.0, 20.0)))],
        "higher_lows" | "lower_highs" => vec![("n", Ok((10.0, 100.0, 30.0))), ("count", Ok((2.0, 5.0, 3.0)))],
        "double_bottom" | "double_top" => vec![("n", Ok((15.0, 120.0, 40.0))), ("tol", Ok((0.5, 10.0, 3.0)))],
        "bull_flag" | "bear_flag" => vec![("pole", Ok((3.0, 30.0, 8.0))), ("gain", Ok((1.0, 100.0, 6.0))), ("flag", Ok((3.0, 20.0, 6.0)))],
        "hammer" | "shooting_star" => vec![("drop", Ok((2.0, 20.0, 5.0)))],
        _ => vec![],
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches('%').parse().ok()))
}

fn nearest(x: f64, set: &[u32]) -> u32 {
    *set.iter().min_by(|a, b| ((**a as f64) - x).abs().total_cmp(&((**b as f64) - x).abs())).unwrap()
}

/// Clean one rule in place: known type, offered timeframe, full parameter set
/// within range, a fresh id.
fn fix_rule(r: &mut Value, id: &mut i64) {
    let Some(o) = r.as_object_mut() else { return };
    *id += 1;
    o.insert("id".into(), json!(*id));
    let kind = o.get("type").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    o.insert("type".into(), json!(kind));
    let tf = o.get("tf").and_then(num).unwrap_or(60.0);
    o.insert("tf".into(), json!(nearest(tf, &TIMEFRAMES)));
    if o.get("src").and_then(|v| v.as_str()).map(|s| s.trim().is_empty()).unwrap_or(true) {
        o.insert("src".into(), json!("self"));
    }
    let when = o.get("when").and_then(|v| v.as_str()).unwrap_or("close").to_string();
    let when = if ["close", "live", "within"].contains(&when.as_str()) { when } else { "close".into() };
    o.insert("when".into(), json!(when));
    let within = o.get("within").and_then(num).unwrap_or(3.0).round().clamp(2.0, 20.0);
    o.insert("within".into(), json!(within as u32));
    let given = o.get("p").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let mut p = Map::new();
    for (k, s) in spec(&kind) {
        match s {
            Ok((lo, hi, d)) => {
                let v = given.get(k).and_then(num).unwrap_or(d).clamp(lo, hi);
                p.insert(k.into(), json!(v));
            }
            Err((opts, d)) => {
                let v = given.get(k).and_then(|v| v.as_str()).map(|s| s.to_lowercase()).filter(|s| opts.contains(&s.as_str())).unwrap_or_else(|| d.to_string());
                p.insert(k.into(), json!(v));
            }
        }
    }
    o.insert("p".into(), Value::Object(p));
}

/// Make the AI's JSON fit the policy shape before it is read: ids, ranges,
/// coin names in upper case, AI-trader fields kept consistent.
fn tidy(v: &mut Value) {
    let mut id = (super::api::now_ms() % 1_000_000) * 100;
    let Some(p) = v.as_object_mut() else { return };
    let lev = p.get("leverage").and_then(num).unwrap_or(1.0).round().clamp(1.0, 3.0);
    p.insert("leverage".into(), json!(lev));
    let size = p.get("size_usd").and_then(num).unwrap_or(100.0).clamp(10.0, 100_000.0);
    p.insert("size_usd".into(), json!(size));
    let every = p.get("check_every_min").and_then(num).unwrap_or(5.0);
    p.insert("check_every_min".into(), json!(nearest(every, &policy::CHECK_CHOICES)));
    let name: String = p.get("name").and_then(|v| v.as_str()).unwrap_or("AI-built agent").chars().take(60).collect();
    p.insert("name".into(), json!(name));
    p.remove("ai");
    let Some(setups) = p.get_mut("setups").and_then(|v| v.as_array_mut()) else { return };
    for s in setups.iter_mut() {
        let Some(o) = s.as_object_mut() else { continue };
        if let Some(legs) = o.get_mut("legs").and_then(|v| v.as_array_mut()) {
            for l in legs.iter_mut() {
                if let Some(c) = l.get("coin").and_then(|v| v.as_str()).map(|c| c.trim().to_uppercase()) {
                    l["coin"] = json!(c);
                }
                if l.get("weight_pct").and_then(num).is_none() {
                    l["weight_pct"] = json!(100.0);
                }
                if let Some(sd) = l.get("side").and_then(|v| v.as_str()).map(|s| s.to_lowercase()) {
                    l["side"] = json!(sd);
                }
            }
        }
        if let Some(ms) = o.get_mut("markets").and_then(|v| v.as_array_mut()) {
            for m in ms.iter_mut() {
                if let Some(c) = m.as_str().map(|c| c.trim().to_uppercase()) {
                    *m = json!(c);
                }
            }
        }
        for k in ["rules", "filters"] {
            if !o.get(k).map(|v| v.is_array()).unwrap_or(false) {
                o.insert(k.into(), json!([]));
            }
            for r in o.get_mut(k).and_then(|v| v.as_array_mut()).unwrap() {
                fix_rule(r, &mut id);
            }
        }
        let ai = o.get("ai_pick").map(|v| v.is_object()).unwrap_or(false);
        if !ai {
            o.remove("ai_pick");
        }
        let ex = o.entry("exit").or_insert_with(|| json!({}));
        if let Some(x) = ex.as_object_mut() {
            x.insert("stop_kind".into(), json!("pct"));
            // The AI writes stop and target as percent of the trade, the way
            // the form shows them; the policy stores the price move.
            let liq = policy::liq_move_pct(lev) * 0.6 * 0.95;
            let stop = (x.get("stop").and_then(num).unwrap_or(3.0) / lev).clamp(0.2, liq.min(20.0));
            x.insert("stop".into(), json!((stop * 10000.0).round() / 10000.0));
            let target = (x.get("target").and_then(num).unwrap_or(0.0) / lev).clamp(0.0, 500.0);
            x.insert("target".into(), json!((target * 10000.0).round() / 10000.0));
            for (k, hi) in [("trail", 50.0), ("max_h", 24.0 * 90.0)] {
                let v = x.get(k).and_then(num).unwrap_or(0.0).clamp(0.0, hi);
                x.insert(k.into(), json!(v));
            }
            if ai {
                x.insert("trail".into(), json!(0.0));
                x.insert("max_h".into(), json!(0.0));
                x.insert("rules".into(), json!([]));
            }
            if !x.get("rules").map(|v| v.is_array()).unwrap_or(false) {
                x.insert("rules".into(), json!([]));
            }
            for r in x.get_mut("rules").and_then(|v| v.as_array_mut()).unwrap() {
                fix_rule(r, &mut id);
            }
        }
        if ai {
            o.insert("mode".into(), json!("screen"));
            o.insert("rules".into(), json!([]));
            o.insert("filters".into(), json!([]));
            if let Some(a) = o.get_mut("ai_pick").and_then(|v| v.as_object_mut()) {
                a.insert("source".into(), json!("auto"));
                let ml = a.get("max_loss_usd").and_then(num).filter(|x| *x > 0.0).unwrap_or(size * 0.15);
                a.insert("max_loss_usd".into(), json!((ml * 100.0).round() / 100.0));
                let tf = a.get("main_tf").and_then(num).unwrap_or(15.0);
                a.insert("main_tf".into(), json!(nearest(tf, &[5, 15, 60, 240])));
                let mc = a.get("max_coins").and_then(num).unwrap_or(12.0).round().clamp(1.0, 20.0);
                a.insert("max_coins".into(), json!(mc as u32));
                let tm = a.get("target_max").and_then(num).unwrap_or(0.0).clamp(0.0, 500.0);
                a.insert("target_max".into(), json!(tm));
                let hn = a.get("history_n").and_then(num).unwrap_or(10.0);
                a.insert("history_n".into(), json!(nearest(hn, &[0, 5, 10, 20])));
                let re = a.get("review_every_min").and_then(num).unwrap_or(15.0);
                a.insert("review_every_min".into(), json!(nearest(re, &[5, 15, 30, 60])));
                for k in ["coin_tfs", "rows", "market", "market_charts", "market_full", "stop_min", "stop_max", "timeout_secs"] {
                    a.remove(k); // the app's defaults
                }
            }
        }
    }
    if p.get("setups").and_then(|v| v.as_array()).map(|a| a.iter().any(|s| s.get("ai_pick").is_some())).unwrap_or(false) {
        let every = p.get("check_every_min").and_then(num).unwrap_or(15.0).max(5.0);
        p.insert("check_every_min".into(), json!(nearest(every, &[5, 15, 60])));
    }
}

/// Draft an agent from the person's words.
pub async fn draft(app_data: &Path, api: &Client, text: &str) -> Result<DraftOut, String> {
    let text = text.trim();
    if text.chars().count() < 10 {
        return Err("Describe the strategy in a sentence or two.".into());
    }
    if text.chars().count() > 3000 {
        return Err("Keep the description under 3,000 characters.".into());
    }
    let markets = api.markets().await?;
    let coins: Vec<String> = markets.iter().map(|m| m.coin.clone()).collect();
    let mut liquid: Vec<_> = markets.iter().filter(|m| m.tradable).collect();
    liquid.sort_by(|a, b| b.volume_24h.total_cmp(&a.volume_24h));
    let tradable: Vec<String> = liquid.iter().map(|m| m.coin.clone()).collect();
    let list = tradable.iter().take(80).cloned().collect::<Vec<_>>().join(", ");
    let _ = KINDS; // the rule types listed in SYSTEM are policy::KINDS

    let base = format!("Coins you may use (liquid enough to trade, most traded first): {list}\n\nThe trader's description:\n\"\"\"\n{text}\n\"\"\"");
    let mut prompt = base.clone();
    let mut last: Option<DraftOut> = None;
    for round in 0..2 {
        let (raw, by) = super::ai::ask(app_data, "auto", SYSTEM, &prompt).await?;
        let Some(mut v) = super::ai::json_in(&raw) else {
            if round == 0 {
                prompt = format!("{base}\n\nYour last reply was not a JSON object. Reply with the JSON object only.");
                continue;
            }
            return Err("The AI did not return a usable draft. Try describing it again, a little more plainly.".into());
        };
        let explain = v.get("explain").and_then(|x| x.as_str()).unwrap_or("").chars().take(800).collect::<String>();
        let mut pv = v.get_mut("policy").map(|x| x.take()).unwrap_or(Value::Null);
        tidy(&mut pv);
        let out = match serde_json::from_value::<Policy>(pv.clone()) {
            Ok(p) => {
                let errors = policy::validate(&p, &coins, &tradable);
                DraftOut { policy: Some(p), explain, errors, by }
            }
            Err(e) => DraftOut { policy: None, explain, errors: vec![format!("The draft did not fit the form: {e}")], by },
        };
        if out.errors.is_empty() || round == 1 {
            return Ok(out);
        }
        prompt = format!(
            "{base}\n\nYour last draft:\n{}\n\nIt has these problems; fix them and reply with the whole corrected JSON object:\n- {}",
            serde_json::to_string(&pv).unwrap_or_default(),
            out.errors.join("\n- ")
        );
        last = Some(out);
    }
    last.ok_or_else(|| "The AI did not return a usable draft.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wild_ai_draft_is_brought_into_range() {
        let mut v = json!({
            "name": "Dip buyer", "size_usd": "250", "leverage": 10, "check_every_min": 7,
            "setups": [{"mode": "one", "legs": [{"side": "Long", "coin": "eth"}],
                "rules": [{"src": "self", "tf": 50, "type": "RSI", "p": {"op": "sideways", "value": 150, "junk": 1}}],
                "exit": {"stop": 60, "target": "8%"}}]
        });
        tidy(&mut v);
        let p: Policy = serde_json::from_value(v).unwrap();
        assert_eq!(p.leverage, 3.0);
        assert_eq!(p.size_usd, 250.0);
        assert_eq!(p.check_every_min, 5);
        let s = &p.setups[0];
        assert_eq!(s.legs[0].coin, "ETH");
        let r = &s.rules[0];
        assert_eq!(r.kind, "rsi");
        assert_eq!(r.tf, 60);
        assert_eq!(r.s("op", ""), "above");
        assert_eq!(r.num("value", 0.0), 99.0);
        assert!(r.p.get("junk").is_none());
        assert!(s.exit.stop < policy::liq_move_pct(3.0) * 0.6);
        assert!((s.exit.target * 3.0 - 8.0).abs() < 0.01); // 8 % of the trade at 3x
        let coins = vec!["ETH".to_string()];
        assert!(policy::validate(&p, &coins, &coins).is_empty(), "{:?}", policy::validate(&p, &coins, &coins));
    }

    #[test]
    fn stop_and_target_are_read_as_percent_of_the_trade() {
        let mut v = json!({"name": "p", "size_usd": 100, "leverage": 2,
            "setups": [{"mode": "one", "legs": [{"side": "long", "coin": "ETH"}], "rules": [{"type": "rsi", "tf": 60}],
                "exit": {"stop": 4, "target": 8}}]});
        tidy(&mut v);
        let p: Policy = serde_json::from_value(v).unwrap();
        assert_eq!(p.setups[0].exit.stop, 2.0); // shown as 4 % of the trade at 2x
        assert_eq!(p.setups[0].exit.target, 4.0);
    }

    #[test]
    fn an_ai_trader_draft_drops_rules_and_extra_exits() {
        let mut v = json!({
            "name": "AI swing", "size_usd": 100, "leverage": 1, "check_every_min": 1,
            "setups": [{"mode": "one", "legs": [{"side": "long", "coin": "BTC"}], "markets": ["BTC", "ETH"],
                "rules": [{"type": "rsi", "tf": 60}], "exit": {"stop": 3, "trail": 2, "max_h": 5},
                "ai_pick": {"brief": "Trade strong trends with the market, long only."}}]
        });
        tidy(&mut v);
        let p: Policy = serde_json::from_value(v).unwrap();
        let s = &p.setups[0];
        assert!(s.rules.is_empty() && s.exit.trail == 0.0 && s.exit.max_h == 0.0);
        assert_eq!(p.check_every_min, 5);
        let ap = s.ai_pick.as_ref().unwrap();
        assert_eq!(ap.max_loss_usd, 15.0);
        let coins = vec!["BTC".to_string(), "ETH".to_string()];
        assert!(policy::validate(&p, &coins, &coins).is_empty(), "{:?}", policy::validate(&p, &coins, &coins));
    }
}
