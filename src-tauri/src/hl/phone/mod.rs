//! Phone link: lets the user's own Android phone, paired by QR code, control
//! BotBun on this PC.
//!
//! The phone holds only a pairing token and an approval key in its secure
//! hardware. The engine, the Agent Wallet key and every limit stay here, and
//! every request is checked here against `allow.rs`. There is no server of
//! ours in between: the phone reaches the PC over the home network or the
//! user's own Tailscale.
//!
//! Pairing (protocol 2): the phone scans the QR code → the PC asks "Allow?"
//! → after Allow the PC shows a one-time 6-digit code → the user types it on
//! the phone once → paired. The code only confirms this pairing; it is never
//! a password. Risky actions are approved with the phone's own lock
//! (fingerprint, face, phone PIN): the phone's Keystore key signs the exact
//! request and this PC checks the signature.
//!
//! Off until the user turns it on (Account → Phone).

pub mod allow;
pub mod dispatch;
pub mod server;
pub mod store;
#[cfg(test)]
mod tests;

use super::api::now_ms;
use super::paper;
use rusqlite::params;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// Wire format version (PROTOCOL.md). Phones with another version are told
/// to update.
pub const PROTOCOL: u64 = 2;
/// Version 1 ships without the phone link (the user, 2026-11-28): the panel is
/// hidden, the listener never starts, and pairing is refused, whatever an
/// earlier test left in the settings. Flip to true to bring it back.
pub const ENABLED: bool = false;
/// How long a pairing QR code works.
pub const PAIR_CODE_MS: i64 = 5 * 60 * 1000;
/// How long a phone waits for Allow on the PC.
const ALLOW_WAIT: Duration = Duration::from_secs(120);
/// How long the one-time code shown after Allow works, and how many tries.
pub const OTP_MS: i64 = 5 * 60 * 1000;
pub const OTP_TRIES: u32 = 3;
/// An approval must be this fresh (phone and PC clocks may differ a little).
pub const APPROVAL_MS: i64 = 2 * 60 * 1000;

struct Pairing {
    code_hash: String,
    expires: i64,
}

struct Pending {
    id: u64,
    device: String,
    addr: String,
    at: i64,
    tx: Option<tokio::sync::oneshot::Sender<bool>>,
}

/// Allowed on the PC; waiting for the one-time code from the phone.
struct Confirm {
    id: String,
    otp: String,
    tries: u32,
    expires: i64,
    device: String,
    addr: String,
    pubkey: String,
}

/// The running app, as the phone link sees it: run a command, tell the
/// desktop screens something happened. Behind a trait so the phone link's
/// tests run without the window system (a test program without the app's
/// manifest cannot load it on Windows).
pub trait Engine: Send + Sync + 'static {
    fn call<'a>(&'a self, cmd: &'a str, args: &'a Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>;
    fn emit(&self, event: &str, payload: Value);
}

struct TauriEngine(AppHandle);

impl Engine for TauriEngine {
    fn call<'a>(&'a self, cmd: &'a str, args: &'a Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>> {
        Box::pin(dispatch::call(&self.0, cmd, args))
    }
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.0.emit(event, payload);
    }
}

pub struct Shared {
    app: Option<Arc<dyn Engine>>,
    db: paper::Db,
    srv: tokio::sync::Mutex<Option<server::Handle>>,
    pairing: Mutex<Option<Pairing>>,
    pending: Mutex<Vec<Pending>>,
    confirming: Mutex<Vec<Confirm>>,
    /// Approval nonces already used, so a signed request can't be replayed.
    nonces: Mutex<HashMap<String, i64>>,
    next_id: AtomicU64,
}

pub struct PhoneState(pub Arc<Shared>);

fn pc_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "This PC".into())
}

impl Shared {
    pub fn new(app: Option<Arc<dyn Engine>>, db: paper::Db) -> Arc<Self> {
        Arc::new(Shared {
            app,
            db,
            srv: Default::default(),
            pairing: Mutex::new(None),
            pending: Mutex::new(vec![]),
            confirming: Mutex::new(vec![]),
            nonces: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        })
    }

    fn emit(&self, event: &str, payload: Value) {
        if let Some(app) = &self.app {
            app.emit(event, payload);
        }
    }

    fn agent_is_live(&self, id: i64) -> bool {
        let db = self.db.lock().unwrap();
        db.query_row("SELECT live FROM hl_agents WHERE id=?1", params![id], |r| r.get::<_, i64>(0)).map(|v| v != 0).unwrap_or(true)
    }

