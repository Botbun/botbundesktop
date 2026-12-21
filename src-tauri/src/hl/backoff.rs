//! A pause after Hyperliquid stops answering, shared by every caller.
//!
//! Without it, each screen and the engine kept asking on their own timers
//! while Hyperliquid (or the line) was not answering: about 280 failed
//! requests in 2.5 minutes after one launch on 2026-11-28. Every failed
//! attempt leaves a half-open entry in the home router, and the user's
//! router then stopped all internet traffic. Now, after a failure, reads
//! wait 5 s, then 10, 20, 40, 80, up to 2 minutes, and screens keep the last
//! reading meanwhile. Orders are never held back (a stop must always be able
//! to go out), but their failures count too.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FIRST: Duration = Duration::from_secs(5);
const MAX: Duration = Duration::from_secs(120);

#[derive(Default, Clone, Copy)]
struct State {
    fails: u32,
    until: Option<Instant>,
}

fn map() -> &'static Mutex<HashMap<&'static str, State>> {
    static M: std::sync::OnceLock<Mutex<HashMap<&'static str, State>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// How long to wait after `fails` failures in a row.
pub fn wait_after(fails: u32) -> Duration {
    if fails == 0 {
        return Duration::ZERO;
    }
    FIRST.saturating_mul(1u32 << (fails - 1).min(10)).min(MAX)
}

/// `Err` with a message while reads to `net` are paused.
pub fn check(net: &'static str, now: Instant) -> Result<(), String> {
    let m = map().lock().unwrap();
    match m.get(net).and_then(|s| s.until) {
        Some(u) if u > now => Err(format!(
            "Hyperliquid {net} is not answering; BotBun tries again in {} s and shows the last reading meanwhile.",
            (u - now).as_secs().max(1)
        )),
        _ => Ok(()),
    }
}

pub fn succeeded(net: &'static str) {
    map().lock().unwrap().remove(net);
}

/// Record a failure; returns the pause now in force.
pub fn failed(net: &'static str, now: Instant) -> Duration {
    let mut m = map().lock().unwrap();
    let s = m.entry(net).or_default();
    // Requests that were already on their way when the first one failed
    // fail together; they are one outage, not many. Only a failure after
    // the pause has run out makes the next pause longer.
    if let Some(u) = s.until {
        if u > now {
            return u - now;
        }
    }
    s.fails = s.fails.saturating_add(1);
    let w = wait_after(s.fails);
    s.until = Some(now + w);
    w
}

/// Failures in a row so far (0 when the last request worked).
pub fn fails(net: &'static str) -> u32 {
    map().lock().unwrap().get(net).map(|s| s.fails).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_doubles_from_5_seconds_to_at_most_2_minutes() {
        let w: Vec<u64> = (0..9).map(|n| wait_after(n).as_secs()).collect();
        assert_eq!(w, vec![0, 5, 10, 20, 40, 80, 120, 120, 120]);
        assert_eq!(wait_after(u32::MAX).as_secs(), 120);
    }

    #[test]
    fn reads_wait_during_the_pause_and_resume_after_success() {
        let net = "unit-test-net";
        let t0 = Instant::now();
        assert!(check(net, t0).is_ok());
        assert_eq!(failed(net, t0).as_secs(), 5);
        // Sixteen requests that were in flight together count once.
        for _ in 0..15 {
            assert!(failed(net, t0).as_secs() <= 5);
        }
        assert_eq!(fails(net), 1);
        assert!(check(net, t0 + Duration::from_secs(4)).is_err());
        assert!(check(net, t0 + Duration::from_secs(6)).is_ok());
        assert_eq!(failed(net, t0 + Duration::from_secs(6)).as_secs(), 10);
        assert_eq!(fails(net), 2);
        succeeded(net);
        assert_eq!(fails(net), 0);
        assert!(check(net, t0).is_ok());
    }
}
