// Account → Phone: pair the user's Android phone as a remote control.
// The phone link runs in this app (src-tauri/src/hl/phone); the phone app is
// a separate project (BotBunMobile). Nothing passes
// through a server of ours.
import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import "../MissionControl.css";
import "./hl.css";

type Device = { id: number; name: string; created_ts: number; last_seen_ts: number; last_addr: string; has_key: boolean };
type Otp = { device: string; otp: string; expires: number; tries_left: number };
type Pending = { id: number; device: string; addr: string; at: number };
type Status = {
  on: boolean; port: number | null; addrs: string[]; tailscale: boolean; pc: string;
  keep_awake: boolean; pairing_expires: number | null;
  pending: Pending[]; otp: Otp[]; devices: Device[];
};
type Pair = { svg: string; payload: string; expires: number; addrs: string[]; port: number; fingerprint: string };
type LogRow = { ts: number; device: string; cmd: string; level: string; ok: boolean; note: string };

const ago = (ms: number) => {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} days ago`;
};
const CMD_WORDS: Record<string, string> = {
  hl_halt: "Stop all agents", hl_set_running: "Start or stop an agent", hl_close_group: "Close a paper trade",
  hl_live_trade_close: "Close a live trade", hl_live_close: "Close a position", hl_set_check_every: "Change check interval",
  hl_set_live: "Change network", hl_set_limits: "Change paper limits", hl_set_live_limits: "Change live limits",
  hl_set_hand_max_leverage: "Change leverage cap", hl_save_agent: "Save an agent", hl_delete_agent: "Delete an agent",
};

export default function HlPhone() {
  const [s, setS] = useState<Status | null>(null);
  const [pair, setPair] = useState<Pair | null>(null);
  const [log, setLog] = useState<LogRow[]>([]);
  const [msg, setMsg] = useState("");
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState("");
  const [now, setNow] = useState(Date.now());
  const [showText, setShowText] = useState(false);
  const alive = useRef(true);

  const load = () => {
    invoke<Status>("hl_phone_status").then((x) => { if (alive.current) setS(x); }).catch((e) => setErr(String(e)));
    invoke<LogRow[]>("hl_phone_log", { limit: 8 }).then((x) => { if (alive.current) setLog(x); }).catch(() => {});
  };
  useEffect(() => {
    alive.current = true;
    load();
    const un = [listen("phone-pair-request", load), listen("phone-pair-otp", () => { setPair(null); load(); }), listen("phone-paired", () => { setPair(null); load(); setMsg("Phone paired."); })];
    return () => { alive.current = false; un.forEach((p) => p.then((f) => f())); };
  }, []);
  // Quick refresh while pairing, slow otherwise.
  const pairing = !!pair || !!s?.pending.length || !!s?.otp.length;
  useEffect(() => {
    const t = window.setInterval(() => { setNow(Date.now()); load(); }, pairing ? 2000 : 15000);
    return () => window.clearInterval(t);
  }, [pairing]);
  useEffect(() => { if (pair && now > pair.expires) setPair(null); }, [now, pair]);

  const run = async (name: string, f: () => Promise<unknown>, ok?: string) => {
    setBusy(name); setErr(""); setMsg("");
    try { await f(); if (ok) setMsg(ok); } catch (e) { setErr(String(e)); }
    setBusy(""); load();
  };
  // Never hide the panel: show that it is waiting, or why it failed.
  if (!s) {
    return (
      <section className="mc-panel hl-phone" aria-label="Phone">
        <div className="mc-hud">Phone · Android remote control</div>
        <b>Control BotBun from your phone</b>
        {err ? <p className="hl-err" role="status" style={{ margin: 0 }}>The phone link did not answer: {err}</p> : <p className="hl-faint" style={{ margin: 0 }}>Checking the phone link…</p>}
      </section>
    );
  }
  const left = pair ? Math.max(0, Math.round((pair.expires - now) / 1000)) : 0;

  return (
    <section className="mc-panel hl-phone" aria-label="Phone">
      <div className="hl-phone-h">
        <div>
          <div className="mc-hud">Phone · Android remote control</div>
          <b>Control BotBun from your phone</b>
          <p className="hl-faint">
            Your phone becomes a remote for this PC: see agents and trades, start or stop agents, close trades. Your keys and
            agents stay here; the phone holds only a pairing token. It works on your home Wi-Fi, and anywhere through your own
            Tailscale. Agents run only while this PC is on.
          </p>
        </div>
        <label className="hl-phone-sw">
          <span>{s.on ? "On" : "Off"}</span>
          <input type="checkbox" role="switch" checked={s.on} disabled={!!busy}
            onChange={(e) => run("on", () => invoke("hl_phone_set_on", { on: e.target.checked }).then(() => { if (!e.target.checked) setPair(null); }), e.target.checked ? "Phone link on." : "Phone link off. Paired phones can't connect until you turn it on.")} />
        </label>
      </div>

      {s.on && (
        <div className="hl-phone-reach mc-mono">
          Reachable at {s.addrs.length ? s.addrs.map((a) => `${a}${a.startsWith("100.") ? " (Tailscale)" : ""}`).join(" and ") : "no network"}
          {s.port ? ` · port ${s.port}` : ""}
          {!s.tailscale && <span className="hl-faint"> · Tailscale not found: the phone works on home Wi-Fi only</span>}
        </div>
      )}

      {s.pending.map((p) => (
        <div key={p.id} className="hl-phone-ask" role="alert">
          <div><b>Allow “{p.device}” to control BotBun?</b><div className="hl-faint">From {p.addr} · only allow a phone you just scanned with</div></div>
          <div className="hl-row">
            <button className="mc-btn sm go" disabled={!!busy} onClick={() => run("ans", () => invoke("hl_phone_answer", { id: p.id, allow: true }))}>Allow</button>
            <button className="mc-btn sm" disabled={!!busy} onClick={() => run("ans", () => invoke("hl_phone_answer", { id: p.id, allow: false }), "Not allowed.")}>Don't allow</button>
          </div>
        </div>
      ))}

      {s.otp.map((o) => {
        const sec = Math.max(0, Math.round((o.expires - now) / 1000));
        return (
          <div key={o.device + o.expires} className="hl-phone-otp" role="status">
            <div>
              <b>Type this code on “{o.device}”</b>
              <div className="hl-faint">It confirms this pairing once. It is not a password. Expires in {Math.floor(sec / 60)}:{String(sec % 60).padStart(2, "0")} · {o.tries_left} {o.tries_left === 1 ? "try" : "tries"} left</div>
            </div>
            <div className="hl-phone-otpnum mc-mono" aria-label={`Code ${o.otp.split("").join(" ")}`}>{o.otp.slice(0, 3)} {o.otp.slice(3)}</div>
          </div>
        );
      })}

      {pair ? (
        <div className="hl-phone-pair">
          <div className="hl-phone-qr" dangerouslySetInnerHTML={{ __html: pair.svg }} aria-label="Pairing QR code" />
          <div className="hl-phone-pairtx">
            <b>Scan with BotBun on your phone</b>
            <ol className="hl-faint">
              <li>Open the BotBun app on your Android phone.</li>
              <li>Tap Scan and point the camera at this code.</li>
              <li>Click Allow here, then type the 6-digit code this PC shows into the phone.</li>
            </ol>
            <div className="hl-faint">Code works once and expires in <span className="mc-mono">{Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}</span></div>
            <div className="hl-row">
              <button className="mc-btn sm" onClick={() => { invoke("hl_phone_pair_cancel"); setPair(null); }}>Cancel</button>
              <button className="mc-btn sm" onClick={() => setShowText((x) => !x)}>{showText ? "Hide code text" : "Enter code by hand"}</button>
            </div>
            {showText && <textarea className="kb-input hl-phone-text mc-mono" readOnly value={pair.payload} onFocus={(e) => e.target.select()} aria-label="Pairing code text" />}
          </div>
        </div>
      ) : (
        <div className="hl-row">
          <button className="mc-btn go" disabled={!!busy} onClick={() => run("pair", () => invoke<Pair>("hl_phone_pair_start").then((p) => { setPair(p); setShowText(false); }))}>Pair a phone</button>
        </div>
      )}

      <div className="hl-phone-list">
        <div className="mc-hud">Paired phones</div>
        {s.devices.length === 0 && <div className="hl-faint">No phone paired yet.</div>}
        {s.devices.map((d) => (
          <div key={d.id} className="hl-phone-dev">
            <div><b>{d.name}</b>{!d.has_key && <span className="hl-phone-old"> · older version: pair again to approve actions</span>}<div className="hl-faint">Paired {new Date(d.created_ts).toLocaleDateString()} · last seen {ago(d.last_seen_ts)}{d.last_addr ? ` · ${d.last_addr.startsWith("100.") ? "via Tailscale" : "via Wi-Fi"}` : ""}</div></div>
            <button className="mc-btn sm hl-danger" disabled={!!busy} onClick={() => run("rev", () => invoke("hl_phone_revoke", { id: d.id }), `${d.name} can no longer connect.`)}>Revoke</button>
          </div>
        ))}
        <div className="hl-faint" style={{ fontSize: 11.5 }}>A phone that hasn't connected for 30 days is removed and has to pair again.</div>
      </div>

      <div className="hl-phone-dev">
        <div>
          <b>Approvals use the phone's own lock</b>
          <div className="hl-faint">The phone opens with its fingerprint, face or screen PIN. Risky actions (starting a live agent, letting agents trade again after a stop, changing limits or leverage) are approved the same way and checked here on the PC. Looking, stopping and closing need no approval.</div>
        </div>
      </div>

      <div className="hl-phone-dev">
        <div>
          <b>Keep this PC awake while agents run</b>
          <div className="hl-faint">Agents stop when Windows sleeps, and a phone can't wake the PC. The screen can still turn off. On a laptop this uses more battery.</div>
        </div>
        <label className="hl-phone-sw">
          <span>{s.keep_awake ? "On" : "Off"}</span>
          <input type="checkbox" role="switch" checked={s.keep_awake} disabled={!!busy}
            onChange={(e) => run("awake", () => invoke("hl_phone_set_keep_awake", { on: e.target.checked }))} />
        </label>
      </div>

      {log.length > 0 && (
        <div className="hl-phone-list">
          <div className="mc-hud">Recent changes from phones</div>
          {log.map((r, i) => (
            <div key={i} className="hl-phone-log mc-mono">
              <span>{new Date(r.ts).toLocaleString()}</span>
              <span>{r.device}</span>
              <span>{CMD_WORDS[r.cmd] ?? r.cmd}</span>
              <span className={r.ok ? "up" : "down"}>{r.ok ? "done" : r.note || "refused"}</span>
            </div>
          ))}
        </div>
      )}

      {(err || msg) && <p className={err ? "hl-err" : "kb-fine"} role="status" style={{ margin: 0 }}>{err || msg}</p>}
    </section>
  );
}
