//! What the PC keeps about paired phones, in `hyperliquid.db`:
//! the phones (token hashes only, never the tokens, and each phone's public
//! approval key), the PC's own TLS certificate (sealed with Windows DPAPI)
//! and a log of every change a phone made.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// A phone not seen for this long is dropped and has to pair again.
pub const IDLE_DROP_MS: i64 = 30 * 24 * 3600 * 1000;

pub fn migrate(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS phone_devices(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            token_hash TEXT NOT NULL UNIQUE,
            created_ts INTEGER NOT NULL,
            last_seen_ts INTEGER NOT NULL,
            last_addr TEXT NOT NULL DEFAULT '',
            revoked INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS phone_log(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts INTEGER NOT NULL,
            device_id INTEGER NOT NULL,
            device TEXT NOT NULL,
            cmd TEXT NOT NULL,
            level TEXT NOT NULL,
            ok INTEGER NOT NULL,
            note TEXT NOT NULL DEFAULT '');",
    )?;
    // Protocol 2: each phone's approval key (DER public key, base64).
    let has: bool = db.prepare("SELECT 1 FROM pragma_table_info('phone_devices') WHERE name='pubkey'")?.exists([])?;
    if !has {
        db.execute_batch("ALTER TABLE phone_devices ADD COLUMN pubkey TEXT NOT NULL DEFAULT '';")?;
    }
    // The PC-set phone PIN of protocol 1 is gone: the phone's own lock approves.
    db.execute("DELETE FROM hl_settings WHERE key IN ('phone_pin','phone_pin_fails')", [])?;
    Ok(())
}

pub fn get(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM hl_settings WHERE key=?1", params![key], |r| r.get(0)).optional().ok().flatten()
}

pub fn set(db: &Connection, key: &str, value: &str) {
    let _ = db.execute("INSERT OR REPLACE INTO hl_settings(key,value) VALUES(?1,?2)", params![key, value]);
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// Six random digits for the one-time pairing code.
pub fn six_digits() -> String {
    use rand::Rng;
    format!("{:06}", rand::thread_rng().gen_range(0..1_000_000u32))
}

#[derive(Serialize, Clone, Debug)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub created_ts: i64,
    pub last_seen_ts: i64,
    pub last_addr: String,
    /// Paired with protocol 2 (can approve with the phone's lock).
    pub has_key: bool,
    #[serde(skip)]
    pub pubkey: String,
}

const COLS: &str = "id,name,created_ts,last_seen_ts,last_addr,pubkey";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Device> {
    let pubkey: String = r.get(5)?;
    Ok(Device { id: r.get(0)?, name: r.get(1)?, created_ts: r.get(2)?, last_seen_ts: r.get(3)?, last_addr: r.get(4)?, has_key: !pubkey.is_empty(), pubkey })
}

pub fn clean_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if n.trim().is_empty() { "Phone".to_string() } else { n.trim().to_string() }
}

/// Store a new phone. Returns its id and the token to hand to it once.
pub fn add_device(db: &Connection, name: &str, addr: &str, now: i64, pubkey: &str) -> rusqlite::Result<(i64, String)> {
    let token = random_hex(32);
    db.execute(
        "INSERT INTO phone_devices(name,token_hash,created_ts,last_seen_ts,last_addr,pubkey) VALUES(?1,?2,?3,?3,?4,?5)",
        params![clean_name(name), hash_token(&token), now, addr, pubkey],
    )?;
    Ok((db.last_insert_rowid(), token))
}

