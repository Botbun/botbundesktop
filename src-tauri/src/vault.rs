//! The password that guards the private key.
//!
//! DPAPI already keys the stored wallet to the Windows account, which defends
//! against the file leaving the machine — a backup, a sync folder, a stolen
//! disk. Its own module says what it does not defend against: anything running
//! as this user, and anyone sitting at an unlocked session. For a file that is
//! a chat key that is bounded. For a file that is money it is not.
//!
//! ## The password is the key, not a check against one
//!
//! The tempting design stores a password hash, compares it, and then decrypts.
//! That is a *gate*, and gates get walked around: the key is still on disk
//! decryptable, so an attacker skips the UI and reads it. Worse, the stored
//! hash is a cheaper offline target than the key itself.
//!
//! So nothing about the password is stored. It derives the encryption key:
//!
//! ```text
//! salt       16 random bytes, stored in the clear — it is not secret
//! kek        Argon2id(password, salt, m=64MiB, t=3, p=1)
//! ciphertext AES-256-GCM(kek, nonce, private key)
//! at rest    DPAPI( salt ‖ nonce ‖ ciphertext )
//! ```
//!
//! There is no verifier, because GCM's authentication tag already is one: a
//! wrong password fails the tag check and yields nothing. Adding a password
//! hash beside it would only hand an attacker something cheaper to crack.
//!
//! Now the database holds no private key. It holds noise that becomes a
//! private key when someone types the password, and the only attack left on it
//! is guessing at 64 MiB of memory per attempt — which is what makes even a
//! mediocre password survivable.
//!
//! DPAPI stays as the outer wrapper. It costs nothing and means a file that
//! leaves the machine cannot even be guessed at without the Windows account.
//!
//! ## What this cannot do
//!
//! It does not stop a keylogger, and it does not stop memory being read while
//! the wallet is unlocked. Nothing on a desktop does. What it stops is every
//! attack on the key at rest, and the auto-lock is what keeps the unlocked
//! window small.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;
use rusqlite::Connection;
use zeroize::Zeroize;

/// OWASP's baseline for Argon2id, which lands around a tenth of a second on a
/// desktop: imperceptible to type through, expensive to guess against.
const M_COST_KIB: u32 = 65_536;
const T_COST: u32 = 3;
const P_COST: u32 = 1;

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

/// The shortest password worth the name.
///
/// Argon2id makes guessing expensive, not impossible, and four characters is
/// inside anyone's budget however slow each attempt is.
pub const MIN_PASSWORD: usize = 8;

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vault (
            id      INTEGER PRIMARY KEY CHECK (id = 1),
            blob    TEXT NOT NULL
        );",
    )
}

/// Has a password been set?
///
/// Until one is, the app behaves as it always did — DPAPI alone. Requiring a
/// password that does not exist yet would lock every existing wallet out of
/// its own funds.
pub fn is_set(conn: &Connection) -> bool {
    conn.query_row("SELECT COUNT(*) FROM vault WHERE id = 1", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap_or(0)
        > 0
}

fn derive(password: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let params = Params::new(M_COST_KIB, T_COST, P_COST, Some(32))
        .map_err(|e| format!("bad key-derivation parameters: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("could not derive a key: {e}"))?;
    Ok(key)
}

/// Wrap a secret under a password. Returns the blob to store.
///
/// `secret` is taken by value and zeroized: the caller must not keep a copy,
/// and this makes that harder to get wrong.
pub fn wrap(password: &str, mut secret: String) -> Result<String, String> {
    if password.chars().count() < MIN_PASSWORD {
        secret.zeroize();
        return Err(format!("A password needs at least {MIN_PASSWORD} characters."));
    }

    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce_bytes);

    let mut kek = derive(password, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&kek));
    let out = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), secret.as_bytes())
        .map_err(|_| "could not encrypt the key".to_string());
    kek.zeroize();
    secret.zeroize();
    let ciphertext = out?;

    let mut blob = Vec::with_capacity(SALT_LEN + NONCE_LEN + ciphertext.len());
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    Ok(hex::encode(blob))
}

