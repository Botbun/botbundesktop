use rusqlite::Connection;
use std::path::Path;

/// The person whose machine this is. On a desktop there is only ever this one.
/// A hosted brain assigns a fresh id to each connection the owner approves —
/// a group password cannot tell one person from another, so identity comes
/// from the approval, never from the credential.
pub const OWNER_SELF: i64 = 1;

pub fn open(app_data_dir: &Path) -> rusqlite::Result<Connection> {
    std::fs::create_dir_all(app_data_dir).ok();
    let conn = Connection::open(app_data_dir.join(crate::migrate::NEW_DB))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    // Deleted and overwritten content is zeroed on disk, not left behind in
    // free pages where a copy of a key could be read back out of the file.
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS conversations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL DEFAULT 'New chat',
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            conversation_id INTEGER NOT NULL REFERENCES conversations(id),
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS memories (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            text TEXT NOT NULL,
            embedding BLOB,
            confidence REAL NOT NULL DEFAULT 0.7,
            category TEXT NOT NULL DEFAULT 'fact',
            source TEXT NOT NULL DEFAULT 'chat',
            importance REAL NOT NULL DEFAULT 0.5,
            decay_score REAL NOT NULL DEFAULT 1.0,
            superseded_by INTEGER,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            last_used_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL DEFAULT '{}',
            ts TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS audit_outbound (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            provider TEXT NOT NULL,
            sent_text TEXT NOT NULL,
            ts TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ai_keys (
            provider TEXT PRIMARY KEY,
            api_key TEXT NOT NULL,
            model TEXT NOT NULL DEFAULT ''
        );
        CREATE TABLE IF NOT EXISTS meetings (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL DEFAULT 'Meeting',
            started_at TEXT NOT NULL,
            duration_secs INTEGER NOT NULL DEFAULT 0,
            transcript TEXT NOT NULL DEFAULT '',
            summary TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS reminders (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            text TEXT NOT NULL,
            due_at TEXT NOT NULL,
            fired INTEGER NOT NULL DEFAULT 0,
            done INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS skills (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            language TEXT NOT NULL,
            topic TEXT NOT NULL,
            facts INTEGER NOT NULL DEFAULT 0,
            taught_by TEXT NOT NULL DEFAULT 'local',
            learned_at TEXT NOT NULL DEFAULT (datetime('now')),
            UNIQUE(language, topic)
        );
        CREATE TABLE IF NOT EXISTS documents (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            chunk_count INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS doc_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            document_id INTEGER NOT NULL REFERENCES documents(id),
            chunk_index INTEGER NOT NULL,
            text TEXT NOT NULL,
            embedding BLOB
        );
        CREATE TABLE IF NOT EXISTS activity (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            app TEXT NOT NULL,
            title TEXT NOT NULL,
            seconds INTEGER NOT NULL DEFAULT 0,
            started_at TEXT NOT NULL DEFAULT (datetime('now')),
            distilled INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    // Migration: track which AI answered each message. Ignore if already added.
    let _ = conn.execute("ALTER TABLE messages ADD COLUMN model TEXT DEFAULT 'local'", []);

    // Migration: whose memory is this?
    //
    // Until now there was exactly one person, so recall had no owner filter —
    // correct for a desktop, a data breach the moment a second person connects
    // to the same brain. These two columns are what keep one person's memories
    // out of another's answers.
    //
    // Existing rows belong to the owner of this machine, and stay private.
    // `visibility` defaults to 'private': a memory whose sharing was never
    // considered must never be shared.
    let _ = conn.execute(
        &format!("ALTER TABLE memories ADD COLUMN owner_id INTEGER NOT NULL DEFAULT {OWNER_SELF}"),
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE memories ADD COLUMN visibility TEXT NOT NULL DEFAULT 'private'",
        [],
    );
    // General knowledge bought from a cloud provider went through the privacy
    // firewall before it was ever asked — it is generalized, scrubbed and
    // guard-checked by construction, so it holds nothing personal and is the
    // one thing worth sharing. Anything else stays private until proven safe.
    let _ = conn.execute(
        "UPDATE memories SET visibility = 'shared'
         WHERE category = 'knowledge' AND source LIKE 'cloud:%' AND visibility = 'private'",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_memories_owner ON memories(owner_id, visibility)",
        [],
    );
    Ok(conn)
}

/// Keys are sealed here, at the one place they reach the disk, rather than at
/// each call site — a caller that forgets is a plaintext key, and there is no
/// reason to give anyone that opportunity.
pub fn set_ai_key(
    conn: &Connection,
    provider: &str,
    api_key: &str,
    model: &str,
) -> rusqlite::Result<()> {
    let sealed = crate::crypto::seal(api_key);
    conn.execute(
        "INSERT INTO ai_keys (provider, api_key, model) VALUES (?1, ?2, ?3)
         ON CONFLICT(provider) DO UPDATE SET api_key = excluded.api_key, model = excluded.model",
        [provider, sealed.as_str(), model],
    )?;
    Ok(())
}

pub fn get_ai_key(conn: &Connection, provider: &str) -> Option<(String, String)> {
    let (stored, model): (String, String) = conn
        .query_row(
            "SELECT api_key, model FROM ai_keys WHERE provider = ?1",
            [provider],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .ok()?;
    Some((crate::crypto::open(&stored), model))
}

/// Seal any key written before encryption existed. Runs once at startup: a key
/// already on disk in plaintext stays exposed until it is rewritten, and users
/// should not have to re-enter keys to become safe.
pub fn upgrade_plaintext_keys(conn: &Connection) -> usize {
    let mut stmt = match conn.prepare("SELECT provider, api_key FROM ai_keys") {
        Ok(s) => s,
        Err(_) => return 0,
    };
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map(|rs| rs.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    drop(stmt);

    let mut upgraded = 0;
    for (provider, stored) in rows {
        if !crate::crypto::is_plaintext(&stored) {
            continue;
        }
        let sealed = crate::crypto::seal(&stored);
        // Never blank a working key because encryption failed.
        if sealed.is_empty() {
            eprintln!("[botbun] could not seal the {provider} key — leaving it as it was");
            continue;
        }
        if conn
            .execute(
                "UPDATE ai_keys SET api_key = ?2 WHERE provider = ?1",
                [provider.as_str(), sealed.as_str()],
            )
            .is_ok()
        {
            upgraded += 1;
        }
    }
    upgraded
}

pub fn providers_with_keys(conn: &Connection) -> Vec<String> {
    let mut stmt = match conn.prepare("SELECT provider FROM ai_keys WHERE api_key != ''") {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map([], |r| r.get::<_, String>(0))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
}

pub fn get_setting(conn: &Connection, key: &str, default: &str) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        [key],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_else(|_| default.to_string())
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(tag: &str) -> Connection {
        let dir = std::env::temp_dir().join(format!("botbun_db_test_{tag}"));
        std::fs::remove_dir_all(&dir).ok();
        open(&dir).expect("db opens")
    }

    /// The claim, checked against the bytes actually on disk rather than the
    /// API: after saving a key, the key itself must not be in the database.
    #[test]
    fn a_saved_key_is_not_readable_in_the_database() {
        let conn = fresh("sealed");
        let key = "sk-proj-SuperSecret-DoNotLeak-1234567890";
        set_ai_key(&conn, "openai", key, "gpt-4o-mini").unwrap();

        let raw: String = conn
            .query_row("SELECT api_key FROM ai_keys WHERE provider = 'openai'", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains(key), "the key must not sit in the column in the clear");
        assert!(!raw.contains("SuperSecret"), "no recognisable fragment may survive");
        assert!(raw.starts_with("dpapi:"), "must be marked as sealed, got: {raw}");

        // And it must still be usable, or encryption has just broken the app.
        let (got, model) = get_ai_key(&conn, "openai").expect("key should read back");
        assert_eq!(got, key, "the key must decrypt to exactly what was saved");
        assert_eq!(model, "gpt-4o-mini");
    }

    /// Someone who already had keys must not have to re-enter them, and must
    /// not stay exposed either.
    #[test]
    fn existing_plaintext_keys_are_upgraded_in_place() {
        let conn = fresh("upgrade");
        let key = "sk-legacy-key-written-before-encryption";
        // Simulate the old code path: straight in, no sealing.
        conn.execute(
            "INSERT INTO ai_keys (provider, api_key, model) VALUES ('openai', ?1, 'gpt-4o')",
            [key],
        )
        .unwrap();

        // Readable before the upgrade — nobody gets locked out.
        assert_eq!(get_ai_key(&conn, "openai").unwrap().0, key);

        assert_eq!(upgrade_plaintext_keys(&conn), 1, "one key should be upgraded");

        let raw: String = conn
            .query_row("SELECT api_key FROM ai_keys WHERE provider = 'openai'", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains(key), "plaintext must be gone from disk");
        assert_eq!(get_ai_key(&conn, "openai").unwrap().0, key, "and still work");

        // Running it twice must not double-seal or corrupt anything.
        assert_eq!(upgrade_plaintext_keys(&conn), 0, "already sealed, nothing to do");
        assert_eq!(get_ai_key(&conn, "openai").unwrap().0, key);
    }

    /// "Which providers have keys?" drives the UI. It reads the sealed column,
    /// so it must not start reporting phantom keys or missing real ones.
    #[test]
    fn providers_with_keys_still_works_when_sealed() {
        let conn = fresh("providers");
        set_ai_key(&conn, "openai", "sk-real-key-here", "gpt-4o").unwrap();
        set_ai_key(&conn, "anthropic", "", "").unwrap();

        let with = providers_with_keys(&conn);
        assert!(with.contains(&"openai".to_string()), "a set key must be listed");
        assert!(!with.contains(&"anthropic".to_string()), "an empty key must not be listed");
    }
}