/// The phone holding `token`, if it is paired and not revoked or idle too long.
pub fn device_for(db: &Connection, token: &str, now: i64) -> Option<Device> {
    db.query_row(
        &format!("SELECT {COLS} FROM phone_devices WHERE token_hash=?1 AND revoked=0 AND last_seen_ts>?2"),
        params![hash_token(token), now - IDLE_DROP_MS],
        row,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn touch(db: &Connection, id: i64, addr: &str, now: i64) {
    let _ = db.execute("UPDATE phone_devices SET last_seen_ts=?1, last_addr=?2 WHERE id=?3", params![now, addr, id]);
}

pub fn devices(db: &Connection, now: i64) -> Vec<Device> {
    let Ok(mut st) = db.prepare(&format!("SELECT {COLS} FROM phone_devices WHERE revoked=0 AND last_seen_ts>?1 ORDER BY last_seen_ts DESC")) else {
        return vec![];
    };
    st.query_map(params![now - IDLE_DROP_MS], row).map(|rows| rows.filter_map(Result::ok).collect()).unwrap_or_default()
}

pub fn revoke(db: &Connection, id: i64) -> bool {
    db.execute("UPDATE phone_devices SET revoked=1 WHERE id=?1 AND revoked=0", params![id]).map(|n| n > 0).unwrap_or(false)
}

pub fn log(db: &Connection, now: i64, dev: &Device, cmd: &str, level: &str, ok: bool, note: &str) {
    let note: String = note.chars().take(300).collect();
    let _ = db.execute(
        "INSERT INTO phone_log(ts,device_id,device,cmd,level,ok,note) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![now, dev.id, dev.name, cmd, level, ok as i64, note],
    );
}

#[derive(Serialize)]
pub struct LogRow {
    pub ts: i64,
    pub device: String,
    pub cmd: String,
    pub level: String,
    pub ok: bool,
    pub note: String,
}

pub fn recent_log(db: &Connection, limit: i64) -> Vec<LogRow> {
    let Ok(mut st) = db.prepare("SELECT ts,device,cmd,level,ok,note FROM phone_log ORDER BY id DESC LIMIT ?1") else {
        return vec![];
    };
    st.query_map(params![limit], |r| {
        Ok(LogRow { ts: r.get(0)?, device: r.get(1)?, cmd: r.get(2)?, level: r.get(3)?, ok: r.get::<_, i64>(4)? != 0, note: r.get(5)? })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Approval keys: ECDSA P-256 keys made in the phone's secure hardware
// (Android Keystore), usable only right after the phone's own unlock.

/// A valid P-256 public key (DER SubjectPublicKeyInfo, base64)?
pub fn valid_pubkey(b64: &str) -> bool {
    use base64::Engine;
    use p256::pkcs8::DecodePublicKey;
    base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()
        .map(|der| p256::ecdsa::VerifyingKey::from_public_key_der(&der).is_ok())
        .unwrap_or(false)
}

/// Does `sig_b64` (DER ECDSA, SHA-256) sign `payload` with `pubkey_b64`?
pub fn verify(pubkey_b64: &str, payload: &str, sig_b64: &str) -> bool {
    use base64::Engine;
    use p256::ecdsa::signature::Verifier;
    use p256::pkcs8::DecodePublicKey;
    let b = base64::engine::general_purpose::STANDARD;
    let (Ok(der), Ok(sig)) = (b.decode(pubkey_b64.trim()), b.decode(sig_b64.trim())) else { return false };
    let (Ok(key), Ok(sig)) = (p256::ecdsa::VerifyingKey::from_public_key_der(&der), p256::ecdsa::Signature::from_der(&sig)) else { return false };
    key.verify(payload.as_bytes(), &sig).is_ok()
}

// ---------------------------------------------------------------------------
// The PC's TLS certificate. Made once; its fingerprint goes in the QR code
// and the phone accepts no other.

pub struct Tls {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
}

impl Tls {
    pub fn fingerprint(&self) -> String {
        hex::encode(Sha256::digest(&self.cert_der))
    }
}

pub fn make_tls() -> Result<Tls, String> {
    let kp = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let params = rcgen::CertificateParams::new(vec!["botbun.local".to_string()]).map_err(|e| e.to_string())?;
    let cert = params.self_signed(&kp).map_err(|e| e.to_string())?;
    Ok(Tls { cert_der: cert.der().to_vec(), key_der: kp.serialize_der() })
}

pub fn load_or_make_tls(db: &Connection) -> Result<Tls, String> {
    if let Some(stored) = get(db, "phone_tls") {
        let plain = crate::crypto::open(&stored);
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&plain) {
            let c = v["cert"].as_str().and_then(|s| hex::decode(s).ok());
            let k = v["key"].as_str().and_then(|s| hex::decode(s).ok());
            if let (Some(cert_der), Some(key_der)) = (c, k) {
                return Ok(Tls { cert_der, key_der });
            }
        }
    }
    let t = make_tls()?;
    let j = serde_json::json!({ "cert": hex::encode(&t.cert_der), "key": hex::encode(&t.key_der) }).to_string();
    set(db, "phone_tls", &crate::crypto::seal(&j));
    Ok(t)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE hl_settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        migrate(&c).unwrap();
        c
    }

    /// A phone key as the Keystore makes it, for tests.
    pub fn phone_key() -> (p256::ecdsa::SigningKey, String) {
        use base64::Engine;
        use p256::pkcs8::EncodePublicKey;
        let sk = p256::ecdsa::SigningKey::random(&mut rand::rngs::OsRng);
        let der = p256::PublicKey::from(sk.verifying_key()).to_public_key_der().unwrap();
        (sk, base64::engine::general_purpose::STANDARD.encode(der.as_bytes()))
    }

    pub fn sign(sk: &p256::ecdsa::SigningKey, payload: &str) -> String {
        use base64::Engine;
        use p256::ecdsa::signature::Signer;
        let sig: p256::ecdsa::Signature = sk.sign(payload.as_bytes());
        base64::engine::general_purpose::STANDARD.encode(sig.to_der().as_bytes())
    }

    #[test]
    fn tokens_are_stored_only_as_hashes_and_revoke_works() {
        let c = db();
        let (id, tok) = add_device(&c, "Pixel 8", "192.168.1.5", 1_000, "").unwrap();
        let stored: String = c.query_row("SELECT token_hash FROM phone_devices", [], |r| r.get(0)).unwrap();
        assert_ne!(stored, tok);
        assert_eq!(device_for(&c, &tok, 2_000).unwrap().id, id);
        assert!(device_for(&c, "wrong", 2_000).is_none());
        assert!(revoke(&c, id));
        assert!(device_for(&c, &tok, 2_000).is_none());
    }

    #[test]
    fn idle_phones_are_dropped_after_30_days() {
        let c = db();
        let (_, tok) = add_device(&c, "Old phone", "", 0, "").unwrap();
        assert!(device_for(&c, &tok, IDLE_DROP_MS - 1).is_some());
        assert!(device_for(&c, &tok, IDLE_DROP_MS + 1).is_none());
    }

    #[test]
    fn device_names_are_cleaned() {
        assert_eq!(clean_name("  \u{7}Pixel\n 8  "), "Pixel 8");
        assert_eq!(clean_name(""), "Phone");
        assert!(clean_name(&"x".repeat(90)).chars().count() <= 40);
    }

    #[test]
    fn approval_signatures_are_checked() {
        let (sk, pk) = phone_key();
        assert!(valid_pubkey(&pk));
        assert!(!valid_pubkey("bm90IGEga2V5"));
        let sig = sign(&sk, "approve this");
        assert!(verify(&pk, "approve this", &sig));
        assert!(!verify(&pk, "approve that", &sig));
        let (_, other) = phone_key();
        assert!(!verify(&other, "approve this", &sig));
        assert!(!verify(&pk, "approve this", "garbage"));
    }

    #[test]
    fn old_pin_settings_are_removed_and_key_column_added() {
        let c = db();
        set(&c, "phone_pin", "x");
        migrate(&c).unwrap();
        assert!(get(&c, "phone_pin").is_none());
        let (id, _) = add_device(&c, "P", "", 0, "abc").unwrap();
        assert!(devices(&c, 0).iter().any(|d| d.id == id && d.has_key));
    }

    #[test]
    fn six_digit_codes() {
        for _ in 0..50 {
            let c = six_digits();
            assert_eq!(c.len(), 6);
            assert!(c.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn tls_certificate_is_made_once_and_kept() {
        let c = db();
        let a = load_or_make_tls(&c).unwrap();
        let b = load_or_make_tls(&c).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.fingerprint().len(), 64);
    }
}