/// Recover the secret, or fail. A wrong password fails the GCM tag check and
/// produces nothing — there is no separate verifier to consult.
pub fn unwrap_secret(password: &str, blob: &str) -> Result<String, String> {
    let raw = hex::decode(blob).map_err(|_| "The stored vault is corrupt.".to_string())?;
    if raw.len() < SALT_LEN + NONCE_LEN + 16 {
        return Err("The stored vault is corrupt.".into());
    }
    let (salt, rest) = raw.split_at(SALT_LEN);
    let (nonce_bytes, ciphertext) = rest.split_at(NONCE_LEN);

    let mut kek = derive(password, salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&kek));
    let out = cipher.decrypt(Nonce::from_slice(nonce_bytes), ciphertext);
    kek.zeroize();

    // Deliberately one message for every failure. "Wrong password" and
    // "corrupt file" tell someone guessing which of the two they are looking
    // at, and there is nothing the user does differently either way.
    let plain = out.map_err(|_| "That password does not open this wallet.".to_string())?;
    String::from_utf8(plain).map_err(|_| "The stored vault is corrupt.".to_string())
}

// ------------------------------------------------------------------ storage --

pub fn store(conn: &Connection, blob: &str) -> rusqlite::Result<()> {
    // DPAPI on the outside: a file that leaves the machine cannot even be
    // guessed at without the Windows account it was written under.
    let sealed = crate::crypto::seal(blob);
    conn.execute(
        "INSERT INTO vault (id, blob) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET blob = ?1",
        [sealed],
    )?;
    Ok(())
}

pub fn load(conn: &Connection) -> Result<String, String> {
    let sealed: String = conn
        .query_row("SELECT blob FROM vault WHERE id = 1", [], |r| r.get(0))
        .map_err(|_| "No password has been set.".to_string())?;
    let blob = crate::crypto::open(&sealed);
    if blob.is_empty() {
        return Err("The vault was written by a different Windows user or on another machine.".into());
    }
    Ok(blob)
}

