//! Tests for the Hyperliquid engine that need no network.

use super::api::{Candle, Market};
use super::eval::{ema_s, judge, rsi_s, sma_s};
use super::paper;
use super::policy::{self, Exit, Leg, Mode, Policy, Rule, Setup, Side, When};
use serde_json::json;

fn rule(kind: &str, p: serde_json::Value) -> Rule {
    Rule { id: 1, src: "self".into(), tf: 60, kind: kind.into(), p: p.as_object().cloned().unwrap_or_default(), when: When::Close, within: 3 }
}

fn candles(closes: &[f64]) -> Vec<Candle> {
    closes
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let o = if i == 0 { c } else { closes[i - 1] };
            Candle { t: i as i64 * 3_600_000, o, h: o.max(c) * 1.001, l: o.min(c) * 0.999, c, v: 100.0 }
        })
        .collect()
}

fn market(coin: &str, px: f64) -> Market {
    Market {
        coin: coin.into(), mark: px, mid: px, oracle: px, prev_day: px, change_24h_pct: 0.0, volume_24h: 1e9,
        open_interest_usd: 1e8, funding_hourly: 0.0, max_leverage: 20, tradable: true, max_trade_usd: 1e6,
    }
}

#[test]
fn moving_averages_match_hand_values() {
    let v = [1.0, 2.0, 3.0, 4.0, 5.0];
    let s = sma_s(&v, 3);
    assert!(s[1].is_nan());
    assert_eq!(s[2], 2.0);
    assert_eq!(s[4], 4.0);
    let e = ema_s(&v, 3);
    assert_eq!(e[2], 2.0); // seeded with the SMA
    assert!((e[3] - 3.0).abs() < 1e-12); // 4*0.5 + 2*0.5
    assert!((e[4] - 4.0).abs() < 1e-12);
}

#[test]
fn rsi_extremes() {
    let up: Vec<f64> = (1..=40).map(|x| x as f64).collect();
    assert_eq!(*rsi_s(&up, 14).last().unwrap(), 100.0);
    let down: Vec<f64> = (1..=40).rev().map(|x| x as f64).collect();
    assert!(*rsi_s(&down, 14).last().unwrap() < 1.0);
}

#[test]
fn rules_on_a_rising_market() {
    let c = candles(&(0..300).map(|i| 100.0 + i as f64).collect::<Vec<_>>());
    assert!(judge(&rule("price_ema", json!({"op": "above", "period": 50, "ma": "ema"})), &c).pass);
    assert!(!judge(&rule("price_ema", json!({"op": "below", "period": 50, "ma": "ema"})), &c).pass);
    assert!(judge(&rule("ema_cross", json!({"op": "above", "fast": 20, "slow": 50, "ma": "ema"})), &c).pass);
    assert!(judge(&rule("rsi", json!({"op": "above", "value": 70, "period": 14})), &c).pass);
    assert!(judge(&rule("breakout", json!({"n": 20})), &c).pass);
    assert!(!judge(&rule("breakdown", json!({"n": 20})), &c).pass);
}

#[test]
fn bearish_patterns_mirror_bullish_ones() {
    let c = candles(&(0..300).map(|i| 500.0 - i as f64).collect::<Vec<_>>());
    assert!(judge(&rule("breakdown", json!({"n": 20})), &c).pass);
    assert!(!judge(&rule("breakout", json!({"n": 20})), &c).pass);
    assert!(judge(&rule("ema_cross", json!({"op": "below", "fast": 20, "slow": 50, "ma": "sma"})), &c).pass);
}

#[test]
fn a_cross_is_true_only_on_its_candle() {
    // Flat, then a jump: EMA 2 crosses above EMA 5 on the jump candle only.
    let mut v = vec![100.0; 100];
    v.extend([110.0, 111.0, 112.0]);
    let c = candles(&v);
    let r = rule("ema_cross", json!({"op": "crosses_above", "fast": 2, "slow": 5, "ma": "ema"}));
    assert!(judge(&r, &c[..101]).pass);
    assert!(!judge(&r, &c).pass);
}

#[test]
fn too_little_history_is_never_true() {
    let c = candles(&[1.0, 2.0, 3.0]);
    let x = judge(&rule("price_ema", json!({"op": "above", "period": 50})), &c);
    assert!(!x.pass);
    assert!(x.val.contains("not enough history"));
}

fn policy_one(stop: f64, lev: f64) -> Policy {
    Policy {
        ai: None,
        name: "t".into(),
        size_usd: 100.0,
        leverage: lev,
        check_every_min: 1,
        setups: vec![Setup {
            ai_pick: None,
            mode: Mode::One,
            legs: vec![Leg { side: Side::Long, coin: "ETH".into(), weight_pct: 100.0 }],
            markets: vec![],
            max_open: 1,
            rules: vec![rule("rsi", json!({"op": "above", "value": 50}))],
            filters: vec![],
            require: "all".into(),
            at_least: 2,
            exit: Exit { stop_kind: "pct".into(), stop, atr_k: 2.0, atr_tf: 60, atr_len: 14, atr_ma: "sma".into(), target: 10.0, trail: 0.0, max_h: 0.0, rules: vec![] },
        }],
    }
}

#[test]
fn validation_requires_a_safe_stop() {
    let coins = vec!["ETH".to_string()];
    assert!(policy::validate(&policy_one(5.0, 1.0), &coins, &coins).is_empty());
    assert!(!policy::validate(&policy_one(0.0, 1.0), &coins, &coins).is_empty());
    // 3x: liquidation about 32 %, so a 25 % stop is too close.
    assert!(!policy::validate(&policy_one(25.0, 3.0), &coins, &coins).is_empty());
    let mut thin = policy_one(5.0, 1.0);
    thin.setups[0].legs[0].coin = "XYZ".into();
    assert!(!policy::validate(&thin, &coins, &coins).is_empty());
}