    /// Start the listener if it is not running. Returns its port.
    pub async fn start(self: &Arc<Self>) -> Result<u16, String> {
        let mut srv = self.srv.lock().await;
        if let Some(h) = srv.as_ref() {
            return Ok(h.port);
        }
        let (tls, port) = {
            let db = self.db.lock().unwrap();
            let port = store::get(&db, "phone_port").and_then(|p| p.parse().ok()).unwrap_or(server::DEFAULT_PORT);
            (store::load_or_make_tls(&db)?, port)
        };
        let h = server::start(port, &tls, Arc::new(AppBackend(self.clone()))).await?;
        let port = h.port;
        store::set(&self.db.lock().unwrap(), "phone_port", &port.to_string());
        *srv = Some(h);
        Ok(port)
    }

    pub async fn stop(&self) {
        if let Some(h) = self.srv.lock().await.take() {
            h.stop();
        }
        *self.pairing.lock().unwrap() = None;
        self.confirming.lock().unwrap().clear();
        for p in self.pending.lock().unwrap().drain(..) {
            if let Some(tx) = p.tx {
                let _ = tx.send(false);
            }
        }
    }

    pub async fn port(&self) -> Option<u16> {
        self.srv.lock().await.as_ref().map(|h| h.port)
    }

    fn fingerprint(&self) -> Result<String, String> {
        Ok(store::load_or_make_tls(&self.db.lock().unwrap())?.fingerprint())
    }

    /// A fresh one-time pairing code for the QR. Only one works at a time.
    pub fn new_code(&self) -> (String, i64) {
        let code = store::random_hex(16);
        let expires = now_ms() + PAIR_CODE_MS;
        *self.pairing.lock().unwrap() = Some(Pairing { code_hash: store::hash_token(&code), expires });
        (code, expires)
    }

    /// Answer a phone waiting for Allow. Returns false if it gave up already.
    pub fn answer(&self, id: u64, allow: bool) -> bool {
        let mut p = self.pending.lock().unwrap();
        let Some(i) = p.iter().position(|x| x.id == id) else { return false };
        let mut x = p.remove(i);
        x.tx.take().map(|tx| tx.send(allow).is_ok()).unwrap_or(false)
    }

