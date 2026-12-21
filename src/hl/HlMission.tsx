import { useEffect, useRef, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { cachedAgents, loadAgents } from "./cache";
import { NET_WORD, TF, cap, describe, everyText, fmtPx, netOf, setupTitle, usd, type AiSources, type Policy, type SetupOut, type Side } from "./model";
import "../MissionControl.css";
import "./hl.css";

type Pos = { id: number; grp: string; coin: string; side: Side; entry_px: number; mark: number; pnl: number; pnl_pct: number; margin: number; leverage: number };
type AgentView = { id: number; name: string; policy: Policy; running: boolean; live?: number; equity: number; realised_pnl: number; unrealised: number; trades: number; open: Pos[]; events: { ts: number; kind: string; text: string }[] };
type LogLine = { agent_id: number; agent: string; ts: number; kind: string; text: string };
type ScanRow = { ts: number; setup_idx: number; checked: number; passed: number; best: string; ms: number };
type ScanStats = { agent_id: number; scans: number; coins_checked: number; scans_24h: number; coins_checked_24h: number; passed_24h: number; recent: ScanRow[] };
type Limits = { per_trade_usd: number; daily_open_usd: number; weekly_open_usd: number; daily_loss_usd: number; weekly_loss_usd: number };
type LimitsView = { limits: Limits; usage: { opened_today: number; opened_week: number; pnl_today: number; pnl_week: number } };
const miniKey = (a: number, i: number) => `hl:scan-mini:${a}-${i}`;
// Collapsed unless the user expanded it (the Live panel is the animation now).
const readMini = (a: number, i: number) => { try { return localStorage.getItem(miniKey(a, i)) !== "0"; } catch { return true; } };
type Live = { sweeps: number; last_sweep_ms: number; sweep_secs: number; agents: Record<string, { ts: number; setups: (SetupOut | null)[] }> };

const clock = (ts: number) => new Date(ts).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
const KIND_COLOR: Record<string, string> = { open: "#4DFFB4", close: "#FF6B8A", wait: "#FFC24B", skip: "#FFC24B", create: "#3CF0FF", edit: "#B86BFF", switch: "#B86BFF" };
const RULE_ICON = "M4 18 9 12l4 3 7-8M15 7h5v5";
const TRADE_ICON = "M5 12l4 4 10-10";

/// One running setup, replayed rule by rule along the scan track. The motion
/// is display only: every ✓ and ✗ is the engine's own latest result.

type AiLogRow = { id: number; setup_idx: number; ts: number; kind: string; by: string; coins: string; outcome: string; ok: boolean; reply: string; prompt: string; ms: number };

/// A reply as the AI wrote it; JSON is laid out so it can be read.
function prettyReply(raw: string): string {
  const t = raw.includes("</think>") ? raw.slice(raw.lastIndexOf("</think>") + 8) : raw;
  const a = t.indexOf("{"), b = t.lastIndexOf("}");
  if (a >= 0 && b > a) {
    try { return JSON.stringify(JSON.parse(t.slice(a, b + 1)), null, 2); } catch { /* not JSON: shown as written */ }
  }
  return t.trim();
}

/// Every question this agent's setup put to the AI and the reply it got, newest first.
export function AiReplies({ agentId, idx, tick, kind, start = 10 }: { agentId: number; idx: number; tick: number; kind?: string; start?: number }) {
  const [rows, setRows] = useState<AiLogRow[] | null>(null);
  const [limit, setLimit] = useState(start);
  const [open, setOpen] = useState<Record<number, "reply" | "sent" | undefined>>({});
  useEffect(() => {
    invoke<AiLogRow[]>("hl_ai_log", { agentId, limit: 500 }).then((r) => setRows(r.filter((x) => x.setup_idx === idx && (!kind || x.kind === kind)))).catch(() => setRows([]));
  }, [agentId, idx, tick, kind]);
  if (!rows) return null;
  const shown = rows.slice(0, limit);
  const toggle = (id: number, what: "reply" | "sent") => setOpen((o) => ({ ...o, [id]: o[id] === what ? undefined : what }));
  return (
    <div className="hl-aireplies">
      <div className="mc-hud">AI replies · {rows.length ? `${rows.length} kept (newest first)` : "none yet"}</div>
      {rows.length === 0 && <div className="mc-muted hl-airow-empty">The AI is asked at each check; its replies will appear here.</div>}
      {shown.map((r) => {
        const picked = r.ok && !/^no trade/i.test(r.outcome) && r.kind === "pick";
        return (
          <div key={r.id} className={`hl-airow ${!r.ok ? "bad" : picked ? "good" : ""}`}>
            <div className="hl-airow-top mc-mono">
              <span className="mc-muted">{new Date(r.ts).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" })}</span>
              <b>{r.by || "no AI"}</b>
              {r.ms > 0 && <span className="mc-muted">{(r.ms / 1000).toFixed(1)} s</span>}
              <span className="mc-muted">{r.kind === "pick" ? "looked at" : r.kind === "review" ? "reviewed open trade" : "second opinion on"} {r.coins}</span>
            </div>
            <div className="hl-airow-out">{r.outcome}</div>
            <div className="hl-airow-btns">
              {r.reply && <button onClick={() => toggle(r.id, "reply")} aria-expanded={open[r.id] === "reply"}>{open[r.id] === "reply" ? "Hide reply" : "AI's reply"}</button>}
              {r.prompt && <button onClick={() => toggle(r.id, "sent")} aria-expanded={open[r.id] === "sent"}>{open[r.id] === "sent" ? "Hide" : "What was sent"}</button>}
            </div>
            {open[r.id] === "reply" && <pre className="hl-airow-pre">{prettyReply(r.reply)}</pre>}
            {open[r.id] === "sent" && <pre className="hl-airow-pre">{r.prompt}</pre>}
          </div>
        );
      })}
      {rows.length > limit && <button className="hl-aimore" onClick={() => setLimit(limit + 20)}>Show older ({rows.length - limit} more)</button>}
    </div>
  );
}

function ScanPanel({ agent, idx, out, halted, nextIn, inTrade, stats, tick, embedded, onAiHistory }: { agent: AgentView; idx: number; out: SetupOut | null | undefined; halted: boolean; nextIn: number | null; inTrade: boolean; stats?: ScanStats; tick: number; embedded?: boolean; onAiHistory?: (agentId: number) => void }) {
  const s = agent.policy.setups[idx];
  const aiTrader = s.mode === "screen" && !!s.ai_pick;
  const usesAi = aiTrader || !!agent.policy.ai;
  const rules = s.rules;
  const steps = rules.length + 1; // the rules, then the trade decision
  const [at, setAt] = useState(0);
  const [mini, setMini] = useState(() => readMini(agent.id, idx));
  const isMini = !embedded && mini;
  const toggleMini = () => { const v = !mini; setMini(v); try { localStorage.setItem(miniKey(agent.id, idx), v ? "1" : "0"); } catch { /* remembered for this session only */ } };
  const pnl = agent.realised_pnl + agent.unrealised;
  const [coinIx, setCoinIx] = useState(0);
  const per = out?.per ?? [];
  const coins = per.length ? per : [];
  const screen = s.mode === "screen";
  // A screener runs through every coin quickly; one coin or a pair slowly.
  const stepMs = screen ? 140 : 900;
  const cur = coins.length ? coins[coinIx % coins.length] : null;

  useEffect(() => {
    const t = window.setInterval(() => {
      setAt((a) => {
        if (a + 1 > steps + 1) { setCoinIx((c) => c + 1); return 0; } // short pause on the verdict
        return a + 1;
      });
    }, stepMs);
    return () => window.clearInterval(t);
  }, [steps, stepMs]);

  const shownAt = Math.min(at, steps - 1);
  const ruleOf = (i: number) => cur?.results.find((x) => x.id === rules[i]?.id);
  const ordered = cur ? out?.orders.some((o) => o.coin === cur.coin) : false;
  const verdict = inTrade ? "inTrade" : !out ? "loading" : ordered ? "trade" : cur && cur.hit && cur.thin ? "thin" : cur && cur.hit && out && !out.filt_ok ? "filter" : "wait";
  const label = s.mode === "pair" ? `${s.legs[0].coin}/${s.legs[1].coin}` : cur?.coin ?? s.legs[0].coin;
  const passed = cur?.passed ?? 0;
  const live = agent.running && !halted;

  return (
    <section className={`mc-panel sl ${live ? "live" : ""} ${isMini ? "mini" : ""}${embedded ? " hl-embed" : ""}`} aria-label={`Chart scan of ${agent.name}`}>
      <div className="sl-head">
        {!embedded && <div className="sl-title">
          <div>
            <div className="mc-hud" style={{ color: "#3CF0FF" }}>Agent details · {halted ? "stopped by kill switch" : live ? "live" : "paused"}</div>
            <h2 className="sl-name">
              {agent.name}{agent.policy.setups.length > 1 ? ` · setup ${idx + 1}` : ""}
              <span className={`hl-livetag ${netOf(agent.live)}`} title="Where this agent's new trades go">{NET_WORD[netOf(agent.live)]}</span>
              <span className="sl-chain">Hyperliquid</span>
            </h2>
            <div className="mc-muted" style={{ fontSize: 12 }}>{setupTitle(s)} · rules checked every {everyText(agent.policy.check_every_min || 1)}</div>
          </div>
        </div>}
        <div className="sl-stats">
          {!aiTrader && <div className={passed >= (cur?.need ?? 1) && cur ? "ok" : ""}><b className="mc-mono">{cur ? `${passed}/${cur.total}` : "—"}</b><span>rules true</span></div>}
          {!aiTrader && <div><b className="mc-mono">{cur ? cur.need : "—"}</b><span>needed</span></div>}
          {screen && <div className="ok"><b className="mc-mono">{per.filter((p) => p.hit).length}/{per.length}</b><span>coins pass</span></div>}
          <div><b className="mc-mono">{stats ? stats.scans.toLocaleString() : "—"}</b><span>scans done</span></div>
          {screen && <div><b className="mc-mono">{stats ? stats.coins_checked_24h.toLocaleString() : "—"}</b><span>coins checked · 24 h</span></div>}
          <div className={pnl > 0 ? "ok" : pnl < 0 ? "bad" : ""}><b className="mc-mono">{pnl >= 0 ? "+" : "-"}${Math.abs(pnl).toFixed(2)}</b><span>paper P&amp;L{agent.open.length ? ` · ${agent.open.length} open` : ""}</span></div>
          <div><b className="mc-mono">{nextIn === null ? "—" : nextIn <= 0 ? "now" : nextIn >= 60 ? `${Math.floor(nextIn / 60)}m ${String(nextIn % 60).padStart(2, "0")}s` : `${nextIn}s`}</b><span>next rule check</span></div>
          {!embedded && <button className="sl-mini-tog" onClick={toggleMini} aria-expanded={!mini} title={mini ? "Show the console and scan records" : "Show only the animation"}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={mini ? "M6 9l6 6 6-6" : "M18 15l-6-6-6 6"} /></svg>
            <span>{mini ? "Expand" : "Minimize"}</span>
          </button>}
        </div>
      </div>

      {!isMini && <div className="sl-track" role="img" aria-label={`${label}: rule ${shownAt + 1} of ${steps}`}>
        <div className="sl-rail"><div className="sl-fill" style={{ width: `${(shownAt / Math.max(1, steps - 1)) * 100}%` }} /></div>
        {rules.map((r, i) => {
          const x = ruleOf(i);
          const st = i < at ? (x ? (x.pass ? "pass" : "fail") : "none") : "idle";
          return (
            <div key={r.id} className={`sl-node ${st} ${i === shownAt ? "here" : ""}`} title={`${cap(describe(r))}${x ? ` · ${x.val}` : ""}`}>
              <div className="sl-dot"><em className="sl-num">{i + 1}</em>
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={RULE_ICON} /></svg>
              </div>
              <span className="mc-hud">{r.src === "self" ? (s.mode === "screen" ? "coin" : s.legs[0].coin) : r.src.replace("/USD", "")} {TF[r.tf]}</span>
            </div>
          );
        })}
        <div className={`sl-node ${at >= steps ? (verdict === "trade" || verdict === "inTrade" ? "pass" : "fail") : "idle"} ${shownAt === steps - 1 ? "here" : ""}`}>
          <div className="sl-dot"><em className="sl-num">✓</em>
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={TRADE_ICON} /></svg>
          </div>
          <span className="mc-hud">Trade</span>
        </div>
        <div className={`sl-chip ${at >= steps ? (verdict === "trade" ? "passed" : verdict === "inTrade" ? "passed" : "waiting") : ""}`} style={{ left: `calc(28px + (100% - 56px) * ${shownAt / Math.max(1, steps - 1)})` }}>
          <span>{label}</span>
        </div>
      </div>}

      {!isMini && screen && coins.length > 0 && (
        <div className="hl-coingrid" aria-label="Coins in this scan">
          {coins.map((p, k) => {
            const here = k === coinIx % coins.length;
            const st = p.hit ? (out?.orders.some((o) => o.coin === p.coin) ? "buy" : "pass") : p.passed > 0 ? "part" : "fail";
            return <span key={p.coin} className={`hl-coinchip ${st} ${here ? "here" : ""}`} title={`${p.coin}: ${p.passed} of ${p.total} rules true${p.thin ? " · too thin" : ""}`}>{p.coin}<i>{p.passed}/{p.total}</i></span>;
          })}
        </div>
      )}

      {!isMini && <div className="sl-console mc-mono" aria-live="polite">
        <div className="sl-cl head">
          <span className="mc-muted">&gt;</span> <b>{label}</b> <span className="sl-src">{s.legs.map((l) => `${l.side} ${s.mode === "screen" ? "" : l.coin}`).join(" + ")}</span>{" "}
          <span className="mc-muted">· Hyperliquid · {out ? "latest check" : "first check running…"}</span>
        </div>
        {rules.map((r, i) => {
          if (i >= at) return null;
          const x = ruleOf(i);
          return (
            <div key={r.id} className={`sl-cl ${x ? (x.pass ? "pass" : "fail") : "skip"}`}>
              <span className="sl-mark">{x ? (x.pass ? "✓" : "✗") : "–"}</span>
              <span className="sl-stage" style={{ whiteSpace: "nowrap", minWidth: 110 }}>{i + 1} · {x?.chart.replace("/USD", "") ?? ""} {TF[r.tf]}</span>
              <span>{cap(describe(r))}{x ? ` — ${x.val}` : ""}</span>
            </div>
          );
        })}
        {at >= steps && (
          <div className={`sl-cl verdict ${verdict === "trade" || verdict === "inTrade" ? "passed" : "waiting"}`}>
            <span className="sl-mark">→</span>
            <b>{aiTrader && verdict !== "inTrade" ? "AI DECIDES" : verdict === "trade" ? `${NET_WORD[netOf(agent.live)]} ${s.legs[0].side.toUpperCase()}` : verdict === "inTrade" ? "IN A TRADE" : verdict === "thin" ? "TOO THIN" : verdict === "filter" ? "MARKET FILTER SAYS WAIT" : verdict === "loading" ? "CHECKING" : "WAITING"}</b>
            <span>
              {aiTrader && verdict !== "inTrade" ? "the AI picks coin, long or short, stop and target at each check — its replies are below"
                : verdict === "trade" ? `rules true: opens on the next check`
                : verdict === "inTrade" ? "holding its trade; stop-loss and target are watched every 20 s"
                : cur ? `${cur.passed} of ${cur.total} true, needs ${cur.need}` : ""}
            </span>
          </div>
        )}
        {at < steps && <div><span className="mc-muted">&gt;</span> <span className="mc-caret" /></div>}
      </div>}

      {!isMini && !onAiHistory && stats && stats.recent.filter((r) => r.setup_idx === idx).length > 0 && (
        <div className="hl-scans">
          <div className="mc-hud">Scan records · {stats.scans.toLocaleString()} scans, {stats.coins_checked.toLocaleString()} coin checks in total · last 24 h: {stats.scans_24h} scans, {stats.passed_24h} passes</div>
          <div className="hl-scanrows mc-mono">
            {stats.recent.filter((r) => r.setup_idx === idx).slice(0, 5).map((r) => (
              <div key={r.ts}>
                <span className="mc-muted">{clock(r.ts)}</span>
                <span>{r.checked} {r.checked === 1 ? "coin" : "coins"} checked</span>
                <span className={r.passed ? "up" : "mc-muted"}>{r.passed} passed</span>
                <span>{r.best ? `best ${r.best}` : "—"}</span>
                <span className="mc-muted">{(r.ms / 1000).toFixed(1)} s</span>
              </div>
            ))}
          </div>
        </div>
      )}

      {!isMini && onAiHistory && (
        <button className="hl-openlink" onClick={() => onAiHistory(agent.id)} title="Scan records, everything the agent did, and every AI question and reply">
          <span><b>History</b></span>
          <span className="mc-muted">{stats ? `${stats.scans.toLocaleString()} scans` : "scans"} · activity{usesAi ? " · AI replies" : ""}</span>
          <span className="hl-openlink-go">Open ›</span>
        </button>
      )}
      {!isMini && !onAiHistory && usesAi && <AiReplies agentId={agent.id} idx={idx} tick={tick} />}
    </section>
  );
}

/// The Live panel at the top of Mission control (design: artifact "BotBun
/// Pages"). Display only: each running setup's coins pass a scanner line, and
/// its rule lights show the engine's latest ✓ / ✗ for the coin under the line.
/// Nothing here asks Hyperliquid for anything; it replays `hl_live` results.
function LivePanel({ agents, live, halted, soonest, everySecs, detail }: { agents: AgentView[]; live: Live | null; halted: boolean; soonest: number | null; everySecs: number; detail: (a: AgentView, k: number) => ReactNode }) {
  const openKey = (a: number, k: number) => `hl:live-open:${a}-${k}`;
  const [opened, setOpened] = useState<Record<string, boolean>>({});
  const isOpen = (a: number, k: number) => { const key = openKey(a, k); if (key in opened) return opened[key]; try { return localStorage.getItem(key) === "1"; } catch { return false; } };
  const toggle = (a: number, k: number) => { const key = openKey(a, k), v = !isOpen(a, k); setOpened((o) => ({ ...o, [key]: v })); try { localStorage.setItem(key, v ? "1" : "0"); } catch { /* this session only */ } };
  const [step, setStep] = useState(0);
  useEffect(() => {
    if (halted) return;
    const t = window.setInterval(() => setStep((n) => n + 1), 1500);
    return () => window.clearInterval(t);
  }, [halted]);
  const lanes = agents.flatMap((a) => a.policy.setups.map((s, k) => ({ a, s, k, out: live?.agents[a.id]?.setups[k] ?? null })));
  const coinsWatched = lanes.reduce((n, l) => n + (l.s.mode === "screen" ? (l.out?.per.length ?? l.s.markets.length) : l.s.mode === "pair" ? 2 : 1), 0);
  let tick: { coin: string; text: string; ok: boolean } | null = null;
  const ringPct = soonest === null || everySecs <= 0 ? 0 : Math.max(0, Math.min(1, 1 - soonest / everySecs));
  const nextTxt = soonest === null ? "first check running…" : soonest <= 0 ? "Checking now…" : soonest >= 60 ? `Next check ${Math.floor(soonest / 60)}:${String(soonest % 60).padStart(2, "0")}` : `Next check 0:${String(soonest).padStart(2, "0")}`;
  return (
    <section className={`mc-panel hl-live ${halted ? "stopped" : ""}`} aria-label="Live scan">
      <div className="hl-live-h">
        <b className="hl-live-t"><i className="hl-beat" />{halted ? "Stopped" : "Live"}</b>
        <span className="hl-live-sub">{halted ? "Kill switch is on: no new trades. Stops and targets still run." : `Watching ${coinsWatched} coin${coinsWatched === 1 ? "" : "s"} · ${agents.length} agent${agents.length === 1 ? "" : "s"} · requests spaced for Hyperliquid's limit`}</span>
        <span className="hl-ring">
          <svg viewBox="0 0 30 30" aria-hidden="true"><circle className="bg" cx="15" cy="15" r="12" /><circle className="fg" cx="15" cy="15" r="12" style={{ strokeDashoffset: 75.4 * (1 - ringPct) }} /></svg>
          <span className="mc-mono">{nextTxt}</span>
        </span>
      </div>
      {lanes.map(({ a, s, k, out }) => {
        const ai = s.mode === "screen" && !!s.ai_pick;
        const items = s.mode === "screen"
          ? (out?.per.map((p) => p.coin) ?? s.markets).slice(0, 40)
          : s.rules.map((r) => `${r.src === "self" ? s.legs[0].coin : r.src.replace("/USD", "")} ${TF[r.tf] ?? ""}`);
        const belt = items.length ? items : [s.legs[0].coin];
        const per = out?.per ?? [];
        const cur = per.length ? per[step % per.length] : null;
        const res = (id: number) => cur?.results.find((x) => x.id === id);
        if (cur && !tick) {
          const firstFalse = s.rules.findIndex((r) => res(r.id) && !res(r.id)!.pass);
          tick = ai
            ? { coin: cur.coin, text: "in the AI's list for this check", ok: true }
            : firstFalse < 0
              ? { coin: cur.coin, text: `all ${cur.total} rules true${out?.orders.some((o) => o.coin === cur.coin) ? " · trade opens on this check" : ""}`, ok: true }
              : { coin: cur.coin, text: `rule ${firstFalse + 1} false (${res(s.rules[firstFalse].id)!.val})`, ok: false };
        }
        const due = !!out?.orders.length || a.open.some((p) => p.grp.startsWith(`${a.id}-${k}-`));
        const verdict = due ? "pass" : "work";
        // A belt of one or two charts looked empty: repeat it to fill the strip.
        const fill: string[] = [];
        while (fill.length < 14) fill.push(...belt);
        const secs = Math.max(10, fill.length * 1.4);
        return (
          <div className="hl-lanewrap" key={`${a.id}-${k}`}>
          <div className={`hl-lane ${isOpen(a.id, k) ? "open" : ""}`}>
            <div className="hl-lane-id">
              <span className={`sl-bot hl-lane-bot ${halted ? "" : verdict}`} aria-hidden="true">
                <svg width="22" height="22" viewBox="0 0 32 32" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M16 3v4" /><circle cx="16" cy="3" r="1.4" className="sl-ant" />
                  <rect x="5" y="8" width="22" height="17" rx="6" />
                  <circle cx="12" cy="16" r="2.2" className="sl-eye" /><circle cx="20" cy="16" r="2.2" className="sl-eye" />
                  <path d="M12.5 21h7" /><path d="M3 14v5M29 14v5" />
                </svg>
              </span>
              <div className="hl-lane-name"><b><span className={`hl-livetag sm ${netOf(a.live)}`} title="Where this agent's new trades go">{NET_WORD[netOf(a.live)]}</span>{a.name}{a.policy.setups.length > 1 ? ` · ${k + 1}` : ""}</b><small>{setupTitle(s)}</small></div>
            </div>
            <div className={`hl-belt ${halted ? "still" : ""}`}>
              <div className="hl-belt-in" style={{ animationDuration: `${secs}s` }}>
                {[...fill, ...fill].map((c, i) => <span key={i}>{c}</span>)}
              </div>
              <i className="hl-beam" />
            </div>
            <div className="hl-lights">
              {ai ? <i className="ai">AI</i> : s.rules.map((r, i) => { const x = res(r.id); return <i key={r.id} className={x ? (x.pass ? "y" : "n") : ""} title={`Rule ${i + 1}${x ? ` · ${x.val}` : ""}`}>R{i + 1}</i>; })}
              {!ai && s.filters.length > 0 && <i className={out ? (out.filt_ok ? "y" : "n") : ""} title="Market filter">F</i>}
            </div>
            <span className={`hl-lane-pnl mc-mono ${a.realised_pnl + a.unrealised >= 0 ? "up" : "down"}`} title="Paper P&L of this agent">
              {a.realised_pnl + a.unrealised >= 0 ? "+" : "-"}${Math.abs(a.realised_pnl + a.unrealised).toFixed(2)}<small>{a.open.length ? `${a.open.length} open` : "no trade"}</small>
            </span>
            <button className="hl-lane-tog" onClick={() => toggle(a.id, k)} aria-expanded={isOpen(a.id, k)} title={isOpen(a.id, k) ? "Hide details" : "Details: stats, console, scan records, AI replies"}>
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={isOpen(a.id, k) ? "M18 15l-6-6-6 6" : "M6 9l6 6 6-6"} /></svg>
            </button>
          </div>
          {isOpen(a.id, k) && <div className="hl-lane-detail">{detail(a, k)}</div>}
          </div>
        );
      })}
      <div className="hl-tick mc-mono" aria-live="off">
        <b>›</b>
        {tick ? <em key={`${step}`} className={(tick as { ok: boolean }).ok ? "" : "bad"}>{(tick as { coin: string }).coin} · {(tick as { text: string }).text}</em>
          : <em key={`${step}`}>{(() => {
              const held = agents.find((a) => a.open.length > 0);
              const aiA = agents.find((a) => a.policy.setups.some((x) => x.mode === "screen" && !!x.ai_pick));
              if (held && (step % 2 === 0 || !aiA)) return `${held.name} · holding ${held.open.map((p) => `${p.side} ${p.coin}`).join(", ")} · stop and target watched every 20 s`;
              if (aiA) return `${aiA.name} · the AI picks coin, side, stop and target at each check`;
              return "first check running…";
            })()}</em>}
      </div>
    </section>
  );
}

/// Mission control for Hyperliquid agents: the chart scan of every running
/// agent, the decision log, open trades and the kill switch.
export default function HlMission({ onAgents, onSources, onAiSettings, onAccount, onAiHistory, onPositions }: { onAgents: () => void; onSources: () => void; onAiSettings: () => void; onAccount?: () => void; onAiHistory?: (agentId: number) => void; onPositions?: (net: "paper" | "testnet" | "mainnet") => void }) {
  void onSources; // data feed status lives in Settings; the light shows it here
  // Get started card (UI only): hidden by the user, remembered on this PC.
  const [hideStart, setHideStart] = useState(() => { try { return localStorage.getItem("hl:getstarted-hidden") === "1"; } catch { return false; } });
  // Read once when the page opens (it asks Hyperliquid when an account is saved).
  // Read from this computer (no network), so a slow or blocked Hyperliquid
  // never shows a connected account as "not connected". Either network counts.
  const [acct, setAcct] = useState<{ account: string | null; approval: unknown | null; mainnet: boolean; testnet: boolean } | null>(null);
  useEffect(() => {
    const read = () => invoke<{ account: string | null; mainnet: unknown | null; testnet: unknown | null }>("hl_live_saved")
      .then((s) => setAcct({ account: s.account, approval: s.mainnet ?? s.testnet, mainnet: !!s.account && !!s.mainnet, testnet: !!s.account && !!s.testnet }))
      .catch(() => {});
    read();
    const t = window.setInterval(read, 15_000);
    return () => window.clearInterval(t);
  }, []);
  const [agents, setAgents] = useState<AgentView[] | null>(() => cachedAgents<AgentView>());
  const [log, setLog] = useState<LogLine[]>([]);
  const [live, setLive] = useState<Live | null>(null);
  const [scanStats, setScanStats] = useState<ScanStats[]>([]);
  const [lim, setLim] = useState<LimitsView | null>(null);
  const [editLim, setEditLim] = useState<Limits | null>(null);
  const [halted, setHalted] = useState(false);
  const [filter, setFilter] = useState<"all" | "trades" | "waits">("all");
  const [confirmResume, setConfirmResume] = useState(false);
  const [err, setErr] = useState("");
  const [now, setNow] = useState(Date.now());
  const [flash, setFlash] = useState(false);
  const [ais, setAis] = useState<AiSources | null>(null);
  const [tick, setTick] = useState(0);
  const logRef = useRef<HTMLDivElement>(null);
  const [liveOpen, setLiveOpen] = useState<{ network: string; pnl: number }[]>([]);
  const [liveUse, setLiveUse] = useState<Record<"testnet" | "mainnet", [number, number] | null>>({ testnet: null, mainnet: null });
  // Live account balance per network for the Home cards: Perps value plus Spot
  // USDC (on a unified account Spot already is the margin, so it is not added
  // twice). Only for connected networks, once a minute (the backend shares a
  // reading under 5 s old with the other screens).
  const [liveBal, setLiveBal] = useState<Record<"testnet" | "mainnet", { total: number; free: number; feeOk: boolean | null } | null>>({ testnet: null, mainnet: null });
  const [balTick, setBalTick] = useState(0);
  const [feeBusy, setFeeBusy] = useState<"" | "testnet" | "mainnet">("");
  const [feeErr, setFeeErr] = useState<Record<string, string>>({});
  const approveFee = async (n: "testnet" | "mainnet") => {
    setFeeBusy(n); setFeeErr((x) => ({ ...x, [n]: "" }));
    try { await invoke<number>("hl_builder_approve", { net: n }); } catch (e) { setFeeErr((x) => ({ ...x, [n]: String(e) })); } finally { setFeeBusy(""); setBalTick((t) => t + 1); }
  };
  useEffect(() => {
    const read = () => (["testnet", "mainnet"] as const).forEach((n) => {
      if (!acct?.[n]) return;
      invoke<{ account_value: number; spot_usdc: number; unified: boolean; trade_free: number; error: string | null; fee_ok?: boolean | null }>("hl_live_status", { net: n })
        .then((st) => { if (!st.error) setLiveBal((x) => ({ ...x, [n]: { total: st.unified ? Math.max(st.account_value, st.spot_usdc) : st.account_value + st.spot_usdc, free: st.trade_free, feeOk: st.fee_ok ?? null } })); })
        .catch(() => {});
    });
    read();
    const t = window.setInterval(read, 60_000);
    return () => window.clearInterval(t);
  }, [acct?.testnet, acct?.mainnet, balTick]);
  // Live limits per network, shown and edited beside the paper limits.
  type LiveLim = { per_trade_usd: number; daily_loss_usd: number; weekly_loss_usd: number };
  const [limTab, setLimTab] = useState<"paper" | "testnet" | "mainnet">("paper");
  const [liveLim, setLiveLim] = useState<Record<"testnet" | "mainnet", LiveLim | null>>({ testnet: null, mainnet: null });
  const [limSaved, setLimSaved] = useState<Record<string, boolean>>({});
  const [editLive, setEditLive] = useState<LiveLim | null>(null);
  const readLive = () => {
    (["testnet", "mainnet"] as const).forEach((n) => invoke<LiveLim>("hl_live_limits", { net: n }).then((l) => setLiveLim((x) => ({ ...x, [n]: l }))).catch(() => {}));
    invoke<Record<string, boolean>>("hl_live_limits_saved").then(setLimSaved).catch(() => {});
  };
  useEffect(() => { readLive(); }, []);
  useEffect(() => {
    const read = () => {
      invoke<{ network: string; pnl: number }[]>("hl_live_trades").then(setLiveOpen).catch(() => {});
      // Live P&L today and this week per network, for the network cards.
      (["testnet", "mainnet"] as const).forEach((n) => invoke<[number, number]>("hl_live_usage", { net: n }).then((u) => setLiveUse((x) => ({ ...x, [n]: u }))).catch(() => {}));
    };
    read();
    const t = window.setInterval(read, 20_000);
    return () => window.clearInterval(t);
  }, []);

  const load = () => {
    loadAgents<AgentView>().then(setAgents).catch((e) => setErr(String(e)));
    invoke<LogLine[]>("hl_events_all", { limit: 200 }).then(setLog).catch(() => {});
    invoke<Live>("hl_live").then(setLive).catch(() => {});
    invoke<ScanStats[]>("hl_scan_stats").then(setScanStats).catch(() => {});
    invoke<LimitsView>("hl_limits").then(setLim).catch(() => {});
    invoke<{ halted: boolean }>("hl_status").then((s) => setHalted(s.halted)).catch(() => {});
  };
  useEffect(() => {
    load();
    const t = window.setInterval(load, 10_000);
    const c = window.setInterval(() => setNow(Date.now()), 1000);
    const un = listen<number>("hl-sweep", () => { load(); setTick((n) => n + 1); setFlash(true); window.setTimeout(() => setFlash(false), 2500); });
    return () => { window.clearInterval(t); window.clearInterval(c); un.then((f) => f()); };
  }, []);
  // Is an AI connected in Settings? (a cloud key, or the local model running with its model downloaded)
  useEffect(() => {
    const check = () => invoke<AiSources>("hl_ai_sources").then(setAis).catch(() => {});
    check();
    const t = window.setInterval(check, 60_000);
    return () => window.clearInterval(t);
  }, []);

  const halt = async (on: boolean) => {
    setErr("");
    try { setHalted(await invoke<boolean>("hl_halt", { on })); setConfirmResume(false); } catch (e) { setErr(String(e)); }
  };

  const running = (agents ?? []).filter((a) => a.running);
  const open = (agents ?? []).flatMap((a) => a.open.map((p) => ({ ...p, agent: a.name })));
  const pnl = (agents ?? []).reduce((s, a) => s + a.realised_pnl + a.unrealised, 0);
  const shown = log.filter((l) => filter === "all" || (filter === "trades" ? ["open", "close"].includes(l.kind) : ["wait", "skip"].includes(l.kind)));
  const nextIn = live?.last_sweep_ms ? Math.max(0, Math.round(live.sweep_secs - (now - live.last_sweep_ms) / 1000)) : null;
  // Each agent's own rule schedule, counted from its last check.
  const nextFor = (a: AgentView): number | null => {
    const t = live?.agents[a.id]?.ts;
    if (!t) return null;
    return Math.max(0, Math.round((a.policy.check_every_min || 1) * 60 - (now - t) / 1000));
  };
  const nextRule = running.map(nextFor).filter((x): x is number => x !== null);
  const soonest = nextRule.length ? Math.min(...nextRule) : null;
  // Share of all rules of running agents that are true right now.
  let tTrue = 0, tAll = 0;
  running.forEach((a) => live?.agents[a.id]?.setups.forEach((o) => { const p = o?.per[0]; if (p) { tTrue += p.passed; tAll += p.total; } }));
  const pctTrue = tAll ? (tTrue / tAll) * 100 : 0;

  const aiReady = ais ? ais.list.length > 1 || ais.local_ready : true;
  const aiAgents = (agents ?? []).filter((a) => a.policy.ai || a.policy.setups.some((x) => x.ai_pick));
  const aiLabel = ais ? (ais.auto === "local" ? (ais.local_ready ? "Local model" : "") : (ais.list.find((x) => x.id === ais.auto)?.label ?? "")) : "";

  return (
    <div className="mc">
      <header className="mc-top">
        <div className="mc-titlebox">
          <div className="mc-hud mc-shimmer">Hyperliquid chart agents{agents ? (["paper", "testnet", "mainnet"] as const).map((n) => { const c = agents.filter((a) => netOf(a.live) === n).length; return c ? ` · ${c} ${n}` : ""; }).join("") : ""}</div>
          <div className="mc-titlerow">
            <h1 style={{ margin: 0, fontSize: 24 }}>Mission control</h1>
            <div className={`mc-sys ${halted ? "bad" : ""}`}>
              <span className="mc-dot" />
              <span className="mc-hud">{halted ? "Kill switch on" : "All systems nominal"}</span>
              <span className="mc-mono">{clock(now)}</span>
            </div>
          </div>
        </div>
        <div className="mc-grow" />
        <button className={`mc-btn ${ais && !aiReady ? "warn" : ""}`} onClick={onAiSettings} title="Open Settings → AI">
          {!ais ? "AI …" : aiReady ? `AI: ${aiLabel || "connected"}` : "AI: not set up"}
        </button>
        {halted
          ? confirmResume
            ? <><button className="mc-btn go" onClick={() => halt(false)}>Yes, resume</button><button className="mc-btn" onClick={() => setConfirmResume(false)}>Keep stopped</button></>
            : <button className="mc-btn go" onClick={() => setConfirmResume(true)}>Resume trading</button>
          : <button className="mc-btn kill" onClick={() => halt(true)} title="No agent opens a new trade. Stop-losses, targets and exits on open paper trades keep working.">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="2" /></svg>
              Stop all agents
            </button>}
      </header>

      {halted && <div className="mc-panel mc-stopped" role="alert"><b>Kill switch is on.</b> No agent opens a new trade. Stop-losses, targets and exits on open paper trades still work.</div>}
      {ais && !aiReady && (
        <div className="mc-panel mc-aiwarn" role="alert">
          <div className="mc-grow">
            <b>AI is not set up yet.</b>{" "}
            {aiAgents.length > 0
              ? <>{aiAgents.length === 1 ? `"${aiAgents[0].name}" uses` : `${aiAgents.length} agents use`} AI, and {aiAgents.length === 1 ? "it" : "they"} cannot trade until an AI is connected.</>
              : <>The AI trader and the AI second opinion need an AI: add a cloud key (OpenAI, Anthropic, Gemini, OpenRouter) or run the free local model.</>}
          </div>
          <button className="mc-btn go" onClick={onAiSettings}>Set up AI</button>
        </div>
      )}
      {err && <div className="mc-err" role="alert">{err}<button onClick={() => setErr("")} aria-label="Dismiss">✕</button></div>}

      {running.length > 0 && <LivePanel agents={running} live={live} halted={halted} soonest={soonest} everySecs={Math.min(...running.map((a) => (a.policy.check_every_min || 1) * 60))}
        detail={(a, k) => <ScanPanel embedded onAiHistory={onAiHistory} agent={a} idx={k} out={live?.agents[a.id]?.setups[k]} halted={halted} nextIn={nextFor(a)} stats={scanStats.find((x) => x.agent_id === a.id)} tick={tick}
          inTrade={!live?.agents[a.id]?.setups[k] && a.open.some((p) => p.grp.startsWith(`${a.id}-${k}-`))} />} />}

      {(() => {
        if (!agents || hideStart) return null;
        const t1 = agents.length > 0, t2 = !!ais && aiReady, t3 = !!acct?.account && !!acct?.approval, t4 = !!limSaved.mainnet && !!limSaved.testnet;
        if (t1 && t2 && t3 && t4) return null;
        const done = [t1, t2, t3, t4].filter(Boolean).length;
        const task = (n: number, ok: boolean, title: string, sub: string, tag: string, btn: string, act?: () => void) => (
          <div className={`hl-gs-task ${ok ? "done" : ""}`}>
            <span className="hl-gs-n">{ok ? "✓" : n}</span>
            <div className="mc-grow"><b>{title}{tag && <em className="hl-gs-tag">{tag}</em>}</b><span>{sub}</span></div>
            {ok ? <span className="hl-gs-done">Done</span> : act && <button className={`mc-btn sm ${btn === "Open Agents" ? "go" : ""}`} onClick={act}>{btn}</button>}
          </div>
        );
        return (
          <section className="mc-panel hl-gs" aria-label="Get started">
            <div className="hl-gs-h">
              <b>Get started</b>
              <span className="hl-gs-bar"><i style={{ width: `${(done / 4) * 100}%` }} /></span>
              <span className="mc-mono mc-muted">{done} of 4</span>
              <button className="hl-gs-x" title="Hide" aria-label="Hide Get started" onClick={() => { setHideStart(true); try { localStorage.setItem("hl:getstarted-hidden", "1"); } catch { /* hidden for this session */ } }}>×</button>
            </div>
            {task(1, t2, "Connect an AI", t2 ? `AI: ${aiLabel || "connected"}` : "For the AI trader and second opinions. Rule agents work without it.", "OPTIONAL", "Set up AI", onAiSettings)}
            {task(2, t3, "Connect Hyperliquid", t3 ? "Trade-only key approved" : "Approve a trade-only key for testnet or mainnet. Paper agents don't need it.", "LATER", "Open Account", onAccount)}
            {task(3, t4, "Set your trading limits", t4 ? `Per trade: paper ${lim ? usd(lim.limits.per_trade_usd) : "—"} · testnet ${liveLim.testnet ? usd(liveLim.testnet.per_trade_usd) : "—"} · mainnet ${liveLim.mainnet ? usd(liveLim.mainnet.per_trade_usd) : "—"}` : `How much one trade may use and how much you may lose a day. ${(["mainnet", "testnet"] as const).map((n) => `${n === "mainnet" ? "Mainnet" : "Testnet"}: ${liveLim[n] ? usd(liveLim[n]!.per_trade_usd) : "—"} per trade, ${limSaved[n] ? "set by you" : "default, still to save"}`).join(" · ")}. An agent bigger than its network's limit cannot trade there.`, "BEFORE LIVE", "Set limits", () => {
              const n = limSaved.mainnet ? "testnet" : "mainnet";
              setLimTab(n); setEditLim(null); setEditLive(liveLim[n] ? { ...liveLim[n]! } : null);
              window.setTimeout(() => {
                const el = document.getElementById("hl-limits-panel");
                el?.scrollIntoView({ behavior: "smooth", block: "center" });
                el?.classList.remove("hl-flash"); void el?.offsetWidth; el?.classList.add("hl-flash");
                (el?.querySelector(".hl-limedit input") as HTMLInputElement | null)?.focus({ preventScroll: true });
              }, 50);
            })}
            {task(4, t1, "Make your first agent", t1 ? `${agents.length} agent${agents.length === 1 ? "" : "s"} saved` : "Pick a template. It runs on paper; change anything later.", "", "Open Agents", onAgents)}
          </section>
        );
      })()}

      {agents && (() => {
        // One card per network: balance, P&L, open trades and today's loss
        // against that network's own daily limit. Click opens its Positions tab.
        const sign = (v: number) => `${v >= 0 ? "+" : "−"}${usd(Math.abs(v), 2)}`;
        const tone = (v: number) => (v > 0 ? "up" : v < 0 ? "down" : "");
        const equity = agents.reduce((s, a) => s + a.equity, 0);
        const start = equity - pnl;
        const cards = (["paper", "testnet", "mainnet"] as const).map((n) => {
          const mine = agents.filter((a) => netOf(a.live) === n);
          const run = mine.filter((a) => a.running).length;
          const lt = liveOpen.filter((t) => t.network === n);
          const paper = n === "paper";
          const openN = paper ? open.length : lt.length;
          const openPnl = paper ? agents.reduce((s, a) => s + a.unrealised, 0) : lt.reduce((s, t) => s + t.pnl, 0);
          const use: [number, number] | null = paper ? (lim ? [lim.usage.pnl_today, lim.usage.pnl_week] : null) : liveUse[n];
          const limit = paper ? lim?.limits.daily_loss_usd : liveLim[n]?.daily_loss_usd;
          const lost = use ? Math.max(0, -use[0]) : 0;
          const share = limit ? Math.min(1, lost / limit) : 0;
          const linked = paper || !!acct?.[n];
          const bal = paper ? null : liveBal[n];
          return (
            <section key={n} className={`mc-panel hl-netcard ${n}`} aria-label={`${NET_WORD[n]} summary`}>
              <header className="hl-nc-h">
                <span className="hl-nc-name"><i className="hl-nc-dot" />{NET_WORD[n]}{n === "mainnet" && <em>Real money</em>}</span>
                <button className="hl-nc-ag" onClick={onAgents} title="Open Agents">
                  {mine.length ? <><b className={run ? "on" : ""}>{run}</b>/{mine.length} running</> : "No agents"}
                </button>
              </header>
              {!linked ? (
                <div className="hl-nc-off">
                  <span className="hl-nc-need">Not connected</span>
                  <p>Connect your Hyperliquid account before agents or the Trade button can use {NET_WORD[n].toLowerCase()}. Two signatures in your browser, no gas: a trade-only key (it can't withdraw), then BotBun's fee.</p>
                  <div className="hl-nc-steps"><span className="now">1 Connect account</span><span>2 Approve fee</span></div>
                  {onAccount && <button className="mc-btn go" onClick={onAccount}>Connect {NET_WORD[n].toLowerCase()} account</button>}
                </div>
              ) : !paper && bal?.feeOk === false ? (
                <div className="hl-nc-off">
                  <span className="hl-nc-need">Approve fee to finish</span>
                  <p>Your account is connected{bal ? ` (${usd(bal.total, 2)})` : ""}. New {NET_WORD[n].toLowerCase()} trades wait until you approve BotBun's fee: 0.04% of each fill on perpetuals, 0.4% on spot. One signature in your browser, no gas.</p>
                  <div className="hl-nc-steps"><span className="done">✓ Connect account</span><span className="now">2 Approve fee</span></div>
                  <button className="mc-btn go" disabled={feeBusy !== ""} onClick={() => approveFee(n as "testnet" | "mainnet")}>{feeBusy === n ? "Waiting for your wallet…" : "Approve fee"}</button>
                  {feeBusy === n && <p className="hl-nc-hint">Sign in the browser tab that just opened; this card updates by itself.</p>}
                  {feeErr[n] && <p className="down" role="alert">{feeErr[n]}</p>}
                </div>
              ) : (
                <button className="hl-nc-body" onClick={() => onPositions?.(n)} title={`Open ${NET_WORD[n].toLowerCase()} positions`}>
                  <div className="hl-nc-bal">
                    <span className="hl-nc-lbl">{paper ? "Paper equity" : "Account balance"}</span>
                    <b className="mc-mono">{paper ? usd(equity, 2) : bal ? usd(bal.total, 2) : "—"}</b>
                    <span className="hl-nc-sub mc-mono">
                      {paper
                        ? <><span className={tone(pnl)}>{sign(pnl)}</span> all time{start > 0 ? ` · ${pnl >= 0 ? "+" : "−"}${Math.abs(pnl / start * 100).toFixed(2)}%` : ""}</>
                        : bal ? <>{usd(bal.free, 2)} available to trade</> : "Reading balance…"}
                    </span>
                  </div>
                  <div className="hl-nc-stats">
                    <div><span className="hl-nc-lbl">Open P&amp;L</span><b className={`mc-mono ${tone(openPnl)}`}>{sign(openPnl)}</b></div>
                    <div><span className="hl-nc-lbl">Today</span><b className={`mc-mono ${tone(use?.[0] ?? 0)}`}>{use ? sign(use[0]) : "—"}</b></div>
                    <div><span className="hl-nc-lbl">This week</span><b className={`mc-mono ${tone(use?.[1] ?? 0)}`}>{use ? sign(use[1]) : "—"}</b></div>
                  </div>
                  <div className="hl-nc-foot">
                    <span>Open trades<b className="mc-mono">{openN}</b></span>
                    <span className="hl-nc-lim" title="Loss today against this network's daily loss limit. At the limit, its agents open no new trades until tomorrow.">
                      Daily loss
                      <i className={share >= 1 ? "full" : share >= 0.7 ? "near" : ""}><em style={{ width: `${share * 100}%` }} /></i>
                      <b className="mc-mono">{usd(lost, 0)} / {limit != null ? usd(limit, 0) : "—"}</b>
                    </span>
                  </div>
                </button>
              )}
            </section>
          );
        });
        return <div className="hl-netcards">{cards}</div>;
      })()}

      {running.length === 0 && (
        <section className="mc-panel mc-idle" aria-label="No agent running">
          <span className="sl-led" />
          <div className="mc-grow">
            <div className="mc-hud">Chart scan · off</div>
            <b>No agent is running.</b> <span className="mc-muted">Start one on paper in Agents and its chart scan plays here.</span>
          </div>
          <button className="mc-btn go" onClick={onAgents}>Open Agents</button>
        </section>
      )}

      <div className="mc-row">
        <section className="mc-panel mc-term">
          <div className="mc-termhead">
            <div className="mc-hud" style={{ color: "#4DFFB4" }}>Agent terminal</div>
            <div className="mc-filter" role="group" aria-label="Show">
              {([["all", "All"], ["trades", "Trades"], ["waits", "Waiting"]] as const).map(([k, label]) => (
                <button key={k} className={filter === k ? "on" : ""} aria-pressed={filter === k} onClick={() => setFilter(k)}>{label}</button>
              ))}
            </div>
            {(flash || running.length > 0) && !halted && <div className="mc-eq" aria-hidden="true"><span /><span /><span /><span /><span /></div>}
          </div>
          <div className="mc-log mc-mono" role="log" aria-live="polite" ref={logRef}>
            {shown.length === 0 && <div className="mc-muted">Nothing yet. Start an agent on paper; every decision it makes shows here.</div>}
            {shown.slice().reverse().map((l, k) => (
              <div key={k} className="mc-line">
                <span className="t">{clock(l.ts)}</span>{" "}
                <b style={{ color: KIND_COLOR[l.kind] ?? "#3CF0FF" }}>{l.kind.toUpperCase()}</b> <b>{l.agent}</b> <span>{l.text}</span>
              </div>
            ))}
            <div><span className="mc-muted">&gt;</span> <span className="mc-caret" /></div>
          </div>
        </section>

        <section className={`mc-panel mc-decide ${open.length ? "live" : ""}`}>
          <div className="mc-termhead"><div className="mc-hud" style={{ color: open.length ? "#4DFFB4" : undefined }}>{open.length ? `Open trades · ${open.length}` : "Open trades"}</div></div>
          {open.length ? (
            <div className="hl-otlist">
              {open.map((p) => (
                <div className="hl-ot" key={p.id} title={`${p.agent} · ${fmtPx(p.entry_px)} → ${fmtPx(p.mark)}`}>
                  <span className={`hl-ot-side ${p.side}`}>{p.side === "long" ? "▲" : "▼"}</span>
                  <div className="hl-ot-main"><b>{p.coin}</b><small>{p.agent} · {fmtPx(p.entry_px)} → {fmtPx(p.mark)}</small></div>
                  <span className={`mc-mono hl-ot-pnl ${p.pnl >= 0 ? "up" : "down"}`}>{p.pnl >= 0 ? "+" : ""}{usd(p.pnl, 2)}</span>
                </div>
              ))}
            </div>
          ) : (
            <div className="mc-muted mc-empty">Nothing open. When an agent's rules are true, its paper trade appears here, with its live P&amp;L.</div>
          )}
        </section>

        <section className="mc-side">
          <div className="mc-panel mc-gauge">
            <svg width="96" height="96" viewBox="0 0 96 96" role="img" aria-label={`${Math.round(pctTrue)} percent of rules true`}>
              <circle cx="48" cy="48" r="40" fill="none" stroke="rgba(255,255,255,0.07)" strokeWidth="8" />
              <circle cx="48" cy="48" r="40" fill="none" stroke="#3CF0FF" strokeWidth="8" strokeLinecap="round" strokeDasharray={`${(pctTrue / 100) * 251} 251`} transform="rotate(-90 48 48)" style={{ transition: "stroke-dasharray .8s ease" }} />
              <text x="48" y="53" textAnchor="middle" fill="#E8F1FF" fontFamily="JetBrains Mono, monospace" fontSize="17">{Math.round(pctTrue)}%</text>
            </svg>
            <div className="mc-capinfo">
              <div className="mc-hud">Rules true now</div>
              <div className="mc-mono mc-num">{tTrue} <span className="mc-muted">/ {tAll}</span></div>
              <div className="mc-hud" style={{ marginTop: 8 }}>Paper P&amp;L</div>
              <div className="mc-mono mc-num" style={{ color: pnl >= 0 ? "#4DFFB4" : "#FF6B8A" }}>{pnl >= 0 ? "+" : ""}{usd(pnl, 2)}</div>
            </div>
          </div>
          <div className="mc-panel hl-limits" id="hl-limits-panel">
            <div className="mc-termhead"><div className="mc-hud">Limits · all agents</div>
              {limTab === "paper" ? (!editLim && lim && <button className="mc-capedit" onClick={() => setEditLim({ ...lim.limits })}>Edit limits ›</button>)
                : (!editLive && liveLim[limTab] && <button className="mc-capedit" onClick={() => setEditLive({ ...liveLim[limTab]! })}>Edit limits ›</button>)}
            </div>
            <div className="hl-limtabs" role="tablist" aria-label="Limits for">
              {(["paper", "testnet", "mainnet"] as const).map((n) => <button key={n} role="tab" aria-selected={limTab === n} className={`${limTab === n ? "on" : ""} ${n}`} onClick={() => { setLimTab(n); setEditLive(null); setEditLim(null); }}>{n === "paper" ? "Paper" : n === "testnet" ? "Testnet" : "Mainnet"}{n !== "paper" && !limSaved[n] ? " ·" : ""}</button>)}
            </div>
            {limTab !== "paper" && !editLive && liveLim[limTab] && (
              <div className="hl-limrows mc-mono">
                <div><span>Most per trade</span><b>${liveLim[limTab]!.per_trade_usd.toFixed(0)}</b></div>
                <div><span>Daily loss limit</span><b>${liveLim[limTab]!.daily_loss_usd.toFixed(0)}</b></div>
                <div><span>Weekly loss limit</span><b>${liveLim[limTab]!.weekly_loss_usd.toFixed(0)}</b></div>
                <div className="mc-muted" style={{ fontSize: 11.5, fontFamily: "inherit" }}>{limSaved[limTab] ? "Set by you." : "Default, not set by you yet."} Agents on {limTab} bigger than the per-trade limit cannot trade there. Stops on Hyperliquid always work.</div>
              </div>
            )}
            {limTab !== "paper" && editLive && (
              <div className="hl-limedit">
                {([["per_trade_usd", "Most per trade"], ["daily_loss_usd", "Daily loss limit"], ["weekly_loss_usd", "Weekly loss limit"]] as [keyof LiveLim, string][]).map(([k, l]) => (
                  <label key={k}><span>{l}</span>$<input type="text" inputMode="decimal" value={String(editLive[k])} onChange={(e) => { const v = Number(e.target.value.replace(/[^0-9.]/g, "")); setEditLive({ ...editLive, [k]: isFinite(v) ? v : 0 }); }} /></label>
                ))}
                {limTab === "mainnet" && <div className="hl-netwarn" style={{ fontSize: 11.5 }}>Mainnet is real money. Start small; raise it once the agents behave as you expect.</div>}
                <div className="hl-row">
                  <button className="mc-btn sm go" onClick={() => invoke<LiveLim>("hl_set_live_limits", { net: limTab, limits: editLive }).then((v) => { setLiveLim((x) => ({ ...x, [limTab]: v })); setEditLive(null); setErr(""); readLive(); }).catch((e) => setErr(String(e)))}>Save {limTab} limits</button>
                  <button className="mc-btn sm" onClick={() => setEditLive(null)}>Cancel</button>
                </div>
              </div>
            )}
            {limTab === "paper" && lim && !editLim && (() => {
              const L = lim.limits, U = lim.usage, lossD = Math.max(0, -U.pnl_today), lossW = Math.max(0, -U.pnl_week);
              const bar = (used: number, cap: number, bad: boolean) => <span className="hl-bar"><i style={{ width: `${Math.min(100, cap ? used / cap * 100 : 0)}%`, background: bad ? "#FF5C7A" : "#3CF0FF" }} /></span>;
              return (
                <div className="hl-limrows mc-mono">
                  <div><span>Per trade</span><b>${L.per_trade_usd.toFixed(0)}</b></div>
                  <div><span>Opened today</span><b>${U.opened_today.toFixed(0)} / ${L.daily_open_usd.toFixed(0)}</b>{bar(U.opened_today, L.daily_open_usd, false)}</div>
                  <div><span>Opened this week</span><b>${U.opened_week.toFixed(0)} / ${L.weekly_open_usd.toFixed(0)}</b>{bar(U.opened_week, L.weekly_open_usd, false)}</div>
                  <div><span>Loss today</span><b className={lossD ? "down" : ""}>${lossD.toFixed(2)} / ${L.daily_loss_usd.toFixed(0)}</b>{bar(lossD, L.daily_loss_usd, true)}</div>
                  <div><span>Loss this week</span><b className={lossW ? "down" : ""}>${lossW.toFixed(2)} / ${L.weekly_loss_usd.toFixed(0)}</b>{bar(lossW, L.weekly_loss_usd, true)}</div>
                </div>
              );
            })()}
            {limTab === "paper" && editLim && (
              <div className="hl-limedit">
                {([["per_trade_usd", "Per trade"], ["daily_open_usd", "Opened per day"], ["weekly_open_usd", "Opened per week"], ["daily_loss_usd", "Daily loss limit"], ["weekly_loss_usd", "Weekly loss limit"]] as [keyof Limits, string][]).map(([k, l]) => (
                  <label key={k}><span>{l}</span>$<input type="number" min={1} step={50} value={editLim[k]} onChange={(e) => setEditLim({ ...editLim, [k]: Number(e.target.value) })} /></label>
                ))}
                <div className="mc-muted" style={{ fontSize: 11.5 }}>Days and weeks are UTC; weeks start on Monday. A trade that would break a limit is not opened. Stop-losses always work.</div>
                <div className="hl-row">
                  <button className="mc-btn sm go" onClick={() => invoke<LimitsView>("hl_set_limits", { limits: editLim }).then((v) => { setLim(v); setEditLim(null); setErr(""); }).catch((e) => setErr(String(e)))}>Save</button>
                  <button className="mc-btn sm" onClick={() => setEditLim(null)}>Cancel</button>
                </div>
              </div>
            )}
          </div>
          <div className="mc-panel mc-stats">
            <div><div className="mc-hud">Checks done</div><div className="mc-mono mc-num" style={{ color: "#3CF0FF" }}>{live?.sweeps ?? 0}</div></div>
            <div><div className="mc-hud">Next rule check</div><div className="mc-mono mc-num" style={{ color: "#B86BFF" }}>{soonest === null ? "—" : soonest >= 60 ? `${Math.floor(soonest / 60)}m ${String(soonest % 60).padStart(2, "0")}s` : `${soonest}s`}</div></div>
            <div><div className="mc-hud">Stop-loss watch</div><div className="mc-mono mc-num" style={{ color: "#4DFFB4" }}>{nextIn === null ? "every 20 s" : `${nextIn}s`}</div></div>
            <div className="mc-wide">
              <div className="mc-hud">Agents</div>
              <button className="mc-link" onClick={onAgents}>{agents ? `${running.length} of ${agents.length} running` : "…"} ›</button>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}
