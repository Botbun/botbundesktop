//! Connecting an AI by authorising this device, not by pasting a key.
//!
//! The wanted experience is VS Code's: press Connect, a browser opens, you
//! approve, the app has access. Worth being exact about who offers that,
//! because the answer decides what can be built:
//!
//! * **OpenAI and Anthropic do not.** Their APIs authenticate with keys, and
//!   neither publishes an OAuth flow a third-party desktop app can use. There
//!   is no endpoint to point at. An app claiming to sign you in to a ChatGPT
//!   or Claude *subscription* is asking for your password, which is a
//!   different and worse thing.
//! * **OpenRouter does**, with PKCE and no app registration — and it serves
//!   Claude and GPT models through one authorisation. So that is the button.
//!
//! ## Why PKCE, and why a loopback port
//!
//! The app cannot keep a client secret: it ships to the user's machine, so
//! anything embedded in it is public. PKCE solves exactly that. A random
//! verifier is generated per attempt, only its SHA-256 hash goes to the
//! browser, and the verifier is what redeems the code. Someone who intercepts
//! the redirect gets a code they cannot spend.
//!
//! The redirect comes back to `127.0.0.1` on a port taken at the moment of
//! use. It never leaves the machine.

use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// How long to wait for someone to finish in the browser.
///
/// Long enough to log in and read the consent screen, short enough that an
/// abandoned attempt does not hold a port for the life of the app.
const WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// A PKCE pair: what the browser sees, and what redeems the code.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

/// Base64url without padding, which is what the spec requires and what
/// several servers reject if you get wrong.
fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn pkce() -> Pkce {
    // 32 bytes of OS randomness. The verifier is the only secret in the flow
    // and it exists for the length of one attempt.
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let verifier = b64(&raw);
    let challenge = b64(Sha256::digest(verifier.as_bytes()).as_slice());
    Pkce { verifier, challenge }
}

/// The page shown in the browser once the code is in hand.
/// `detail` can carry the callback's `error` value, which anyone who can
/// point a browser at the loopback port controls. It is text, never markup.
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn done_page(ok: bool, detail: &str) -> String {
    let (title, body) = if ok {
        ("Connected", "BotBun has been authorised. You can close this tab.".to_string())
    } else {
        ("Not connected", html_escape(detail))
    };
    format!(
        "<!doctype html><meta charset=utf-8><title>{title}</title>\
         <body style=\"background:#050b14;color:#f4f8ff;font:16px system-ui;display:grid;\
         place-items:center;height:100vh;margin:0\">\
         <div style=\"text-align:center;max-width:34rem;padding:2rem\">\
         <h1 style=\"font-size:1.4rem;margin:0 0 .6rem\">{title}</h1>\
         <p style=\"color:#a9bdce;line-height:1.6\">{body}</p></div>"
    )
}

async fn reply(stream: &mut TcpStream, body: &str) {
    let out = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(out.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Wait for the browser to come back with a code.
///
/// Returns the code, or why it did not arrive. Only the first request that
/// carries one is honoured — a browser will happily also ask for a favicon.
async fn wait_for_code(listener: TcpListener) -> Result<String, String> {
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|e| format!("the callback socket failed: {e}"))?;

        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]).to_string();
        let first = head.lines().next().unwrap_or("").to_string();

        if let Some(code) = query_value(&first, "code") {
            reply(&mut stream, &done_page(true, "")).await;
            return Ok(code);
        }
        if let Some(err) = query_value(&first, "error") {
            let msg = format!("The provider refused: {err}");
            reply(&mut stream, &done_page(false, &msg)).await;
            return Err(msg);
        }
        // Anything else — favicon, a stray reload — gets a page and the loop
        // keeps waiting rather than treating it as a failed attempt.
        reply(&mut stream, &done_page(false, "Waiting for authorisation…")).await;
    }
}

/// Pull one query parameter out of a request line like
/// `GET /?code=abc&scope=x HTTP/1.1`.
pub fn query_value(request_line: &str, key: &str) -> Option<String> {
    let path = request_line.split_whitespace().nth(1)?;
    let query = path.split_once('?')?.1;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key && !v.is_empty() {
            return Some(percent_decode(v));
        }
    }
    None
}