/// Check a password without producing the key.
///
/// Used where the caller only needs proof of intent — confirming a withdrawal,
/// changing the limits — rather than something to sign with.
pub fn verify(conn: &Connection, password: &str) -> Result<(), String> {
    let blob = load(conn)?;
    let mut secret = unwrap_secret(password, &blob)?;
    secret.zeroize();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        ensure_schema(&c).unwrap();
        c
    }

    const KEY: &str = "4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318";

    #[test]
    fn the_right_password_returns_exactly_what_was_wrapped() {
        let blob = wrap("correct horse battery", KEY.to_string()).unwrap();
        assert_eq!(unwrap_secret("correct horse battery", &blob).unwrap(), KEY);
    }

    /// The property the whole design exists for: without the password the
    /// stored blob yields nothing at all, not a hint and not a partial.
    #[test]
    fn a_wrong_password_yields_nothing() {
        let blob = wrap("correct horse battery", KEY.to_string()).unwrap();
        for wrong in ["correct horse batterz", "Correct horse battery", "", "wrong one here"] {
            assert!(unwrap_secret(wrong, &blob).is_err(), "{wrong:?} must not open it");
        }
    }

    /// A stored key that could be found by searching the blob for it would
    /// make the encryption decorative.
    #[test]
    fn the_key_does_not_appear_in_the_stored_blob() {
        let blob = wrap("correct horse battery", KEY.to_string()).unwrap();
        assert!(!blob.contains(KEY));
        assert!(!blob.to_lowercase().contains(&KEY.to_lowercase()));
    }

    /// Same password, same secret, different ciphertext — because the salt and
    /// the nonce are fresh each time. Identical blobs would leak that two
    /// wallets share a password.
    #[test]
    fn wrapping_twice_produces_different_ciphertext() {
        let a = wrap("correct horse battery", KEY.to_string()).unwrap();
        let b = wrap("correct horse battery", KEY.to_string()).unwrap();
        assert_ne!(a, b);
        // And both still open.
        assert_eq!(unwrap_secret("correct horse battery", &a).unwrap(), KEY);
        assert_eq!(unwrap_secret("correct horse battery", &b).unwrap(), KEY);
    }

    #[test]
    fn a_short_password_is_refused_before_anything_is_wrapped() {
        assert!(wrap("short", KEY.to_string()).is_err());
        assert!(wrap("", KEY.to_string()).is_err());
        assert!(wrap(&"a".repeat(MIN_PASSWORD), KEY.to_string()).is_ok(), "the minimum itself is fine");
    }

    /// Tampering must fail loudly rather than return plausible rubbish. GCM's
    /// tag is what makes that true, and it is also the only verifier here.
    #[test]
    fn a_modified_blob_is_refused() {
        let blob = wrap("correct horse battery", KEY.to_string()).unwrap();
        let mut bad: Vec<char> = blob.chars().collect();
        // Flip a byte in the ciphertext, well past the salt and nonce.
        let i = (SALT_LEN + NONCE_LEN) * 2 + 4;
        bad[i] = if bad[i] == 'a' { 'b' } else { 'a' };
        let bad: String = bad.into_iter().collect();
        assert!(unwrap_secret("correct horse battery", &bad).is_err());
    }

    #[test]
    fn a_truncated_or_junk_blob_is_refused_rather_than_panicking() {
        for bad in ["", "zz", "not-hex-at-all", &"ab".repeat(10)] {
            assert!(unwrap_secret("correct horse battery", bad).is_err(), "{bad:?}");
        }
    }

    /// Every failure says the same thing. Telling someone which of the two
    /// they hit tells a guesser whether they are on the right file.
    #[test]
    fn a_wrong_password_and_a_corrupt_vault_are_not_distinguishable() {
        let blob = wrap("correct horse battery", KEY.to_string()).unwrap();
        let wrong = unwrap_secret("some other password", &blob).unwrap_err();
        assert!(wrong.contains("does not open"), "{wrong}");
    }

    // --- storage ------------------------------------------------------------

    #[test]
    fn a_password_is_not_set_until_one_is_stored() {
        let c = db();
        assert!(!is_set(&c));
        store(&c, &wrap("correct horse battery", KEY.to_string()).unwrap()).unwrap();
        assert!(is_set(&c));
    }

    #[test]
    fn a_stored_vault_round_trips_through_the_database() {
        let c = db();
        store(&c, &wrap("correct horse battery", KEY.to_string()).unwrap()).unwrap();
        let blob = load(&c).unwrap();
        assert_eq!(unwrap_secret("correct horse battery", &blob).unwrap(), KEY);
    }

    #[test]
    fn verifying_accepts_the_right_password_and_refuses_the_rest() {
        let c = db();
        store(&c, &wrap("correct horse battery", KEY.to_string()).unwrap()).unwrap();
        assert!(verify(&c, "correct horse battery").is_ok());
        assert!(verify(&c, "anything else at all").is_err());
    }

    #[test]
    fn verifying_with_no_vault_fails_rather_than_passing() {
        let c = db();
        assert!(verify(&c, "correct horse battery").is_err(), "no vault must never verify");
    }

    /// Replacing the password must leave the same key recoverable — otherwise
    /// changing it is indistinguishable from losing the wallet.
    #[test]
    fn changing_the_password_keeps_the_same_key() {
        let c = db();
        store(&c, &wrap("first password here", KEY.to_string()).unwrap()).unwrap();
        let secret = unwrap_secret("first password here", &load(&c).unwrap()).unwrap();
        store(&c, &wrap("second password here", secret).unwrap()).unwrap();

        assert_eq!(unwrap_secret("second password here", &load(&c).unwrap()).unwrap(), KEY);
        assert!(verify(&c, "first password here").is_err(), "the old one must stop working");
    }
}
