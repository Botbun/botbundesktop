//! The documents the user is asked to accept, and the record that they did.
//!
//! Both are compiled into the binary rather than fetched. A local-first app
//! that had to reach a website before it could show you its terms would be
//! contradicting the first clause of them, and a user with no connection could
//! not get past the first screen.
//!
//! The record is a version, a timestamp and the SHA-256 of each document as it
//! was on screen. The version alone is not enough: a document edited without a
//! version bump would leave a record claiming the user accepted text they never
//! saw, and there would be no way to tell from the record that it had happened.
//! The hash makes that detectable.

use alloy::primitives::keccak256;
use rusqlite::Connection;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db;

/// Bump when a change is material enough to ask everybody again.
///
/// Not on a typo. The spec is explicit that minor copy and formatting changes
/// should not interrupt people, and an app that demands re-acceptance over a
/// comma teaches them to click through without reading — which costs more than
/// the correction was worth.
pub const TERMS_VERSION: &str = "3.1";
pub const PRIVACY_VERSION: &str = "2.2";

pub const TERMS: &str = include_str!("../legal/terms-of-use.md");
/// The licence the Terms name.
///
/// Compiled in rather than linked to. Clause 13 says the text is included with
/// the Software, and a clause that points at a file which is not there is the
/// kind of claim that makes the rest of the document worth less.
///
/// The path leaves the crate on purpose: the licence belongs at the root of
/// the repository, where every tool that looks for one looks, and a second
/// copy beside this file would be a second copy to drift.
pub const LICENSE: &str = include_str!("../../LICENSE");
pub const PRIVACY: &str = include_str!("../legal/privacy-policy.md");