#[test]
fn paper_round_trip_charges_fees_both_ways() {
    let dir = std::env::temp_dir().join(format!("hl-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = paper::open_db(&dir).unwrap();
    let pol = policy_one(5.0, 2.0);
    db.execute(
        "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES('t',?1,1,0,0,10000)",
        [serde_json::to_string(&pol).unwrap()],
    )
    .unwrap();
    let a = paper::agents(&db).pop().unwrap();
    let orders = vec![super::eval::Order { coin: "ETH".into(), side: Side::Long, weight_pct: 100.0 }];
    paper::open_group(&db, &a, 0, &orders, 5.0, 10.0, &[market("ETH", 2000.0)], "test").unwrap();
    let p = paper::positions(&db, Some(a.id)).pop().unwrap();
    assert!((p.qty * p.entry_px - 200.0).abs() < 1e-6); // $100 margin Ã— 2x
    assert!(p.entry_px > 2000.0); // bought a little above mid
    // Price up 10 %: close.
    let net = paper::close_group(&db, &p.grp, &[market("ETH", 2200.0)], "test").unwrap();
    let gross = (2200.0 * (1.0 - paper::SLIPPAGE) - p.entry_px) * p.qty;
    let fees = 200.0 * paper::TAKER_FEE + p.qty * 2200.0 * (1.0 - paper::SLIPPAGE) * paper::TAKER_FEE;
    assert!((net - (gross - fees)).abs() < 1e-6, "net {net} vs {}", gross - fees);
    let a2 = paper::agent(&db, a.id).unwrap();
    assert!((a2.realised_pnl - net).abs() < 1e-6);
    assert!(paper::positions(&db, Some(a.id)).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shorts_profit_when_price_falls() {
    let dir = std::env::temp_dir().join(format!("hl-test-s-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = paper::open_db(&dir).unwrap();
    let mut pol = policy_one(5.0, 1.0);
    pol.setups[0].legs[0].side = Side::Short;
    db.execute("INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES('s',?1,1,0,0,10000)", [serde_json::to_string(&pol).unwrap()]).unwrap();
    let a = paper::agents(&db).pop().unwrap();
    let orders = vec![super::eval::Order { coin: "ETH".into(), side: Side::Short, weight_pct: 100.0 }];
    paper::open_group(&db, &a, 0, &orders, 5.0, 10.0, &[market("ETH", 2000.0)], "t").unwrap();
    let p = paper::positions(&db, Some(a.id)).pop().unwrap();
    assert!(p.pnl_at(1900.0) > 0.0);
    assert!(p.pnl_at(2100.0) < 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Real data, real rules. Run with:
/// cargo test --lib hl::tests::live -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn live_hyperliquid_smoke() {
    let api = super::api::Client::new();
    let markets = api.markets().await.expect("markets");
    println!("{} markets; tradable: {:?}", markets.len(), markets.iter().filter(|m| m.tradable).map(|m| m.coin.as_str()).collect::<Vec<_>>());
    let mut s = policy_one(5.0, 1.0).setups.remove(0);
    let r = |src: &str, tf: u32, kind: &str, p: serde_json::Value, when: When| { let mut x = rule(kind, p); x.src = src.into(); x.tf = tf; x.when = when; x.id = s.rules.len() as i64 + 1; x };
    let rules = vec![
        r("self", 240, "ema_cross", json!({"op": "above", "fast": 20, "slow": 50}), When::Close),
        r("self", 60, "rsi", json!({"op": "above", "value": 50, "period": 14}), When::Live),
        r("self", 60, "macd", json!({"op": "above_signal", "fast": 12, "slow": 26, "signal": 9}), When::Close),
        r("self", 15, "bollinger", json!({"op": "below_lower", "period": 20, "mult": 2}), When::Close),
        r("ETH/BTC", 240, "price_ema", json!({"op": "above", "period": 50}), When::Close),
        r("TOTAL", 240, "price_ema", json!({"op": "above", "period": 50}), When::Close),
        r("BTC.D", 1440, "ema_cross", json!({"op": "crosses_above", "fast": 20, "slow": 50}), When::Within),
        r("self", 1440, "price_ema", json!({"op": "above", "period": 200, "ma": "sma"}), When::Close),
    ];
    s.rules = rules;
    let t = std::time::Instant::now();
    let out = super::eval::evaluate_setup(&api, &s, 500.0, &markets, false).await;
    for x in &out.per[0].results {
        println!("  rule {} on {}: {} ({})", x.id, x.chart, x.pass, x.val);
        assert!(!x.val.starts_with("no data"), "rule {} had no data: {}", x.id, x.val);
    }
    println!("one-coin setup evaluated in {:?}", t.elapsed());
    let mut sc = s.clone();
    sc.mode = Mode::Screen;
    sc.markets = markets.iter().filter(|m| m.tradable).map(|m| m.coin.clone()).collect();
    sc.rules = vec![rule("ema_cross", json!({"op": "above", "fast": 20, "slow": 50})), rule("rsi", json!({"op": "above", "value": 50}))];
    let t = std::time::Instant::now();
    let out = super::eval::evaluate_setup(&api, &sc, 500.0, &markets, false).await;
    for p in &out.per {
        println!("  {:>6}: passed {}/{} strength {:+.1}% thin {}", p.coin, p.passed, p.total, p.strength, p.thin);
    }
    println!("screener over {} coins in {:?}; orders {:?}", sc.markets.len(), t.elapsed(), out.orders.iter().map(|o| &o.coin).collect::<Vec<_>>());
    // A second pass must come from the cache (no new candle closed).
    let t = std::time::Instant::now();
    let _ = super::eval::evaluate_setup(&api, &sc, 500.0, &markets, false).await;
    println!("second screener pass (cached) in {:?}", t.elapsed());
}

#[test]
fn limits_block_big_trades_and_losses() {
    let dir = std::env::temp_dir().join(format!("hl-test-l-{}", std::process::id()));
    // Start empty: a folder left by an earlier run with the same process id
    // would carry its limits and trades.
    let _ = std::fs::remove_dir_all(&dir);
    let db = paper::open_db(&dir).unwrap();
    assert!(paper::limit_block(&db, 500.0).is_none());
    assert!(paper::limit_block(&db, 1500.0).unwrap().contains("per-trade"));
    let l = paper::Limits { per_trade_usd: 100.0, daily_open_usd: 150.0, weekly_open_usd: 1000.0, daily_loss_usd: 20.0, weekly_loss_usd: 50.0 };
    paper::set_limits(&db, &l).unwrap();
    let pol = policy_one(5.0, 1.0);
    db.execute("INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES('t',?1,1,0,0,10000)", [serde_json::to_string(&pol).unwrap()]).unwrap();
    let a = paper::agents(&db).pop().unwrap();
    let orders = vec![super::eval::Order { coin: "ETH".into(), side: Side::Long, weight_pct: 100.0 }];
    paper::open_group(&db, &a, 0, &orders, 5.0, 10.0, &[market("ETH", 2000.0)], "t").unwrap();
    // $100 opened today; another $100 would pass the $150 daily limit.
    assert!(paper::limit_block(&db, 100.0).unwrap().contains("daily limit"));
    let p = paper::positions(&db, Some(a.id)).pop().unwrap();
    paper::close_group(&db, &p.grp, &[market("ETH", 1500.0)], "t").unwrap(); // a big loss
    assert!(paper::limit_block(&db, 10.0).unwrap().contains("daily loss limit"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Evaluate a saved agent from the real database, printing every coin.
/// HL_DB=<path to hyperliquid.db> HL_AGENT=<id> cargo test --lib hl::tests::dump_agent -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn dump_agent() {
    let path = std::env::var("HL_DB").expect("HL_DB");
    let id: i64 = std::env::var("HL_AGENT").expect("HL_AGENT").parse().unwrap();
    let conn = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let pj: String = conn.query_row("SELECT policy_json FROM hl_agents WHERE id=?1", [id], |r| r.get(0)).unwrap();
    let pol: Policy = serde_json::from_str(&pj).unwrap();
    let api = super::api::Client::new();
    let markets = api.markets().await.unwrap();
    let s = &pol.setups[0];
    println!("need {} of {} rules; markets {}", s.need(), s.rules.len(), s.markets.len());
    let out = super::eval::evaluate_setup(&api, s, pol.size_usd * pol.leverage, &markets, false).await;
    for p in out.per.iter().take(12) {
        println!("{:>8} hit={} passed={}/{} thin={} :: {}", p.coin, p.hit, p.passed, p.total, p.thin,
            p.results.iter().map(|r| format!("[{}] {}", r.pass, r.val)).collect::<Vec<_>>().join(" | "));
    }
    println!("hits: {} ; orders: {:?}", out.per.iter().filter(|p| p.hit).count(), out.orders.iter().map(|o| &o.coin).collect::<Vec<_>>());
}

/// Sends a harmless action signed by a fresh, unapproved key to testnet:
/// Hyperliquid refuses it, and its error names the address it recovered
/// from the signature. That must be our key's address.
/// cargo test --lib hl::tests::testnet_recovers_our_signer -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn testnet_recovers_our_signer() {
    use alloy::signers::local::PrivateKeySigner;
    let key = PrivateKeySigner::random();
    let n = super::api::now_ms() as u64;
    let action = super::sign::LeverageAction { kind: "updateLeverage".into(), asset: 0, is_cross: false, leverage: 1 };
    let sig = super::sign::sign_l1(&key, &action, n, false).unwrap();
    let body = json!({"action": action, "nonce": n, "signature": sig, "vaultAddress": null, "expiresAfter": null});
    let r = reqwest::Client::new().post("https://api.hyperliquid-testnet.xyz/exchange").json(&body).send().await.unwrap().text().await.unwrap();
    let ours = format!("{}", key.address()).to_lowercase();
    println!("our address {ours}\nhyperliquid said: {r}");
    assert!(r.to_lowercase().contains(&ours[2..]), "Hyperliquid recovered a different signer");
}

/// A throwaway "wallet" signs the approval exactly like MetaMask would
/// (eth_signTypedData_v4 over the same digest) and it goes through the real
/// bridge code to testnet. Hyperliquid must name that wallet in its answer.
/// cargo test --lib hl::tests::testnet_accepts_wallet_approval_format -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn testnet_accepts_wallet_approval_format() {
    use alloy::signers::{local::PrivateKeySigner, SignerSync};
    let wallet = PrivateKeySigner::random();
    let agent = format!("{}", PrivateKeySigner::random().address()).to_lowercase();
    let nonce = super::api::now_ms() as u64;
    let digest = super::sign::approve_agent_digest(42161, "Testnet", &agent, super::bridge::AGENT_NAME, nonce).unwrap();
    let raw = wallet.sign_hash_sync(&digest).unwrap();
    let d = super::bridge::Done { token: String::new(), address: format!("{}", wallet.address()), chain_hex: "0xa4b1".into(), signature: format!("0x{}", alloy::hex::encode(raw.as_bytes())) };
    let r = super::bridge::finish(super::live::Net::Testnet, &d, &agent, nonce).await;
    let w = format!("{}", wallet.address()).to_lowercase();
    println!("wallet {w}\nresult {r:?}");
    let text = format!("{r:?}").to_lowercase();
    assert!(r.is_ok() || text.contains(&w[2..]) || text.contains("deposit"), "unexpected answer");
}

#[test]
fn a_pair_leg_closes_on_its_own() {
    let dir = std::env::temp_dir().join(format!("hl-test-leg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = paper::open_db(&dir).unwrap();
    let pol = policy_one(5.0, 1.0);
    db.execute(
        "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES('t',?1,1,0,0,10000)",
        [serde_json::to_string(&pol).unwrap()],
    )
    .unwrap();
    let a = paper::agents(&db).pop().unwrap();
    let orders = vec![
        super::eval::Order { coin: "BTC".into(), side: Side::Long, weight_pct: 50.0 },
        super::eval::Order { coin: "ETH".into(), side: Side::Short, weight_pct: 50.0 },
    ];
    let mk = [market("BTC", 60000.0), market("ETH", 2000.0)];
    paper::open_group(&db, &a, 0, &orders, 2.0, 6.0, &mk, "test").unwrap();
    let ps = paper::positions(&db, Some(a.id));
    assert_eq!(ps.len(), 2);
    let eth = ps.iter().find(|p| p.coin == "ETH").unwrap();
    paper::close_leg(&db, eth.id, &mk, "take-profit hit").unwrap();
    let left = paper::positions(&db, Some(a.id));
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].coin, "BTC");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Live: draft agents from words with the real AI settings (HL_DATA = the
/// app data folder) and print what came back. Saves nothing.
#[tokio::test]
#[ignore]
async fn live_ai_draft() {
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let api = super::api::Client::new();
    let asks = [
        "Buy ETH when RSI on the 1h drops below 30 while the 4h trend is up. Stop 3%, take profit 6%, $200 a trade.",
        "Long SOL and short ETH 50/50 when SOL/ETH ratio is trending up on 4h. 2x leverage, stop 4%, target 8%.",
    ];
    for a in asks {
        let t = std::time::Instant::now();
        match super::draft::draft(&dir, &api, a).await {
            Ok(o) => println!("\n=== {a}\n[{} s, by {}] explain: {}\nerrors: {:?}\npolicy: {}", t.elapsed().as_secs(), o.by, o.explain, o.errors, serde_json::to_string(&o.policy).unwrap()),
            Err(e) => println!("\n=== {a}\nERROR after {} s: {e}", t.elapsed().as_secs()),
        }
    }
}

/// Live: draft agents from words with the real AI and save the valid ones
/// PAUSED into the app's own database (HL_DATA). Nothing is started.
#[tokio::test]
#[ignore]
async fn live_ai_build_agents() {
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let api = super::api::Client::new();
    let asks = [
        "BTC trend pullback: go long BTC when on the 4h chart EMA 20 is above EMA 50 and the 1h RSI crosses back above 40. Stop 3%, take profit 6%, $100 a trade, 1x.",
        "ETH breakdown short: short ETH when the 1h candle closes below the lowest low of the last 20 candles, the 4h price is below its 50 EMA, and 1h volume is at least 150% of average. Stop 3%, target 6%, $100, 1x.",
        "Momentum screener: check the 15 most traded coins; go long any coin whose 4h EMA 20 is above EMA 50 and whose 1h MACD histogram turns positive, but only while BTC on the 4h is above its 50 EMA. At most 2 trades open. Stop 4%, target 8%, close after 48 hours. $100 a trade, 1x.",
        "SOL mean reversion: long SOL when the 1h candle closes below the lower Bollinger band (20, 2) while the 4h RSI is above 40. Stop 2.5%, target 4%, $100, 1x.",
        "Long BTC and short ETH 50/50 when ETH/BTC on the 4h has EMA 20 below EMA 50. Stop 3%, target 6%, $100, 1x, check every hour.",
    ];
    for a in asks {
        let t = std::time::Instant::now();
        let o = match super::draft::draft(&dir, &api, a).await {
            Ok(o) => o,
            Err(e) => { println!("\n=== {a}\nERROR: {e}"); continue; }
        };
        println!("\n=== {a}\n[{} s, by {}] {}\nerrors: {:?}", t.elapsed().as_secs(), o.by, o.explain, o.errors);
        let (Some(p), true) = (o.policy, o.errors.is_empty()) else { println!("NOT SAVED"); continue };
        let db = paper::open_db(&dir).unwrap();
        let _ = db.busy_timeout(std::time::Duration::from_secs(10));
        let now = super::api::now_ms();
        db.execute(
            "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES(?1,?2,0,?3,?3,?4)",
            rusqlite::params![p.name, serde_json::to_string(&p).unwrap(), now, paper::PAPER_START_USD],
        )
        .unwrap();
        let id = db.last_insert_rowid();
        paper::event(&db, id, "create", "Built by AI from a description (paused; check it, then start)");
        println!("SAVED paused as agent {id}: {}\npolicy: {}", p.name, serde_json::to_string(&p.setups).unwrap());
    }
}

/// Live on TESTNET with the app's own database and approved key (HL_DATA):
/// open $20 BTC long with exchange stop/target, move the stop, close; then
/// open again and close it behind the app's back so the running app's sweep
/// has to reconcile it. Leaves nothing open.
#[tokio::test]
#[ignore]
async fn testnet_live_round_trip() {
    use std::sync::{Arc, Mutex};
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let agent_id: i64 = std::env::var("HL_AGENT").expect("HL_AGENT").parse().unwrap();
    let conn = paper::open_db(&dir).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(15)).unwrap();
    let db: paper::Db = Arc::new(Mutex::new(conn));
    let mut a = paper::agent(&db.lock().unwrap(), agent_id).expect("agent");
    a.policy.size_usd = 20.0; // in memory only; the saved agent is unchanged
    a.policy.leverage = 1.0;
    a.live = 1; // testnet, in memory only
    let (user, _) = super::livebot::creds(&db.lock().unwrap()).expect("creds");
    let show = |what: &str, st: &super::live::Status| {
        println!("  [{what}] value ${:.2} free ${:.2}", st.account_value, st.withdrawable);
        for p in &st.positions { println!("    POSITION {} {} size {} entry {} mark {} pnl {:.4}", p.coin, p.side, p.size, p.entry_px, p.mark_px, p.pnl); }
        for o in &st.orders { println!("    ORDER {} {} {} trigger {:?} reduce_only {} oid {}", o.coin, o.kind, o.side, o.trigger_px, o.reduce_only, o.oid); }
    };
    let order = super::eval::Order { coin: "BTC".into(), side: Side::Long, weight_pct: 100.0 };

    println!("\n1) OPEN $20 BTC long, stop 2%, target 4%");
    let m = super::livebot::open_trade(&db, &a, 0, &order, 2.0, 4.0, "testnet round-trip test").await.expect("open");
    println!("  {m}");
    let st = super::live::status(super::live::Net::Testnet, Some(user.clone()), None).await;
    show("after open", &st);
    let r = super::livebot::rows(&db.lock().unwrap()).into_iter().find(|r| r.coin == "BTC").expect("row");
    println!("  app row: grp {} entry {} stop {} target {:?}", r.grp, r.entry_px, r.stop_px, r.target_px);
    assert!(st.positions.iter().any(|p| p.coin == "BTC"), "no BTC position on the exchange");
    assert!(st.orders.iter().any(|o| o.coin == "BTC" && o.reduce_only && o.kind.to_lowercase().contains("stop")), "no stop on the exchange");

    println!("\n2) MOVE STOP to 1% below entry (what an AI tighten does)");
    let new_px = (r.entry_px * 0.99).round();
    super::livebot::move_stop(&db, &r, new_px, "test: tighten").await.expect("move stop");
    let st = super::live::status(super::live::Net::Testnet, Some(user.clone()), None).await;
    show("after move", &st);
    let stops: Vec<f64> = st.orders.iter().filter(|o| o.coin == "BTC" && o.kind.to_lowercase().contains("stop")).filter_map(|o| o.trigger_px).collect();
    println!("  stops on exchange: {stops:?} (want only ~{new_px})");
    assert_eq!(stops.len(), 1, "exactly one stop expected");
    assert!((stops[0] - new_px).abs() / new_px < 0.001);

    println!("\n3) CLOSE by the app");
    let m = super::livebot::close_trade(&db, &r.grp, "test: closed by app").await.expect("close");
    println!("  {m}");
    let st = super::live::status(super::live::Net::Testnet, Some(user.clone()), None).await;
    show("after close", &st);
    assert!(!st.positions.iter().any(|p| p.coin == "BTC"));
    assert!(!st.orders.iter().any(|o| o.coin == "BTC"), "leftover BTC orders");
    {
        let c = db.lock().unwrap();
        let (px, pnl, reason): (f64, f64, String) = c.query_row("SELECT px,pnl,reason FROM hl_live_fills WHERE grp=?1 AND action='close'", [&r.grp], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).expect("close fill");
        println!("  recorded close: px {px} pnl {pnl:.4} reason {reason}");
    }

    println!("\n4) OPEN again, then close ON THE EXCHANGE behind the app's back");
    let m = super::livebot::open_trade(&db, &a, 0, &order, 2.0, 4.0, "testnet reconcile test").await.expect("open 2");
    println!("  {m}");
    let r2 = super::livebot::rows(&db.lock().unwrap()).into_iter().find(|r| r.coin == "BTC").expect("row 2");
    let key = super::live::key_for(&db.lock().unwrap()).unwrap();
    let logf = super::live::logger(db.clone());
    let out = super::live::close(super::live::Net::Testnet, &key, &user, "BTC", &logf).await.expect("raw close");
    println!("  closed directly on Hyperliquid: {out:?}");
    println!("  app row still open (the running app must reconcile it): grp {}", r2.grp);
}

/// Live, read only: the account on both networks (HL_DATA) and mainnet markets.
#[tokio::test]
#[ignore]
async fn read_both_networks() {
    use super::live::Net;
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let db = paper::open_db(&dir).unwrap();
    let (acct, agent) = (super::live::account(&db), super::live::agent(&db));
    for n in [Net::Testnet, Net::Mainnet] {
        let st = super::live::status(n, acct.clone(), agent.clone()).await;
        println!("{}: perps ${:.2} free ${:.2} spot ${:.2} unified {} trade_free ${:.2} approval {:?} positions {} orders {} error {:?} api {}", st.network, st.account_value, st.withdrawable, st.spot_usdc, st.unified, st.trade_free, st.approval.as_ref().map(|a| (&a.name, a.valid_until_ms)), st.positions.len(), st.orders.len(), st.error, st.api_page);
    }
    let m = super::live::markets(Net::Mainnet).await.unwrap();
    let btc = m.iter().find(|x| x.coin == "BTC").unwrap();
    println!("mainnet markets {}; BTC asset {} mid {} szDec {}", m.len(), btc.asset, btc.mid, btc.sz_decimals);
}

/// Live, MAINNET, safe: an agent switched to mainnet with no USDC in Perps
/// must be refused before anything is signed or sent (HL_DATA, HL_AGENT).
#[tokio::test]
#[ignore]
async fn mainnet_refuses_without_perps_funds() {
    use std::sync::{Arc, Mutex};
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let agent_id: i64 = std::env::var("HL_AGENT").expect("HL_AGENT").parse().unwrap();
    let conn = paper::open_db(&dir).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(15)).unwrap();
    let db: paper::Db = Arc::new(Mutex::new(conn));
    let mut a = paper::agent(&db.lock().unwrap(), agent_id).expect("agent");
    a.policy.size_usd = 11.0;
    a.policy.leverage = 1.0;
    a.live = 2; // mainnet, in memory only
    // Never place a real order from a test: only run when the account cannot fund it.
    let acct = super::live::account(&db.lock().unwrap());
    let st = super::live::status(super::live::Net::Mainnet, acct, None).await;
    if st.trade_free >= 11.0 {
        println!("skipped: mainnet has ${:.2} free to trade (unified {}), a real order could go out", st.trade_free, st.unified);
        return;
    }
    let order = super::eval::Order { coin: "BTC".into(), side: Side::Long, weight_pct: 100.0 };
    let r = super::livebot::open_trade(&db, &a, 0, &order, 2.0, 4.0, "mainnet safety test").await;
    println!("mainnet open_trade -> {r:?}");
    assert!(r.is_err(), "mainnet must refuse with no Perps funds");
    let n: i64 = db.lock().unwrap().query_row("SELECT COUNT(*) FROM hl_live_pos WHERE net='mainnet'", [], |x| x.get(0)).unwrap();
    assert_eq!(n, 0);
}

/// LIVE, REAL MONEY: one $11 BTC long at 1x on mainnet with exchange stop and
/// target, stop moved once, then closed by the app. Runs only with
/// HL_MAINNET_OK=YES. Leaves nothing open.
#[tokio::test]
#[ignore]
async fn mainnet_live_round_trip() {
    use std::sync::{Arc, Mutex};
    use super::live::Net;
    assert_eq!(std::env::var("HL_MAINNET_OK").as_deref(), Ok("YES"), "set HL_MAINNET_OK=YES to spend real money");
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let agent_id: i64 = std::env::var("HL_AGENT").expect("HL_AGENT").parse().unwrap();
    let conn = paper::open_db(&dir).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(15)).unwrap();
    let db: paper::Db = Arc::new(Mutex::new(conn));
    let mut a = paper::agent(&db.lock().unwrap(), agent_id).expect("agent");
    a.policy.size_usd = std::env::var("HL_SIZE").ok().and_then(|x| x.parse().ok()).unwrap_or(11.0); // in memory only
    a.policy.leverage = std::env::var("HL_LEV").ok().and_then(|x| x.parse().ok()).unwrap_or(1.0);
    a.live = 2; // mainnet, in memory only
    let l = super::livebot::limits(&db.lock().unwrap(), Net::Mainnet);
    if let Some(why) = super::livebot::cannot_go_live(&a, &l) { panic!("agent cannot go live: {why}"); }
    println!("agent '{}' size ${} x{} (notional ${})", a.name, a.policy.size_usd, a.policy.leverage, a.policy.size_usd * a.policy.leverage);
    let (user, _) = super::livebot::creds(&db.lock().unwrap()).expect("creds");
    let show = |what: &str, st: &super::live::Status| {
        println!("  [{what}] spot ${:.2} free to trade ${:.2} unified {}", st.spot_usdc, st.trade_free, st.unified);
        for p in &st.positions { println!("    POSITION {} {} size {} entry {} mark {} pnl {:.4}", p.coin, p.side, p.size, p.entry_px, p.mark_px, p.pnl); }
        for o in &st.orders { println!("    ORDER {} {} {} trigger {:?} reduce_only {} oid {}", o.coin, o.kind, o.side, o.trigger_px, o.reduce_only, o.oid); }
    };
    let before = super::live::status(Net::Mainnet, Some(user.clone()), None).await;
    show("before", &before);
    let coin = std::env::var("HL_COIN").unwrap_or_else(|_| "BTC".into());
    assert!(!before.positions.iter().any(|p| p.coin == coin) && !before.orders.iter().any(|o| o.coin == coin), "{coin} already in use on mainnet; not testing");
    let order = super::eval::Order { coin: coin.clone(), side: Side::Long, weight_pct: 100.0 };

    println!("\n1) OPEN $11 BTC long 1x on MAINNET, stop 2%, target 4%");
    let m = super::livebot::open_trade(&db, &a, 0, &order, 2.0, 4.0, "mainnet round-trip test").await.expect("open");
    println!("  {m}");
    let st = super::live::status(Net::Mainnet, Some(user.clone()), None).await;
    show("after open", &st);
    let r = super::livebot::rows(&db.lock().unwrap()).into_iter().find(|r| r.coin == coin && r.net == Net::Mainnet).expect("row");
    println!("  app row: grp {} net {:?} entry {} stop {} target {:?}", r.grp, r.net, r.entry_px, r.stop_px, r.target_px);
    let has_stop = st.orders.iter().any(|o| o.coin == coin && o.reduce_only && o.kind.to_lowercase().contains("stop"));

    println!("\n2) MOVE STOP to 1% below entry");
    let new_px = (r.entry_px * 0.99).round();
    let moved = super::livebot::move_stop(&db, &r, new_px, "test: tighten").await;
    let st = super::live::status(Net::Mainnet, Some(user.clone()), None).await;
    show("after move", &st);
    let stops: Vec<f64> = st.orders.iter().filter(|o| o.coin == coin && o.kind.to_lowercase().contains("stop")).filter_map(|o| o.trigger_px).collect();
    println!("  move -> {moved:?}; stops on exchange: {stops:?} (want only ~{new_px})");

    println!("\n3) CLOSE by the app");
    let m = super::livebot::close_trade(&db, &r.grp, "test: closed by app").await.expect("close");
    println!("  {m}");
    let st = super::live::status(Net::Mainnet, Some(user.clone()), None).await;
    show("after close", &st);
    {
        let c = db.lock().unwrap();
        let (px, pnl, reason): (f64, f64, String) = c.query_row("SELECT px,pnl,reason FROM hl_live_fills WHERE grp=?1 AND action='close'", [&r.grp], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).expect("close fill");
        println!("  recorded close: px {px} pnl {pnl:.4} reason {reason}");
    }
    assert!(has_stop, "no stop was on the exchange after open");
    assert_eq!(stops.len(), 1, "exactly one stop expected after move");
    assert!(!st.positions.iter().any(|p| p.coin == coin), "position still open");
    assert!(!st.orders.iter().any(|o| o.coin == coin), "leftover BTC orders");
}

/// LIVE on TESTNET: every trade-box perp order type, each cancelled or
/// closed again. HL_DATA must point at the app data folder.
#[tokio::test]
#[ignore]
async fn testnet_trade_box_order_types() {
    use super::live::Net;
    use super::trade::{self, TradeReq};
    let n = Net::Testnet;
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let db = std::sync::Arc::new(std::sync::Mutex::new(paper::open_db(&dir).unwrap()));
    let key = super::live::key_for(&db.lock().unwrap()).unwrap();
    let user = super::live::account(&db.lock().unwrap()).unwrap();
    let logf = super::live::logger(db.clone());
    let coin = std::env::var("HL_COIN").unwrap_or_else(|_| "ETH".into());
    let mid = super::live::markets(n).await.unwrap().into_iter().find(|m| m.coin == coin).unwrap().mid;
    let base = |kind: &str| TradeReq { market: "perp".into(), coin: coin.clone(), side: "buy".into(), size_usd: Some(20.0), size_coin: None, leverage: 1, cross: false, kind: kind.into(), limit_px: None, trigger_px: None, tif: None, reduce_only: false, stop_pct: Some(3.0), target_pct: Some(6.0), scale_from: None, scale_to: None, scale_n: None, twap_minutes: None, twap_random: false };
    let clean = || async {
        let st = super::live::status(n, Some(user.clone()), None).await;
        for o in st.orders.iter().filter(|o| o.coin == coin) {
            let _ = trade::cancel(n, &key, &coin, o.oid, &logf).await;
        }
        let _ = super::live::close(n, &key, &user, &coin, &logf).await;
    };
    let show = |what: &str| { let user = user.clone(); let coin = coin.clone(); let what = what.to_string(); async move {
        let st = super::live::status(n, Some(user), None).await;
        let p: Vec<String> = st.positions.iter().filter(|p| p.coin == coin).map(|p| format!("{} {}", p.side, p.size)).collect();
        let o: Vec<String> = st.orders.iter().filter(|o| o.coin == coin).map(|o| format!("{} {} {} px {} trig {:?} ro {}", o.kind, o.side, o.sz, o.px, o.trigger_px, o.reduce_only)).collect();
        println!("  [{what}] positions {p:?}\n    orders {o:?}");
    }};
    println!("{coin} testnet mid {mid}");
    clean().await;

    let mut r = base("limit"); r.limit_px = Some(mid * 0.9); r.tif = Some("Alo".into());
    println!("\nLIMIT ALO -10% -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("limit").await; clean().await;

    let mut r = base("stop_market"); r.trigger_px = Some(mid * 1.05);
    println!("\nSTOP MARKET buy +5% -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("stop market").await; clean().await;

    let mut r = base("stop_limit"); r.side = "sell".into(); r.trigger_px = Some(mid * 0.95); r.limit_px = Some(mid * 0.945);
    println!("\nSTOP LIMIT sell -5% -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("stop limit").await; clean().await;

    let mut r = base("scale"); r.size_usd = Some(24.0); r.scale_from = Some(mid * 0.9); r.scale_to = Some(mid * 0.92); r.scale_n = Some(2);
    println!("\nSCALE 2 orders -10%..-8% -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("scale").await; clean().await;

    let mut r = base("market"); r.leverage = 2; r.cross = true; r.stop_pct = Some(2.0);
    println!("\nMARKET 2x cross -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("market").await;
    let mut r = base("market"); r.side = "sell".into(); r.reduce_only = true; r.size_coin = Some(1.0);
    println!("\nREDUCE-ONLY market sell (bigger than the position) -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("reduce").await; clean().await;

    // A scale buy priced above the market fills at once: its stop must be
    // added by the guard, sized to the whole position.
    let mut r = base("scale"); r.size_usd = Some(24.0); r.scale_from = Some(mid * 1.002); r.scale_to = Some(mid * 1.004); r.scale_n = Some(2); r.tif = Some("Gtc".into());
    println!("\nSCALE that fills now -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await); show("scale filled, before guard").await;
    trade::protect_pending(&db).await; show("after guard").await;
    trade::protect_pending(&db).await; show("guard again (no change)").await;
    clean().await; trade::protect_pending(&db).await;
    let left: i64 = db.lock().unwrap().query_row("SELECT COUNT(*) FROM hl_trade_guard WHERE coin=?1", [&coin], |x| x.get(0)).unwrap();
    println!("  guards left after close: {left}");

    let mut r = base("twap"); r.size_usd = Some(110.0); r.twap_minutes = Some(5);
    let t = trade::place(&db, n, &key, &r, 200.0, 3, &logf).await;
    println!("\nTWAP $110 / 5 min -> {t:?}"); show("twap").await;
    if let Ok(lines) = &t {
        if let Some(id) = lines.iter().find_map(|l| l.split("(id ").nth(1).and_then(|x| x.trim_end_matches(')').parse::<u64>().ok())) {
            println!("  cancel twap {id} -> {:?}", trade::twap_cancel(&db, n, &key, &coin, id, &logf).await);
        }
    }
    clean().await; show("end").await;

    let mut r = base("market"); r.stop_pct = None;
    println!("\nNO STOP must refuse -> {:?}", trade::place(&db, n, &key, &r, 100.0, 3, &logf).await);
    let r = base("market");
    println!("OVER LIMIT must refuse -> {:?}", trade::place(&db, n, &key, &r, 10.0, 3, &logf).await);
}

#[tokio::test]
#[ignore]
async fn testnet_probe_position_tpsl() {
    use super::live::Net;
    use super::sign::*;
    let n = Net::Testnet;
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let db = std::sync::Arc::new(std::sync::Mutex::new(paper::open_db(&dir).unwrap()));
    let key = super::live::key_for(&db.lock().unwrap()).unwrap();
    let user = super::live::account(&db.lock().unwrap()).unwrap();
    let logf = super::live::logger(db.clone());
    let mk = super::live::markets(n).await.unwrap().into_iter().find(|m| m.coin == "ETH").unwrap();
    let w = |x: f64| float_to_wire(x).unwrap();
    let trig = |b: bool, px: f64, sz: &str, k: &str| OrderWire { a: mk.asset, b, p: w(px), s: sz.into(), r: true, t: OrderType { limit: None, trigger: Some(Trigger { is_market: true, trigger_px: w(px), tpsl: k.into() }) }, c: None };
    let sl = round_px(mk.mid * 0.9, mk.sz_decimals); let tp = round_px(mk.mid * 1.1, mk.sz_decimals);
    for (label, sz, grouping) in [("positionTpsl sz 0.02", "0.02", "positionTpsl"), ("na sz 0.02", "0.02", "na")] {
        let a = OrderAction { kind: "order".into(), orders: vec![trig(false, sl, sz, "sl"), trig(false, tp, sz, "tp")], grouping: grouping.into(), builder: None };
        let v = super::live::exchange(n, &logf, "probe", &key, &a).await;
        println!("{label}: {}", v.map(|v| v["response"].to_string()).unwrap_or_else(|e| e));
        let st = super::live::status(n, Some(user.clone()), None).await;
        for o in st.orders.iter().filter(|o| o.coin == "ETH") { println!("   {} {} trig {:?}", o.kind, o.sz, o.trigger_px); let _ = super::trade::cancel(n, &key, "ETH", o.oid, &logf).await; }
    }
}

#[test]
fn agent_leverage_follows_the_account_max() {
    let coins = vec!["BTC".to_string(), "ETH".to_string()];
    let p = policy_one(1.0, 10.0);
    assert!(!policy::validate(&p, &coins, &coins).is_empty(), "10x must be refused at the default 3x max");
    assert!(policy::validate_with(&p, &coins, &coins, 20.0).is_empty(), "{:?}", policy::validate_with(&p, &coins, &coins, 20.0));
    assert!(!policy::validate_with(&policy_one(1.0, 2.5), &coins, &coins, 20.0).is_empty(), "whole numbers only");
    assert!(!policy::validate_with(&policy_one(1.0, 60.0), &coins, &coins, 99.0).is_empty(), "50x is the ceiling");
}

/// LIVE, read only (nothing is signed or sent): every feature added today
/// that talks to Hyperliquid or the app's settings. HL_DATA = app data folder.
#[tokio::test]
#[ignore]
async fn smoke_new_features() {
    use super::live::{self, Net};
    use super::trade::{self, TradeReq};
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let db = std::sync::Arc::new(std::sync::Mutex::new(paper::open_db(&dir).unwrap()));
    let (acct, agent) = { let c = db.lock().unwrap(); (live::account(&c), live::agent(&c)) };
    let user = acct.clone().expect("account");
    let mut fails = 0;
    let mut check = |ok: bool, what: String| { println!("{} {what}", if ok { "PASS" } else { "FAIL" }); if !ok { fails += 1; } };

    for n in [Net::Mainnet, Net::Testnet] {
        let t = std::time::Instant::now();
        let st = live::status(n, acct.clone(), agent.clone()).await;
        check(st.error.is_none(), format!("{} status read in {:.1}s (5 reads at once)", n.word(), t.elapsed().as_secs_f64()));
        let t = std::time::Instant::now();
        let _ = live::status_cached(n, acct.clone(), agent.clone()).await;
        let first = t.elapsed();
        let t = std::time::Instant::now();
        let _ = live::status_cached(n, acct.clone(), agent.clone()).await;
        check(t.elapsed().as_millis() < 50, format!("{} shared reading: 2nd call {:?} (1st {:?})", n.word(), t.elapsed(), first));
        if n.is_mainnet() {
            check(st.unified && st.trade_free > 80.0, format!("mainnet unified account, free to trade ${:.2} (Spot counts)", st.trade_free));
        }
        let sm = trade::spot_markets(n).await.unwrap_or_default();
        let hype = sm.iter().find(|m| m.base == "HYPE");
        check(!sm.is_empty() && sm.iter().all(|m| m.asset >= 10_000 && m.name.ends_with("/USDC")), format!("{} spot markets: {} USDC pairs, all asset ids 10000+", n.word(), sm.len()));
        check(hype.is_some(), format!("{} HYPE/USDC spot found: {:?}", n.word(), hype.map(|m| (&m.coin, m.mid))));
        let (d, w) = super::livebot::usage(&db.lock().unwrap(), n);
        check(true, format!("{} live P&L today {d:.4}, this week {w:.4}", n.word()));
        check(true, format!("{} limits saved by you: {}", n.word(), super::livebot::limits_saved(&db.lock().unwrap(), n)));
    }
    let bals = trade::spot_balances(Net::Mainnet, &user).await.unwrap_or_default();
    check(bals.iter().any(|b| b.coin == "USDC"), format!("mainnet spot balances: {:?}", bals.iter().map(|b| (&b.coin, b.total)).collect::<Vec<_>>()));
    let ml = live::hand_max_leverage(&db.lock().unwrap());
    check((1..=50).contains(&ml), format!("max leverage setting {ml}x"));

    // Refusals that happen before anything is signed.
    let key = live::key_for(&db.lock().unwrap()).unwrap();
    let logf = live::logger(db.clone());
    let base = || TradeReq { market: "perp".into(), coin: "BTC".into(), side: "buy".into(), size_usd: Some(20.0), size_coin: None, leverage: 2, cross: false, kind: "market".into(), limit_px: None, trigger_px: None, tif: None, reduce_only: false, stop_pct: Some(1.0), target_pct: None, scale_from: None, scale_to: None, scale_n: None, twap_minutes: None, twap_random: false };
    let refuse = |r: Result<Vec<String>, String>, want: &str| matches!(&r, Err(e) if e.contains(want));
    let mut r = base(); r.stop_pct = None;
    let o = trade::place(&db, Net::Mainnet, &key, &r, 50.0, ml, &logf).await;
    check(refuse(o.clone(), "stop-loss is required"), format!("no stop refused: {o:?}"));
    let o = trade::place(&db, Net::Mainnet, &key, &base(), 10.0, ml, &logf).await;
    check(refuse(o.clone(), "per-trade limit"), format!("over per-trade limit refused: {o:?}"));
    let mut r = base(); r.leverage = 30;
    let o = trade::place(&db, Net::Mainnet, &key, &r, 50.0, 20, &logf).await;
    check(refuse(o.clone(), "above your max leverage"), format!("30x with a 20x max refused: {o:?}"));
    let mut r = base(); r.leverage = 20; r.stop_pct = Some(5.0);
    let o = trade::place(&db, Net::Mainnet, &key, &r, 50.0, 20, &logf).await;
    check(refuse(o.clone(), "too close to liquidation"), format!("5% stop at 20x refused: {o:?}"));
    let mut r = base(); r.market = "spot".into(); r.coin = "HYPE/USDC".into(); r.kind = "stop_market".into(); r.trigger_px = Some(50.0);
    let o = trade::place(&db, Net::Mainnet, &key, &r, 50.0, ml, &logf).await;
    check(refuse(o.clone(), "Spot supports"), format!("spot stop order refused: {o:?}"));
    let mut r = base(); r.kind = "scale".into(); r.size_usd = Some(10.0); r.leverage = 1; r.scale_from = Some(50_000.0); r.scale_to = Some(51_000.0); r.scale_n = Some(5);
    let o = trade::place(&db, Net::Mainnet, &key, &r, 50.0, ml, &logf).await;
    check(refuse(o.clone(), "Each of the 5 orders"), format!("scale too small per order refused: {o:?}"));

    // Agent leverage ladder follows the setting.
    let coins = vec!["BTC".to_string(), "ETH".to_string()];
    let mut p = policy_one(1.0, 10.0);
    p.size_usd = 100.0;
    check(policy::validate_with(&p, &coins, &coins, ml as f64).is_empty() == (ml >= 10), format!("agent at 10x with a {ml}x max: {:?}", policy::validate_with(&p, &coins, &coins, ml as f64)));
    println!("\n{fails} failed");
    assert_eq!(fails, 0);
}

// ---------------------------------------------------------------- TradingView settings

#[test]
fn tradingview_moving_averages() {
    use super::eval::{hma_s, ma_s, rma_s, vwma_s, wma_s};
    let v = [1.0, 2.0, 3.0, 4.0, 5.0];
    // WMA(3) of 3,4,5 = (3*1 + 4*2 + 5*3) / 6
    assert!((wma_s(&v, 3)[4] - 26.0 / 6.0).abs() < 1e-12);
    // RMA(3): seeded with SMA 2, then (2*2 + 4) / 3
    let r = rma_s(&v, 3);
    assert_eq!(r[2], 2.0);
    assert!((r[3] - 8.0 / 3.0).abs() < 1e-12);
    // VWMA weights by volume; without volume it is the SMA
    let w = vwma_s(&v, &[1.0, 1.0, 0.0, 0.0, 4.0], 3);
    assert_eq!(w[4], 5.0);
    assert_eq!(vwma_s(&v, &[0.0; 5], 3)[4], 4.0);
    // HMA(16) on a straight line lags 2/3 of a step (WMA lag is (p-1)/3)
    let line: Vec<f64> = (0..60).map(|x| x as f64).collect();
    assert!((hma_s(&line, 16)[59] - (59.0 - 2.0 / 3.0)).abs() < 1e-9);
    // unknown type falls back to EMA
    assert_eq!(ma_s("zzz", &v, &[], 3)[4], super::eval::ema_s(&v, 3)[4]);
}

#[test]
fn atr_smoothing_and_old_agents() {
    use super::eval::{atr_pct, atr_pct_with};
    let c: Vec<Candle> = (0..120).map(|i| { let b = 100.0 + (i % 7) as f64; Candle { t: i as i64 * 60_000, o: b, h: b + 1.0 + (i % 3) as f64, l: b - 1.0, c: b + 0.5, v: 1.0 } }).collect();
    // The old simple average is kept exactly for agents saved before the setting.
    let old = { let n = c.len(); let mut s = 0.0; for i in n - 14..n { s += (c[i].h - c[i].l).max((c[i].h - c[i - 1].c).abs()).max((c[i].l - c[i - 1].c).abs()); } 2.0 * (s / 14.0) / c[n - 1].c * 100.0 };
    assert!((atr_pct(&c, 2.0).unwrap() - old).abs() < 1e-9);
    assert!((atr_pct_with(&c, 2.0, 14, "sma").unwrap() - old).abs() < 1e-9);
    // RMA (TradingView's default) differs but stays close on a steady chart
    let rma = atr_pct_with(&c, 2.0, 14, "rma").unwrap();
    assert!(rma > 0.0 && (rma / old - 1.0).abs() < 0.25);
    assert!(atr_pct_with(&c[..10], 2.0, 14, "rma").is_none());
}

#[test]
fn source_and_new_settings_in_rules() {
    let c = candles(&(0..1200).map(|i| 100.0 + i as f64).collect::<Vec<_>>());
    for ma in ["ema", "sma", "wma", "hma", "vwma", "rma"] {
        assert!(judge(&rule("price_ema", json!({"op": "above", "period": 50, "ma": ma, "source": "hl2"})), &c).pass, "{ma}");
        assert!(judge(&rule("ema_cross", json!({"op": "above", "fast": 10, "slow": 30, "ma": ma, "source": "ohlc4"})), &c).pass, "{ma}");
    }
    assert!(judge(&rule("macd", json!({"op": "above_signal", "osc_ma": "sma", "sig_ma": "sma"})), &c).val.contains("histogram"));
    for basis in ["sma", "ema", "wma", "rma", "vwma"] {
        let x = judge(&rule("bollinger", json!({"op": "squeeze", "basis": basis, "sq_n": 100, "period": 20})), &c);
        assert!(x.val.contains("100-candle low"), "{basis}: {}", x.val);
    }
    assert!(judge(&rule("rsi", json!({"op": "above", "value": 60, "period": 100, "source": "low"})), &c).pass);
    // EMA 500 asks for enough history
    assert!(super::eval::warmup(&rule("price_ema", json!({"period": 500}))) >= 2500);
}

#[test]
fn new_timeframes_are_offered() {
    for tf in [1, 30, 120, 720, 10080] {
        assert!(super::api::interval(tf).is_some(), "{tf}");
        assert!(super::api::TIMEFRAMES.contains(&tf));
    }
}

#[test]
fn adx_slope_and_ma_gap() {
    let up = candles(&(0..1100).map(|i| 100.0 * 1.01f64.powi(i)).collect::<Vec<_>>());
    // A steady rise: strong trend, buyers lead
    assert!(judge(&rule("adx", json!({"op": "adx_above", "value": 25})), &up).pass);
    assert!(judge(&rule("adx", json!({"op": "di_bull"})), &up).pass);
    assert!(!judge(&rule("adx", json!({"op": "di_bear"})), &up).pass);
    // Slope of EMA 21 over 10 candles is about +10.5 %
    assert!(judge(&rule("ma_slope", json!({"op": "rising", "period": 21, "n": 10, "value": 1.0})), &up).pass);
    assert!(!judge(&rule("ma_slope", json!({"op": "rising", "period": 21, "n": 10, "value": 20.0})), &up).pass);
    assert!(!judge(&rule("ma_slope", json!({"op": "falling", "value": 0.0})), &up).pass);
    // Gap between EMA 21 and EMA 50 on a 1 %/candle rise is well over 1 %
    assert!(judge(&rule("ema_cross", json!({"op": "above", "fast": 21, "slow": 50, "gap": 1.0})), &up).pass);
    assert!(!judge(&rule("ema_cross", json!({"op": "above", "fast": 21, "slow": 50, "gap": 90.0})), &up).pass);
    assert!(!judge(&rule("ema_cross", json!({"op": "within", "fast": 50, "slow": 200, "gap": 8.0})), &up).pass);
    assert!(judge(&rule("ema_cross", json!({"op": "within", "fast": 50, "slow": 200, "gap": 500.0})), &up).pass);
    assert!(judge(&rule("price_ema", json!({"op": "above", "period": 200, "gap": 5.0})), &up).pass);
    // Sideways: weak trend
    let flat = candles(&(0..1100).map(|i| 100.0 + 3.0 * (i as f64 * 0.7).sin()).collect::<Vec<_>>());
    let x = judge(&rule("adx", json!({"op": "adx_below", "value": 25})), &flat);
    assert!(x.pass, "{}", x.val);
    // The AI draft and the engine know the new types
    assert!(policy::KINDS.contains(&"adx") && policy::KINDS.contains(&"ma_slope"));
}

/// LIVE, read only: every indicator and setting on real Hyperliquid candles,
/// on every timeframe, plus the "4H Trend Expansion" TradingView strategy
/// entered as rules.
#[tokio::test]
#[ignore]
async fn live_indicator_settings() {
    use super::eval::eval_rule;
    let api = super::api::Client::new();
    let mut fails = 0;
    let mut rid = 0;
    let mut mk = |tf: u32, kind: &str, p: serde_json::Value| { rid += 1; let mut x = rule(kind, p); x.src = "self".into(); x.tf = tf; x.id = rid; x };
    // 1. every timeframe answers, with a long MA where history allows
    for tf in super::api::TIMEFRAMES {
        let r = mk(tf, "price_ema", json!({"op": "above", "period": if tf == 10080 { 20 } else { 50 }}));
        let o = eval_rule(&api, &r, "BTC").await;
        let ok = !o.val.contains("no data") && !o.val.contains("not enough");
        if !ok { fails += 1; }
        println!("{} tf {:>5}: {}", if ok { "PASS" } else { "FAIL" }, tf, o.val);
    }
    // 2. every rule type and new setting on 4h and 1h
    let cases = vec![
        ("rsi", json!({"op": "above", "value": 50, "period": 14, "source": "hlc3"})),
        ("rsi", json!({"op": "below", "value": 50, "period": 100})),
        ("macd", json!({"op": "above_signal", "osc_ma": "sma", "sig_ma": "sma", "source": "hl2"})),
        ("bollinger", json!({"op": "squeeze", "basis": "ema", "sq_n": 120, "period": 20, "mult": 2.5})),
        ("bollinger", json!({"op": "below_lower", "basis": "vwma", "source": "ohlc4"})),
        ("adx", json!({"op": "adx_above", "value": 25})),
        ("adx", json!({"op": "di_bull", "len": 10, "smooth": 20})),
        ("ma_slope", json!({"op": "rising", "ma": "hma", "period": 21, "n": 10, "value": 0})),
        ("ema_cross", json!({"op": "within", "fast": 50, "slow": 200, "gap": 8})),
        ("ema_cross", json!({"op": "above", "fast": 21, "slow": 50, "gap": 1, "ma": "rma"})),
        ("price_ema", json!({"op": "above", "period": 500, "ma": "wma", "gap": 1})),
        ("volume", json!({"value": 150, "period": 20})),
        ("breakout", json!({"n": 20})),
    ];
    for tf in [240, 60] {
        for (k, p) in &cases {
            let r = mk(tf, k, p.clone());
            let o = eval_rule(&api, &r, "ETH").await;
            let ok = !o.val.contains("no data") && !o.val.contains("not enough") && !o.val.contains("unknown") && !o.val.contains("NaN");
            if !ok { fails += 1; }
            println!("{} {tf:>4} {k:<10} {:<5} {}", if ok { "PASS" } else { "FAIL" }, o.pass, o.val);
        }
    }
    // 3. ATR stop: TradingView's RMA and the old simple mean, on real candles
    let c = api.candles("BTC", 240, super::eval::atr_need(14, "rma"), false).await.expect("candles");
    let (a, b) = (super::eval::atr_pct_with(&c, 1.0, 14, "rma"), super::eval::atr_pct_with(&c, 1.0, 14, "sma"));
    let ok = a.is_some() && b.is_some();
    if !ok { fails += 1; }
    println!("{} BTC 4h ATR(14) RMA {:.3}% / SMA {:.3}%", if ok { "PASS" } else { "FAIL" }, a.unwrap_or(0.0), b.unwrap_or(0.0));
    // 4. the TradingView strategy, long side, as rules on 4h
    let strat = vec![
        mk(240, "price_ema", json!({"op": "above", "period": 200})),
        mk(240, "ema_cross", json!({"op": "above", "fast": 21, "slow": 50, "gap": 1})),
        mk(240, "ma_slope", json!({"op": "rising", "period": 21, "n": 10, "value": 1})),
        mk(240, "ma_slope", json!({"op": "rising", "period": 50, "n": 10, "value": 0})),
        mk(240, "ema_cross", json!({"op": "within", "fast": 50, "slow": 200, "gap": 8})),
        mk(240, "rsi", json!({"op": "above", "value": 60})),
        mk(240, "adx", json!({"op": "adx_above", "value": 25})),
        mk(240, "breakout", json!({"n": 20})),
    ];
    for coin in ["BTC", "ETH", "SOL"] {
        let mut line = String::new();
        let mut n = 0;
        for r in &strat {
            let o = eval_rule(&api, r, coin).await;
            if o.val.contains("no data") || o.val.contains("not enough") { fails += 1; }
            if o.pass { n += 1; }
            line += &format!(" [{}] {} |", if o.pass { "x" } else { " " }, o.val);
        }
        println!("STRATEGY {coin}: {n}/8 true:{line}");
    }
    println!("fails: {fails}");
    assert_eq!(fails, 0);
}

#[test]
fn live_trading_needs_its_own_confirmation() {
    use super::live;
    let dir = std::env::temp_dir().join(format!("hl-test-elig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = paper::open_db(&dir).unwrap();
    // Nothing confirmed: new live positions refused, with a way forward.
    let e = live::require_eligible(&db).unwrap_err();
    assert!(e.contains("Account page") && e.contains("Closing and cancelling still work"));
    // An out-of-date list cannot be confirmed.
    assert!(live::confirm_eligibility(&db, "R0").is_err());
    live::confirm_eligibility(&db, live::REGIONS_VERSION).unwrap();
    assert!(live::require_eligible(&db).is_ok() && live::eligible_at(&db).is_some());
    // The record holds the version and the hash of the text shown, not a country.
    let rec = live::get(&db, "eligibility").unwrap();
    assert!(rec.contains(live::REGIONS_VERSION) && rec.contains(&crate::legal::digest(&live::eligibility_text())));
    // A record for different wording does not count.
    live::put(&db, "eligibility", &serde_json::json!({"version": live::REGIONS_VERSION, "hash": "old", "at": 1}).to_string()).unwrap();
    assert!(live::require_eligible(&db).is_err());
    live::confirm_eligibility(&db, live::REGIONS_VERSION).unwrap();
    live::withdraw_eligibility(&db);
    assert!(live::require_eligible(&db).is_err());
    // The Terms name every place the app shows.
    for p in ["United States of America", "Ontario, Canada", "Cuba", "Iran", "North Korea", "Crimea", "Donetsk", "Luhansk"] {
        assert!(crate::legal::TERMS.contains(p), "Terms do not name {p}");
        assert!(live::eligibility_text().contains(p), "screen does not name {p}");
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

/// End to end on paper, against live Hyperliquid prices: create agents the way
/// the Save button does (validate, insert, start), let the real engine sweep
/// open their trades on its own, then let it close them on its own.
/// cargo test --release --lib hl::tests::e2e_paper_agents_trade_by_themselves -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn e2e_paper_agents_trade_by_themselves() {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    let dir = std::env::temp_dir().join(format!("hl-test-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db: paper::Db = Arc::new(Mutex::new(paper::open_db(&dir).unwrap()));
    let api = super::api::Client::new();
    let markets = api.markets().await.expect("markets");
    let coins: Vec<String> = markets.iter().map(|m| m.coin.clone()).collect();
    let tradable: Vec<String> = markets.iter().filter(|m| m.tradable).map(|m| m.coin.clone()).collect();

    // 1) Create: a long ETH agent (RSI + the new ADX rule) and a short BTC one.
    let mut long = policy_one(3.0, 2.0);
    long.name = "E2E long ETH".into();
    long.setups[0].rules = vec![
        rule("rsi", json!({"op": "above", "value": 1})),
        { let mut r = rule("adx", json!({"op": "adx_above", "value": 0, "len": 14, "smooth": 14})); r.id = 2; r.tf = 240; r },
    ];
    let mut short = policy_one(3.0, 1.0);
    short.name = "E2E short BTC".into();
    short.setups[0].legs[0] = Leg { side: Side::Short, coin: "BTC".into(), weight_pct: 100.0 };
    short.setups[0].rules = vec![rule("rsi", json!({"op": "below", "value": 99, "source": "hlc3"}))];
    let mut ids = vec![];
    for p in [&long, &short] {
        let errs = policy::validate_with(p, &coins, &tradable, 3.0);
        assert!(errs.is_empty(), "{}: {errs:?}", p.name);
        let c = db.lock().unwrap();
        c.execute(
            "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd) VALUES(?1,?2,1,?3,?3,?4)",
            rusqlite::params![p.name, serde_json::to_string(p).unwrap(), super::api::now_ms(), paper::PAPER_START_USD],
        ).unwrap();
        ids.push(c.last_insert_rowid());
        println!("created agent {} '{}'", ids.last().unwrap(), p.name);
    }

    // 2) The engine opens the trades by itself.
    let (fh, le, latest, lc) = (Mutex::new(0i64), Mutex::new(HashMap::new()), Mutex::new(HashMap::new()), Mutex::new(HashMap::new()));
    paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
    let open = paper::positions(&db.lock().unwrap(), None);
    for p in &open { println!("OPEN agent {} {} {:?} qty {:.5} entry {} stop {}% target {}%", p.agent_id, p.coin, p.side, p.qty, p.entry_px, p.stop_pct, p.target_pct); }
    for id in &ids { assert!(open.iter().any(|p| p.agent_id == *id), "agent {id} did not trade"); }
    assert!(open.iter().any(|p| p.coin == "ETH" && p.side == Side::Long));
    assert!(open.iter().any(|p| p.coin == "BTC" && p.side == Side::Short));

    // 3) A second sweep must not open a duplicate (one trade per setup).
    lc.lock().unwrap().clear();
    paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
    assert_eq!(paper::positions(&db.lock().unwrap(), None).len(), open.len(), "opened a duplicate");

    // 4) The engine closes them by itself: give the open trades a time limit
    //    that has already passed, as if hours went by.
    let n = db.lock().unwrap().execute("UPDATE hl_positions SET max_h=1, opened_ts=opened_ts-7200000", []).unwrap();
    println!("time limit set on {n} trade(s)");
    for _ in 0..3 {
        paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
        let left = paper::positions(&db.lock().unwrap(), None);
        for p in &left { println!("  still open {} max_h {} opened {} now {}", p.coin, p.max_h, p.opened_ts, super::api::now_ms()); }
        if left.is_empty() { break; }
    }
    assert!(paper::positions(&db.lock().unwrap(), None).is_empty(), "trades still open");
    for id in &ids {
        let a = paper::agent(&db.lock().unwrap(), *id).unwrap();
        println!("agent {} '{}': realised {:+.4} fees {:.4}", a.id, a.name, a.realised_pnl, a.fees);
        assert!(a.fees > 0.0, "no fees charged");
    }
    let c = db.lock().unwrap();
    let mut st = c.prepare("SELECT agent_id, kind, text FROM hl_events ORDER BY id").unwrap();
    for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).unwrap().flatten() {
        println!("  event agent {} [{}] {}", r.0, r.1, r.2);
    }
    drop(st);
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// End to end on Hyperliquid TESTNET (test funds): a new agent switched to
/// testnet is refused until eligibility is confirmed, then the engine opens a
/// real testnet trade with an exchange-side stop by itself and closes it by
/// itself. Run it on a COPY of a data folder that has a testnet Agent Wallet:
/// HL_DATA=<copy> cargo test --release --lib hl::tests::e2e_testnet_agent_trades_by_itself -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn e2e_testnet_agent_trades_by_itself() {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use super::live::{self, Net};
    let dir = std::path::PathBuf::from(std::env::var("HL_DATA").expect("HL_DATA"));
    let conn = paper::open_db(&dir).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(15)).unwrap();
    let db: paper::Db = Arc::new(Mutex::new(conn));
    let api = super::api::Client::new();
    let (user, _) = super::livebot::creds(&db.lock().unwrap()).expect("creds");
    // Only the new test agent runs; the copy's own agents are paused.
    db.lock().unwrap().execute("UPDATE hl_agents SET running=0", []).unwrap();

    let mut p = policy_one(3.0, 1.0);
    p.name = "E2E testnet ETH".into();
    p.size_usd = 15.0;
    p.setups[0].rules = vec![rule("rsi", json!({"op": "above", "value": 1}))];
    let id = {
        let c = db.lock().unwrap();
        c.execute(
            "INSERT INTO hl_agents(name,policy_json,running,created_ts,updated_ts,start_usd,live) VALUES(?1,?2,1,?3,?3,?4,1)",
            rusqlite::params![p.name, serde_json::to_string(&p).unwrap(), super::api::now_ms(), paper::PAPER_START_USD],
        ).unwrap();
        c.last_insert_rowid()
    };
    println!("created testnet agent {id}");
    let a = paper::agent(&db.lock().unwrap(), id).unwrap();
    let l = super::livebot::limits(&db.lock().unwrap(), Net::Testnet);
    assert!(super::livebot::cannot_go_live(&a, &l).is_none(), "{:?}", super::livebot::cannot_go_live(&a, &l));

    let (fh, le, latest, lc) = (Mutex::new(0i64), Mutex::new(HashMap::new()), Mutex::new(HashMap::new()), Mutex::new(HashMap::new()));
    let mine = |db: &paper::Db| super::livebot::rows(&db.lock().unwrap()).into_iter().filter(|r| r.agent_id == id).collect::<Vec<_>>();

    // 1) Without the eligibility confirmation the engine must not trade.
    live::withdraw_eligibility(&db.lock().unwrap());
    paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
    assert!(mine(&db).is_empty(), "traded without eligibility");
    println!("1) refused without eligibility: OK");

    // 2) Confirmed (in this copy only): the engine opens a testnet trade itself.
    live::confirm_eligibility(&db.lock().unwrap(), live::REGIONS_VERSION).unwrap();
    lc.lock().unwrap().clear();
    le.lock().unwrap().clear();
    paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
    let rows = mine(&db);
    let st = live::status(Net::Testnet, Some(user.clone()), None).await;
    for p in &st.positions { println!("  EXCHANGE POSITION {} {} size {} entry {}", p.coin, p.side, p.size, p.entry_px); }
    for o in &st.orders { println!("  EXCHANGE ORDER {} {} {} trigger {:?} reduce_only {}", o.coin, o.kind, o.side, o.trigger_px, o.reduce_only); }
    assert_eq!(rows.len(), 1, "the agent did not open a testnet trade");
    let r = &rows[0];
    println!("2) agent opened {} entry {} stop {} target {:?}", r.coin, r.entry_px, r.stop_px, r.target_px);
    assert!(st.positions.iter().any(|p| p.coin == "ETH"), "no ETH position on testnet");
    assert!(st.orders.iter().any(|o| o.coin == "ETH" && o.reduce_only && o.kind.to_lowercase().contains("stop")), "no exchange-side stop");

    // 3) The engine closes it itself when its time limit has passed.
    db.lock().unwrap().execute("UPDATE hl_live_pos SET max_h=1, opened_ts=opened_ts-7200000 WHERE agent_id=?1", [id]).unwrap();
    for _ in 0..3 {
        lc.lock().unwrap().clear();
        paper::sweep(&api, &db, &dir, &fh, &le, &latest, &lc).await;
        if mine(&db).is_empty() { break; }
    }
    let left = mine(&db);
    for r in &left { let _ = super::livebot::close_trade(&db, &r.grp, "test cleanup").await; }
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let st = live::status(Net::Testnet, Some(user), None).await;
    let c = db.lock().unwrap();
    let mut q = c.prepare("SELECT kind, text FROM hl_events WHERE agent_id=?1 ORDER BY id").unwrap();
    for e in q.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().flatten() { println!("  event [{}] {}", e.0, e.1); }
    assert!(left.is_empty(), "the engine did not close the trade itself");
    assert!(!st.positions.iter().any(|p| p.coin == "ETH"), "ETH still open on testnet");
    assert!(!st.orders.iter().any(|o| o.coin == "ETH"), "ETH orders left on testnet");
    println!("3) closed by the engine; nothing left on testnet");
}

#[test]
fn coin_list_is_kept_for_saving_offline() {
    let dir = std::env::temp_dir().join(format!("hl-test-coins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = paper::open_db(&dir).unwrap();
    let read = |db: &rusqlite::Connection| -> serde_json::Value {
        serde_json::from_str(&db.query_row("SELECT value FROM hl_settings WHERE key='coins_last'", [], |r| r.get::<_, String>(0)).unwrap()).unwrap()
    };
    let mut thin = market("XYZ", 1.0);
    thin.tradable = false;
    paper::remember_coins(&db, &[market("ETH", 2000.0), thin], false);
    let v = read(&db);
    assert_eq!(v["coins"], json!(["ETH", "XYZ"]));
    assert_eq!(v["tradable"], json!(["ETH"]));
    // Within the hour a sweep does not rewrite it; a forced write (a save) does.
    paper::remember_coins(&db, &[market("BTC", 1.0)], false);
    assert_eq!(read(&db)["coins"], json!(["ETH", "XYZ"]));
    paper::remember_coins(&db, &[market("BTC", 1.0)], true);
    assert_eq!(read(&db)["coins"], json!(["BTC"]));
    // An empty answer never wipes the list.
    paper::remember_coins(&db, &[], true);
    assert_eq!(read(&db)["coins"], json!(["BTC"]));
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- BotBun's builder fee (2026-11-30) ----

#[test]
fn builder_fee_rates_are_the_owners() {
    use super::live::*;
    assert_eq!(BUILDER_ADDR, BUILDER_ADDR.to_lowercase(), "Hyperliquid wants the builder address in lower case");
    assert!(valid_address(BUILDER_ADDR));
    assert_eq!(fee_word(BUILDER_PERP), "0.04%");
    assert_eq!(fee_word(BUILDER_SPOT), "0.4%");
    assert_eq!(BUILDER_MAX, "0.4%");
    // Hyperliquid's caps: 0.1 % on perps, 1 % on spot (tenths of a basis point).
    assert!(BUILDER_PERP <= 100 && BUILDER_SPOT <= 1000);
    // One approval covers both: the maximum is at least the larger rate.
    let max_tenths = (BUILDER_MAX.trim_end_matches('%').parse::<f64>().unwrap() * 1000.0).round() as u32;
    assert!(max_tenths >= BUILDER_SPOT && max_tenths >= BUILDER_PERP);
    assert_eq!(builder(false).unwrap().f, 40);
    assert_eq!(builder(true).unwrap().f, 400);
}

#[test]
fn orders_carry_the_fee_as_hyperliquid_expects() {
    use super::sign::*;
    let a = OrderAction { kind: "order".into(), orders: vec![], grouping: "na".into(), builder: super::live::builder(true) };
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["builder"], serde_json::json!({"b": "0x5ff9264c8d00931cc601815c77778d08e4a0df10", "f": 400}));
}

#[tokio::test]
async fn fee_approval_from_another_wallet_is_refused_before_sending() {
    use alloy::signers::{local::PrivateKeySigner, SignerSync};
    let wallet = PrivateKeySigner::random();
    let account = format!("{}", PrivateKeySigner::random().address()).to_lowercase();
    let nonce = 1_700_000_000_000u64;
    let digest = super::sign::approve_builder_digest(0xa4b1, "Testnet", super::live::BUILDER_MAX, super::live::BUILDER_ADDR, nonce).unwrap();
    let raw = wallet.sign_hash_sync(&digest).unwrap();
    let d = super::bridge::Done { token: String::new(), address: format!("{}", wallet.address()), chain_hex: "0xa4b1".into(), signature: format!("0x{}", alloy::hex::encode(raw.as_bytes())) };
    let r = super::bridge::finish_builder(super::live::Net::Testnet, &d, &account, nonce).await;
    assert!(r.unwrap_err().contains("owns this Hyperliquid account"));
}

/// Sends a fee approval signed by a new, empty wallet to testnet. Hyperliquid
/// should read it (and refuse it only because the wallet has never deposited).
/// cargo test --lib hl::tests::testnet_reads_builder_fee_approval -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn testnet_reads_builder_fee_approval() {
    use alloy::signers::{local::PrivateKeySigner, SignerSync};
    let wallet = PrivateKeySigner::random();
    let w = format!("{}", wallet.address()).to_lowercase();
    let nonce = super::api::now_ms() as u64;
    let digest = super::sign::approve_builder_digest(0xa4b1, "Testnet", super::live::BUILDER_MAX, super::live::BUILDER_ADDR, nonce).unwrap();
    let raw = wallet.sign_hash_sync(&digest).unwrap();
    let d = super::bridge::Done { token: String::new(), address: format!("{}", wallet.address()), chain_hex: "0xa4b1".into(), signature: format!("0x{}", alloy::hex::encode(raw.as_bytes())) };
    let r = super::bridge::finish_builder(super::live::Net::Testnet, &d, &w, nonce).await;
    println!("wallet {w}
result {r:?}");
    let text = format!("{r:?}").to_lowercase();
    assert!(r.is_ok() || text.contains("deposit") || text.contains(&w[2..]), "Hyperliquid did not read the approval: {text}");
    // And the read side: an empty wallet has approved nothing.
    assert_eq!(super::live::builder_approved(super::live::Net::Testnet, &w).await.unwrap(), 0);
}
