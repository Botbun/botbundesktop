//! Don't be the app that kills the machine. A local model is the heaviest
//! thing on this PC, so BotBun checks there's room before loading one — and
//! says so plainly instead of freezing everything.

use serde::Serialize;
use sysinfo::System;

/// Above this, Windows starts swapping and everything crawls.
const DANGER_PCT: f32 = 90.0;
/// Above this, we still run but warn — the model may be slow.
const TIGHT_PCT: f32 = 78.0;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Plenty of room.
    Fine,
    /// Will work, but it'll be slow.
    Tight,
    /// Refuse — loading a model now would freeze the machine.
    Danger,
}

#[derive(Serialize, Clone)]
pub struct Memory {
    pub used_pct: f32,
    pub used_gb: f32,
    pub total_gb: f32,
    pub available_gb: f32,
    pub verdict: Verdict,
    /// Something BotBun can actually say out loud.
    pub message: String,
    /// The biggest things to close, so the advice is specific.
    pub hogs: Vec<Hog>,
}

#[derive(Serialize, Clone)]
pub struct Hog {
    pub name: String,
    pub gb: f32,
}

fn verdict_for(pct: f32) -> Verdict {
    if pct >= DANGER_PCT {
        Verdict::Danger
    } else if pct >= TIGHT_PCT {
        Verdict::Tight
    } else {
        Verdict::Fine
    }
}

/// Group processes by name — Chrome is 40 processes but one problem.
fn top_hogs(sys: &System, limit: usize) -> Vec<Hog> {
    use std::collections::HashMap;
    let mut totals: HashMap<String, u64> = HashMap::new();
    for p in sys.processes().values() {
        let name = p.name().to_string_lossy().trim_end_matches(".exe").to_string();
        // Don't tell the user to close Windows.
        const SYSTEM: &[&str] = &[
            "System", "Registry", "Memory Compression", "svchost", "csrss",
            "wininit", "services", "lsass", "smss", "dwm", "fontdrvhost",
        ];
        if SYSTEM.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            continue;
        }
        *totals.entry(name).or_insert(0) += p.memory();
    }
    let mut v: Vec<Hog> = totals
        .into_iter()
        .map(|(name, bytes)| Hog {
            name,
            gb: bytes as f32 / 1_073_741_824.0,
        })
        .filter(|h| h.gb >= 0.4)
        .collect();
    v.sort_by(|a, b| b.gb.partial_cmp(&a.gb).unwrap_or(std::cmp::Ordering::Equal));
    v.truncate(limit);
    v
}

/// Read memory now. Cheap enough to call before every model load.
pub fn check() -> Memory {
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);

    let total = sys.total_memory() as f32;
    let avail = sys.available_memory() as f32;
    let used = total - avail;
    let pct = if total > 0.0 { used / total * 100.0 } else { 0.0 };
    let gb = |b: f32| b / 1_073_741_824.0;

    let verdict = verdict_for(pct);
    let hogs = if verdict == Verdict::Fine { vec![] } else { top_hogs(&sys, 3) };

    let message = match verdict {
        Verdict::Fine => String::new(),
        Verdict::Tight => format!(
            "Your PC's memory is {pct:.0}% full, so I'll be slow. Closing something would help."
        ),
        Verdict::Danger => {
            let names: Vec<String> = hogs
                .iter()
                .map(|h| format!("{} ({:.1} GB)", h.name, h.gb))
                .collect();
            if names.is_empty() {
                format!(
                    "Your PC's memory is {pct:.0}% full. I'd freeze it if I loaded my brain now \
                     — close something and ask me again."
                )
            } else {
                format!(
                    "Your PC's memory is {pct:.0}% full. If I load my brain now it'll freeze. \
                     Could you close {}? Then ask me again.",
                    names.join(" or ")
                )
            }
        }
    };

    Memory {
        used_pct: pct,
        used_gb: gb(used),
        total_gb: gb(total),
        available_gb: gb(avail),
        verdict,
        message,
        hogs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_are_sane() {
        assert_eq!(verdict_for(50.0), Verdict::Fine);
        assert_eq!(verdict_for(77.9), Verdict::Fine);
        assert_eq!(verdict_for(80.0), Verdict::Tight);
        assert_eq!(verdict_for(89.9), Verdict::Tight);
        assert_eq!(verdict_for(90.0), Verdict::Danger);
        assert_eq!(verdict_for(97.0), Verdict::Danger);
    }

    #[test]
    fn reads_real_memory() {
        let m = check();
        assert!(m.total_gb > 0.5, "total looks wrong: {}", m.total_gb);
        assert!(m.used_pct > 0.0 && m.used_pct <= 100.0, "pct: {}", m.used_pct);
        assert!(m.available_gb <= m.total_gb);
        // Fine must never carry a scary message.
        if m.verdict == Verdict::Fine {
            assert!(m.message.is_empty());
        } else {
            assert!(!m.message.is_empty(), "a warning must explain itself");
        }
    }
}
