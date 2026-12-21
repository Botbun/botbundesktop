import { useEffect, useMemo, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { invoke } from "../invoke";
import { LiveLimitsCard } from "./HlLive";
import HlPhone from "./HlPhone";
// Version 1 ships without the phone link; the PC side refuses it too (phone/mod.rs ENABLED).
const PHONE_LINK = false;
import { levSteps, MAXLEV_EVENT, fmtPx, lastStatus, liveStatus, usd } from "./model";
import "../MissionControl.css";
import "./hl.css";

type Pos = { coin: string; side: "long" | "short"; size: number; entry_px: number; mark_px: number; value: number; pnl: number; roe_pct: number; liq_px: number | null; leverage: number; margin: number };
type Ord = { coin: string; side: string; px: number; sz: number; oid: number; kind: string; trigger_px: number | null; reduce_only: boolean; ts: number };
type Status = {
  network: string; account: string | null; agent: string | null; agent_created_ms: number | null; agent_origin: string | null;
  approval: { name: string; valid_until_ms: number } | null; account_value: number; withdrawable: number; margin_used: number;
  positions: Pos[]; orders: Ord[]; error: string | null; api_page: string; faucet: string; builder_fee: string | null; spot_usdc: number; unified: boolean; trade_free: number; approval_unchecked?: boolean; fee_ok?: boolean | null;
};
type Net = "testnet" | "mainnet";
const NET_KEY = "hl:account-net";
const savedNet = (): Net => { try { return localStorage.getItem(NET_KEY) === "mainnet" ? "mainnet" : "testnet"; } catch { return "testnet"; } };
type LiveMarket = { coin: string; asset: number; sz_decimals: number; max_leverage: number; mid: number };

const day = (ms: number) => new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;

/// Connect a real Hyperliquid account (testnet in this build) in three steps,
/// then see its balance, positions and orders and place orders with an
/// exchange-side stop-loss.
export default function HlWallet() {
  return (
    <div className="mc hl-acctpage">
      <header className="mc-top">
        <div>
          <div className="mc-hud">Hyperliquid account · mainnet and testnet</div>
          <h1 style={{ margin: "4px 0 0", fontSize: 26 }}>Account</h1>
        </div>
      </header>
      <SharedWallet />
      <EligibilityCard />
      <NetSection net="mainnet" />
      <NetSection net="testnet" />
      <MaxLeverageCard />
      {PHONE_LINK && <HlPhone />}
    </div>
  );
}
void [savedNet, NET_KEY];

type Elig = { version: string; restricted: string[]; confirms: string[]; confirmed_at: number | null };

/// "Where live trading is not allowed": a separate confirmation, required
/// before the first testnet or mainnet order (the backend enforces it).
function EligibilityCard() {
  const [e, setE] = useState<Elig | null>(null);
  const [ticks, setTicks] = useState<boolean[]>([]);
  const [open, setOpen] = useState(false);
  const [err, setErr] = useState("");
  const load = () => invoke<Elig>("hl_eligibility").then((x) => { setE(x); setTicks(x.confirms.map(() => false)); }).catch((x) => setErr(String(x)));
  useEffect(() => { load(); }, []);
  if (!e) return err ? <div className="mc-err">{err}</div> : null;
  const list = e.restricted.join(" · ");
  if (e.confirmed_at && !open) {
    return (
      <section className="hl-elig ok">
        <span>✓ Live trading confirmed {new Date(e.confirmed_at).toLocaleDateString()} · <span className="hl-info" title={`Not available in: ${list}`} tabIndex={0}>restricted regions ⓘ</span></span>
        <button className="mc-link" onClick={() => setOpen(true)}>Review</button>
      </section>
    );
  }
  const all = ticks.length > 0 && ticks.every(Boolean);
  const confirm = () => invoke("hl_eligibility_confirm", { version: e.version }).then(() => { setOpen(false); load(); }).catch((x) => setErr(String(x)));
  const withdraw = () => invoke("hl_eligibility_withdraw").then(() => { setOpen(false); load(); }).catch((x) => setErr(String(x)));
  return (
    <section className="hl-elig">
      <b>Where live trading is not allowed</b>
      <p>Testnet and mainnet trading send orders to Hyperliquid. BotBun does not allow them for people or companies connected to these places:</p>
      <p className="hl-elig-list">{list}, or any other sanctioned country or territory.</p>
      <p>Please confirm all of these:</p>
      {e.confirms.map((c, i) => (
        <label key={i} className="hl-elig-row"><input type="checkbox" checked={!!ticks[i]} onChange={() => setTicks((t) => t.map((v, j) => (j === i ? !v : v)))} /> {c}</label>
      ))}
      <p className="hl-faint">If any of this changes later, stop opening new trades and close what you have open. Paper trading needs no confirmation. Only your confirmation and its date are saved, never your country.</p>
      {err && <div className="mc-err">{err}</div>}
      <div className="hl-elig-bar">
        {e.confirmed_at ? <button className="mc-btn" onClick={withdraw}>I no longer meet these</button> : <span className="hl-faint">Until you confirm, live trading stays off; closing and cancelling still work.</span>}
        {e.confirmed_at && <button className="mc-btn" onClick={() => setOpen(false)}>Close</button>}
        <button className="mc-btn primary" disabled={!all} onClick={confirm}>Confirm and turn on live trading</button>
      </div>
    </section>
  );
}

/// One network's connection, key and limits on the Account page.
function NetSection({ net }: { net: Net }) {
  const main = net === "mainnet";
  const [s, setS] = useState<Status | null>(() => lastStatus<Status>(net));
  const [manage, setManage] = useState(false);
  // Manage asks Hyperliquid first: still active -> offer its page to revoke;
  // already revoked -> the app shows it at once.
  const [chk, setChk] = useState<"" | "checking" | "active" | "error">("");
  const [sentToHl, setSentToHl] = useState(false);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [addr, setAddr] = useState("");
  const [busy, setBusy] = useState("");
  const [copied, setCopied] = useState(false);
  const [confirmForget, setConfirmForget] = useState(false);
  const [manual, setManual] = useState(false);

  const load = () => liveStatus<Status>(net).then((x) => { if (x.network === net && (!x.error || !s)) setS(x); if (x.error) setErr(`Could not reach Hyperliquid ${net}: ${x.error}. Showing the last reading. If your internet works, security software (antivirus or firewall) may be blocking BotBun: allow BotBun in it.`); else setErr(""); if (x.account && !addr) setAddr(x.account); }).catch((e) => setErr(String(e)));
  // Connected only once the Agent Wallet is approved AND the trading fee is
  // approved (the owner's rule, 2026-11-30).
  const keyOk = !!(s?.account && s?.agent && s?.approval);
  const feeDue = keyOk && s?.fee_ok === false;
  const connected = keyOk && s?.fee_ok === true;
  useEffect(() => {
    load();
    // While waiting for the approval, look every 4 s so it turns green by itself.
    // Slower while Hyperliquid is not answering, so we never flood it.
    const t = window.setInterval(load, connected ? 10_000 : s?.error ? 15_000 : 5_000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connected, net, !!s?.error]);

  const act = async (name: string, f: () => Promise<unknown>, ok?: string) => {
    setBusy(name); setErr(""); setNote("");
    try { await f(); if (ok) setNote(ok); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); }
  };
  const recheck = () => {
    setChk("checking");
    invoke<Status>("hl_live_recheck", { net }).then((x) => {
      if (x.error) { setChk("error"); return; }
      setS(x);
      if (x.approval) setChk("active");
      else { setChk(""); setManage(false); setSentToHl(false); setNote(`The Agent Wallet is no longer approved on ${net} (revoked on Hyperliquid). BotBun can't trade there until you connect again below.`); }
    }).catch(() => setChk("error"));
  };
  // Back from Hyperliquid's page: check again by itself.
  useEffect(() => {
    if (!sentToHl) return;
    const back = () => recheck();
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sentToHl, net]);
  const copy = async (text: string) => { try { await navigator.clipboard.writeText(text); setCopied(true); window.setTimeout(() => setCopied(false), 2000); } catch { /* select it by hand */ } };

  const step1 = !!s?.account, step2 = !!s?.agent, step3 = !!s?.approval;
  const daysLeft = s?.approval?.valid_until_ms ? Math.round((s.approval.valid_until_ms - Date.now()) / 86_400_000) : null;

  return (
    <section className={`hl-netsec ${net}`} aria-label={main ? "Mainnet" : "Testnet"}>
      <div className="hl-netsec-h">
        <span className={`hl-livetag ${net}`} title={main ? "Real money. Agents trade here only after you switch them to Mainnet and type MAINNET." : "Test USDC: real signing and exchange-side stops, no real money."}>{main ? "MAINNET · REAL MONEY" : "TESTNET · TEST USDC"}</span>
        <div className="mc-grow" />
        {s ? <span className={`st4-state ${connected ? "on" : ""}`}>{connected ? (s.error ? "Connected · can't reach Hyperliquid, retrying" : "Connected") : keyOk ? (feeDue ? "Step 2 of 2 · approve the fee" : "Checking the fee approval…") : s.error && s.account ? "Can't reach Hyperliquid, retrying" : "Not connected"}</span> : <span className="hl-wait"><i />Reading Hyperliquid…</span>}
      </div>

      {main && s && !s.unified && s.spot_usdc > 0.5 && s.withdrawable < 1 && (
        <div className="hl-netline mainnet">Your {usd(s.spot_usdc, 2)} is in Spot: move it to Perps on <button className="mc-link" onClick={() => openUrl("https://app.hyperliquid.xyz/portfolio")}>Hyperliquid</button>.</div>
      )}
      {s?.agent && s.approval && (
        <section className={`mc-panel hl-connbar ${s.approval ? "ok" : ""}`}>
          <span className="hl-connbar-dot" aria-hidden="true">{s.approval ? "✓" : "!"}</span>
          <div className="hl-connbar-main">
            <b>{s.approval ? `Agent Wallet approved on ${net}` : `Agent Wallet not approved on ${net}`}</b>
            <span className="hl-faint">{s.approval ? `Approved as “${s.approval.name || "unnamed"}”${s.approval.valid_until_ms ? ` until ${day(s.approval.valid_until_ms)}${daysLeft !== null ? ` · ${daysLeft} days left` : ""}` : ""}` : "Approve it below to trade from BotBun."}</span>
          </div>
          {s.account && <div className="hl-connbar-kv"><span>{main ? "Balance" : "Test balance"}</span><b className="mc-mono">{usd(s.unified ? s.account_value + s.spot_usdc : s.account_value, 2)} · {usd(s.trade_free, 2)} free</b></div>}
          <button className="mc-btn sm" aria-expanded={manage} onClick={() => { const o = !manage; setManage(o); if (o) recheck(); else { setChk(""); setSentToHl(false); } }}>{manage ? "Close" : "Manage"}</button>
          {manage && (
            <div className="hl-connbar-manage">
              <div className="hl-row hl-keyacts">
                {chk === "checking" && <span className="hl-wait"><i />Checking on Hyperliquid…</span>}
                {chk === "error" && <span className="hl-faint">Couldn't reach Hyperliquid to check. <button className="mc-link" onClick={recheck}>Check again</button></span>}
                {chk === "active" && <>
                  <span className="up" style={{ fontSize: 12.5 }} title="Checked on Hyperliquid just now">✓ Active on Hyperliquid</span>
                  <button className="mc-btn sm" onClick={() => { setSentToHl(true); openUrl(s.api_page); }} title={`Opens Hyperliquid's API page in your browser; your own wallet signs the removal. Revoking stops the Agent Wallet on ${net} only; to change the Agent Wallet itself, use the card at the top.`}>Revoke or renew on Hyperliquid ›</button>
                  <button className="mc-link" onClick={recheck}>Check again</button>
                </>}

                <button className="mc-link" onClick={() => setManual(!manual)}>{manual ? "Hide setup steps" : "Change account / setup steps"}</button>
              </div>
              {sentToHl && chk !== "checking" && <p className="hl-faint" style={{ fontSize: 11.5, margin: 0 }}>Come back after removing it; BotBun checks again by itself.</p>}
            </div>
          )}
        </section>
      )}
      {keyOk && <FeeCard key={`fee-${net}-${s?.fee_ok}`} net={net} step={!connected} onDone={load} />}
      {connected && <LiveLimitsCard key={net} net={net} />}
      {err && <div className="mc-err" role="alert">{err}<button onClick={() => setErr("")} aria-label="Dismiss">✕</button></div>}
      {note && <div className="st4-notice ok" role="status"><span>✓</span><div className="mc-grow">{note}</div><button className="mc-link" onClick={() => setNote("")} aria-label="Dismiss">✕</button></div>}

      {/* ---------------- one click: the browser wallet approves ---------------- */}
      {s && !s.approval && s.approval_unchecked && <div className="hl-netline"><span className="hl-wait"><i />Checking the Agent Wallet approval on {net}…</span></div>}
      {s && !s.approval && !s.approval_unchecked && (
        <section className={`hl-connect1 ${net}`}>
          <div className="mc-grow">
            <b><span className="hl-stepn">Step 1 of 2</span>Approve the Agent Wallet on {net}</b>
            <span className="hl-faint" title={`Your browser opens; your wallet connects and signs. No gas. Step 2, approving BotBun's fee, opens right after in a second tab.${main ? " Needs USDC deposited on mainnet." : ""}`}>Signs in your browser · no gas{main ? " · needs USDC on mainnet" : <> · <button className="mc-link" onClick={() => s && openUrl(s.faucet)}>get test USDC</button></>}</span>
            {busy === "oneclick" && <span className="hl-wait"><i />Finish in the browser tab that just opened, then sign the fee approval in the next one. This updates by itself.</span>}
          </div>
          <button className="mc-btn go" disabled={busy !== ""} onClick={() => act("oneclick", async () => { await invoke<string>("hl_live_connect_approve", { net }); await invoke<number>("hl_builder_approve", { net }); }, `Approved on ${main ? "mainnet" : "testnet"}: Agent Wallet and BotBun fee. BotBun is connected to your Hyperliquid account.`)}>
            {busy === "oneclick" ? "Waiting for your wallet…" : "Connect wallet & approve"}
          </button>
          <button className="mc-link hl-connect1-other" onClick={() => setManual(!manual)}>{manual ? "Hide other ways" : "Other ways ›"}</button>
        </section>
      )}

      {/* ---------------- three steps by hand (other ways, and the managed view) ---------------- */}
      {manual && <section className="mc-panel hl-connect">
        <div className="mc-hud">Connect in 3 steps · your own wallet keeps the money</div>

        <div className={`hl-cstep ${step1 ? "done" : "now"}`}>
          <span className="hl-cnum">{step1 ? "✓" : 1}</span>
          <div className="mc-grow">
            <b>Your Hyperliquid account</b>
            <p>The address of the wallet you use on Hyperliquid (MetaMask, Rabby, Ledger…). BotBun only reads it; it never asks for that wallet's key.</p>
            <div className="hl-row">
              <input className="hl-addr" placeholder="0x… your wallet address" value={addr} onChange={(e) => setAddr(e.target.value.trim())} spellCheck={false} />
              <button className="mc-btn sm go" disabled={busy !== "" || !addr || addr.toLowerCase() === s?.account} onClick={() => act("acct", () => invoke("hl_live_set_account", { address: addr }), "Account saved.")}>{step1 ? "Change" : "Save"}</button>
            </div>
            {step1 && s && (
              <div className="hl-row mc-mono" style={{ fontSize: 12.5 }}>
                <span>{main ? "Mainnet" : "Testnet"} balance: <b>{usd(s.unified ? s.account_value + s.spot_usdc : s.account_value, 2)}</b> {s.unified ? <> · <b>{usd(s.trade_free, 2)}</b> available to trade (unified account: Spot USDC is margin)</> : <> in Perps{s.spot_usdc > 0 ? <> · {usd(s.spot_usdc, 2)} in Spot</> : ""}</>}</span>
                {s.account_value === 0 && !main && <button className="mc-link" onClick={() => openUrl(s.faucet)}>Get free test USDC ›</button>}
              </div>
            )}
          </div>
        </div>

        <div className={`hl-cstep ${step2 ? "done" : step1 ? "now" : ""}`}>
          <span className="hl-cnum">{step2 ? "✓" : 2}</span>
          <div className="mc-grow">
            <b>BotBun's Agent Wallet</b>
            <p>A key made on this PC that can only place and cancel orders for you. It cannot withdraw. It is stored encrypted for your Windows account.</p>
            {!step2 ? (
              <div className="hl-row">
                <button className="mc-btn sm go" disabled={!step1 || busy !== ""} onClick={() => act("create", () => invoke("hl_live_create_agent"))}>Create Agent Wallet</button>
              </div>
            ) : (
              <div className="hl-row">
                <code className="hl-code">{s!.agent}</code>
                <button className="mc-btn sm" onClick={() => copy(s!.agent!)}>{copied ? "Copied ✓" : "Copy address"}</button>
                <span className="hl-faint" style={{ fontSize: 12 }}>{s!.agent_origin} · {s!.agent_created_ms ? day(s!.agent_created_ms) : ""}</span>
              </div>
            )}
          </div>
        </div>

        <div className={`hl-cstep ${step3 ? "done" : step2 ? "now" : ""}`}>
          <span className="hl-cnum">{step3 ? "✓" : 3}</span>
          <div className="mc-grow">
            <b>Approve it on Hyperliquid</b>
            {step3 ? (
              <p className="up">Approved as “{s!.approval!.name || "unnamed"}”{s!.approval!.valid_until_ms ? ` · valid until ${day(s!.approval!.valid_until_ms)}${daysLeft !== null ? ` (${daysLeft} days)` : ""}` : ""}. BotBun can now trade for you on {main ? "mainnet" : "testnet"}.</p>
            ) : (
              <>
                <p>Done once, on Hyperliquid's own site, signed by your wallet. BotBun turns green by itself when it sees the approval.</p>
                <ol className="hl-steps">
                  <li>Click <b>Open Hyperliquid API page</b> and connect the same wallet as in step 1.</li>
                  <li>Paste BotBun's address{step2 ? <> (<button className="mc-link" onClick={() => copy(s!.agent!)}>{copied ? "copied ✓" : "copy it"}</button>)</> : ""}, name it <b>BotBun</b>, choose how many days it stays valid.</li>
                  <li>Click <b>Authorize API Wallet</b> and confirm in your wallet.</li>
                </ol>
                <div className="hl-row">
                  <button className="mc-btn sm go" disabled={!step2} onClick={() => s && openUrl(s.api_page)}>Open Hyperliquid API page</button>
                  {step2 && <span className="hl-wait"><i />Waiting for the approval…</span>}
                </div>
              </>
            )}
          </div>
        </div>

        {step2 && (
          <div className="hl-row hl-manage">
            <span className="hl-faint" style={{ fontSize: 12 }}>Manage:</span>
            <button className="mc-link" onClick={() => s && openUrl(s.api_page)}>Revoke or renew on Hyperliquid</button>
            {confirmForget
              ? <><button className="mc-btn sm st2-danger" onClick={() => act("forget", () => invoke("hl_live_forget_agent").then(() => setConfirmForget(false)), "Agent Wallet removed from this PC. Revoke it on Hyperliquid too.")}>Remove key from this PC</button><button className="mc-link" onClick={() => setConfirmForget(false)}>Keep it</button></>
              : <button className="mc-link" onClick={() => setConfirmForget(true)}>Replace or remove the key</button>}
            <span className="hl-faint" style={{ fontSize: 12 }}>BotBun fee: {s?.builder_fee ? `${s.builder_fee} of each fill` : "none"}</span>
          </div>
        )}
      </section>}

      {/* Positions and orders: Positions page; placing orders: the Trade button. */}
    </section>
  );
}

type FeeStatus = { builder: string; perp: string; spot: string; max: string; need: number; account: string | null; approved: number | null; error: string | null };

/// BotBun's trading fee on one network. New live trades wait until the
/// account's own wallet has approved it (the owner's rule, 2026-11-30).
function FeeCard({ net, step, onDone }: { net: Net; step?: boolean; onDone?: () => void }) {
  const [f, setF] = useState<FeeStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const load = () => invoke<FeeStatus>("hl_builder_status", { net }).then(setF).catch((e) => setErr(String(e)));
  useEffect(() => { load(); }, [net]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!f) return null;
  const ok = f.approved != null && f.approved >= f.need;
  const short = `${f.builder.slice(0, 6)}…${f.builder.slice(-4)}`;
  const approve = async () => {
    setBusy(true); setErr("");
    try { await invoke<number>("hl_builder_approve", { net }); } catch (e) { setErr(String(e)); } finally { setBusy(false); load(); onDone?.(); }
  };
  return (
    <section className={`hl-connect1 hl-feecard ${net} ${ok ? "ok" : ""}`} aria-label={`BotBun fee on ${net}`}>
      <div className="mc-grow">
        <b>{step && !ok && <span className="hl-stepn">Step 2 of 2</span>}{ok ? `BotBun fee approved on ${net}` : `Approve BotBun's fee on ${net}`}</b>
        <span className="hl-faint" title={`${f.perp} of each fill on perpetuals, ${f.spot} on spot, opening and closing fills alike, paid to ${f.builder}. ` + (ok ? "You can revoke it on Hyperliquid any time; new trades then wait until you approve again." : `New trades on ${net} wait until you approve it. Your wallet signs once in the browser (no gas); the Agent Wallet can't. Closing and cancelling work without it.`)}>
          {f.perp} perps · {f.spot} spot · to <span className="mc-mono">{short}</span>{ok ? "" : " · one signature, no gas"}
        </span>
        {f.error && f.approved == null && <span className="hl-faint">Couldn't check the approval: {f.error} <button className="mc-link" onClick={load}>Check again</button></span>}
        {busy && <span className="hl-wait"><i />Finish in the browser tab that just opened; this updates by itself.</span>}
        {err && <span className="down" role="alert">{err}</span>}
      </div>
      {!ok && <button className="mc-btn go" disabled={busy} onClick={approve}>{busy ? "Waiting for your wallet…" : "Approve fee"}</button>}
    </section>
  );
}

void [Account];
function Account({ s, busy, act, net }: { s: Status; busy: string; act: (n: string, f: () => Promise<unknown>, ok?: string) => Promise<void>; net: Net }) {
  return (
    <>
      <section className="mc-panel hl-pfstats">
        <div><span className="mc-hud">Account value</span><b className="mc-mono">{usd(s.account_value, 2)}</b><em>{net === "mainnet" ? "USDC in Perps (real)" : "testnet USDC"}</em></div>
        <div><span className="mc-hud">Free to trade</span><b className="mc-mono">{usd(s.trade_free, 2)}</b><em>{s.unified ? "unified: Spot + Perps" : "not used as margin"}</em></div>
        <div><span className="mc-hud">Margin in use</span><b className="mc-mono">{usd(s.margin_used, 2)}</b><em>{s.positions.length} position{s.positions.length === 1 ? "" : "s"}</em></div>
        <div><span className="mc-hud">Open P&amp;L</span><b className={`mc-mono ${s.positions.reduce((a, p) => a + p.pnl, 0) >= 0 ? "up" : "down"}`}>{money(s.positions.reduce((a, p) => a + p.pnl, 0))}</b><em>{s.orders.length} open order{s.orders.length === 1 ? "" : "s"}</em></div>
      </section>
      <div className="hl-pfgrid">
        <div className="hl-side-col">
          <section className="mc-panel">
            <div className="mc-hud">Positions on Hyperliquid</div>
            {s.positions.length === 0 ? <div className="mc-muted" style={{ fontSize: 13, padding: "10px 0" }}>No open positions.</div> : (
              <div className="hl-scroll"><table className="hl-table hl-pftable">
                <thead><tr><th>Position</th><th className="r">Size</th><th className="r">Entry</th><th className="r">Mark</th><th className="r">Liq.</th><th className="r">P&amp;L</th><th></th></tr></thead>
                <tbody>{s.positions.map((p) => (
                  <tr key={p.coin}>
                    <td><span className={`hl-side ${p.side}`}>{p.side === "long" ? "▲ Long" : "▼ Short"}</span> <b>{p.coin}</b> <span className="hl-faint">{p.leverage}x</span></td>
                    <td className="r mono">{usd(p.value, 2)}<div className="hl-faint">{p.size} {p.coin}</div></td>
                    <td className="r mono">{fmtPx(p.entry_px)}</td><td className="r mono">{fmtPx(p.mark_px)}</td>
                    <td className="r mono hl-faint">{p.liq_px ? fmtPx(p.liq_px) : "—"}</td>
                    <td className={`r mono ${p.pnl >= 0 ? "up" : "down"}`}>{money(p.pnl)}<div className="hl-faint">{p.roe_pct.toFixed(2)}% ROE</div></td>
                    <td><button className="mc-btn sm" disabled={busy !== ""} onClick={() => act(`close-${p.coin}`, () => invoke<string[]>("hl_live_close", { coin: p.coin, net }).then((r) => r), `${p.coin} closed at market; its stop/target orders were cancelled.`)}>{busy === `close-${p.coin}` ? "Closing…" : "Close"}</button></td>
                  </tr>))}</tbody>
              </table></div>
            )}
          </section>
          <section className="mc-panel">
            <div className="mc-hud">Open orders · stops and targets sit on the exchange</div>
            {s.orders.length === 0 ? <div className="mc-muted" style={{ fontSize: 13, padding: "10px 0" }}>No open orders.</div> : (
              <div className="hl-scroll"><table className="hl-table">
                <thead><tr><th>Order</th><th>Type</th><th className="r">Size</th><th className="r">Price</th><th className="r">Trigger</th><th></th></tr></thead>
                <tbody>{s.orders.map((o) => (
                  <tr key={o.oid}>
                    <td><b>{o.coin}</b> <span className={o.side === "buy" ? "up" : "down"}>{o.side}</span>{o.reduce_only && <span className="hl-faint"> · reduce-only</span>}</td>
                    <td>{o.kind}</td><td className="r mono">{o.sz}</td><td className="r mono">{fmtPx(o.px)}</td><td className="r mono">{o.trigger_px ? fmtPx(o.trigger_px) : "—"}</td>
                    <td><button className="mc-link" disabled={busy !== ""} onClick={() => act(`cancel-${o.oid}`, () => invoke("hl_live_cancel", { coin: o.coin, oid: o.oid, net }), "Order cancelled.")}>Cancel</button></td>
                  </tr>))}</tbody>
              </table></div>
            )}
          </section>
        </div>
        <Ticket key={net} busy={busy} act={act} free={s.trade_free} net={net} />
      </div>
    </>
  );
}

function Ticket({ busy, act, free, net }: { busy: string; act: (n: string, f: () => Promise<unknown>, ok?: string) => Promise<void>; free: number; net: Net }) {
  const [tkMax, setTkMax] = useState(3);
  useEffect(() => { invoke<number>("hl_hand_max_leverage").then(setTkMax).catch(() => {}); }, []);
  const [mkts, setMkts] = useState<LiveMarket[]>([]);
  const [coin, setCoin] = useState("BTC");
  const [side, setSide] = useState<"long" | "short">("long");
  const [size, setSize] = useState(net === "mainnet" ? 10 : 20);
  const [lev, setLev] = useState(1);
  const [kind, setKind] = useState<"market" | "limit">("market");
  const [limitPx, setLimitPx] = useState(0);
  const [stop, setStop] = useState(3);
  const [target, setTarget] = useState(6);
  const [confirm, setConfirm] = useState(false);
  const [result, setResult] = useState<string[]>([]);
  useEffect(() => {
    const load = () => invoke<LiveMarket[]>("hl_live_markets", { net }).then(setMkts).catch(() => {});
    load(); const t = window.setInterval(load, 15_000); return () => window.clearInterval(t);
  }, []);
  const m = useMemo(() => mkts.find((x) => x.coin === coin), [mkts, coin]);
  const ref = kind === "limit" && limitPx > 0 ? limitPx : m?.mid ?? 0;
  const dir = side === "long" ? 1 : -1;
  const notional = size * lev;
  const popular = ["BTC", "ETH", "SOL", "HYPE"].filter((c) => mkts.some((x) => x.coin === c));
  return (
    <aside className="mc-panel hl-ticket">
      <div className="mc-hud" style={net === "mainnet" ? { color: "#FF6B8A" } : undefined}>Order ticket · {net === "mainnet" ? "MAINNET · real money" : "testnet"}</div>
      <div className="hl-bigseg">{(["long", "short"] as const).map((v) => <button key={v} className={side === v ? `on ${v}` : ""} onClick={() => setSide(v)}><b>{v === "long" ? "▲ Long" : "▼ Short"}</b></button>)}</div>
      <label className="hl-tk"><span>Coin</span>
        <select value={coin} onChange={(e) => setCoin(e.target.value)}>{popular.map((c) => <option key={c}>{c}</option>)}<option disabled>──────</option>{mkts.filter((x) => !popular.includes(x.coin)).map((x) => <option key={x.coin}>{x.coin}</option>)}</select>
        <em className="mc-mono">{m ? fmtPx(m.mid) : "…"}</em></label>
      <label className="hl-tk"><span>Order</span><select value={kind} onChange={(e) => setKind(e.target.value as "market" | "limit")}><option value="market">Market</option><option value="limit">Limit</option></select>
        {kind === "limit" && <input type="number" value={limitPx || ""} placeholder="price" onChange={(e) => setLimitPx(Number(e.target.value))} />}</label>
      <label className="hl-tk"><span>Margin $</span><input type="number" min={1} value={size} onChange={(e) => setSize(Number(e.target.value))} /></label>
      <label className="hl-tk"><span>Leverage</span><select className="hl-tk-lev" value={lev} onChange={(e) => setLev(Number(e.target.value))}>{levSteps(tkMax).map((v) => <option key={v} value={v}>{v}x{v > 3 ? " ⚠" : ""}</option>)}</select></label>
      <label className="hl-tk"><span>Stop-loss %</span><input type="number" min={0.3} step={0.5} value={stop} onChange={(e) => setStop(Number(e.target.value))} /><em className="mc-mono down">{ref ? fmtPx(ref * (1 - dir * stop / 100)) : ""}</em></label>
      <label className="hl-tk"><span>Take-profit %</span><input type="number" min={0} step={0.5} value={target} onChange={(e) => setTarget(Number(e.target.value))} /><em className="mc-mono up">{ref && target ? fmtPx(ref * (1 + dir * target / 100)) : "none"}</em></label>
      <div className="hl-money">Position about <b>{usd(notional, 2)}</b> ({ref ? (notional / ref).toPrecision(4) : "…"} {coin}). If the stop is hit you lose about <b>{usd(notional * stop / 100, 2)}</b>. Free: {usd(free, 2)}. Minimum order on Hyperliquid: $10 position.</div>
      {!confirm
        ? <button className="mc-btn go" disabled={busy !== "" || !m || notional < 10 || !(stop > 0)} onClick={() => setConfirm(true)}>Review order</button>
        : <div className="hl-row">
            <button className="mc-btn go" disabled={busy !== ""} onClick={() => act("order", () => invoke<string[]>("hl_live_order", { net, req: { coin, side, size_usd: size, leverage: lev, kind, limit_px: kind === "limit" ? limitPx : null, stop_pct: stop, target_pct: target || null } }).then((r) => setResult(r)), `Order sent to Hyperliquid ${net}.`).then(() => setConfirm(false))}>{busy === "order" ? "Sending…" : net === "mainnet" ? `Place ${side} ${coin} with REAL money` : `Place ${side} ${coin} on testnet`}</button>
            <button className="mc-link" onClick={() => setConfirm(false)}>Cancel</button>
          </div>}
      {result.length > 0 && <div className="hl-result mc-mono">{result.map((r, k) => <div key={k}>{r}</div>)}</div>}
      <p className="mc-muted" style={{ fontSize: 11.5, margin: 0 }}>The stop-loss and take-profit are placed on Hyperliquid with the order and trigger on its mark price, so they work even when this PC is off. Market orders fill within 1 % of the mid price or not at all. Your per-trade limit applies; the kill switch blocks new orders.</p>
    </aside>
  );
}

/// Account setting: the most leverage the person's own trades may use.
function MaxLeverageCard() {
  const [v, setV] = useState<number | null>(null);
  const [draft, setDraft] = useState(3);
  const [msg, setMsg] = useState("");
  useEffect(() => { invoke<number>("hl_hand_max_leverage").then((x) => { setV(x); setDraft(x); }).catch((e) => setMsg(String(e))); }, []);
  const save = (x: number) => invoke<number>("hl_set_hand_max_leverage", { value: x }).then((y) => { setV(y); setDraft(y); setMsg(`Saved: up to ${y}x.`); window.dispatchEvent(new Event(MAXLEV_EVENT)); }).catch((e) => setMsg(String(e)));
  if (v === null) return null;
  return (
    <section className="mc-panel hl-maxlev">
      <div className="hl-maxlev-h">
        <div>
          <div className="mc-hud">Trading settings · trade box and agents</div>
          <b>Max leverage</b>
          <p className="hl-faint">The highest leverage the trade box offers. Each market has its own cap on Hyperliquid (BTC 40x, many coins 3x–20x). It also caps the leverage you can pick for each agent.</p>
        </div>
        <div className="hl-maxlev-now mc-mono">{v}x</div>
      </div>
      <div className="hl-maxlev-row">
        {[3, 5, 10, 20, 25, 40, 50].map((x) => <button key={x} className={`htb-chip ${draft === x ? "on" : ""}`} onClick={() => setDraft(x)}>{x}x</button>)}
        <label className={`hl-maxlev-other ${[3, 5, 10, 20, 25, 40, 50].includes(draft) ? "" : "on"}`}>
          <span>Other</span>
          <input type="text" inputMode="numeric" maxLength={2} aria-label="Other max leverage, 1 to 50" placeholder="1–50" value={String(draft)} onFocus={(e) => e.target.select()} onChange={(e) => { const d = e.target.value.replace(/[^0-9]/g, ""); if (d) setDraft(Math.max(1, Math.min(50, Number(d)))); }} />
          <b>x</b>
        </label>
        <button className="mc-btn sm go" disabled={draft === v} onClick={() => save(draft)}>Save</button>
      </div>
      {draft > 10 && draft !== v && <div className="htb-warn">At {draft}x a {(100 / draft).toFixed(1)}% price move against you wipes out the margin. Stops must sit very close to the entry.</div>}
      {msg && <div className="hl-faint">{msg}</div>}
    </section>
  );
}

/// The parts both networks share: your wallet and BotBun's Agent Wallet.
function SharedWallet() {
  const [st, setSt] = useState<Status | null>(() => lastStatus<Status>("mainnet"));
  const [explain, setExplain] = useState(false);
  const [confirmNew, setConfirmNew] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [copied, setCopied] = useState("");
  const load = () => liveStatus<Status>("mainnet").then((x) => { if (!x.error) setSt(x); }).catch(() => {});
  useEffect(() => { load(); }, []);
  if (!st?.agent) return null;
  const copy = async (t: string, which: string) => { try { await navigator.clipboard.writeText(t); setCopied(which); window.setTimeout(() => setCopied(""), 2000); } catch { /* select it by hand */ } };
  const renew = async () => {
    setBusy(true); setMsg(null);
    try {
      const was = await invoke<string[]>("hl_agent_wallet_renew");
      setConfirmNew(false);
      setMsg({ ok: true, text: `New Agent Wallet made on this PC. Approve it in ${was.length ? was.join(" and ") : "each network"} below (Connect wallet & approve); approving it under the old name revokes the old one there.` });
      load();
    } catch (e) { setMsg({ ok: false, text: String(e) }); } finally { setBusy(false); }
  };
  return (
    <section className="mc-panel hl-sharedw">
      <div className="hl-sharedw-row">
        <div className="hl-addrbox">
          <span className="hl-addrbox-l">Your wallet · holds the money</span>
          <code className="hl-addrbox-v">{st.account ?? "not set"}</code>
          {st.account && <div className="hl-addrbox-a">
            <button className="mc-btn sm" onClick={() => copy(st.account!, "wallet")}>{copied === "wallet" ? "Copied ✓" : "Copy"}</button>
            <button className="mc-link" onClick={() => openUrl(`https://app.hyperliquid.xyz/explorer/address/${st.account}`)}>View on Hyperliquid ›</button>
          </div>}
        </div>
        <span className="hl-sharedw-arrow" aria-hidden="true">allows →</span>
        <div className="hl-addrbox agent">
          <span className="hl-addrbox-l">Agent Wallet · this PC · trades only, can't withdraw</span>
          <code className="hl-addrbox-v">{st.agent}</code>
          <div className="hl-addrbox-a">
            <button className="mc-btn sm" onClick={() => copy(st.agent!, "agent")}>{copied === "agent" ? "Copied ✓" : "Copy"}</button>
            <button className="mc-link" onClick={() => openUrl(`https://app.hyperliquid.xyz/explorer/address/${st.agent}`)}>View on Hyperliquid ›</button>
            <div className="mc-grow" />
            {!confirmNew && <button className="mc-btn sm" disabled={busy} onClick={() => setConfirmNew(true)}>Create a new Agent Wallet</button>}
          </div>
        </div>
      </div>
      <div className="hl-awexplain">
        <span title="A separate wallet BotBun made on this PC. You allowed it to place and cancel orders on your Hyperliquid account; it cannot withdraw or move your money, and your own wallet's key is never asked for."><b>Agent Wallet</b> places and cancels orders for you; it <b>can't withdraw</b>.</span>
        <button className="mc-link" aria-expanded={explain} onClick={() => setExplain(!explain)}>{explain ? "Less" : "What is an Agent Wallet?"}</button>
        {explain && (
          <ul className="hl-awlist">
            <li><b>Your wallet</b> (MetaMask, Rabby, Ledger…) holds the money on Hyperliquid. BotBun only reads its address.</li>
            <li><b>The Agent Wallet</b> lives only in this desktop app, encrypted for your Windows account. Hyperliquid lets an approved agent wallet trade for you, nothing more: no withdrawals, no transfers.</li>
            <li>It is why agents and stops can act without asking your wallet to sign every order. It is approved separately on mainnet and testnet (below).</li>
            <li>You can <b>revoke</b> it on Hyperliquid at any time, or <b>create a new one</b> here: approved under the same name, the old one stops working.</li>
            <li>If this PC may be compromised: revoke it on Hyperliquid first, then create a new one.</li>
          </ul>
        )}
      </div>
      {confirmNew && (
        <div className="hl-keyconfirm">
          <span>BotBun makes a new Agent Wallet on this PC. Then approve it in each network below; it is approved under the old wallet's name, so <b>the old Agent Wallet stops working</b> there. Open trades keep their stops on the exchange; agents on testnet or mainnet pause opening trades until the new one is approved.</span>
          <button className="mc-btn sm st2-danger" disabled={busy} onClick={renew}>{busy ? "Making it…" : "Create new Agent Wallet"}</button>
          <button className="mc-link" onClick={() => setConfirmNew(false)}>Cancel</button>
        </div>
      )}
      {msg && <div className={msg.ok ? "st4-notice ok" : "mc-err"} role="status">{msg.text}</div>}
    </section>
  );
}
