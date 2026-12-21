//! The kill switch. A file, not a flag.
//!
//! Stopping a strategy today means setting `running = 0` in SQLite, which
//! requires the app to be responsive enough to serve the command. That is
//! exactly the condition you cannot rely on when you most want to stop —
//! the UI wedged, a loop spinning, the database locked behind something slow.
//!
//! The idea is lifted from HKUDS/Vibe-Trading's `halt.py`, and their framing is
//! the right one: enforcement lives at the filesystem layer, **independent of
//! the application cooperating**. The check runs before every decision, so a
//! halt takes effect even if everything above it is stuck.
//!
//! Two consequences follow from "the file's existence is the halt":
//!
//!   * **Anyone can trip it without the app.** `type nul > HALT` in a terminal,
//!     a scheduled task, an external watchdog, a colleague over remote desktop.
//!     No API, no credentials, no running process required.
//!   * **Malformed contents still count.** The JSON inside is attribution —
//!     who tripped it and why — and nothing more. A truncated write, a
//!     half-flushed file, a zero-byte file left by a crash: all halted. Parsing
//!     is never allowed to decide whether trading stops, because a parser that
//!     can fail closed can also fail open.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FILENAME: &str = "HALT";

/// Why trading is stopped, when it can be read.
///
/// Every field is optional in effect: a halt with no readable metadata is still
/// a halt, and `read` returns `None` for the metadata while `is_halted` keeps
/// returning true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trip {
    pub tripped_at: String,
    /// Who tripped it: `"user"`, `"file"` (someone touched it by hand),
    /// `"watchdog"`, or whatever an external tool wrote.
    pub by: String,
    pub reason: String,
}

/// Where the sentinel lives. Directly in the app data directory, so it is easy
/// for a person to find and delete without the app.
pub fn path(app_data: &Path) -> PathBuf {
    app_data.join(FILENAME)
}

/// Is trading halted?
///
/// The only question that matters, and it is answered by `exists()` alone. No
/// parsing, no reading, no chance of an error path deciding trading may
/// continue.
pub fn is_halted(app_data: &Path) -> bool {
    path(app_data).exists()
}

/// Trip the kill switch.
///
/// Writing the file is what halts; the metadata is written into it for the
/// audit trail. If the metadata cannot be serialised the file is still created
/// empty, because the halt matters and the explanation does not.
pub fn trip(app_data: &Path, by: &str, reason: &str) -> Result<(), String> {
    std::fs::create_dir_all(app_data).ok();

    let t = Trip {
        tripped_at: chrono::Utc::now().to_rfc3339(),
        by: by.to_string(),
        reason: reason.to_string(),
    };
    let body = serde_json::to_string_pretty(&t).unwrap_or_default();

    std::fs::write(path(app_data), body)
        .map_err(|e| format!("Could not create the halt file: {e}"))
}

/// Clear the halt. Deliberately a separate, explicit action — nothing in the
/// trading path may ever call this, or a halt could be undone by the very loop
/// it was meant to stop.
pub fn clear(app_data: &Path) -> Result<(), String> {
    let p = path(app_data);
    if !p.exists() {
        return Ok(());
    }
    std::fs::remove_file(&p).map_err(|e| format!("Could not clear the halt: {e}"))
}

/// Read the attribution, if there is any that parses.
///
/// `None` means "halted, but we cannot say by whom" — never "not halted".
/// Callers must use `is_halted` for that question.
pub fn read(app_data: &Path) -> Option<Trip> {
    let body = std::fs::read_to_string(path(app_data)).ok()?;
    serde_json::from_str(&body).ok()
}

/// What the UI shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub halted: bool,
    /// `None` when not halted, or when the file exists but says nothing
    /// readable.
    pub trip: Option<Trip>,
    /// The full path, so the user can find and delete the file themselves.
    pub file: String,
}

pub fn status(app_data: &Path) -> Status {
    Status {
        halted: is_halted(app_data),
        trip: read(app_data),
        file: path(app_data).display().to_string(),
    }
}

