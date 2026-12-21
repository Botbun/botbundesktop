//! A hash-chained, append-only record of everything the agent did.
//!
//! The fill log in SQLite answers "what happened" for as long as nobody edits
//! it. `UPDATE fills SET reason = ...` leaves no trace, which is fine for a
//! convenience log and not fine for the record of why money moved.
//!
//! The construction is from HKUDS/Vibe-Trading's `governance/ledger.py`: every
//! record carries its position, the **previous record's hash**, and a hash over
//! both plus its own payload. Because each hash folds in its predecessor's,
//! editing or deleting any earlier record breaks the hash of every record after
//! it. That propagation — not a per-line checksum — is what makes tampering
//! detectable: a forger must rewrite the entire tail, and `verify` walks it.
//!
//! ## What this is not
//!
//! It is not a defence against someone who can rewrite the whole file, and it
//! makes no attempt to be. Nothing stored locally can be. What it gives you is
//! that **quiet, selective edits are impossible** — you cannot change one
//! reason, one price, or one timestamp and leave the rest standing. Detection,
//! not prevention, and that is the honest claim.
//!
//! ## Durability
//!
//! Every append is fsynced. A log that loses its last record in a crash is
//! missing exactly the record you most want after a crash.

use alloy::primitives::keccak256;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

const FILENAME: &str = "ledger.jsonl";

/// The `prev_hash` of the first record. Sixty-four zeros — a value no keccak
/// output will collide with in practice, and one that reads unmistakably as
/// "nothing came before this".
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// 1-based position in the chain.
    pub seq: u64,
    /// Unix seconds.
    pub ts: i64,
    /// What kind of event: `"fill"`, `"refusal"`, `"approval"`, `"halt"`, …
    pub kind: String,
    /// The event itself.
    pub payload: serde_json::Value,
    pub prev_hash: String,
    /// keccak256 over seq, ts, kind, payload and prev_hash.
    pub hash: String,
}

pub fn path(app_data: &Path) -> PathBuf {
    app_data.join(FILENAME)
}

/// Compute a record's hash from its own fields.
///
/// The pre-image is built by hand rather than by serialising the struct,
/// because a struct's serialisation would include `hash` itself and because
/// field order must never drift with a refactor. Fields are separated by a
/// newline, which cannot appear in the hex or the integers, so no field can be
/// made to look like the start of the next.
fn compute_hash(seq: u64, ts: i64, kind: &str, payload: &serde_json::Value, prev: &str) -> String {
    let pre = format!(
        "{seq}\n{ts}\n{kind}\n{}\n{prev}",
        serde_json::to_string(payload).unwrap_or_default()
    );
    format!("{:x}", keccak256(pre.as_bytes()))
}

/// Read the last record, to find the sequence and hash to chain onto.
///
/// Reads the whole file, which is fine at this scale — a busy strategy writes a
/// few hundred records a day, and correctness beats an incremental index that
/// could disagree with the file.
fn tail(app_data: &Path) -> Option<Record> {
    let body = std::fs::read_to_string(path(app_data)).ok()?;
    body.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| serde_json::from_str(l).ok())
}

/// Append an event.
///
/// Returns the record as written, so a caller can log or display its hash.
pub fn append(
    app_data: &Path,
    kind: &str,
    payload: serde_json::Value,
    ts: i64,
) -> Result<Record, String> {
    std::fs::create_dir_all(app_data).ok();

    let prev = tail(app_data);
    let seq = prev.as_ref().map_or(1, |r| r.seq + 1);
    let prev_hash = prev.map_or_else(|| GENESIS.to_string(), |r| r.hash);

    let hash = compute_hash(seq, ts, kind, &payload, &prev_hash);
    let record = Record {
        seq,
        ts,
        kind: kind.to_string(),
        payload,
        prev_hash,
        hash,
    };

    let line = serde_json::to_string(&record).map_err(|e| e.to_string())?;

    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path(app_data))
        .map_err(|e| format!("Could not open the ledger: {e}"))?;
    writeln!(f, "{line}").map_err(|e| format!("Could not write to the ledger: {e}"))?;
    // A ledger that loses its last record in a crash is missing exactly the
    // record you most want afterwards.
    f.sync_all().map_err(|e| format!("Could not flush the ledger: {e}"))?;

    Ok(record)
}

