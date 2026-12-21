//! The old token wallet's key row (`gas_wallet` in botbun.db), as far as the
//! app password still needs it.
//!
//! BotBun no longer trades tokens; `wallet.rs` went with that code on
//! 2026-12-01. The app password (`vault.rs`) was first built to wrap that
//! wallet's key, and installs that set a password while a key existed still
//! have it there: `trader_set_password` re-wraps that key and `trader_unlock`
//! proves the password by turning it back into a signer. These helpers are
//! moved here unchanged so the lock behaves exactly as before, on new installs
//! (no `gas_wallet` row) and old ones (a row and a vault blob) alike.
//!
//! The key is sealed with Windows DPAPI (`crypto.rs`) until a password wraps
//! it; after that the vault holds the only copy.

use crate::crypto;
use alloy::signers::local::PrivateKeySigner;
use rusqlite::Connection;

#[cfg(test)]
pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gas_wallet (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            address TEXT NOT NULL,
            sealed_key TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )
}

pub fn stored_address(conn: &Connection) -> Option<String> {
    conn.query_row("SELECT address FROM gas_wallet WHERE id = 1", [], |r| r.get::<_, String>(0))
        .ok()
}

pub fn exists(conn: &Connection) -> bool {
    stored_address(conn).is_some()
}

/// Build a signer from a hex private key.
///
/// Split out so the vault path and the DPAPI path produce a signer the same
/// way, and neither can quietly accept something the other would refuse.
pub fn signer_from_hex(hex_key: &str) -> Result<PrivateKeySigner, String> {
    let bytes = hex::decode(hex_key.trim().trim_start_matches("0x"))
        .map_err(|_| "The stored wallet key is corrupt.".to_string())?;
    if bytes.len() != 32 {
        return Err("The stored wallet key is the wrong length.".into());
    }
    PrivateKeySigner::from_slice(&bytes).map_err(|_| "The stored wallet key is invalid.".into())
}

/// The raw sealed key, still under DPAPI only.
///
/// The one caller is the vault, which re-wraps it under a password. Nothing
/// else should reach for this.
pub fn dpapi_hex(conn: &Connection) -> Result<String, String> {
    let sealed: String = conn
        .query_row("SELECT sealed_key FROM gas_wallet WHERE id = 1", [], |r| r.get(0))
        .map_err(|_| "No gas wallet has been created yet.".to_string())?;
    if sealed.is_empty() {
        return Err(PASSWORD_ONLY.into());
    }
    let hex_key = crypto::open(&sealed);
    if hex_key.is_empty() {
        return Err("The stored wallet key could not be decrypted.".into());
    }
    Ok(hex_key)
}

/// What a key read says once the password vault is the only copy.
const PASSWORD_ONLY: &str = "The wallet key is held under your password only. Unlock the wallet first.";

/// Rewrite the database file so nothing deleted survives in it: the
/// write-ahead log is folded in and emptied, then the file is rebuilt. With
/// `secure_delete` on, what was overwritten is zeroed rather than left as
/// free pages a same-user program could read a key back out of.
pub fn scrub(conn: &Connection) {
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
}

/// Remove the DPAPI copy, once the password vault holds the same key.
///
/// DPAPI opens for any process running as this Windows user, so while that
/// copy exists the password guards the app's screens and nothing else: malware
/// reads `sealed_key`, calls `CryptUnprotectData`, and has the key with no
/// password and no Argon2 cost. The row keeps the address, which is public.
pub fn drop_dpapi_copy(conn: &Connection) -> Result<(), String> {
    conn.execute("UPDATE gas_wallet SET sealed_key = '' WHERE id = 1", [])
        .map_err(|e| e.to_string())?;
    scrub(conn);
    Ok(())
}
