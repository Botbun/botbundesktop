//! One-click approval: the user's own browser wallet (MetaMask, Rabby, …)
//! approves BotBun's trading key directly, without visiting Hyperliquid's
//! site and without pasting anything.
//!
//! How: BotBun opens a small page on 127.0.0.1 in the user's normal
//! browser (where the wallet extension lives). The page asks the wallet to
//! connect, then to sign Hyperliquid's official `ApproveAgent` message. The
//! signature comes back here; BotBun checks it recovers to the connected
//! address, then sends the approval to Hyperliquid itself. The wallet's
//! address becomes the account, so nothing is typed.
//!
//! Same safety shape as the copied app's wallet bridge (`connect.rs`):
//! loopback only, a random port, a random token in the URL that must come
//! back, five minutes at most. The wallet's key never leaves the wallet.

use super::api::now_ms;
use super::live::{self, Net};
use super::sign;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TIMEOUT: Duration = Duration::from_secs(300);
pub const AGENT_NAME: &str = "BotBun";

pub struct Approved {
    pub account: String,
}

#[derive(Deserialize)]
pub(crate) struct Done {
    pub(crate) token: String,
    pub(crate) address: String,
    #[serde(rename = "chainHex")]
    pub(crate) chain_hex: String,
    pub(crate) signature: String,
}

fn token() -> String {
    use rand::Rng;
    let b: [u8; 16] = rand::thread_rng().gen();
    alloy::hex::encode(b)
}

fn open_browser(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(url).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Open the browser and wait until the user's wallet has approved `agent`.
pub async fn approve_via_browser(net: Net, agent: String) -> Result<Approved, String> {
    approve_named(net, agent, AGENT_NAME.to_string()).await
}

/// What the browser page asks the wallet to sign.
#[derive(Clone)]
enum Ask {
    /// Approve BotBun's trading key (Agent Wallet) under `name`.
    Agent { agent: String, name: String },
    /// Approve BotBun's trading fee up to `live::BUILDER_MAX`. Only the
    /// account's own wallet may sign it.
    Builder { account: String },
}

/// Same, approving under `name`. Hyperliquid keeps one agent wallet per
/// name, so approving a new wallet under an old wallet's name replaces it:
/// the old one stops working at once.
pub async fn approve_named(net: Net, agent: String, name: String) -> Result<Approved, String> {
    run(net, Ask::Agent { agent, name }).await
}

/// Open the browser and wait until the account's own wallet has approved
/// BotBun's trading fee on `net`.
pub async fn approve_builder_via_browser(net: Net, account: String) -> Result<Approved, String> {
    run(net, Ask::Builder { account }).await
}

async fn run(net: Net, ask: Ask) -> Result<Approved, String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("Could not open a local port for your browser: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let tok = token();
    let nonce = now_ms() as u64;
    let url = format!("http://127.0.0.1:{port}/?t={tok}");
    if let Err(e) = open_browser(&url) {
        return Err(format!("Could not open your browser ({e}). Open this address yourself:\n{url}"));
    }
    match tokio::time::timeout(TIMEOUT, serve(net, listener, &tok, ask, nonce)).await {
        Ok(r) => r,
        Err(_) => Err("Timed out waiting for your wallet. Nothing was approved.".into()),
    }
}

/// Each browser connection is handled on its own task: browsers open spare
/// connections and send nothing on them, and one idle socket must never hold
/// up the page (it did: the approval tab stayed blank).
async fn serve(net: Net, listener: TcpListener, tok: &str, ask: Ask, nonce: u64) -> Result<Approved, String> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<Approved, String>>();
    loop {
        tokio::select! {
            acc = listener.accept() => {
                let (stream, _) = acc.map_err(|e| format!("Local connection failed: {e}"))?;
                let (tok, ask, tx) = (tok.to_string(), ask.clone(), tx.clone());
                tokio::spawn(async move {
                    // An idle socket is simply dropped after a while.
                    match tokio::time::timeout(std::time::Duration::from_secs(180), handle(net, stream, &tok, &ask, nonce)).await {
                        Ok(Ok(Some(done))) => { let _ = tx.send(Ok(done)); }
                        Ok(Err(e)) => { let _ = tx.send(Err(e)); }
                        _ => {}
                    }
                });
            }
            Some(r) = rx.recv() => return r,
        }
    }
}

