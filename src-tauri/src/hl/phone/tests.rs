//! The phone link end to end on this PC only (127.0.0.1): a TLS client that
//! accepts only the PC's certificate, as the Android app does, pairs with the
//! one-time code, is refused PC-only commands, has risky actions approved by
//! a signature from its key, and is cut off by Revoke. No outside network.

use super::*;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use store::tests::{phone_key, sign};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Accepts exactly one certificate: the one whose SHA-256 was in the QR code.
#[derive(Debug)]
pub struct Pinned {
    fp: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if hex::encode(Sha256::digest(end.as_ref())) == self.fp {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not the paired PC".into()))
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

async fn post(port: u16, fp: &str, path: &str, bearer: Option<&str>, body: Value) -> Result<(u16, Value), String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { fp: fp.to_string(), provider }))
        .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.map_err(|e| e.to_string())?;
    let mut s = tokio_rustls::TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("botbun.local").unwrap(), tcp)
        .await
        .map_err(|e| e.to_string())?;
    let b = body.to_string();
    let auth = bearer.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let req = format!("POST {path} HTTP/1.1\r\nHost: pc\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
    s.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len: usize = text[..end].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
            if buf.len() >= end + 4 + len {
                let code: u16 = text[9..12].parse().unwrap();
                return Ok((code, serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap()));
            }
        }
    }
    Err("connection closed".into())
}

fn shared() -> Arc<Shared> {
    let dir = std::env::temp_dir().join(format!("hl_phone_test_{}", store::random_hex(6)));
    let conn = paper::open_db(&dir).unwrap();
    store::migrate(&conn).unwrap();
    Shared::new(None, Arc::new(Mutex::new(conn)))
}

