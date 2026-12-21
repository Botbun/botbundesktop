//! The phone link's listener: TLS with the PC's own certificate, a tiny
//! HTTP/1.1 reader, and limits so a phone can never flood the PC or the
//! router.
//!
//! It answers only devices on the home network or on Tailscale. Connections
//! from any other address are dropped before TLS starts. Nothing is opened
//! on the router: there is no port forwarding and no relay.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

/// Port tried first, so a phone finds the PC at the same place after a
/// restart. Another free port is used when it is taken.
pub const DEFAULT_PORT: u16 = 47821;
const MAX_CONNECTIONS: usize = 16;
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 256 * 1024;
const IDLE: Duration = Duration::from_secs(20);
/// Requests per second each address may make, and the burst allowed.
const RATE: f64 = 4.0;
const BURST: f64 = 12.0;

pub struct Req {
    pub method: String,
    pub path: String,
    pub bearer: Option<String>,
    pub body: Value,
    pub peer: IpAddr,
}

pub type Reply = (u16, Value);
pub type Fut = Pin<Box<dyn Future<Output = Reply> + Send>>;

/// What answers requests. The app's version runs commands; tests use a fake.
pub trait Backend: Send + Sync + 'static {
    fn handle(&self, req: Req) -> Fut;
}

pub struct Handle {
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Handle {
    pub fn stop(self) {
        self.task.abort();
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Home network, Tailscale or this PC. Everything else is refused.
pub fn peer_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => is_home_or_tailscale(v),
        IpAddr::V6(v) => v.to_ipv4_mapped().map(is_home_or_tailscale).unwrap_or(v.is_loopback()),
    }
}

fn is_home_or_tailscale(v: Ipv4Addr) -> bool {
    let o = v.octets();
    v.is_loopback() || v.is_private() || (o[0] == 100 && (o[1] & 0xC0) == 64)
}

pub fn is_tailscale(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if v.octets()[0] == 100 && (v.octets()[1] & 0xC0) == 64)
}

/// This PC's home network and Tailscale addresses, for the QR code. Asks the
/// operating system which local address it would use for a route; no packet
/// is sent.
pub fn local_addresses() -> Vec<IpAddr> {
    let via = |target: &str| -> Option<IpAddr> {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        s.connect(target).ok()?;
        s.local_addr().ok().map(|a| a.ip())
    };
    let mut out = vec![];
    for t in ["192.0.2.1:9", "100.100.100.100:53"] {
        if let Some(ip) = via(t) {
            if peer_allowed(ip) && !ip.is_loopback() && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

pub async fn start(preferred: u16, tls: &super::store::Tls, backend: Arc<dyn Backend>) -> Result<Handle, String> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(tls.cert_der.clone())], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(tls.key_der.clone())))
        .map_err(|e| e.to_string())?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    // Tests listen on this PC only, so they never open a port on the network
    // (and never raise a Windows Firewall prompt).
    let host = if cfg!(test) { "127.0.0.1" } else { "0.0.0.0" };
    let listener = match TcpListener::bind((host, preferred)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind((host, 0)).await.map_err(|e| format!("Could not open a port for the phone link: {e}"))?,
    };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let buckets: Arc<Mutex<HashMap<IpAddr, (f64, Instant)>>> = Arc::default();
    let task = tokio::spawn(async move {
        loop {
            let Ok((tcp, peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            if !peer_allowed(peer.ip()) {
                drop(tcp);
                continue;
            }
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                drop(tcp);
                continue;
            };
            let (acceptor, backend, buckets) = (acceptor.clone(), backend.clone(), buckets.clone());
            tokio::spawn(async move {
                let _permit = permit;
                let _ = tcp.set_nodelay(true);
                let Ok(Ok(tls)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await else { return };
                serve_conn(tls, peer, backend, buckets).await;
            });
        }
    });
    Ok(Handle { port, task })
}

fn allow_rate(buckets: &Mutex<HashMap<IpAddr, (f64, Instant)>>, ip: IpAddr) -> bool {
    let mut b = buckets.lock().unwrap();
    let now = Instant::now();
    if b.len() > 256 {
        b.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(60));
    }
    let e = b.entry(ip).or_insert((BURST, now));
    e.0 = (e.0 + now.duration_since(e.1).as_secs_f64() * RATE).min(BURST);
    e.1 = now;
    if e.0 >= 1.0 {
        e.0 -= 1.0;
        true
    } else {
        false
    }
}