/// The sentence shown wherever a halt blocks something.
pub fn explain(app_data: &Path) -> Option<String> {
    if !is_halted(app_data) {
        return None;
    }
    Some(match read(app_data) {
        Some(t) if !t.reason.trim().is_empty() => {
            format!("Trading is halted — {} (stopped by {}, {}).", t.reason, t.by, t.tripped_at)
        }
        Some(t) => format!("Trading is halted (stopped by {}, {}).", t.by, t.tripped_at),
        None => format!(
            "Trading is halted. Delete {} to resume.",
            path(app_data).display()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        // A unique directory per test: these all create and delete the same
        // filename, and cargo runs them in parallel.
        let d = std::env::temp_dir().join(format!("botbun_halt_{tag}"));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_is_halted_by_default() {
        let d = dir("default");
        assert!(!is_halted(&d));
        assert!(explain(&d).is_none());
        assert!(!status(&d).halted);
    }

    #[test]
    fn tripping_halts_and_clearing_resumes() {
        let d = dir("cycle");
        trip(&d, "user", "stepping away for the weekend").unwrap();
        assert!(is_halted(&d));

        clear(&d).unwrap();
        assert!(!is_halted(&d), "clearing must actually resume trading");
    }

    #[test]
    fn the_reason_survives_for_the_audit_trail() {
        let d = dir("reason");
        trip(&d, "user", "market looks wrong").unwrap();

        let t = read(&d).unwrap();
        assert_eq!(t.by, "user");
        assert_eq!(t.reason, "market looks wrong");
        assert!(!t.tripped_at.is_empty());
        assert!(explain(&d).unwrap().contains("market looks wrong"));
    }

    /// The whole point of a file sentinel: someone can stop the bot without the
    /// app running, without an API, without credentials.
    #[test]
    fn a_file_created_by_hand_halts_trading() {
        let d = dir("byhand");
        std::fs::write(path(&d), "").unwrap();
        assert!(is_halted(&d), "an empty file touched by a human is a halt");
        assert!(explain(&d).is_some());
    }

    /// Fail-closed, stated as bluntly as it deserves. A parser must never be
    /// able to decide that trading may continue.
    #[test]
    fn unreadable_contents_still_halt() {
        let d = dir("garbage");
        for body in ["", "not json at all", "{\"partial\": ", "\0\0\0", "{}"] {
            std::fs::write(path(&d), body).unwrap();
            assert!(
                is_halted(&d),
                "a halt file containing {body:?} must still halt trading"
            );
            assert!(explain(&d).is_some(), "and must still explain itself");
        }
    }

    #[test]
    fn unreadable_metadata_reads_as_none_not_as_not_halted() {
        let d = dir("nometa");
        std::fs::write(path(&d), "corrupt").unwrap();
        assert!(read(&d).is_none(), "metadata is unavailable");
        assert!(is_halted(&d), "but the halt is not in doubt");
        // And the message must tell the user how to get out of it.
        assert!(explain(&d).unwrap().contains("Delete"));
    }

    #[test]
    fn clearing_when_not_halted_is_not_an_error() {
        let d = dir("clearnoop");
        assert!(clear(&d).is_ok(), "clearing twice must be harmless");
        assert!(clear(&d).is_ok());
    }

    #[test]
    fn tripping_twice_replaces_the_reason() {
        let d = dir("retrip");
        trip(&d, "user", "first").unwrap();
        trip(&d, "watchdog", "second").unwrap();
        let t = read(&d).unwrap();
        assert_eq!(t.reason, "second");
        assert_eq!(t.by, "watchdog");
    }

    /// The status must name the file, or a user cannot clear a halt whose
    /// origin they do not recognise.
    #[test]
    fn the_status_names_the_file_so_it_can_be_found() {
        let d = dir("status");
        trip(&d, "user", "testing").unwrap();
        let s = status(&d);
        assert!(s.halted);
        assert!(s.file.ends_with("HALT"));
        assert!(s.trip.is_some());
    }

    /// Trips into a directory that does not exist yet must still work — the
    /// halt cannot depend on setup having run.
    #[test]
    fn tripping_creates_the_directory_if_needed() {
        let d = std::env::temp_dir().join("botbun_halt_fresh").join("nested");
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
        trip(&d, "user", "cold start").unwrap();
        assert!(is_halted(&d));
    }
}
