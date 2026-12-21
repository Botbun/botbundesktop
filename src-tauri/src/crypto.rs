//! Encryption at rest for the few secrets BotBun must keep.
//!
//! API keys were stored as plain text in the database. Anyone who could read
//! one file — a backup, a sync folder, a support zip, another program on the
//! machine — could read them. That is bounded for a chat key and unbounded for
//! anything else, so it gets fixed at the storage layer rather than per-caller.
//!
//! Windows DPAPI does the work. The key is derived by the OS from the logged-in
//! Windows account, so ciphertext is worthless on any other machine or to any
//! other user — and BotBun never holds a master key it could leak. The user
//! already trusts their Windows login; this borrows that trust rather than
//! inventing a second password to forget.
//!
//! Note what this is not: it does not defend against a program already running
//! as this user. Nothing on a desktop can. It defends against the file leaving
//! the machine, which is the realistic risk.

/// Prefix marking a value this module wrote, so plaintext rows written before
/// encryption existed are still readable and get upgraded on next write.
const MARKER: &str = "dpapi:";

#[cfg(windows)]
mod imp {
    use base64::Engine;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    /// Copy the OS-allocated result out, then free it. Skipping the free leaks
    /// a little memory on every single key read.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(out.pbData as *mut _));
        v
    }

    pub fn protect(plain: &str) -> Result<String, String> {
        unsafe {
            let mut input = blob(plain.as_bytes());
            let mut out = CRYPT_INTEGER_BLOB::default();
            CryptProtectData(&mut input, None, None, None, None, 0, &mut out)
                .map_err(|e| format!("Windows could not protect that value: {e}"))?;
            Ok(base64::engine::general_purpose::STANDARD.encode(take(out)))
        }
    }

    pub fn unprotect(cipher_b64: &str) -> Result<String, String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(cipher_b64)
            .map_err(|_| "That stored value is not valid base64.".to_string())?;
        unsafe {
            let mut input = blob(&raw);
            let mut out = CRYPT_INTEGER_BLOB::default();
            CryptUnprotectData(&mut input, None, None, None, None, 0, &mut out).map_err(|e| {
                format!("Windows could not read that value — it was saved by a different user or machine: {e}")
            })?;
            String::from_utf8(take(out)).map_err(|_| "Stored value was not text.".to_string())
        }
    }
}

/// macOS: the Keychain plays DPAPI's part. A random 256-bit key lives in the
/// login Keychain (generic password, service `app.botbun.desktop`), made on
/// first use; values are AES-256-GCM sealed with it (12-byte nonce, then the
/// ciphertext with its tag, base64). Like DPAPI, the Keychain opens for this
/// user's login, so a copied database is useless on another Mac or account.
#[cfg(target_os = "macos")]
mod imp {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Key, Nonce};
    use base64::Engine;
    use rand::RngCore;
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::sync::Mutex;

    const SERVICE: &str = "app.botbun.desktop";
    const ACCOUNT: &str = "botbun-secrets-key";
    /// Read once per run: every Keychain read can cost a system prompt.
    static KEY: Mutex<Option<[u8; 32]>> = Mutex::new(None);

    fn key() -> Result<[u8; 32], String> {
        let mut k = KEY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = *k {
            return Ok(v);
        }
        let v = match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) if bytes.len() == 32 => {
                let mut v = [0u8; 32];
                v.copy_from_slice(&bytes);
                v
            }
            Ok(_) => return Err("The Keychain item for BotBun's secrets is damaged.".into()),
            Err(_) => {
                let mut v = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut v);
                set_generic_password(SERVICE, ACCOUNT, &v)
                    .map_err(|e| format!("The Keychain refused to keep BotBun's key: {e}"))?;
                v
            }
        };
        *k = Some(v);
        Ok(v)
    }

    pub fn protect(plain: &str) -> Result<String, String> {
        let k = key()?;
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&k))
            .encrypt(Nonce::from_slice(&nonce), plain.as_bytes())
            .map_err(|_| "could not encrypt the value".to_string())?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        Ok(base64::engine::general_purpose::STANDARD.encode(out))
    }

    pub fn unprotect(cipher_b64: &str) -> Result<String, String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(cipher_b64)
            .map_err(|_| "That stored value is not valid base64.".to_string())?;
        if raw.len() < 12 + 16 {
            return Err("That stored value is too short.".into());
        }
        let (nonce, ct) = raw.split_at(12);
        let plain = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key()?))
            .decrypt(Nonce::from_slice(nonce), ct)
            .map_err(|_| "That value was saved by a different Mac user or machine.".to_string())?;
        String::from_utf8(plain).map_err(|_| "Stored value was not text.".to_string())
    }
}