/// What a verification found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Integrity {
    /// Every record checks out. Carries how many there were.
    Intact { records: u64 },
    /// The chain breaks. Carries where and why, in the user's words.
    Broken { at_seq: u64, reason: String },
}

impl Integrity {
    pub fn ok(&self) -> bool {
        matches!(self, Integrity::Intact { .. })
    }

    pub fn summary(&self) -> String {
        match self {
            Integrity::Intact { records: 0 } => "The log is empty.".into(),
            Integrity::Intact { records } => {
                format!("All {records} records verified — nothing has been altered.")
            }
            Integrity::Broken { at_seq, reason } => {
                format!("The log has been altered at record {at_seq}: {reason}")
            }
        }
    }
}

/// Walk the chain and check every link.
pub fn verify(app_data: &Path) -> Integrity {
    let body = match std::fs::read_to_string(path(app_data)) {
        Ok(b) => b,
        // No file is not a broken chain — it is a chain with nothing in it.
        Err(_) => return Integrity::Intact { records: 0 },
    };

    let mut expected_seq = 1u64;
    let mut expected_prev = GENESIS.to_string();
    let mut count = 0u64;

    for line in body.lines().filter(|l| !l.trim().is_empty()) {
        let r: Record = match serde_json::from_str(line) {
            Ok(r) => r,
            Err(e) => {
                return Integrity::Broken {
                    at_seq: expected_seq,
                    reason: format!("a record could not be read ({e})"),
                }
            }
        };

        if r.seq != expected_seq {
            // A gap means a record was deleted; a repeat means one was
            // inserted. Both are the same answer to the user.
            return Integrity::Broken {
                at_seq: expected_seq,
                reason: format!("expected record {expected_seq} but found {}", r.seq),
            };
        }
        if r.prev_hash != expected_prev {
            return Integrity::Broken {
                at_seq: r.seq,
                reason: "it does not follow on from the record before it".into(),
            };
        }

        let recomputed = compute_hash(r.seq, r.ts, &r.kind, &r.payload, &r.prev_hash);
        if recomputed != r.hash {
            return Integrity::Broken {
                at_seq: r.seq,
                reason: "its contents no longer match its own signature".into(),
            };
        }

        expected_prev = r.hash;
        expected_seq += 1;
        count += 1;
    }

    Integrity::Intact { records: count }
}