    /// Step 1: the phone scanned the QR code. Waits for Allow on the PC, then
    /// shows the one-time code on the PC and tells the phone to ask for it.
    async fn pair(self: Arc<Self>, req: server::Req) -> server::Reply {
        if req.body.get("v").and_then(Value::as_u64) != Some(PROTOCOL) {
            return (400, json!({ "error": "Update BotBun on this phone: it is older than BotBun on the PC.", "update": true }));
        }
        let code = req.body.get("code").and_then(Value::as_str).unwrap_or("");
        let device = store::clean_name(req.body.get("device").and_then(Value::as_str).unwrap_or("Phone"));
        let pubkey = req.body.get("key").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if !store::valid_pubkey(&pubkey) {
            return (400, json!({ "error": "This phone did not send a valid approval key. Make sure it has a screen lock, then pair again." }));
        }
        let addr = req.peer.to_string();
        {
            let mut pairing = self.pairing.lock().unwrap();
            let good = pairing.as_ref().map(|p| p.expires > now_ms() && p.code_hash == store::hash_token(code)).unwrap_or(false);
            if !good {
                return (403, json!({ "error": "This QR code has expired or was already used. Show a new one on the PC: Account → Phone → Pair a phone." }));
            }
            *pairing = None; // one use only
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap().push(Pending { id, device: device.clone(), addr: addr.clone(), at: now_ms(), tx: Some(tx) });
        self.emit("phone-pair-request", json!({ "id": id, "device": device, "addr": addr }));
        let allowed = matches!(tokio::time::timeout(ALLOW_WAIT, rx).await, Ok(Ok(true)));
        self.pending.lock().unwrap().retain(|p| p.id != id);
        if !allowed {
            return (403, json!({ "error": "The PC did not allow this phone." }));
        }
        let otp = store::six_digits();
        let cid = store::random_hex(16);
        let expires = now_ms() + OTP_MS;
        {
            let mut c = self.confirming.lock().unwrap();
            c.retain(|x| x.expires > now_ms());
            c.push(Confirm { id: cid.clone(), otp, tries: 0, expires, device: device.clone(), addr, pubkey });
        }
        self.emit("phone-pair-otp", json!({ "device": device }));
        (200, json!({ "need_otp": true, "pairing": cid, "expires": expires, "pc": pc_name() }))
    }

    /// Step 2: the phone sends the one-time code the PC is showing.
    async fn confirm(self: Arc<Self>, req: server::Req) -> server::Reply {
        let cid = req.body.get("pairing").and_then(Value::as_str).unwrap_or("");
        let otp: String = req.body.get("otp").and_then(Value::as_str).unwrap_or("").chars().filter(|c| c.is_ascii_digit()).collect();
        let now = now_ms();
        let done = {
            let mut c = self.confirming.lock().unwrap();
            c.retain(|x| x.expires > now);
            let Some(i) = c.iter().position(|x| x.id == cid) else {
                return (403, json!({ "error": "This pairing has expired. Scan a new QR code on the PC.", "restart": true }));
            };
            if c[i].otp != otp {
                c[i].tries += 1;
                let left = OTP_TRIES.saturating_sub(c[i].tries);
                if left == 0 {
                    c.remove(i);
                    drop(c);
                    self.emit("phone-pair-otp", json!({}));
                    return (403, json!({ "error": "Wrong code three times. Scan a new QR code on the PC.", "restart": true }));
                }
                return (403, json!({ "error": format!("That code doesn't match the one on your PC. {left} {} left.", if left == 1 { "try" } else { "tries" }), "wrong_otp": true, "tries_left": left }));
            }
            c.remove(i)
        };
        let db = self.db.lock().unwrap();
        match store::add_device(&db, &done.device, &done.addr, now, &done.pubkey) {
            Ok((device_id, token)) => {
                drop(db);
                self.emit("phone-paired", json!({ "id": device_id }));
                (200, json!({ "token": token, "device_id": device_id, "pc": pc_name() }))
            }
            Err(e) => (500, json!({ "error": e.to_string() })),
        }
    }

    /// Check a signed approval. On success returns the command and arguments
    /// the phone signed (these are what runs, not the unsigned copies).
    fn check_approval(&self, dev: &store::Device, ap: &Value, now: i64) -> Result<(String, Value), server::Reply> {
        let payload = ap.get("payload").and_then(Value::as_str).unwrap_or("");
        let sig = ap.get("sig").and_then(Value::as_str).unwrap_or("");
        if !dev.has_key {
            return Err((403, json!({ "error": "This phone was paired with an older BotBun. Pair it again to approve actions.", "need_repair": true })));
        }
        if !store::verify(&dev.pubkey, payload, sig) {
            return Err((403, json!({ "error": "The approval from this phone could not be verified." })));
        }
        let p: Value = serde_json::from_str(payload).map_err(|_| (403, json!({ "error": "The approval could not be read." })))?;
        let ts = p.get("ts").and_then(Value::as_i64).unwrap_or(0);
        let nonce = p.get("n").and_then(Value::as_str).unwrap_or("").to_string();
        if p.get("v").and_then(Value::as_u64) != Some(PROTOCOL) || p.get("d").and_then(Value::as_i64) != Some(dev.id) || nonce.len() < 16 {
            return Err((403, json!({ "error": "The approval is not for this phone or this PC." })));
        }
        if (now - ts).abs() > APPROVAL_MS {
            return Err((403, json!({ "error": "The approval is too old, or the phone's clock is wrong. Try again." })));
        }
        {
            let mut n = self.nonces.lock().unwrap();
            n.retain(|_, t| now - *t < 2 * APPROVAL_MS);
            if n.insert(nonce, now).is_some() {
                return Err((403, json!({ "error": "This approval was already used." })));
            }
        }
        let cmd = p.get("cmd").and_then(Value::as_str).unwrap_or("").to_string();
        let args = p.get("args").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        Ok((cmd, args))
    }

    async fn call(self: Arc<Self>, req: server::Req) -> server::Reply {
        let now = now_ms();
        let dev = {
            let db = self.db.lock().unwrap();
            match req.bearer.as_deref().and_then(|t| store::device_for(&db, t, now)) {
                Some(d) => {
                    if now - d.last_seen_ts > 30_000 || d.last_addr != req.peer.to_string() {
                        store::touch(&db, d.id, &req.peer.to_string(), now);
                    }
                    d
                }
                None => return (401, json!({ "error": "This phone is not paired with the PC any more. Pair it again: Account → Phone on the PC.", "unpaired": true })),
            }
        };
        let mut cmd = req.body.get("cmd").and_then(Value::as_str).unwrap_or("").to_string();
        let mut args = req.body.get("args").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        let mut approved = false;
        if let Some(ap) = req.body.get("approval").filter(|v| v.is_object()) {
            match self.check_approval(&dev, ap, now) {
                Ok((c, a)) => {
                    cmd = c;
                    args = a;
                    approved = true;
                }
                Err(r) => {
                    store::log(&self.db.lock().unwrap(), now, &dev, &cmd, "approve", false, r.1["error"].as_str().unwrap_or(""));
                    return r;
                }
            }
        }
        let me = self.clone();
        let level = allow::level(&cmd, &args, move |id| me.agent_is_live(id));
        let lname = serde_json::to_value(level).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let log = |ok: bool, note: &str| {
            if level != allow::Level::Read {
                store::log(&self.db.lock().unwrap(), now_ms(), &dev, &cmd, &lname, ok, note);
            }
        };
        match level {
            allow::Level::PcOnly => {
                log(false, "refused: PC only");
                return (403, json!({ "error": "This can only be done on the PC.", "pc_only": true }));
            }
            allow::Level::Approve if !approved => {
                if !dev.has_key {
                    return (403, json!({ "error": "This phone was paired with an older BotBun. Pair it again to approve actions.", "need_repair": true }));
                }
                return (403, json!({ "error": "Approve this on your phone.", "need_approval": true }));
            }
            _ => {}
        }
        let Some(app) = self.app.clone() else {
            return (500, json!({ "error": "The engine is not running." }));
        };
        match app.call(&cmd, &args).await {
            Ok(v) => {
                log(true, if approved { "approved on phone" } else { "" });
                (200, json!({ "ok": v }))
            }
            Err(e) => {
                log(false, &e);
                (422, json!({ "error": e }))
            }
        }
    }
}

struct AppBackend(Arc<Shared>);

impl server::Backend for AppBackend {
    fn handle(&self, req: server::Req) -> server::Fut {
        let sh = self.0.clone();
        Box::pin(async move {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/pair") => sh.pair(req).await,
                ("POST", "/pair/confirm") => sh.confirm(req).await,
                ("POST", "/call") => sh.call(req).await,
                _ => (404, json!({ "error": "Not found" })),
            }
        })
    }
}