async fn read_request(stream: &mut TcpStream) -> Result<String, String> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 8192];
    loop {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some(head_end) = text.find("\r\n\r\n") {
            let len = text[..head_end]
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                .unwrap_or(0);
            if buf.len() >= head_end + 4 + len {
                break;
            }
        }
        if buf.len() > 64 * 1024 {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

async fn handle(net: Net, mut stream: TcpStream, tok: &str, ask: &Ask, nonce: u64) -> Result<Option<Approved>, String> {
    let req = read_request(&mut stream).await?;
    let first = req.lines().next().unwrap_or("").to_string();
    // Only the page BotBun opened (it has the token from its own address) may
    // read what is being approved or cancel the approval.
    if (first.starts_with("GET /params") || first.starts_with("POST /cancel")) && !first.contains(&format!("t={tok}")) {
        respond(&mut stream, 403, "application/json", "{\"error\":\"wrong token\"}").await;
        return Ok(None);
    }
    if first.starts_with("GET /params") {
        let body = match ask {
            Ask::Agent { agent, name } => json!({"kind": "agent", "agent": agent, "name": name, "nonce": nonce, "chain": net.chain()}),
            Ask::Builder { account } => json!({
                "kind": "builder", "builder": live::BUILDER_ADDR, "maxFeeRate": live::BUILDER_MAX,
                "perp": live::fee_word(live::BUILDER_PERP), "spot": live::fee_word(live::BUILDER_SPOT),
                "account": account, "nonce": nonce, "chain": net.chain()
            }),
        };
        respond(&mut stream, 200, "application/json", &body.to_string()).await;
        return Ok(None);
    }
    if first.starts_with("POST /cancel") {
        respond(&mut stream, 200, "application/json", "{\"ok\":true}").await;
        return Err("You closed the approval page without approving.".into());
    }
    if first.starts_with("POST /done") {
        let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
        let d: Done = match serde_json::from_str(body) {
            Ok(d) => d,
            Err(e) => {
                respond(&mut stream, 400, "application/json", &json!({"error": format!("bad request: {e}")}).to_string()).await;
                return Ok(None);
            }
        };
        if d.token != tok {
            respond(&mut stream, 403, "application/json", "{\"error\":\"wrong token\"}").await;
            return Ok(None);
        }
        let r = match ask {
            Ask::Agent { agent, name } => finish_named(net, &d, agent, name, nonce).await,
            Ask::Builder { account } => finish_builder(net, &d, account, nonce).await,
        };
        match r {
            Ok(acct) => {
                respond(&mut stream, 200, "application/json", "{\"ok\":true}").await;
                return Ok(Some(Approved { account: acct }));
            }
            Err(e) => {
                // Let the user try again on the same page (wrong network,
                // rejected signature, …) rather than ending the flow.
                respond(&mut stream, 400, "application/json", &json!({"error": e}).to_string()).await;
                return Ok(None);
            }
        }
    }
    if first.starts_with("GET /favicon") {
        respond(&mut stream, 404, "text/plain", "").await;
        return Ok(None);
    }
    respond(&mut stream, 200, "text/html; charset=utf-8", PAGE).await;
    Ok(None)
}

/// Check the account wallet's signature of the fee approval, then send it to
/// Hyperliquid. Refused if any other wallet signed it.
pub(crate) async fn finish_builder(net: Net, d: &Done, account: &str, nonce: u64) -> Result<String, String> {
    let chain_id = u64::from_str_radix(d.chain_hex.trim_start_matches("0x"), 16).map_err(|_| "The wallet reported an unreadable network id.".to_string())?;
    let hl_chain = net.chain();
    let digest = sign::approve_builder_digest(chain_id, hl_chain, live::BUILDER_MAX, live::BUILDER_ADDR, nonce)?;
    let (sig, who) = sign::split_and_recover(&d.signature, &digest)?;
    let claimed: alloy::primitives::Address = d.address.parse().map_err(|_| "The wallet reported an unreadable address.".to_string())?;
    if who != claimed {
        return Err("The signature does not match the connected wallet. Nothing was sent.".into());
    }
    let who_s = format!("{who}").to_lowercase();
    if who_s != account.to_lowercase() {
        return Err(format!("Sign with the wallet that owns this Hyperliquid account ({account}). The connected wallet is {who_s}. Nothing was sent."));
    }
    let action = json!({
        "type": "approveBuilderFee",
        "signatureChainId": d.chain_hex,
        "hyperliquidChain": hl_chain,
        "maxFeeRate": live::BUILDER_MAX,
        "builder": live::BUILDER_ADDR,
        "nonce": nonce,
    });
    let body = json!({"action": action, "nonce": nonce, "signature": sig, "vaultAddress": Value::Null, "expiresAfter": Value::Null});
    let r = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{}/exchange", net.api()))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Hyperliquid did not answer: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&r).map_err(|_| format!("Hyperliquid answered: {r}"))?;
    if v["status"].as_str() != Some("ok") {
        let why = v["response"].as_str().map(String::from).unwrap_or_else(|| v["response"].to_string());
        return Err(format!("Hyperliquid refused the fee approval: {why}"));
    }
    Ok(who_s)
}

/// Check the wallet's signature, then send the approval to Hyperliquid.
pub(crate) async fn finish(net: Net, d: &Done, agent: &str, nonce: u64) -> Result<String, String> {
    finish_named(net, d, agent, AGENT_NAME, nonce).await
}

pub(crate) async fn finish_named(net: Net, d: &Done, agent: &str, name: &str, nonce: u64) -> Result<String, String> {
    let chain_id = u64::from_str_radix(d.chain_hex.trim_start_matches("0x"), 16).map_err(|_| "The wallet reported an unreadable network id.".to_string())?;
    let hl_chain = net.chain();
    let digest = sign::approve_agent_digest(chain_id, hl_chain, agent, name, nonce)?;
    let (sig, who) = sign::split_and_recover(&d.signature, &digest)?;
    let claimed: alloy::primitives::Address = d.address.parse().map_err(|_| "The wallet reported an unreadable address.".to_string())?;
    if who != claimed {
        return Err("The signature does not match the connected wallet. Nothing was sent.".into());
    }
    let action = json!({
        "type": "approveAgent",
        "signatureChainId": d.chain_hex,
        "hyperliquidChain": hl_chain,
        "agentAddress": agent,
        "agentName": name,
        "nonce": nonce,
    });
    let body = json!({"action": action, "nonce": nonce, "signature": sig, "vaultAddress": Value::Null, "expiresAfter": Value::Null});
    let r = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{}/exchange", net.api()))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Hyperliquid did not answer: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&r).map_err(|_| format!("Hyperliquid answered: {r}"))?;
    if v["status"].as_str() != Some("ok") {
        let why = v["response"].as_str().map(String::from).unwrap_or_else(|| v["response"].to_string());
        return Err(format!("Hyperliquid refused the approval: {why}"));
    }
    Ok(format!("{who}").to_lowercase())
}

async fn respond(stream: &mut TcpStream, code: u16, ct: &str, body: &str) {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let head = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.flush().await;
}

/// The page shown in the browser. No libraries, no internet: it only talks
/// to the wallet extension and to this app on 127.0.0.1.
const PAGE: &str = r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>BotBun · approve trading key</title>
<style>
:root{color-scheme:dark}
body{margin:0;min-height:100vh;display:grid;place-items:center;background:radial-gradient(1200px 600px at 50% -10%,#123048,#070b14);color:#e8f1ff;font:15px/1.55 "Segoe UI",system-ui,sans-serif}
.card{width:min(520px,92vw);background:#0d1626;border:1px solid #1f3550;border-radius:16px;padding:26px 26px 20px;box-shadow:0 30px 80px -30px #000}
h1{margin:0 0 4px;font-size:21px}.tn{color:#ffc24b;font-size:12px;font-weight:700;letter-spacing:.08em}
p{color:#a9b8d0;margin:8px 0}.addr{font:600 13px Consolas,monospace;background:#0a1220;border:1px solid #1f3550;border-radius:8px;padding:8px 10px;word-break:break-all;color:#cfe3ff}
ul{margin:10px 0 16px;padding-left:18px;color:#c7d4e8}li{margin:3px 0}
button{width:100%;height:46px;border:0;border-radius:11px;font:700 15px "Segoe UI",sans-serif;cursor:pointer;background:linear-gradient(90deg,#3cf0ff,#7a5cff);color:#06101c}
button:disabled{opacity:.5;cursor:default}.ghost{background:none;color:#8fa3bf;height:34px;font-weight:600;margin-top:6px}
.msg{margin-top:12px;padding:10px 12px;border-radius:9px;font-size:13.5px;display:none}.ok{display:block;background:#0f2e24;color:#4dffb4;border:1px solid #1e6b50}.bad{display:block;background:#2e1018;color:#ff8fa4;border:1px solid #6b1e33}.wait{display:block;background:#0b2233;color:#9fe9ff;border:1px solid #1d4a66}
.wl{margin:4px 0 14px}.wl-h{font-size:12px;font-weight:700;letter-spacing:.06em;color:#8fa3bf;text-transform:uppercase;margin:0 0 8px}.wl-g{display:grid;grid-template-columns:repeat(auto-fill,minmax(140px,1fr));gap:8px}.wl-g button{height:44px;display:flex;align-items:center;gap:9px;padding:0 12px;background:#0a1220;color:#e8f1ff;border:1px solid #1f3550;border-radius:10px;font:600 14px "Segoe UI",sans-serif;text-align:left}.wl-g button img{width:22px;height:22px;border-radius:5px;flex:none}.wl-g button i{width:22px;height:22px;border-radius:5px;background:#1f3550;flex:none}.wl-g button:hover{border-color:#3cf0ff}.wl-g button.on{border-color:#3cf0ff;background:#0b2233;box-shadow:0 0 0 1px #3cf0ff inset}.wl-none{font-size:13.5px;color:#ff8fa4}.steps{display:flex;gap:8px;margin:14px 0 4px}.steps span{flex:1;height:4px;border-radius:2px;background:#1f3550}.steps span.on{background:#3cf0ff}
</style></head><body><div class="card">
<div class="tn" id="net">HYPERLIQUID</div>
<h1 id="h">Approve BotBun's trading key</h1>
<p id="lead">Your wallet will sign one message that lets this key place and cancel orders for your Hyperliquid account.</p>
<div class="addr" id="agent">loading…</div>
<ul id="pts"><li>It <b>cannot withdraw</b> or move your money.</li><li>Your wallet's key stays in your wallet.</li><li>You can revoke it any time on Hyperliquid.</li></ul>
<div class="wl"><div class="wl-h">Choose your wallet</div><div class="wl-g" id="wl"></div></div>
<div class="steps"><span id="s1"></span><span id="s2"></span><span id="s3"></span></div>
<button id="go">Connect wallet and approve</button>
<button class="ghost" id="cancel">Cancel</button>
<div class="msg" id="msg"></div>
</div>
<script>
const t = new URLSearchParams(location.search).get("t");
const $ = (id) => document.getElementById(id);
let P = null;
// Every wallet in this browser: EIP-6963 announcements (MetaMask, Rabby,
// Trust, Ronin, OKX, Coinbase, Phantom, ...) plus wallets that only inject a
// global object. The user picks one; nothing is sent until they click.
const W = []; let pick = null;
function addW(provider, name, icon, rdns){
  if (!provider || typeof provider.request !== "function") return;
  if (W.some(w => w.provider === provider || (rdns && w.rdns === rdns))) return;
  W.push({ provider, name: name || "Browser wallet", icon: icon || "", rdns: rdns || "" });
  drawW();
}
function drawW(){
  const g = $("wl"); if (!g) return;
  if (!W.length) { g.innerHTML = '<div class="wl-none">No wallet found in this browser. Install or unlock a wallet extension (MetaMask, Rabby, Trust, Ronin, OKX...), then reload this page.</div>'; return; }
  if (!pick && W.length === 1) pick = W[0];
  g.innerHTML = "";
  W.forEach(w => {
    const b = document.createElement("button"); b.type = "button"; b.className = pick === w ? "on" : "";
    if (w.icon && /^data:image\/|^https:\/\//.test(w.icon)) { const im = document.createElement("img"); im.src = w.icon; im.alt = ""; b.appendChild(im); } else b.appendChild(document.createElement("i"));
    b.appendChild(document.createTextNode(w.name));
    b.onclick = () => { pick = w; drawW(); $("msg").className = "msg"; };
    g.appendChild(b);
  });
}
window.addEventListener("eip6963:announceProvider", (e) => { const d = e.detail || {}; const i = d.info || {}; addW(d.provider, i.name, i.icon, i.rdns); });
window.dispatchEvent(new Event("eip6963:requestProvider"));
setTimeout(() => {
  const legacy = [
    [window.ronin && window.ronin.provider, "Ronin Wallet"],
    [window.rabby, "Rabby"],
    [window.trustwallet && (window.trustwallet.ethereum || window.trustwallet), "Trust Wallet"],
    [window.okxwallet, "OKX Wallet"],
    [window.coinbaseWalletExtension, "Coinbase Wallet"],
    [window.phantom && window.phantom.ethereum, "Phantom"],
    [window.bitkeep && window.bitkeep.ethereum, "Bitget Wallet"],
  ];
  legacy.forEach(([p, n]) => addW(p, n));
  const eth = window.ethereum;
  if (eth) {
    (Array.isArray(eth.providers) ? eth.providers : [eth]).forEach(p => addW(p,
      p.isRabby ? "Rabby" : p.isRonin ? "Ronin Wallet" : p.isTrust || p.isTrustWallet ? "Trust Wallet" : p.isOkxWallet || p.isOKExWallet ? "OKX Wallet" : p.isCoinbaseWallet ? "Coinbase Wallet" : p.isPhantom ? "Phantom" : p.isMetaMask ? "MetaMask" : "Browser wallet"));
  }
  drawW();
}, 400);
function say(cls, text){ const m=$("msg"); m.className="msg "+cls; m.textContent=text; }
function step(n){ ["s1","s2","s3"].forEach((id,i)=>$(id).className = i<n ? "on" : ""); }
fetch("/params?t=" + encodeURIComponent(t)).then(r=>r.json()).then(p=>{ P=p; $("net").textContent = "HYPERLIQUID · " + p.chain.toUpperCase();
  if (p.kind === "builder") {
    document.title = "BotBun · approve trading fee";
    $("h").textContent = "Approve BotBun's trading fee";
    $("lead").textContent = "Your wallet will sign one message that lets BotBun add its fee to the orders it places for your account " + p.account + ".";
    $("agent").textContent = "Fee goes to " + p.builder;
    $("pts").innerHTML = "<li>Perpetuals: <b>" + p.perp + "</b> of each filled order. Spot: <b>" + p.spot + "</b>. Opening and closing fills both pay it.</li><li>You approve up to <b>" + p.maxFeeRate + "</b> (the spot rate); perpetual orders pay " + p.perp + ".</li><li>It <b>cannot move your money</b>. Hyperliquid takes it from each fill.</li><li>You can revoke it on Hyperliquid any time; fees already charged are not refunded.</li>";
    $("go").textContent = "Connect wallet and approve the fee";
  } else { $("agent").textContent = p.agent; }
});
$("cancel").onclick = async () => { await fetch("/cancel?t=" + encodeURIComponent(t),{method:"POST"}).catch(()=>{}); say("bad","Cancelled. You can close this tab."); $("go").disabled = true; };
$("go").onclick = async () => {
  if (!W.length) { say("bad","No wallet found in this browser. Install or unlock a wallet extension, then reload this page."); return; }
  if (!pick) { say("bad","Choose your wallet above first."); return; }
  const eth = pick.provider;
  if (!P) { say("bad","Still loading, try again in a second."); return; }
  $("go").disabled = true;
  try {
    say("wait","1/3 Connect " + pick.name + " in its pop-up…"); step(1);
    const accounts = await eth.request({ method: "eth_requestAccounts" });
    const account = accounts[0];
    const chainHex = await eth.request({ method: "eth_chainId" });
    say("wait","2/3 Sign the approval in your wallet (no gas, nothing is spent)…"); step(2);
    const domain = { name: "HyperliquidSignTransaction", version: "1", chainId: parseInt(chainHex, 16), verifyingContract: "0x0000000000000000000000000000000000000000" };
    const D712 = [ {name:"name",type:"string"}, {name:"version",type:"string"}, {name:"chainId",type:"uint256"}, {name:"verifyingContract",type:"address"} ];
    const typed = P.kind === "builder" ? {
      domain,
      types: { EIP712Domain: D712, "HyperliquidTransaction:ApproveBuilderFee": [ {name:"hyperliquidChain",type:"string"}, {name:"maxFeeRate",type:"string"}, {name:"builder",type:"address"}, {name:"nonce",type:"uint64"} ] },
      primaryType: "HyperliquidTransaction:ApproveBuilderFee",
      message: { hyperliquidChain: P.chain, maxFeeRate: P.maxFeeRate, builder: P.builder, nonce: P.nonce }
    } : {
      domain,
      types: {
        EIP712Domain: [ {name:"name",type:"string"}, {name:"version",type:"string"}, {name:"chainId",type:"uint256"}, {name:"verifyingContract",type:"address"} ],
        "HyperliquidTransaction:ApproveAgent": [ {name:"hyperliquidChain",type:"string"}, {name:"agentAddress",type:"address"}, {name:"agentName",type:"string"}, {name:"nonce",type:"uint64"} ]
      },
      primaryType: "HyperliquidTransaction:ApproveAgent",
      message: { hyperliquidChain: P.chain, agentAddress: P.agent, agentName: P.name, nonce: P.nonce }
    };
    const signature = await eth.request({ method: "eth_signTypedData_v4", params: [account, JSON.stringify(typed)] });
    say("wait","3/3 Sending the approval to Hyperliquid…"); step(3);
    const r = await fetch("/done", { method: "POST", headers: {"Content-Type":"application/json"}, body: JSON.stringify({ token: t, address: account, chainHex, signature }) });
    const j = await r.json().catch(()=>({}));
    if (r.ok && j.ok) { say("ok","Approved. Go back to BotBun; it is connected. You can close this tab."); }
    else { say("bad", (j.error || "Something went wrong.") + " You can try again."); $("go").disabled = false; step(0); }
  } catch (e) {
    say("bad", (e && e.message ? e.message : String(e)) + " — nothing was approved. You can try again.");
    $("go").disabled = false; step(0);
  }
};
</script></body></html>
"##;

#[cfg(test)]
mod idle_socket_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// A browser's spare connection that never sends anything must not hold
    /// up the approval page.
    #[tokio::test]
    async fn an_idle_connection_does_not_block_the_page() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move { serve(Net::Testnet, listener, "tok", Ask::Agent { agent: "0x0000000000000000000000000000000000000001".into(), name: "BotBun".into() }, 1).await });
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut page = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        page.write_all(b"GET /params?t=tok HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(std::time::Duration::from_secs(3), page.read(&mut buf)).await.expect("page blocked by the idle socket").unwrap();
        let text = String::from_utf8_lossy(&buf[..n]);
        assert!(text.starts_with("HTTP/1.1 200"), "{text}");
        assert!(text.contains("BotBun"), "{text}");
        server.abort();
    }

    /// Another program on the PC, without the token, may neither read what
    /// is being approved nor cancel it.
    #[tokio::test]
    async fn params_and_cancel_need_the_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move { serve(Net::Testnet, listener, "tok", Ask::Agent { agent: "0x0000000000000000000000000000000000000001".into(), name: "BotBun".into() }, 1).await });
        for req in [&b"GET /params HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"[..], b"GET /params?t=nope HTTP/1.1\r\n\r\n", b"POST /cancel HTTP/1.1\r\nContent-Length: 0\r\n\r\n"] {
            let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            c.write_all(req).await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = tokio::time::timeout(std::time::Duration::from_secs(3), c.read(&mut buf)).await.unwrap().unwrap();
            let text = String::from_utf8_lossy(&buf[..n]);
            assert!(text.starts_with("HTTP/1.1 403"), "{text}");
        }
        assert!(!server.is_finished(), "a refused cancel must not end the approval");
        server.abort();
    }
}