/// The most recent records, newest first, for display.
pub fn recent(app_data: &Path, limit: usize) -> Vec<Record> {
    let Ok(body) = std::fs::read_to_string(path(app_data)) else {
        return Vec::new();
    };
    let mut out: Vec<Record> = body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    out.reverse();
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("botbun_ledger_{tag}"));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_raw(d: &Path, records: &[Record]) {
        let body: String = records
            .iter()
            .map(|r| serde_json::to_string(r).unwrap() + "\n")
            .collect();
        std::fs::write(path(d), body).unwrap();
    }

    #[test]
    fn an_empty_ledger_is_intact() {
        let d = dir("empty");
        assert_eq!(verify(&d), Integrity::Intact { records: 0 });
        assert!(verify(&d).ok());
        assert!(recent(&d, 10).is_empty());
    }

    #[test]
    fn the_first_record_chains_from_genesis() {
        let d = dir("genesis");
        let r = append(&d, "fill", json!({"side": "buy"}), 1000).unwrap();
        assert_eq!(r.seq, 1);
        assert_eq!(r.prev_hash, GENESIS);
        assert_eq!(r.hash.len(), 64);
    }

    #[test]
    fn records_chain_onto_one_another() {
        let d = dir("chain");
        let a = append(&d, "fill", json!({"n": 1}), 1000).unwrap();
        let b = append(&d, "fill", json!({"n": 2}), 1001).unwrap();
        let c = append(&d, "refusal", json!({"n": 3}), 1002).unwrap();

        assert_eq!(b.prev_hash, a.hash);
        assert_eq!(c.prev_hash, b.hash);
        assert_eq!((a.seq, b.seq, c.seq), (1, 2, 3));
        assert!(verify(&d).ok());
    }

    /// The property the whole module exists for: change one field of one
    /// record and the ledger says so.
    #[test]
    fn editing_a_record_is_detected() {
        let d = dir("edit");
        append(&d, "fill", json!({"price": 100.0}), 1000).unwrap();
        append(&d, "fill", json!({"price": 200.0}), 1001).unwrap();
        append(&d, "fill", json!({"price": 300.0}), 1002).unwrap();
        assert!(verify(&d).ok());

        // Rewrite the middle record's payload, leaving its hash alone —
        // the naive forgery.
        let body = std::fs::read_to_string(path(&d)).unwrap();
        let tampered = body.replace("\"price\":200.0", "\"price\":999.0");
        assert_ne!(tampered, body, "the test must actually change something");
        std::fs::write(path(&d), tampered).unwrap();

        match verify(&d) {
            Integrity::Broken { at_seq, reason } => {
                assert_eq!(at_seq, 2);
                assert!(reason.contains("no longer match"), "got: {reason}");
            }
            other => panic!("tampering went undetected: {other:?}"),
        }
    }

    /// The sophisticated forgery: recompute the edited record's own hash so it
    /// is self-consistent. The chain still catches it, because the NEXT record
    /// commits to the old hash.
    #[test]
    fn re_signing_an_edited_record_still_breaks_the_chain() {
        let d = dir("resign");
        append(&d, "fill", json!({"price": 100.0}), 1000).unwrap();
        append(&d, "fill", json!({"price": 200.0}), 1001).unwrap();
        append(&d, "fill", json!({"price": 300.0}), 1002).unwrap();

        let body = std::fs::read_to_string(path(&d)).unwrap();
        let mut records: Vec<Record> =
            body.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

        // Edit record 2 and re-sign it properly.
        records[1].payload = json!({"price": 999.0});
        records[1].hash = compute_hash(
            records[1].seq,
            records[1].ts,
            &records[1].kind,
            &records[1].payload,
            &records[1].prev_hash,
        );
        write_raw(&d, &records);

        match verify(&d) {
            Integrity::Broken { at_seq, reason } => {
                assert_eq!(at_seq, 3, "record 3 still points at the ORIGINAL record 2");
                assert!(reason.contains("does not follow on"), "got: {reason}");
            }
            other => panic!("a re-signed forgery went undetected: {other:?}"),
        }
    }

    /// Rewriting the entire tail is the only forgery that works — and this test
    /// documents that limit honestly rather than pretending otherwise.
    #[test]
    fn rewriting_the_whole_tail_is_not_detectable_and_that_is_the_stated_limit() {
        let d = dir("wholetail");
        append(&d, "fill", json!({"price": 100.0}), 1000).unwrap();
        append(&d, "fill", json!({"price": 200.0}), 1001).unwrap();

        let body = std::fs::read_to_string(path(&d)).unwrap();
        let mut records: Vec<Record> =
            body.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

        // Re-sign every record from the edit onwards.
        records[1].payload = json!({"price": 999.0});
        let mut prev = records[0].hash.clone();
        for r in records.iter_mut().skip(1) {
            r.prev_hash = prev.clone();
            r.hash = compute_hash(r.seq, r.ts, &r.kind, &r.payload, &r.prev_hash);
            prev = r.hash.clone();
        }
        write_raw(&d, &records);

        assert!(
            verify(&d).ok(),
            "a full rewrite verifies — detection, not prevention, is the claim"
        );
    }

    #[test]
    fn deleting_a_record_is_detected() {
        let d = dir("delete");
        for i in 1..=4 {
            append(&d, "fill", json!({"n": i}), 1000 + i).unwrap();
        }

        let body = std::fs::read_to_string(path(&d)).unwrap();
        let kept: Vec<&str> = body
            .lines()
            .enumerate()
            .filter(|(i, _)| *i != 1) // drop record 2
            .map(|(_, l)| l)
            .collect();
        std::fs::write(path(&d), kept.join("\n") + "\n").unwrap();

        match verify(&d) {
            Integrity::Broken { at_seq, reason } => {
                assert_eq!(at_seq, 2);
                assert!(reason.contains("expected record 2 but found 3"), "got: {reason}");
            }
            other => panic!("a deletion went undetected: {other:?}"),
        }
    }

    #[test]
    fn truncating_the_end_is_not_an_error() {
        // Losing the tail is data loss, not tampering — the remaining chain is
        // still internally consistent and must verify.
        let d = dir("truncate");
        for i in 1..=4 {
            append(&d, "fill", json!({"n": i}), 1000 + i).unwrap();
        }
        let body = std::fs::read_to_string(path(&d)).unwrap();
        let head: Vec<&str> = body.lines().take(2).collect();
        std::fs::write(path(&d), head.join("\n") + "\n").unwrap();

        assert_eq!(verify(&d), Integrity::Intact { records: 2 });
    }

    #[test]
    fn a_corrupt_line_is_reported_rather_than_skipped() {
        let d = dir("corrupt");
        append(&d, "fill", json!({"n": 1}), 1000).unwrap();
        let mut body = std::fs::read_to_string(path(&d)).unwrap();
        body.push_str("this is not json\n");
        std::fs::write(path(&d), body).unwrap();

        match verify(&d) {
            Integrity::Broken { reason, .. } => assert!(reason.contains("could not be read")),
            other => panic!("a corrupt line must not be silently skipped: {other:?}"),
        }
    }

    #[test]
    fn appending_survives_a_restart() {
        // A second append with no in-memory state must still chain correctly —
        // the sequence comes from the file, not from a counter.
        let d = dir("restart");
        let a = append(&d, "fill", json!({"n": 1}), 1000).unwrap();
        let b = append(&d, "fill", json!({"n": 2}), 1001).unwrap();
        assert_eq!(b.prev_hash, a.hash);
        assert_eq!(b.seq, 2);
    }

    #[test]
    fn recent_returns_newest_first_and_respects_its_limit() {
        let d = dir("recent");
        for i in 1..=10 {
            append(&d, "fill", json!({"n": i}), 1000 + i).unwrap();
        }
        let r = recent(&d, 3);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].seq, 10, "newest first");
        assert_eq!(r[2].seq, 8);
        assert_eq!(recent(&d, 100).len(), 10, "asking for more than exists is fine");
    }

    #[test]
    fn the_hash_covers_every_field_that_matters() {
        let base = compute_hash(1, 1000, "fill", &json!({"a": 1}), GENESIS);
        assert_ne!(base, compute_hash(2, 1000, "fill", &json!({"a": 1}), GENESIS), "seq");
        assert_ne!(base, compute_hash(1, 1001, "fill", &json!({"a": 1}), GENESIS), "ts");
        assert_ne!(base, compute_hash(1, 1000, "refusal", &json!({"a": 1}), GENESIS), "kind");
        assert_ne!(base, compute_hash(1, 1000, "fill", &json!({"a": 2}), GENESIS), "payload");
        assert_ne!(base, compute_hash(1, 1000, "fill", &json!({"a": 1}), "ff"), "prev_hash");
    }

    /// Field separation: no combination of field values may produce the same
    /// pre-image as a different combination.
    #[test]
    fn fields_cannot_be_run_together_to_forge_a_hash() {
        // "fill" + payload {"a":1} must not collide with a kind that swallows
        // the boundary.
        let a = compute_hash(1, 1000, "fill", &json!({"a": 1}), GENESIS);
        let b = compute_hash(1, 1000, "fill\n{\"a\":1}", &json!(null), GENESIS);
        assert_ne!(a, b);
    }

    #[test]
    fn the_summary_says_what_happened_in_plain_words() {
        let d = dir("summary");
        assert!(verify(&d).summary().contains("empty"));
        append(&d, "fill", json!({"n": 1}), 1000).unwrap();
        assert!(verify(&d).summary().contains("nothing has been altered"));
    }
}
