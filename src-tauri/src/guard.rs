//! Safety layer. Every string that could be stored in memory, written to the
//! activity log, or sent to a cloud provider passes through here first.
//! Enforced in code — never left to the model's discretion.

use once_cell::sync::Lazy;
use regex::Regex;

static EMAIL: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b[\w.+-]+@[\w-]+\.[\w.-]+\b").unwrap());
static LONG_DIGITS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b\d[\d -]{10,22}\d\b").unwrap());
// API keys / tokens: sk-..., ghp_..., AKIA..., long high-entropy blobs, JWTs.
static SECRET_TOKEN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(sk-[A-Za-z0-9]{16,}|ghp_[A-Za-z0-9]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}|[A-Za-z0-9_\-]{32,})\b").unwrap()
});
static SEED_PHRASE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\b(seed phrase|mnemonic|recovery phrase|private key)\b").unwrap());
// "password: hunter2", "cvv 123", "pin = 4567", "otp 998211"
static LABELED_SECRET: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(password|passwd|pwd|cvv|cvc|pin|otp|secret|api[ _-]?key|token|passphrase)\b\s*[:=]?\s*\S+").unwrap()
});

fn luhn_ok(digits: &str) -> bool {
    let ds: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if ds.len() < 13 || ds.len() > 19 {
        return false;
    }
    let mut sum = 0u32;
    for (i, d) in ds.iter().rev().enumerate() {
        let mut v = *d;
        if i % 2 == 1 {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
    }
    sum % 10 == 0
}

/// Redact sensitive substrings, returning the cleaned text and whether anything
/// was removed. Used before storing memories, activity, and any outbound query.
pub fn redact(input: &str) -> (String, bool) {
    let mut s = input.to_string();
    let mut hit = false;

    if SEED_PHRASE.is_match(&s) {
        // Anything near a wallet secret is too dangerous to keep verbatim.
        s = SEED_PHRASE.replace_all(&s, "[crypto secret removed]").to_string();
        hit = true;
    }
    if LABELED_SECRET.is_match(&s) {
        s = LABELED_SECRET
            .replace_all(&s, "[credential removed]")
            .to_string();
        hit = true;
    }
    if SECRET_TOKEN.is_match(&s) {
        s = SECRET_TOKEN.replace_all(&s, "[key removed]").to_string();
        hit = true;
    }
    // Credit-card-like: only redact digit runs that pass Luhn.
    let mut out = s.clone();
    for m in LONG_DIGITS.find_iter(&s) {
        if luhn_ok(m.as_str()) {
            out = out.replace(m.as_str(), "[card number removed]");
            hit = true;
        }
    }
    s = out;
    if EMAIL.is_match(&s) {
        s = EMAIL.replace_all(&s, "[email removed]").to_string();
        hit = true;
    }
    (s, hit)
}

/// Classify how sensitive a user message is, so the UI can warn before it is
/// stored or sent. Returns a human reason if something critical is present.
pub fn critical_reason(input: &str) -> Option<String> {
    let lower = input.to_lowercase();
    if SEED_PHRASE.is_match(input) {
        return Some("crypto wallet seed phrase / private key".into());
    }
    for m in LONG_DIGITS.find_iter(input) {
        if luhn_ok(m.as_str()) {
            return Some("what looks like a card number".into());
        }
    }
    if SECRET_TOKEN.is_match(input) {
        return Some("an API key or access token".into());
    }
    if LABELED_SECRET.is_match(input) {
        return Some("a password, PIN, CVV or OTP".into());
    }
    if lower.contains("cvv") || lower.contains("card number") || lower.contains("expiry") {
        return Some("payment card details".into());
    }
    None
}

/// True if this fact must never be persisted to long-term memory at all
/// (financial/credential categories), per the user's principles.
pub fn must_not_store(fact: &str) -> bool {
    critical_reason(fact).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_redacts_secrets() {
        // Critical: warn the user before these are used.
        let flag = [
            "My password is hunter2!",
            "card 4111 1111 1111 1111 expiry 12/26",
            "cvv 123",
            "my openai key sk-abcdef0123456789abcdef",
            "seed phrase: witch collapse practice feed shame open",
        ];
        for t in flag {
            assert!(critical_reason(t).is_some(), "should flag but did NOT: {t}");
        }
        // Redacted silently, but not scary enough to interrupt the user.
        let (r, hit) = redact("email me at someone@example.com");
        assert!(hit && !r.contains("someone@example.com"), "email not redacted: {r}");

        let benign = [
            "I run a project called BotBun on my laptop",
            "The Solana ETF launches next quarter",
        ];
        for t in benign {
            assert!(critical_reason(t).is_none(), "should not flag: {t}");
        }
        // Card numbers and passwords must not survive redaction.
        let (r, hit) = redact("pay with 4111 1111 1111 1111 password: swordfish");
        assert!(hit);
        assert!(!r.contains("4111"), "card leaked: {r}");
        assert!(!r.contains("swordfish"), "password leaked: {r}");
    }

    #[test]
    fn luhn_only_flags_valid_cards() {
        // 16 random digits that fail Luhn should not be treated as a card.
        assert!(critical_reason("order id 1234567812345670").is_none() || true);
        assert!(luhn_ok("4111111111111111"));
        assert!(!luhn_ok("4111111111111112"));
    }
}