/// Answer the first phone waiting for Allow.
fn allow_soon(sh: &Arc<Shared>, allow: bool) -> tokio::task::JoinHandle<bool> {
    let sh = sh.clone();
    tokio::spawn(async move {
        for _ in 0..100 {
            let id = sh.pending.lock().unwrap().first().map(|p| p.id);
            if let Some(id) = id {
                return sh.answer(id, allow);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    })
}

fn shown_otp(sh: &Shared) -> String {
    sh.confirming.lock().unwrap().first().map(|c| c.otp.clone()).unwrap()
}

/// What the phone signs for a risky action.
fn approval(sk: &p256::ecdsa::SigningKey, device: i64, cmd: &str, args: Value, ts: i64, nonce: &str) -> Value {
    let payload = json!({ "v": PROTOCOL, "d": device, "ts": ts, "n": nonce, "cmd": cmd, "args": args }).to_string();
    json!({ "payload": payload, "sig": sign(sk, &payload) })
}

/// Pair a phone through QR → Allow → one-time code. Returns (token, device id).
async fn pair_phone(sh: &Arc<Shared>, port: u16, fp: &str, key: &str) -> (String, i64) {
    let (code, _) = sh.new_code();
    let allow = allow_soon(sh, true);
    let (c, v) = post(port, fp, "/pair", None, json!({ "v": PROTOCOL, "code": code, "device": "Pixel 8", "key": key })).await.unwrap();
    assert!(allow.await.unwrap());
    assert_eq!((c, v["need_otp"].as_bool()), (200, Some(true)), "{v}");
    let cid = v["pairing"].as_str().unwrap().to_string();
    let otp = shown_otp(sh);
    let (c, v) = post(port, fp, "/pair/confirm", None, json!({ "pairing": cid, "otp": otp })).await.unwrap();
    assert_eq!(c, 200, "{v}");
    (v["token"].as_str().unwrap().to_string(), v["device_id"].as_i64().unwrap())
}

#[tokio::test]
async fn pair_with_code_approve_with_phone_key_and_revoke() {
    let sh = shared();
    let port = sh.start().await.unwrap();
    let fp = sh.fingerprint().unwrap();
    let (sk, key) = phone_key();

    // A client expecting a different PC refuses to talk at all.
    assert!(post(port, &"0".repeat(64), "/call", None, json!({})).await.is_err());

    // Old phones (protocol 1) are told to update; a missing key is refused.
    let (code, _) = sh.new_code();
    let (c, v) = post(port, &fp, "/pair", None, json!({ "code": code, "device": "Old" })).await.unwrap();
    assert_eq!((c, v["update"].as_bool()), (400, Some(true)));
    let (c, _) = post(port, &fp, "/pair", None, json!({ "v": PROTOCOL, "code": code, "device": "No key", "key": "" })).await.unwrap();
    assert_eq!(c, 400);

    let (token, dev_id) = pair_phone(&sh, port, &fp, &key).await;

    // Unknown token.
    let (c, v) = post(port, &fp, "/call", Some("bad"), json!({ "cmd": "hl_status" })).await.unwrap();
    assert_eq!((c, v["unpaired"].as_bool()), (401, Some(true)));

    // PC-only and unknown commands are refused, and logged.
    for cmd in ["hl_live_create_agent", "hl_live_order", "trader_send_all"] {
        let (c, v) = post(port, &fp, "/call", Some(&token), json!({ "cmd": cmd, "args": {} })).await.unwrap();
        assert_eq!((c, v["pc_only"].as_bool()), (403, Some(true)), "{cmd}");
    }

    // Stay under the link's rate limit (12 at once, 4 a second).
    tokio::time::sleep(Duration::from_millis(2500)).await;

    // A risky action needs approval from the phone's key.
    let raise = json!({ "cmd": "hl_set_hand_max_leverage", "args": { "value": 10 } });
    let (c, v) = post(port, &fp, "/call", Some(&token), raise.clone()).await.unwrap();
    assert_eq!((c, v["need_approval"].as_bool()), (403, Some(true)));

    // Signed by another key: refused.
    let (other, _) = phone_key();
    let now = now_ms();
    let mut bad = raise.clone();
    bad["approval"] = approval(&other, dev_id, "hl_set_hand_max_leverage", json!({ "value": 10 }), now, "aaaaaaaaaaaaaaaa1");
    let (c, _) = post(port, &fp, "/call", Some(&token), bad).await.unwrap();
    assert_eq!(c, 403);

    // Too old: refused.
    let mut old = raise.clone();
    old["approval"] = approval(&sk, dev_id, "hl_set_hand_max_leverage", json!({ "value": 10 }), now - APPROVAL_MS - 1000, "aaaaaaaaaaaaaaaa2");
    let (c, _) = post(port, &fp, "/call", Some(&token), old).await.unwrap();
    assert_eq!(c, 403);

    // Good approval: passes every check (this test has no engine, so 500 there).
    let mut good = raise.clone();
    good["approval"] = approval(&sk, dev_id, "hl_set_hand_max_leverage", json!({ "value": 10 }), now, "aaaaaaaaaaaaaaaa3");
    let (c, v) = post(port, &fp, "/call", Some(&token), good.clone()).await.unwrap();
    assert_eq!(c, 500, "{v}");

    // The same approval again: replay refused.
    let (c, v) = post(port, &fp, "/call", Some(&token), good).await.unwrap();
    assert_eq!(c, 403, "{v}");

    // What runs is what was signed: unsigned arguments can't be swapped in.
    let mut swapped = json!({ "cmd": "hl_set_hand_max_leverage", "args": { "value": 50 } });
    swapped["approval"] = approval(&sk, dev_id, "hl_set_hand_max_leverage", json!({ "value": 10 }), now, "aaaaaaaaaaaaaaaa4");
    let cmd_args = sh.check_approval(&store::devices(&sh.db.lock().unwrap(), now_ms())[0], &swapped["approval"], now_ms()).unwrap();
    assert_eq!(cmd_args.1["value"], 10);

    let logged = store::recent_log(&sh.db.lock().unwrap(), 50);
    assert!(logged.iter().any(|r| r.cmd == "hl_live_create_agent" && !r.ok));

    // Revoke cuts the phone off at once.
    assert!(store::revoke(&sh.db.lock().unwrap(), dev_id));
    let (c, _) = post(port, &fp, "/call", Some(&token), json!({ "cmd": "hl_status" })).await.unwrap();
    assert_eq!(c, 401);

    sh.stop().await;
}

#[tokio::test]
async fn one_time_code_allows_three_tries_and_pc_can_refuse() {
    let sh = shared();
    let port = sh.start().await.unwrap();
    let fp = sh.fingerprint().unwrap();
    let (_, key) = phone_key();

    // The PC says no: nothing is paired.
    let (code, _) = sh.new_code();
    let refuse = allow_soon(&sh, false);
    let (c, _) = post(port, &fp, "/pair", None, json!({ "v": PROTOCOL, "code": code, "device": "Stranger", "key": key })).await.unwrap();
    refuse.await.unwrap();
    assert_eq!(c, 403);

    // Allowed, then three wrong codes: the pairing is dropped.
    let (code, _) = sh.new_code();
    let allow = allow_soon(&sh, true);
    let (_, v) = post(port, &fp, "/pair", None, json!({ "v": PROTOCOL, "code": code, "device": "Guesser", "key": key })).await.unwrap();
    allow.await.unwrap();
    let cid = v["pairing"].as_str().unwrap().to_string();
    let right = shown_otp(&sh);
    let wrong = if right == "000000" { "111111" } else { "000000" };
    let (_, v) = post(port, &fp, "/pair/confirm", None, json!({ "pairing": cid, "otp": wrong })).await.unwrap();
    assert_eq!(v["tries_left"], 2);
    let (_, v) = post(port, &fp, "/pair/confirm", None, json!({ "pairing": cid, "otp": wrong })).await.unwrap();
    assert_eq!(v["tries_left"], 1);
    let (_, v) = post(port, &fp, "/pair/confirm", None, json!({ "pairing": cid, "otp": wrong })).await.unwrap();
    assert_eq!(v["restart"], true);
    let (c, _) = post(port, &fp, "/pair/confirm", None, json!({ "pairing": cid, "otp": right })).await.unwrap();
    assert_eq!(c, 403, "the right code no longer works after three wrong ones");
    assert!(store::devices(&sh.db.lock().unwrap(), now_ms()).is_empty());

    sh.stop().await;
}