/// Register the phone link. Starts the listener if the user left it on.
pub fn init(app: &AppHandle) {
    let Some(hl) = app.try_state::<super::HlState>() else { return };
    let db = hl.db.clone();
    let _ = store::migrate(&db.lock().unwrap());
    let on = store::get(&db.lock().unwrap(), "phone_on").as_deref() == Some("1");
    let sh = Shared::new(Some(Arc::new(TauriEngine(app.clone()))), db.clone());
    app.manage(PhoneState(sh.clone()));
    if on && ENABLED {
        tauri::async_runtime::spawn(async move {
            if let Err(e) = sh.start().await {
                eprintln!("Phone link did not start: {e}");
            }
        });
    }
    if ENABLED {
        keep_awake_loop(db, hl.app_data.clone());
    }
}

/// While the user wants it and an agent is running, ask Windows not to go
/// to sleep. Agents stop when the PC sleeps; the phone cannot wake it.
fn keep_awake_loop(db: paper::Db, app_data: std::path::PathBuf) {
    std::thread::spawn(move || loop {
        let want = {
            let d = db.lock().unwrap();
            store::get(&d, "phone_keep_awake").as_deref() == Some("1")
                && d.query_row("SELECT COUNT(*) FROM hl_agents WHERE running=1", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
        };
        if want && !crate::halt::is_halted(&app_data) {
            #[cfg(windows)]
            unsafe {
                use windows::Win32::System::Power::{SetThreadExecutionState, ES_SYSTEM_REQUIRED};
                SetThreadExecutionState(ES_SYSTEM_REQUIRED);
            }
        }
        std::thread::sleep(Duration::from_secs(30));
    });
}

// ---------------------------------------------------------------------------
// Commands for the desktop's Account → Phone panel. None of these are in the
// phone allow-list: a phone cannot pair other phones.

#[derive(Serialize)]
pub struct PendingView {
    pub id: u64,
    pub device: String,
    pub addr: String,
    pub at: i64,
}

/// A one-time code the PC is showing, for the phone to type.
#[derive(Serialize)]
pub struct OtpView {
    pub device: String,
    pub otp: String,
    pub expires: i64,
    pub tries_left: u32,
}

#[derive(Serialize)]
pub struct PhoneStatus {
    pub on: bool,
    pub port: Option<u16>,
    pub addrs: Vec<String>,
    pub tailscale: bool,
    pub pc: String,
    pub keep_awake: bool,
    pub pairing_expires: Option<i64>,
    pub pending: Vec<PendingView>,
    pub otp: Vec<OtpView>,
    pub devices: Vec<store::Device>,
}

#[tauri::command]
pub async fn hl_phone_status(state: State<'_, PhoneState>) -> Result<PhoneStatus, String> {
    let sh = state.0.clone();
    let port = sh.port().await;
    let ips = server::local_addresses();
    let now = now_ms();
    let pairing_expires = sh.pairing.lock().unwrap().as_ref().map(|p| p.expires).filter(|e| *e > now);
    let pending: Vec<PendingView> = sh.pending.lock().unwrap().iter().map(|p| PendingView { id: p.id, device: p.device.clone(), addr: p.addr.clone(), at: p.at }).collect();
    let otp: Vec<OtpView> = sh
        .confirming
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.expires > now)
        .map(|c| OtpView { device: c.device.clone(), otp: c.otp.clone(), expires: c.expires, tries_left: OTP_TRIES.saturating_sub(c.tries) })
        .collect();
    let db = sh.db.lock().unwrap();
    let status = PhoneStatus {
        on: port.is_some(),
        port,
        tailscale: ips.iter().any(|ip| server::is_tailscale(*ip)),
        addrs: ips.iter().map(|ip| ip.to_string()).collect(),
        pc: pc_name(),
        keep_awake: store::get(&db, "phone_keep_awake").as_deref() == Some("1"),
        pairing_expires,
        pending,
        otp,
        devices: store::devices(&db, now),
    };
    Ok(status)
}