/// Lower-case hex SHA-256 of the raw file, which is what goes in the record.
pub fn digest(body: &str) -> String {
    Sha256::digest(body.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// When each version took effect. Part of the canonical form, so a document
/// re-dated is a different document even if not a word of it changed.
pub const TERMS_EFFECTIVE: &str = "2026-12-13";
pub const PRIVACY_EFFECTIVE: &str = "2026-12-13";

/// The canonical form of a document: the thing that actually gets hashed.
///
/// Not the markdown file, and emphatically not a PDF. A PDF carries a producer
/// string, a creation date and an xref table, so the same words exported twice
/// hash differently — which makes the hash useless for the one job it has.
/// This is compact JSON with a fixed field order, and serde follows the
/// declaration order of the struct, so the same document always produces the
/// same bytes on any machine.
#[derive(Serialize)]
struct Canonical<'a> {
    title: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    version: &'a str,
    #[serde(rename = "effectiveDate")]
    effective_date: &'a str,
    content: &'a str,
}

pub fn canonical(kind: &str, title: &str, version: &str, effective: &str, body: &str) -> String {
    serde_json::to_string(&Canonical {
        title,
        kind,
        version,
        effective_date: effective,
        content: body,
    })
    .unwrap_or_default()
}

/// Lower-case hex keccak256, with no `0x`.
///
/// Used for the canonical form of each document and for the record hash. The
/// SHA-256 of the file stays beside it: that is the one a person can check by
/// hand against the text they read.
pub fn keccak_hex(bytes: &[u8]) -> String {
    format!("{:x}", keccak256(bytes))
}

#[derive(Serialize)]
pub struct Document {
    pub id: &'static str,
    pub title: &'static str,
    pub version: &'static str,
    pub body: &'static str,
    /// SHA-256 of the file as shipped. What the local acceptance record holds.
    pub sha256: String,
    /// TERMS or PRIVACY; empty for a document nobody is asked to accept.
    pub kind: &'static str,
    pub effective_date: &'static str,
    /// keccak256 of the canonical JSON, which goes into the record hash.
    pub keccak256: String,
}

pub fn documents() -> Vec<Document> {
    vec![
        Document {
            id: "terms",
            title: "Terms of Use",
            version: TERMS_VERSION,
            body: TERMS,
            sha256: digest(TERMS),
            kind: "TERMS",
            effective_date: TERMS_EFFECTIVE,
            keccak256: keccak_hex(
                canonical("TERMS", "BotBun Terms of Use", TERMS_VERSION, TERMS_EFFECTIVE, TERMS)
                    .as_bytes(),
            ),
        },
        Document {
            id: "privacy",
            title: "Privacy & Local Data Policy",
            version: PRIVACY_VERSION,
            body: PRIVACY,
            sha256: digest(PRIVACY),
            kind: "PRIVACY",
            effective_date: PRIVACY_EFFECTIVE,
            keccak256: keccak_hex(
                canonical(
                    "PRIVACY",
                    "BotBun Privacy & Local Data Policy",
                    PRIVACY_VERSION,
                    PRIVACY_EFFECTIVE,
                    PRIVACY,
                )
                .as_bytes(),
            ),
        },
        // Readable, but not something to agree to: the MIT licence grants
        // rights rather than asking for them, and putting a checkbox beside it
        // would misrepresent what it is.
        Document {
            id: "license",
            title: "MIT License",
            version: "MIT",
            body: LICENSE,
            sha256: digest(LICENSE),
            kind: "",
            effective_date: "",
            keccak256: String::new(),
        },
    ]
}

#[derive(Serialize)]
pub struct Acceptance {
    /// Whether the versions on this build are the versions that were accepted.
    pub accepted: bool,
    pub terms_version: String,
    pub privacy_version: String,
    /// Unix seconds, or 0 if nothing has been accepted.
    pub at: i64,
    /// True when a record exists but names an older version — the user has
    /// accepted before and is being asked again, which reads differently on
    /// screen from being asked for the first time.
    pub superseded: bool,
}

/// Which build was running when the user agreed.
///
/// Part of the record because "which words were on screen" is answered by the
/// hash, and "which program put them there" is not. A signed release plus a
/// build number plus a document hash is the whole of what happened.
pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// A random identifier for this installation, made once.
///
/// Not an identity and not sent anywhere. It is here so that an acceptance
/// record says which installation accepted, which is what makes a copied
/// database distinguishable from the machine it was copied from. Random
/// because anything derived from the hardware would be a fingerprint, and a
/// privacy policy that promises not to build one should not have the app
/// building one for its own paperwork.
pub fn installation_id(conn: &Connection) -> String {
    let existing = db::get_setting(conn, "installation_id", "");
    if !existing.trim().is_empty() {
        return existing;
    }
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = db::set_setting(conn, "installation_id", &id);
    id
}

/// A hash over the acceptance record itself.
///
/// Tamper-evidence for the local half of the proof: the individual fields can
/// each be edited in the database, but not without this stopping agreeing with
/// them. It is not tamper-*proof* — anyone who can edit the row can recompute
/// this — and the point is only that it cannot happen silently or by accident.
pub fn acceptance_hash(
    terms_keccak: &str,
    privacy_keccak: &str,
    accepted_at: i64,
    app_version: &str,
    installation_id: &str,
) -> String {
    let joined = format!(
        "{terms_keccak}|{privacy_keccak}|{accepted_at}|{app_version}|{installation_id}"
    );
    keccak_hex(joined.as_bytes())
}

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    // The first version of this table held one row, replaced on each
    // acceptance. That records what is in force and throws away the fact that
    // somebody agreed to 1.0 before they agreed to 1.1 — which is the part of
    // a consent record worth keeping. Anyone already carrying the old table
    // keeps their row; it becomes the first entry of the history.
    let existing: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'legal_acceptance'",
            [],
            |r| r.get(0),
        )
        .ok();
    let single_row = existing.map(|s| s.contains("CHECK (id = 1)")).unwrap_or(false);
    if single_row {
        conn.execute_batch("ALTER TABLE legal_acceptance RENAME TO legal_acceptance_v1;")?;
    }

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS legal_acceptance (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            terms_version TEXT NOT NULL,
            terms_sha256 TEXT NOT NULL,
            privacy_version TEXT NOT NULL,
            privacy_sha256 TEXT NOT NULL,
            app_version TEXT NOT NULL DEFAULT '',
            accepted_at INTEGER NOT NULL
        );",
    )?;

    // Added after the table shipped, so they arrive by ALTER rather than in
    // the CREATE above — an existing row keeps its acceptance and simply has
    // empty hashes, which is true: it was recorded before they existed.
    //
    // Records from earlier builds may also carry chain_id, registry,
    // terms_doc_id and privacy_doc_id columns. They are left in place and no
    // longer written.
    for column in [
        "terms_keccak TEXT NOT NULL DEFAULT ''",
        "privacy_keccak TEXT NOT NULL DEFAULT ''",
        "installation_id TEXT NOT NULL DEFAULT ''",
        "acceptance_hash TEXT NOT NULL DEFAULT ''",
    ] {
        // Already-present columns come back as an error that is the expected
        // outcome on every run after the first.
        let _ = conn.execute(&format!("ALTER TABLE legal_acceptance ADD COLUMN {column}"), []);
    }

    if single_row {
        conn.execute_batch(
            "INSERT INTO legal_acceptance
                (terms_version, terms_sha256, privacy_version, privacy_sha256,
                 app_version, accepted_at)
             SELECT terms_version, terms_sha256, privacy_version, privacy_sha256,
                    '', accepted_at
             FROM legal_acceptance_v1;
             DROP TABLE legal_acceptance_v1;",
        )?;
    }
    Ok(())
}