/// Enough percent-decoding for an authorisation code. Works on bytes: the
/// request line is attacker-shaped, and slicing the str at `i+1..i+3` panics
/// when a multibyte character follows a '%'.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Authorise this device with OpenRouter and come back with an API key.
pub async fn openrouter() -> Result<String, String> {
    let p = pkce();

    // Port zero: the OS picks a free one at the moment of use, so nothing is
    // reserved and two attempts cannot collide.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("could not open a local callback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();
    let callback = format!("http://127.0.0.1:{port}/");

    let url = format!(
        "https://openrouter.ai/auth?callback_url={}&code_challenge={}&code_challenge_method=S256",
        urlencode(&callback),
        p.challenge
    );

    // Opened before waiting, so the browser and the listener are both up.
    tauri_plugin_opener::open_url(&url, None::<&str>)
        .map_err(|e| format!("could not open the browser: {e}"))?;

    let code = tokio::time::timeout(WAIT, wait_for_code(listener))
        .await
        .map_err(|_| {
            "Timed out waiting for authorisation. Nothing was saved — press Connect to try again."
                .to_string()
        })??;

    // The verifier never left this process; it is what proves the app that
    // started the flow is the one redeeming it.
    let body = serde_json::json!({
        "code": code,
        "code_verifier": p.verifier,
        "code_challenge_method": "S256",
    });

    let resp = reqwest::Client::new()
        .post("https://openrouter.ai/api/v1/auth/keys")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("could not reach OpenRouter: {e}"))?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("OpenRouter refused the exchange ({status}): {text}"));
    }

    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v["key"].as_str().map(str::to_string))
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("OpenRouter returned no key: {text}"))
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The challenge must be the SHA-256 of the verifier, base64url and
    /// unpadded. Padding is the classic way this fails: the server rejects it
    /// and the error says nothing useful.
    #[test]
    fn the_challenge_is_the_hash_of_the_verifier() {
        let p = pkce();
        let expect = b64(Sha256::digest(p.verifier.as_bytes()).as_slice());
        assert_eq!(p.challenge, expect);
        assert!(!p.challenge.contains('='), "must be unpadded");
        assert!(!p.challenge.contains('+') && !p.challenge.contains('/'), "must be url-safe");
    }

    /// Two attempts must not share a verifier — the whole point is that an
    /// intercepted code cannot be redeemed by anyone else.
    #[test]
    fn every_attempt_gets_its_own_secret() {
        let a = pkce();
        let b = pkce();
        assert_ne!(a.verifier, b.verifier);
        assert_ne!(a.challenge, b.challenge);
        assert!(a.verifier.len() >= 43, "43 characters is the spec's minimum");
    }

    #[test]
    fn the_code_is_read_out_of_the_callback() {
        let line = "GET /?code=abc123&scope=openrouter HTTP/1.1";
        assert_eq!(query_value(line, "code").as_deref(), Some("abc123"));
        assert_eq!(query_value(line, "scope").as_deref(), Some("openrouter"));
        assert_eq!(query_value(line, "error"), None);
    }

    #[test]
    fn a_refusal_is_read_too() {
        let line = "GET /?error=access_denied HTTP/1.1";
        assert_eq!(query_value(line, "error").as_deref(), Some("access_denied"));
        assert_eq!(query_value(line, "code"), None);
    }

    /// A browser asking for the favicon must not be mistaken for an answer.
    #[test]
    fn a_request_with_no_code_yields_nothing() {
        assert_eq!(query_value("GET /favicon.ico HTTP/1.1", "code"), None);
        assert_eq!(query_value("GET / HTTP/1.1", "code"), None);
        assert_eq!(query_value("", "code"), None);
    }

    #[test]
    fn a_refusal_cannot_inject_markup() {
        let line = "GET /?error=%3Cscript%3Ealert(1)%3C/script%3E HTTP/1.1";
        let err = query_value(line, "error").unwrap();
        let page = done_page(false, &format!("The provider refused: {err}"));
        assert!(!page.contains("<script>"), "{page}");
        assert!(page.contains("&lt;script&gt;"), "{page}");
    }

    #[test]
    fn a_percent_before_a_multibyte_character_does_not_panic() {
        assert_eq!(percent_decode("a%\u{e9}b"), "a%\u{e9}b");
        assert_eq!(percent_decode("%C3%A9"), "\u{e9}");
    }

    #[test]
    fn an_encoded_code_comes_back_decoded() {
        let line = "GET /?code=a%2Fb%2Bc HTTP/1.1";
        assert_eq!(query_value(line, "code").as_deref(), Some("a/b+c"));
    }

    /// The callback URL is a query parameter of another URL, so its slashes
    /// and colon have to survive being nested.
    #[test]
    fn the_callback_url_is_escaped_for_nesting() {
        let e = urlencode("http://127.0.0.1:53211/");
        assert!(!e.contains('/') && !e.contains(':'), "{e}");
        assert_eq!(e, "http%3A%2F%2F127.0.0.1%3A53211%2F");
    }
}