#[tauri::command]
pub async fn hl_phone_set_on(state: State<'_, PhoneState>, on: bool) -> Result<bool, String> {
    if on && !ENABLED {
        return Err("The phone link is not part of this version.".into());
    }
    let sh = state.0.clone();
    store::set(&sh.db.lock().unwrap(), "phone_on", if on { "1" } else { "0" });
    if on {
        sh.start().await?;
    } else {
        sh.stop().await;
    }
    Ok(on)
}

#[tauri::command]
pub async fn hl_phone_pair_start(state: State<'_, PhoneState>) -> Result<Value, String> {
    use qrcode::render::svg;
    use qrcode::{EcLevel, QrCode};
    if !ENABLED {
        return Err("The phone link is not part of this version.".into());
    }
    let sh = state.0.clone();
    let addrs: Vec<String> = server::local_addresses().iter().map(|ip| ip.to_string()).collect();
    if addrs.is_empty() {
        return Err("This PC is not on a home network or Tailscale, so a phone cannot reach it. Connect to your Wi-Fi or start Tailscale, then try again.".into());
    }
    store::set(&sh.db.lock().unwrap(), "phone_on", "1");
    let port = sh.start().await?;
    let fp = sh.fingerprint()?;
    let (code, expires) = sh.new_code();
    let payload = json!({ "ha": PROTOCOL, "n": pc_name(), "a": addrs, "p": port, "f": fp, "c": code }).to_string();
    let svg = QrCode::with_error_correction_level(&payload, EcLevel::M)
        .map_err(|e| format!("Could not draw the QR code: {e}"))?
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .quiet_zone(true)
        .dark_color(svg::Color("#07131f"))
        .light_color(svg::Color("#ffffff"))
        .build();
    // The payload text too: "Enter code by hand" on the phone, and for testing.
    Ok(json!({ "svg": svg, "payload": payload, "expires": expires, "addrs": addrs, "port": port, "fingerprint": fp }))
}

#[tauri::command]
pub fn hl_phone_pair_cancel(state: State<'_, PhoneState>) {
    *state.0.pairing.lock().unwrap() = None;
    state.0.confirming.lock().unwrap().clear();
}

#[tauri::command]
pub fn hl_phone_answer(state: State<'_, PhoneState>, id: u64, allow: bool) -> bool {
    state.0.answer(id, allow)
}

#[tauri::command]
pub fn hl_phone_revoke(state: State<'_, PhoneState>, id: i64) -> bool {
    store::revoke(&state.0.db.lock().unwrap(), id)
}

#[tauri::command]
pub fn hl_phone_set_keep_awake(state: State<'_, PhoneState>, on: bool) -> bool {
    store::set(&state.0.db.lock().unwrap(), "phone_keep_awake", if on { "1" } else { "0" });
    on
}

#[tauri::command]
pub fn hl_phone_log(state: State<'_, PhoneState>, limit: Option<i64>) -> Vec<store::LogRow> {
    store::recent_log(&state.0.db.lock().unwrap(), limit.unwrap_or(50).clamp(1, 500))
}