/// One entry of the history, newest first when listed.
#[derive(Serialize)]
pub struct Entry {
    pub terms_version: String,
    pub terms_sha256: String,
    pub privacy_version: String,
    pub privacy_sha256: String,
    pub app_version: String,
    pub at: i64,
    /// Whether the text hashed here is the text this build carries. False on
    /// an older entry, which is expected and is the point of keeping it.
    pub matches_build: bool,
    /// The canonical hashes. Empty on an entry written before builds recorded
    /// them.
    pub terms_keccak: String,
    pub privacy_keccak: String,
    pub installation_id: String,
    /// Whether the stored record hash still agrees with the fields beside it.
    /// `None` when the entry predates the hash and there is nothing to check.
    pub intact: Option<bool>,
}

/// Every acceptance ever recorded on this machine, newest first.
pub fn history(conn: &Connection) -> Vec<Entry> {
    let _ = ensure_schema(conn);
    let Ok(mut q) = conn.prepare(
        "SELECT terms_version, terms_sha256, privacy_version, privacy_sha256,
                app_version, accepted_at, terms_keccak, privacy_keccak,
                installation_id, acceptance_hash
         FROM legal_acceptance ORDER BY accepted_at DESC, id DESC",
    ) else {
        return Vec::new();
    };
    let rows = q.query_map([], |r| {
        let tv: String = r.get(0)?;
        let th: String = r.get(1)?;
        let pv: String = r.get(2)?;
        let ph: String = r.get(3)?;
        let app: String = r.get(4)?;
        let at: i64 = r.get(5)?;
        let tk: String = r.get(6)?;
        let pk: String = r.get(7)?;
        let install: String = r.get(8)?;
        let stored: String = r.get(9)?;
        Ok(Entry {
            matches_build: th == digest(TERMS) && ph == digest(PRIVACY),
            intact: if stored.is_empty() {
                None
            } else {
                Some(stored == acceptance_hash(&tk, &pk, at, &app, &install))
            },
            terms_version: tv,
            terms_sha256: th,
            privacy_version: pv,
            privacy_sha256: ph,
            app_version: app,
            at,
            terms_keccak: tk,
            privacy_keccak: pk,
            installation_id: install,
        })
    });
    match rows {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

pub fn state(conn: &Connection) -> Acceptance {
    let _ = ensure_schema(conn);
    // The most recent entry is the one in force. Earlier ones stay where they
    // are: what somebody agreed to in March is not untrue in April.
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT terms_version, privacy_version, accepted_at
             FROM legal_acceptance ORDER BY accepted_at DESC, id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();

    match row {
        Some((t, p, at)) => Acceptance {
            accepted: t == TERMS_VERSION && p == PRIVACY_VERSION,
            superseded: t != TERMS_VERSION || p != PRIVACY_VERSION,
            terms_version: t,
            privacy_version: p,
            at,
        },
        None => Acceptance {
            accepted: false,
            superseded: false,
            terms_version: String::new(),
            privacy_version: String::new(),
            at: 0,
        },
    }
}

/// Append an acceptance. Never overwrites an earlier one.
///
/// A consent record that keeps only the latest agreement cannot answer the
/// question it exists for — what was agreed, when, and to which words. Each
/// entry stands on its own: the versions, the hash of each document as it was
/// shown, the build that showed it, and the time.
pub fn accept(conn: &Connection, now: i64) -> Result<(), String> {
    ensure_schema(conn).map_err(|e| e.to_string())?;

    // The keccak of the canonical form, recorded beside the SHA-256 of the file
    // rather than instead of it: the file hash is what the user can check by
    // hand against the text they read, and the canonical form also covers the
    // title, version and effective date.
    let docs = documents();
    let terms_keccak =
        docs.iter().find(|d| d.id == "terms").map(|d| d.keccak256.clone()).unwrap_or_default();
    let privacy_keccak =
        docs.iter().find(|d| d.id == "privacy").map(|d| d.keccak256.clone()).unwrap_or_default();
    let install = installation_id(conn);
    let record_hash =
        acceptance_hash(&terms_keccak, &privacy_keccak, now, app_version(), &install);

    conn.execute(
        "INSERT INTO legal_acceptance
            (terms_version, terms_sha256, privacy_version, privacy_sha256,
             app_version, accepted_at, terms_keccak, privacy_keccak,
             installation_id, acceptance_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            TERMS_VERSION,
            digest(TERMS),
            PRIVACY_VERSION,
            digest(PRIVACY),
            app_version(),
            now,
            terms_keccak,
            privacy_keccak,
            install,
            record_hash
        ],
    )
    .map_err(|e| e.to_string())?;
    // Mirrored into settings so the existing setup summary can show it without
    // learning about a second table.
    let _ = db::set_setting(conn, "legal_accepted_at", &now.to_string());
    Ok(())
}

/// Does the document on this build still match what was accepted?
///
/// Answers the case the version number cannot: text edited in place, with the
/// version left alone. Used by the acceptance record's own audit, not to block
/// anybody — a mismatch means the record is stale, which is worth knowing and
/// is not the user's fault.
pub fn record_matches_build(conn: &Connection) -> Option<bool> {
    let _ = ensure_schema(conn);
    conn.query_row(
        "SELECT terms_sha256, privacy_sha256
         FROM legal_acceptance ORDER BY accepted_at DESC, id DESC LIMIT 1",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
    .ok()
    .map(|(t, p)| t == digest(TERMS) && p == digest(PRIVACY))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        c
    }

    #[test]
    fn nothing_is_accepted_until_it_is() {
        let c = blank();
        let s = state(&c);
        assert!(!s.accepted);
        assert!(!s.superseded);
        assert_eq!(s.at, 0);
    }

    #[test]
    fn accepting_records_the_versions_and_the_time() {
        let c = blank();
        accept(&c, 1_700_000_000).unwrap();
        let s = state(&c);
        assert!(s.accepted);
        assert!(!s.superseded);
        assert_eq!(s.terms_version, TERMS_VERSION);
        assert_eq!(s.privacy_version, PRIVACY_VERSION);
        assert_eq!(s.at, 1_700_000_000);
    }

    #[test]
    fn a_newer_version_supersedes_the_record_rather_than_erasing_it() {
        // Somebody who accepted 1.0 and is met with 1.1 has accepted before.
        // That is a different screen from a first run, so the state says so
        // instead of being indistinguishable from never having agreed.
        let c = blank();
        ensure_schema(&c).unwrap();
        c.execute(
            "INSERT INTO legal_acceptance
                (terms_version, terms_sha256, privacy_version, privacy_sha256,
                 app_version, accepted_at)
             VALUES ('0.9', 'x', '0.9', 'y', '0.0.1', 42)",
            [],
        )
        .unwrap();
        let s = state(&c);
        assert!(!s.accepted);
        assert!(s.superseded);
        assert_eq!(s.terms_version, "0.9");
        assert_eq!(s.at, 42);
    }

    #[test]
    fn every_acceptance_is_kept_and_the_latest_is_the_one_in_force() {
        // The first version of this replaced the row, which answers "what is
        // in force" and throws away "what did they agree to, and when" — the
        // question a consent record exists for.
        let c = blank();
        accept(&c, 10).unwrap();
        accept(&c, 20).unwrap();
        assert_eq!(history(&c).len(), 2);
        assert_eq!(state(&c).at, 20);
        // Newest first.
        assert_eq!(history(&c)[0].at, 20);
        assert_eq!(history(&c)[1].at, 10);
    }

    #[test]
    fn the_entry_says_which_build_showed_the_documents() {
        // The hash says which words were on screen; it does not say which
        // program put them there.
        let c = blank();
        accept(&c, 1).unwrap();
        let h = history(&c);
        assert_eq!(h[0].app_version, app_version());
        assert!(h[0].matches_build);
    }

    #[test]
    fn an_older_entry_survives_a_change_of_wording() {
        // What somebody agreed to in March is not untrue in April. The old
        // entry stays and simply stops matching this build, which is how a
        // record of the past is supposed to behave.
        let c = blank();
        ensure_schema(&c).unwrap();
        c.execute(
            "INSERT INTO legal_acceptance
                (terms_version, terms_sha256, privacy_version, privacy_sha256,
                 app_version, accepted_at)
             VALUES ('0.9', 'old-hash', '0.9', 'old-hash', '0.0.1', 5)",
            [],
        )
        .unwrap();
        accept(&c, 6).unwrap();

        let h = history(&c);
        assert_eq!(h.len(), 2);
        assert!(h[0].matches_build, "the new entry is this build's text");
        assert!(!h[1].matches_build, "the old entry is not, and is kept anyway");
        assert_eq!(h[1].terms_version, "0.9");
    }

    #[test]
    fn the_single_row_table_becomes_the_first_entry_of_the_history() {
        // Anyone who installed the build before this one carries the old shape.
        // Their acceptance is not thrown away for being in the wrong table.
        let c = blank();
        c.execute_batch(
            "CREATE TABLE legal_acceptance (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                terms_version TEXT NOT NULL,
                terms_sha256 TEXT NOT NULL,
                privacy_version TEXT NOT NULL,
                privacy_sha256 TEXT NOT NULL,
                accepted_at INTEGER NOT NULL
            );
             INSERT INTO legal_acceptance VALUES (1, '1.0', 'h1', '1.0', 'h2', 99);",
        )
        .unwrap();

        ensure_schema(&c).unwrap();
        let h = history(&c);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].at, 99);
        assert_eq!(h[0].terms_sha256, "h1");

        // And it is a history now, so a second acceptance appends.
        accept(&c, 100).unwrap();
        assert_eq!(history(&c).len(), 2);
    }

    #[test]
    fn the_record_holds_the_hash_of_what_was_on_screen() {
        let c = blank();
        accept(&c, 1).unwrap();
        assert_eq!(record_matches_build(&c), Some(true));

        // The same version with different text: the version says nothing is
        // wrong and the hash says otherwise, which is the whole point of
        // storing it.
        c.execute(
            "UPDATE legal_acceptance SET terms_sha256 = 'not-the-same'",
            [],
        )
        .unwrap();
        assert_eq!(record_matches_build(&c), Some(false));
    }

    #[test]
    fn the_documents_are_present_and_hashed() {
        let docs = documents();
        let ids: Vec<&str> = docs.iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["terms", "privacy", "license"]);

        for d in &docs {
            // A floor per document rather than one for all three: the licence
            // is a page and the Terms are seven, and a single number that
            // accommodates both would not catch either being truncated.
            let floor = if d.id == "license" { 900 } else { 2000 };
            assert!(d.body.len() > floor, "{} looks truncated", d.id);
            assert_eq!(d.sha256.len(), 64);
        }

        // Three different documents, three different hashes. Equal ones would
        // mean the same file is being read under two names, which the record
        // would then be unable to tell apart.
        let mut hashes: Vec<&str> = docs.iter().map(|d| d.sha256.as_str()).collect();
        hashes.sort_unstable();
        let before = hashes.len();
        hashes.dedup();
        assert_eq!(hashes.len(), before);
    }

    #[test]
    fn only_the_two_that_are_agreed_to_are_versioned_documents() {
        // The licence is offered, not accepted: it grants rights rather than
        // asking for them, and a checkbox beside it would misrepresent that.
        // So it carries no version number of its own and the record ignores it.
        let docs = documents();
        let licence = docs.iter().find(|d| d.id == "license").unwrap();
        assert_eq!(licence.version, "MIT");
    }

    #[test]
    fn no_blank_is_left_in_a_document_somebody_is_asked_to_accept() {
        // These carried [DATE], [WEBSITE], [GITHUB URL], [SECURITY CONTACT],
        // [SUPPORT CHANNEL] and [CONTACT]. A document with a blank in it is one
        // the user cannot act on — a security contact that does not resolve is
        // worse than none — and the acceptance record would be hashing a form
        // rather than an agreement. The tripwire stays, pointed the other way,
        // so a later edit cannot reintroduce one unnoticed.
        for (name, body) in [("terms", TERMS), ("privacy", PRIVACY)] {
            for blank in [
                "[DATE]",
                "[WEBSITE]",
                "[GITHUB URL]",
                "[SECURITY CONTACT]",
                "[SUPPORT CHANNEL]",
                "[CONTACT]",
            ] {
                assert!(!body.contains(blank), "{name} still contains {blank}");
            }
        }
    }

    #[test]
    fn the_canonical_form_writes_utf8_rather_than_escapes() {
        // The trap in reimplementing this anywhere else.
        //
        // These documents are full of em dashes and curly quotes. serde_json
        // writes them as UTF-8, and so does RFC 8785 JCS; Python's json.dumps
        // escapes them by default, and every serialiser has an opinion. A
        // tool written in another language with default settings would
        // compute a different hash from the app for the same document. Pinned
        // here so that the rule is written down somewhere executable.
        let json = canonical("TERMS", "T", "1.0", "2026-09-17", "a dash — here");
        assert!(json.contains('—'), "the character itself, not an escape");
        assert!(!json.contains("u2014"));
    }

    #[test]
    fn the_canonical_form_is_stable_and_field_ordered() {
        // Byte-for-byte, or the hash is not an identity. Field order comes
        // from the struct declaration, and `type` is a Rust keyword so it is
        // renamed — which is exactly the kind of detail that would otherwise
        // change the bytes without anybody noticing.
        let a = canonical("TERMS", "T", "1.0", "2026-09-17", "body");
        let b = canonical("TERMS", "T", "1.0", "2026-09-17", "body");
        assert_eq!(a, b);
        assert_eq!(
            a,
            r#"{"title":"T","type":"TERMS","version":"1.0","effectiveDate":"2026-09-17","content":"body"}"#
        );
    }

    #[test]
    fn a_word_of_the_document_changes_its_hash() {
        let a = keccak_hex(canonical("TERMS", "T", "1.0", "2026-09-17", "body").as_bytes());
        let b = keccak_hex(canonical("TERMS", "T", "1.0", "2026-09-17", "body.").as_bytes());
        assert_ne!(a, b);
        // And so does re-dating it without touching a word, which is the point
        // of the effective date being inside the canonical form.
        let c = keccak_hex(canonical("TERMS", "T", "1.0", "2026-09-18", "body").as_bytes());
        assert_ne!(a, c);
    }

    #[test]
    fn the_shipped_documents_carry_a_canonical_hash() {
        let docs = documents();
        for d in docs.iter().filter(|d| d.id != "license") {
            assert_eq!(d.keccak256.len(), 64, "{} has no canonical hash", d.id);
            assert!(!d.effective_date.is_empty());
        }
        // The licence has none: nobody accepts it.
        let licence = docs.iter().find(|d| d.id == "license").unwrap();
        assert!(licence.keccak256.is_empty());
    }

    #[test]
    fn an_installation_id_is_made_once_and_then_kept() {
        let c = blank();
        let a = installation_id(&c);
        let b = installation_id(&c);
        assert_eq!(a, b);
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn the_record_notices_a_field_edited_underneath_it() {
        // Tamper-evidence, not tamper-proofing: whoever can edit the row can
        // recompute the hash. What it buys is that it cannot happen silently.
        let c = blank();
        accept(&c, 1_700_000_000).unwrap();
        assert_eq!(history(&c)[0].intact, Some(true));

        c.execute("UPDATE legal_acceptance SET accepted_at = 1", []).unwrap();
        assert_eq!(history(&c)[0].intact, Some(false));
    }

    #[test]
    fn an_entry_from_before_the_hash_is_not_called_broken() {
        // `None`, not `Some(false)`. An older record is not evidence of
        // tampering, and reporting it as such would be the app accusing the
        // user of something on the strength of its own upgrade.
        let c = blank();
        ensure_schema(&c).unwrap();
        c.execute(
            "INSERT INTO legal_acceptance
                (terms_version, terms_sha256, privacy_version, privacy_sha256,
                 app_version, accepted_at)
             VALUES ('1.0', 'a', '1.0', 'b', '0.0.1', 7)",
            [],
        )
        .unwrap();
        assert_eq!(history(&c)[0].intact, None);
    }

    #[test]
    fn the_licence_the_terms_name_is_actually_shipped() {
        // Clause 13 used to say source "may be" under open-source licenses,
        // with no licence file anywhere in the repository — a claim the
        // project could not keep. It now names MIT, so MIT has to be here.
        assert!(LICENSE.contains("MIT License"));
        assert!(LICENSE.contains("Permission is hereby granted"));
        assert!(TERMS.contains("MIT License"));
    }

    #[test]
    fn the_documents_agree_with_the_versions_the_code_compares() {
        // The masthead is what the user reads and the constant is what decides
        // whether they are asked again. They drifting apart is silent: nobody
        // is re-prompted, and the screen shows a version the record does not.
        assert!(
            TERMS.contains(&format!("Version {TERMS_VERSION}")),
            "terms masthead does not say {TERMS_VERSION}"
        );
        assert!(
            PRIVACY.contains(&format!("Version {PRIVACY_VERSION}")),
            "privacy masthead does not say {PRIVACY_VERSION}"
        );
    }

    #[test]
    fn the_policy_says_what_the_update_check_does() {
        // The Policy did not mention update checks at all, and an app that can
        // make an outbound request the privacy policy does not describe is the
        // one thing a privacy policy exists to prevent. It is user-initiated in
        // this version and the text says so; if that ever becomes automatic,
        // this is the sentence that has to change with it.
        assert!(PRIVACY.contains("Update Checks"));
        assert!(PRIVACY.contains("only when you ask for it"));
    }

    #[test]
    fn the_policy_sections_are_numbered_once_each() {
        // Inserting the update-check section renumbered the ones after it, and
        // the first attempt produced two 10s and two 14s.
        let mut seen: Vec<u32> = PRIVACY
            .lines()
            .filter_map(|l| l.strip_prefix("## "))
            .filter_map(|l| l.split('.').next())
            .filter_map(|n| n.parse().ok())
            .collect();
        let count = seen.len();
        seen.dedup();
        assert_eq!(seen.len(), count, "a section number is repeated");
        assert_eq!(seen, (1..=count as u32).collect::<Vec<_>>());
    }
}