async fn serve_conn<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, peer: SocketAddr, backend: Arc<dyn Backend>, buckets: Arc<Mutex<HashMap<IpAddr, (f64, Instant)>>>) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let req = match tokio::time::timeout(IDLE, read_one(&mut s, &mut buf, peer.ip())).await {
            Ok(Ok(Some(r))) => r,
            Ok(Err(e)) => {
                let _ = write(&mut s, 400, &json!({ "error": e })).await;
                return;
            }
            _ => return,
        };
        let (code, body) = if !allow_rate(&buckets, peer.ip()) {
            (429, json!({ "error": "Too many requests from this phone. Wait a moment." }))
        } else if req.method == "GET" && req.path == "/hello" {
            (200, json!({ "ha": super::PROTOCOL, "v": super::PROTOCOL }))
        } else {
            backend.handle(req).await
        };
        if write(&mut s, code, &body).await.is_err() {
            return;
        }
    }
}

/// Read one request from `s`. Bytes after it stay in `buf` for the next one.
async fn read_one<S: AsyncRead + Unpin>(s: &mut S, buf: &mut Vec<u8>, peer: IpAddr) -> Result<Option<Req>, String> {
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let mut lines = head.split("\r\n");
            let first = lines.next().unwrap_or("");
            let mut parts = first.split(' ');
            let method = parts.next().unwrap_or("").to_string();
            let path = parts.next().unwrap_or("").to_string();
            let (mut len, mut bearer) = (0usize, None);
            for l in lines {
                let Some((k, v)) = l.split_once(':') else { continue };
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                if k == "content-length" {
                    len = v.parse().map_err(|_| "Bad Content-Length")?;
                } else if k == "authorization" {
                    bearer = v.strip_prefix("Bearer ").map(|t| t.trim().to_string());
                }
            }
            if len > MAX_BODY {
                return Err("Request too large".into());
            }
            while buf.len() < end + 4 + len {
                let n = s.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Ok(None);
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body_bytes: Vec<u8> = buf[end + 4..end + 4 + len].to_vec();
            buf.drain(..end + 4 + len);
            let body = if body_bytes.is_empty() { Value::Null } else { serde_json::from_slice(&body_bytes).map_err(|_| "Body is not JSON")? };
            return Ok(Some(Req { method, path, bearer, body, peer }));
        }
        if buf.len() > MAX_HEAD {
            return Err("Request head too large".into());
        }
        let n = s.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

async fn write<S: AsyncWrite + Unpin>(s: &mut S, code: u16, body: &Value) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let b = body.to_string();
    let head = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\nCache-Control: no-store\r\n\r\n", b.len());
    s.write_all(head.as_bytes()).await?;
    s.write_all(b.as_bytes()).await?;
    s.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_home_network_and_tailscale_may_connect() {
        for ok in ["127.0.0.1", "192.168.1.20", "10.0.0.5", "172.16.3.4", "172.31.255.1", "100.64.0.1", "100.88.4.12", "100.127.255.254"] {
            assert!(peer_allowed(ok.parse().unwrap()), "{ok} should be allowed");
        }
        for bad in ["8.8.8.8", "172.32.0.1", "100.63.255.255", "100.128.0.1", "49.36.1.2", "169.254.1.1"] {
            assert!(!peer_allowed(bad.parse().unwrap()), "{bad} should be refused");
        }
        assert!(is_tailscale("100.88.4.12".parse().unwrap()));
        assert!(!is_tailscale("192.168.1.20".parse().unwrap()));
    }

    #[test]
    fn rate_limit_allows_a_burst_then_refuses() {
        let b = Mutex::new(HashMap::new());
        let ip: IpAddr = "192.168.1.9".parse().unwrap();
        let allowed = (0..40).filter(|_| allow_rate(&b, ip)).count();
        assert!(allowed >= BURST as usize && allowed <= BURST as usize + 1, "allowed {allowed}");
    }
}