/// Other systems (Linux) keep the same shape so tests and tooling still run.
/// It stores plaintext, which is why it is loud about it rather than silent.
#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn protect(plain: &str) -> Result<String, String> {
        eprintln!("[botbun] WARNING: no DPAPI on this platform — secret stored unencrypted");
        Ok(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            plain.as_bytes(),
        ))
    }
    pub fn unprotect(cipher_b64: &str) -> Result<String, String> {
        let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, cipher_b64)
            .map_err(|_| "not valid base64".to_string())?;
        String::from_utf8(raw).map_err(|_| "not text".to_string())
    }
}

/// Encrypt a secret for storage. Empty stays empty — an absent key is not a
/// secret, and encrypting "" would make "is a key set?" impossible to answer.
pub fn seal(plain: &str) -> String {
    if plain.is_empty() {
        return String::new();
    }
    match imp::protect(plain) {
        Ok(c) => format!("{MARKER}{c}"),
        Err(e) => {
            // Never silently downgrade to plaintext: the caller asked for a
            // secret to be protected, and pretending it was is worse than
            // failing. Storing nothing makes the failure visible immediately.
            eprintln!("[botbun] could not encrypt a secret, refusing to store it: {e}");
            String::new()
        }
    }
}

/// Read a stored secret. Values written before encryption existed have no
/// marker and are returned as-is, so upgrading never locks anyone out of
/// their own keys.
pub fn open(stored: &str) -> String {
    if stored.is_empty() {
        return String::new();
    }
    match stored.strip_prefix(MARKER) {
        Some(cipher) => imp::unprotect(cipher).unwrap_or_else(|e| {
            eprintln!("[botbun] could not decrypt a stored secret: {e}");
            String::new()
        }),
        // Legacy plaintext. Readable, and rewritten sealed on next save.
        None => stored.to_string(),
    }
}

/// True if a stored value still needs upgrading from plaintext.
pub fn is_plaintext(stored: &str) -> bool {
    !stored.is_empty() && !stored.starts_with(MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_secret_survives_the_round_trip() {
        let key = "sk-proj-abc123XYZ_a-real-looking-key-0987654321";
        let sealed = seal(key);
        assert!(sealed.starts_with(MARKER), "must be marked as sealed");
        assert!(!sealed.contains(key), "the key must not appear in the stored text");
        assert_eq!(open(&sealed), key, "must come back exactly");
    }

    /// The whole point: what lands on disk must not contain the secret.
    #[test]
    fn the_stored_form_does_not_leak_the_secret() {
        // A deliberately fake, non-secret test vector.
        let key = "TESTKEY0000FAKE0000NOTAREALSECRET00";
        let sealed = seal(key);
        assert!(!sealed.contains("TESTKEY"), "no fragment of the key may survive");
        assert!(!sealed.contains(&key[..8]), "not even the first few characters");
    }

    /// Upgrading must never lock someone out of keys they already saved.
    #[test]
    fn keys_saved_before_encryption_still_work() {
        let legacy = "sk-legacy-plaintext-key";
        assert!(is_plaintext(legacy));
        assert_eq!(open(legacy), legacy, "old plaintext must still be readable");

        let sealed = seal(legacy);
        assert!(!is_plaintext(&sealed), "once sealed it is no longer plaintext");
        assert_eq!(open(&sealed), legacy);
    }

    /// "No key" must stay distinguishable from "a key that decrypts to
    /// nothing", or the UI cannot tell whether one is set.
    #[test]
    fn empty_stays_empty() {
        assert_eq!(seal(""), "");
        assert_eq!(open(""), "");
        assert!(!is_plaintext(""));
    }

    #[test]
    fn garbage_ciphertext_fails_closed() {
        assert_eq!(open("dpapi:!!!not-base64!!!"), "", "must not panic or return junk");
        assert_eq!(open("dpapi:aGVsbG8="), "", "valid base64 but not DPAPI output");
    }

    /// Keys are long and awkward; none of that may matter.
    #[test]
    fn handles_the_shapes_real_keys_come_in() {
        for k in [
            "sk-proj-VeryLong_Key-With.Punctuation~And+Slashes/And=Equals",
            "a",
            &"x".repeat(4096),
        ] {
            assert_eq!(open(&seal(k)), k, "round trip failed for a {}-char key", k.len());
        }
    }
}
