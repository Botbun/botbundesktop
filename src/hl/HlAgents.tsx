import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { cachedAgents, cachedFills, loadAgents, loadFills } from "./cache";
import HlChart, { type Line } from "./HlChart";
import { atrNeed, atrPct } from "./ind";
import {
  CATALOG, CHECK_CHOICES, FAMILIES, INDEXES, MA_NAME, PRESETS, TF, TFP, TF_LIST, WHEN, everyText,
  AI_PICK, EXIT, MARKET_CHARTS_DEFAULT, NET_TAG, netOf, aiStopCap, cap, clone, describe, fmtUsd, isPair, leg, liqMove, chartName, nextId, pct, plainMid, ruleFrom, setupTitle, summary, usd, levSteps,
  type AiSources, type Candle, type CheckOut, type PickOut, type Market, type Mode, type Policy, type Rule, type Setup, type SetupOut, type Side,
} from "./model";
import "../MissionControl.css";
import "./hl.css";

// ---------------------------------------------------------------- agent list

type PosView = { id: number; agent_id: number; setup_idx: number; grp: string; coin: string; side: Side; qty: number; entry_px: number; margin: number; leverage: number; stop_pct: number; target_pct: number; opened_ts: number; mark: number; pnl: number; pnl_pct: number; stop_px: number; target_px: number | null };
type AgentView = { id: number; name: string; policy: Policy; running: boolean; live?: number; created_ts: number; start_usd: number; realised_pnl: number; fees: number; funding: number; open: PosView[]; unrealised: number; equity: number; trades: number; wins: number; events: { ts: number; kind: string; text: string }[] };

const ago = (ts: number) => { const s = Math.max(0, (Date.now() - ts) / 1000); return s < 90 ? `${Math.round(s)} s ago` : s < 5400 ? `${Math.round(s / 60)} min ago` : s < 129600 ? `${Math.round(s / 3600)} h ago` : `${Math.round(s / 86400)} d ago`; };

type Fill = { id: number; agent_id: number; agent: string; grp: string; coin: string; action: "open" | "close"; side: Side; px: number; qty: number; notional: number; fee: number; pnl: number | null; reason: string; ts: number };
type Trip = { grp: string; agent_id: number; coins: string; side: Side; opened: number; closed: number; cost: number; out: number; pnl: number; exit: string; reason: string };

const EXIT_BADGE: Record<string, [string, string]> = {
  target: ["Target", "#4DFFB4"], stop: ["Stop-loss", "#FF5C7A"], trail: ["Trailing stop", "#4DFFB4"], rule: ["Exit rule", "#3CF0FF"],
  time: ["Time limit", "#FFC56B"], hand: ["Closed by hand", "#C7D4E8"], liq: ["Liquidated", "#FF5C7A"], other: ["Other", "#8FA3BF"],
};
const exitOf = (reason: string) => /take-profit/.test(reason) ? "target" : /trailing/.test(reason) ? "trail" : /stop-loss/.test(reason) ? "stop" : /liquidated/.test(reason) ? "liq"
  : /exit rule/.test(reason) ? "rule" : /time limit/.test(reason) ? "time" : /by you/.test(reason) ? "hand" : "other";
const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;
const when = (ts: number) => new Date(ts).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
const held = (a: number, b: number) => { const m = Math.max(1, Math.round((b - a) / 60000)); return m < 90 ? `${m} min` : m < 2880 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`; };

function tripsOf(fills: Fill[]): Trip[] {
  const by = new Map<string, Fill[]>();
  fills.forEach((f) => { const l = by.get(f.grp) ?? []; l.push(f); by.set(f.grp, l); });
  const out: Trip[] = [];
  by.forEach((fs, grp) => {
    const opens = fs.filter((f) => f.action === "open"), closes = fs.filter((f) => f.action === "close");
    if (!closes.length || closes.length < opens.length) return;
    out.push({
      grp, agent_id: fs[0].agent_id, coins: opens.map((f) => f.coin).join(" / "), side: opens[0]?.side ?? "long",
      opened: Math.min(...opens.map((f) => f.ts)), closed: Math.max(...closes.map((f) => f.ts)),
      cost: opens.reduce((a, f) => a + f.notional, 0), out: closes.reduce((a, f) => a + f.notional, 0),
      pnl: closes.reduce((a, f) => a + (f.pnl ?? 0), 0), exit: exitOf(closes[0].reason), reason: closes[0].reason,
    });
  });
  return out.sort((a, b) => b.closed - a.closed);
}

/// `onPositions` opens the Positions page (the open trades live there).
export default function HlAgents({ onPositions, onAiHistory }: { onPositions?: () => void; onAiHistory?: (agentId: number) => void } = {}) {
  const [agents, setAgents] = useState<AgentView[] | null>(() => cachedAgents<AgentView>());
  const [fills, setFills] = useState<Fill[]>(() => cachedFills<Fill>() ?? []);
  const [markets, setMarkets] = useState<Market[]>([]);
  const [halted, setHalted] = useState(false);
  const [editing, setEditing] = useState<{ id: number | null; policy: Policy | null; ai?: AiDraftNote; live?: number } | null>(null);
  const [err, setErr] = useState("");
  const [confirmDel, setConfirmDel] = useState<number | null>(null);
  const [only, setOnly] = useState<number | null>(null);
  // The agent whose "go Live" confirmation is open.
  const [liveAsk, setLiveAsk] = useState<{ id: number; net: "testnet" | "mainnet" } | null>(null);
  // Switching network: progress and the answer stay on the agent's own card.
  const [netMsg, setNetMsg] = useState<{ id: number; ok: boolean; text: string } | null>(null);
  const [switching, setSwitching] = useState<number | null>(null);
  const [netLim, setNetLim] = useState<Record<"testnet" | "mainnet", number | null>>({ testnet: null, mainnet: null });
  const readNetLim = () => (["testnet", "mainnet"] as const).forEach((n) => invoke<{ per_trade_usd: number }>("hl_live_limits", { net: n }).then((l) => setNetLim((x) => ({ ...x, [n]: l.per_trade_usd }))).catch(() => {}));
  useEffect(() => { readNetLim(); }, []);
  // Raise one network's per-trade limit (the other limits stay as they are).
  const raiseLimit = async (net: "testnet" | "mainnet", v: number) => {
    const l = await invoke<{ per_trade_usd: number; daily_loss_usd: number; weekly_loss_usd: number }>("hl_live_limits", { net });
    await invoke("hl_set_live_limits", { net, limits: { ...l, per_trade_usd: Math.ceil(v) } });
    readNetLim();
  };
  const switchNet = async (a: { id: number; name: string }, net: "paper" | "testnet" | "mainnet", confirm?: string) => {
    setLiveAsk(null); setTyped(""); setSwitching(a.id); setNetMsg(null);
    try {
      await invoke("hl_set_live", { id: a.id, net, confirm });
      setNetMsg({ id: a.id, ok: true, text: net === "paper" ? "Back on paper." : `Now trading on ${net}. New trades are real orders on Hyperliquid ${net}.` });
    } catch (e) {
      setNetMsg({ id: a.id, ok: false, text: String(e) });
    } finally { setSwitching(null); load(); }
  };
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");

  const load = () => {
    loadAgents<AgentView>().then(setAgents).catch((e) => setErr(String(e)));
    loadFills<Fill>().then(setFills).catch(() => {});
    invoke<{ halted: boolean }>("hl_status").then((s) => setHalted(s.halted)).catch(() => {});
  };
  const [marketErr, setMarketErr] = useState("");
  const haveMarkets = useRef(false);
  const loadMarkets = () => {
    if (haveMarkets.current) return;
    invoke<Market[]>("hl_markets")
      .then((m) => { if (m.length) { haveMarkets.current = true; setMarkets(m); setMarketErr(""); } else setMarketErr("Hyperliquid sent an empty coin list."); })
      .catch((e) => setMarketErr(String(e)));
  };
  useEffect(() => {
    load();
    loadMarkets();
    const t = window.setInterval(() => { load(); loadMarkets(); }, 10_000);
    const un = listen("hl-sweep", () => load());
    return () => { window.clearInterval(t); un.then((f) => f()); };
  }, []);

  const act = async (f: () => Promise<unknown>) => { setErr(""); setBusy(true); try { await f(); } catch (e) { setErr(String(e)); } finally { setBusy(false); } load(); };

  if (editing) return <Wizard markets={markets} marketErr={marketErr} onRetryMarkets={loadMarkets} initial={editing.policy} id={editing.id} ai={editing.ai} liveNow={editing.live ?? 0} onDone={(msg?: string) => { setNotice(msg ?? (editing.id === null ? "Agent saved. It checks its rules on its own schedule; watch it on Mission control." : "Changes saved.")); setEditing(null); load(); }} onCancel={() => setEditing(null)} />;

  const trips = tripsOf(fills);
  const nameOf = (id: number) => agents?.find((a) => a.id === id)?.name ?? "(deleted)";
  const shownTrips = trips.filter((t) => only === null || t.agent_id === only);

  return (
    <div className="mc">
      <header className="mc-top">
        <div>
          <div className="mc-hud">Agent studio · Hyperliquid</div>
          <h1 style={{ margin: "4px 0 0", fontSize: 26 }}>Agents</h1>
        </div>
        <div className="mc-grow" />
        {agents && agents.length > 0 && <button className="mc-btn go" onClick={() => setEditing({ id: null, policy: null })}>+ New agent</button>}
      </header>

      {notice && <div className="st4-notice ok" role="status"><span>✓</span><div className="mc-grow">{notice}</div><button className="mc-link" onClick={() => setNotice("")} aria-label="Dismiss">✕</button></div>}
      {halted && <div className="mc-panel mc-stopped" role="alert"><b>Kill switch is on.</b> Agents open no new trades; stop-losses on open trades still work. Resume on Mission control.</div>}
      {err && <div className="mc-err" role="alert">{err}<button onClick={() => setErr("")} aria-label="Dismiss">✕</button></div>}

      <DescribeBox onDraft={(policy, ai) => setEditing({ id: null, policy, ai })} />

      {!agents ? <div className="mc-muted">Loading…</div> : agents.length === 0 ? (
        <section className="mc-panel mc-idle">
          <span className="sl-led" />
          <div className="mc-grow"><div className="mc-hud">No agents yet</div><b>Create your first agent.</b> <span className="mc-muted">Six short steps: goal, coin, signals, stop-loss, size, check. It starts on paper.</span></div>
          <button className="mc-btn go" onClick={() => setEditing({ id: null, policy: null })}>+ New agent</button>
        </section>
      ) : (
        <>
          <div className="st4-tip">Each agent runs by itself on its own $10,000 paper account, following its own chart rules on Hyperliquid. Turn on as many as you like; the kill switch on Mission control stops them all.</div>
          <div className="st5-list" role="list" aria-label="Your agents">
            {agents.map((a) => {
              const mine = trips.filter((t) => t.agent_id === a.id);
              const wins = mine.filter((t) => t.pnl > 0).length;
              const pnl = a.realised_pnl + a.unrealised;
              const every = a.policy.check_every_min || 1;
              const last = a.events.find((e) => ["wait", "open", "close", "skip"].includes(e.kind));
              return (
                <article key={a.id} role="listitem" className={`mc-panel st5-card ${a.running ? "on" : ""}`}>
                  <div className="st5-head">
                    <span className="st4-chain" style={{ color: "#3CF0FF", borderColor: "#3CF0FF" }}>HL</span>
                    <b className="st5-name">{a.name}</b>
                    {netOf(a.live) !== "paper" && <span className={`hl-livetag ${netOf(a.live)}`} title={netOf(a.live) === "mainnet" ? "New trades are real orders with real money on Hyperliquid" : "New trades are real orders on Hyperliquid testnet (test USDC)"}>{NET_TAG[netOf(a.live)]}</span>}
                    <div className="mc-grow" />
                    <span className={`st4-state ${a.running ? "on" : ""}`}>{a.running ? (halted ? "Stopped" : "Running") : "Off"}</span>
                    <button className={`st4-switch ${a.running ? "on" : ""}`} role="switch" aria-checked={a.running} aria-label={`${a.running ? "Turn off" : "Turn on"} ${a.name}`} disabled={busy}
                      title={a.running ? "Stop opening new trades (open trades keep their stop-loss)" : "Start checking its rules on paper"}
                      onClick={() => act(() => invoke("hl_set_running", { id: a.id, running: !a.running }))}><i /></button>
                  </div>
                  <div className="st5-sum">{summary(a.policy).join(" ")}</div>
                  <div className="st5-stats">
                    <div><span>Paper return</span><b className={`mc-mono ${pnl >= 0 ? "up" : "down"}`}>{money(pnl)} · {pct(pnl / a.start_usd * 100, 2)}</b></div>
                    <div><span>Trades</span><b className="mc-mono">{mine.length}</b></div>
                    <div><span>Hit target</span><b className="mc-mono up">{mine.filter((t) => t.exit === "target" || t.exit === "trail").length}</b></div>
                    <div><span>Stopped out</span><b className="mc-mono down">{mine.filter((t) => t.exit === "stop" || t.exit === "liq").length}</b></div>
                    <div><span>Win rate</span><b className="mc-mono">{mine.length ? `${Math.round(wins / mine.length * 100)}%` : "—"}</b></div>
                    <div><span>Holding now</span><b className="mc-mono">{a.open.length}</b></div>
                  </div>
                  {a.open.length > 0 && onPositions && (
                    <button className="hl-openlink" onClick={onPositions} title="See and close these trades on the Positions page">
                      <span><b className="mc-mono">{a.open.length}</b> open trade{a.open.length === 1 ? "" : "s"}</span>
                      <span className={`mc-mono ${a.unrealised >= 0 ? "up" : "down"}`}>{money(a.unrealised)} open P&amp;L</span>
                      <span className="hl-openlink-go">Positions ›</span>
                    </button>
                  )}
                  {liveAsk?.id === a.id && liveAsk.net === "testnet" && (
                    <div className="hl-liveask" role="alertdialog" aria-label={`Move ${a.name} to Hyperliquid testnet`}>
                      <b>Trade on Hyperliquid testnet?</b>
                      {netLim.testnet !== null && a.policy.size_usd > netLim.testnet && (
                        <div className="hl-netwarn">
                          Its size is <b>{usd(a.policy.size_usd)}</b> per trade, above your testnet limit of <b>{usd(netLim.testnet)}</b>, so it would be refused. Choose one:
                          <div className="hl-row" style={{ marginTop: 6, flexWrap: "wrap" }}>
                            <button className="mc-btn sm" disabled={switching === a.id} onClick={() => raiseLimit("testnet", a.policy.size_usd).catch((e) => setNetMsg({ id: a.id, ok: false, text: String(e) }))}>Raise testnet limit to {usd(a.policy.size_usd)}</button>
                            <button className="mc-btn sm" onClick={() => { setLiveAsk(null); setEditing({ id: a.id, policy: clone(a.policy), live: a.live }); }}>Lower its size (Edit)</button>
                          </div>
                        </div>
                      )}
                      <p>New trades of <b>{a.name}</b> become real orders on your testnet account (test USDC, no real money), each with its stop-loss placed on Hyperliquid. Open trades stay where they are. The testnet limits on the Account page apply.</p>
                      <div className="hl-row">
                        <button className="mc-btn sm go" disabled={busy || (netLim.testnet !== null && a.policy.size_usd > netLim.testnet)} onClick={() => switchNet(a, "testnet")}>Use testnet</button>
                        <button className="mc-btn sm" onClick={() => setLiveAsk(null)}>Cancel</button>
                      </div>
                    </div>
                  )}
                  {liveAsk?.id === a.id && liveAsk.net === "mainnet" && (
                    <div className="hl-liveask mainnet" role="alertdialog" aria-label={`Move ${a.name} to Hyperliquid mainnet`}>
                      <b>Trade with REAL MONEY on Hyperliquid mainnet?</b>
                      {netLim.mainnet !== null && a.policy.size_usd > netLim.mainnet && (
                        <div className="hl-netwarn">
                          Its size is <b>{usd(a.policy.size_usd)}</b> per trade, above your mainnet limit of <b>{usd(netLim.mainnet)}</b>, so it would be refused. Choose one:
                          <div className="hl-row" style={{ marginTop: 6, flexWrap: "wrap" }}>
                            <button className="mc-btn sm" disabled={switching === a.id} onClick={() => raiseLimit("mainnet", a.policy.size_usd).catch((e) => setNetMsg({ id: a.id, ok: false, text: String(e) }))}>Raise mainnet limit to {usd(a.policy.size_usd)}</button>
                            <button className="mc-btn sm" onClick={() => { setLiveAsk(null); setEditing({ id: a.id, policy: clone(a.policy), live: a.live }); }}>Lower its size (Edit)</button>
                          </div>
                        </div>
                      )}
                      <p>New trades of <b>{a.name}</b> become real orders on your Hyperliquid account with your own USDC: <b>{usd(a.policy.size_usd)} per trade at {a.policy.leverage}x</b>, each with its stop-loss on Hyperliquid. Losses are real. The mainnet limits on the Account page apply (they start small), and the kill switch stops new trades at once.</p>
                      <p className="hl-faint">The trading key must be approved on mainnet (Account → Mainnet), and your USDC must be in Perps, not Spot.</p>
                      <label className="hl-typeconfirm">Type <b>MAINNET</b> to confirm <input value={typed} onChange={(e) => setTyped(e.target.value.trim())} placeholder="MAINNET" spellCheck={false} autoFocus /></label>
                      <div className="hl-row">
                        <button className="mc-btn sm st2-danger" disabled={busy || typed !== "MAINNET" || (netLim.mainnet !== null && a.policy.size_usd > netLim.mainnet)} onClick={() => switchNet(a, "mainnet", "MAINNET")}>Trade with real money</button>
                        <button className="mc-btn sm" onClick={() => { setLiveAsk(null); setTyped(""); }}>Cancel</button>
                      </div>
                    </div>
                  )}
                  <div className="st5-mode">
                    <div className="mc-seg hl-netseg" role="group" aria-label={`${a.name}: paper, testnet or mainnet`} title="Where this agent's trades go: simulated (paper), Hyperliquid testnet (test USDC) or Hyperliquid mainnet (real money)">
                      <span className="hl-seglabel">Trades on</span>
                      {(["paper", "testnet", "mainnet"] as const).map((n) => {
                        const cur = netOf(a.live);
                        return (
                          <button key={n} className={`${cur === n ? "on" : ""} ${n !== "paper" && cur === n ? `live ${n}` : ""}`} aria-pressed={cur === n} disabled={busy || switching === a.id}
                            title={n === "paper" ? "Simulated trades, no orders" : n === "testnet" ? "Real orders on Hyperliquid testnet (test USDC)" : "Real orders with real money on Hyperliquid"}
                            onClick={() => { setTyped(""); if (cur === n) { setLiveAsk(null); return; } if (n === "paper") { switchNet(a, "paper"); } else setLiveAsk(liveAsk?.id === a.id && liveAsk.net === n ? null : { id: a.id, net: n }); }}>
                            {n === "paper" ? "Paper" : n === "testnet" ? "Testnet" : "Mainnet"}
                          </button>
                        );
                      })}
                    </div>
                    {switching === a.id && <div className="hl-netmsg">Checking your Hyperliquid account…</div>}
                    {netMsg?.id === a.id && <div className={`hl-netmsg ${netMsg.ok ? "ok" : "bad"}`} role={netMsg.ok ? "status" : "alert"}>{netMsg.text}<button className="hl-netmsg-x" aria-label="Dismiss" onClick={() => setNetMsg(null)}>✕</button></div>}
                    <div className="mc-seg" role="group" aria-label={`${a.name}: how often it checks its rules`} title="How often the agent reads its charts and checks whether its entry rules are true. It is not the chart timeframe: each rule has its own chart (for example ETH 4-hour). Stop-loss and target are watched every 20 seconds whatever you pick.">
                      <span className="hl-seglabel">Checks rules every</span>
                      {CHECK_CHOICES.map(([m, l]) => <button key={m} className={every === m ? "on" : ""} aria-pressed={every === m} disabled={busy} onClick={() => every !== m && act(() => invoke("hl_set_check_every", { id: a.id, minutes: m }))}>{l}</button>)}
                    </div>
                    {a.policy.setups.map((s, si) => s.mode !== "screen" ? null : (
                      <div key={si} className="mc-seg" role="group" title="How many coins this screener may hold at once" aria-label={`${a.name}: setup ${si + 1}, coins held at once`}>
                        <span className="hl-faint" style={{ padding: "0 8px", fontSize: 12, alignSelf: "center" }}>{a.policy.setups.length > 1 ? `S${si + 1} ` : ""}Holds</span>
                        {([[1, "1"], [2, "2"], [3, "3"], [5, "5"], [10, "10"], [0, "All"]] as [number, string][]).map(([v, l]) => <button key={v} className={s.max_open === v ? "on" : ""} aria-pressed={s.max_open === v} disabled={busy} onClick={() => s.max_open !== v && act(() => invoke("hl_set_max_open", { id: a.id, setup: si, n: v }))}>{l}</button>)}
                      </div>
                    ))}
                    <span className="mc-muted" style={{ fontSize: 12 }}>
                      Rules checked every {everyText(every)}; stop-loss and target watched every 20 s. {usd(a.policy.size_usd)} per trade at {a.policy.leverage}x, simulated on its own paper account.{a.policy.ai ? " AI second opinion before each trade." : ""}
                    </span>
                  </div>
                  {last && a.running && <div className="mc-muted" style={{ fontSize: 12.5 }}>Now: {last.text} · {ago(last.ts)}</div>}
                  <div className="st5-actions">
                    <button className="mc-btn sm" disabled={busy} onClick={() => setEditing({ id: a.id, policy: clone(a.policy), live: a.live })}>Edit</button>
                    <button className="mc-btn sm" disabled={!mine.length} onClick={() => setOnly(only === a.id ? null : a.id)}>{only === a.id ? "Show all trades" : "Its trades"}</button>
                    {onAiHistory && <button className="mc-btn sm" onClick={() => onAiHistory(a.id)}>History</button>}
                    <div className="mc-grow" />
                    <button className="mc-btn sm st2-danger" disabled={busy || a.running || a.open.length > 0}
                      title={a.running ? "Turn it off first" : a.open.length ? "Close its open trades first" : "Delete this agent"}
                      onBlur={() => setConfirmDel(null)}
                      onClick={() => (confirmDel !== a.id ? setConfirmDel(a.id) : act(() => invoke("hl_delete_agent", { id: a.id })).then(() => setConfirmDel(null)))}>
                      {confirmDel === a.id ? "Click again to delete" : "Delete"}
                    </button>
                  </div>
                </article>
              );
            })}
          </div>

          <section className="mc-panel st5-trades" aria-label="Paper trade results">
            <div className="mc-termhead">
              <div>
                <div className="mc-hud">Paper results</div>
                <h2 style={{ margin: "4px 0 0", fontSize: 18 }}>{only === null ? "Every closed paper trade" : `Closed paper trades · ${nameOf(only)}`}</h2>
              </div>
              {only !== null && <button className="mc-link" onClick={() => setOnly(null)}>Show all</button>}
            </div>
            {shownTrips.length === 0 ? (
              <div className="mc-muted" style={{ fontSize: 13 }}>No paper trade has closed yet. Each one lands here when it closes: by its target, its stop-loss, a rule, the time limit or by hand.</div>
            ) : (
              <div className="st5-table" role="table">
                <div className="st5-tr st5-th" role="row"><span>Coin</span><span>Agent</span><span>Opened · held</span><span>In</span><span>Out</span><span>Result</span><span>How it ended</span></div>
                {shownTrips.map((t) => {
                  const [label, color] = EXIT_BADGE[t.exit] ?? EXIT_BADGE.other;
                  return (
                    <div key={t.grp} className="st5-tr" role="row" title={t.reason}>
                      <span><span className={`hl-side ${t.side}`}>{t.side === "long" ? "▲" : "▼"}</span> <b>{t.coins}</b></span>
                      <span className="mc-muted">{nameOf(t.agent_id)}</span>
                      <span className="mc-mono mc-muted">{when(t.opened)} · {held(t.opened, t.closed)}</span>
                      <span className="mc-mono">${t.cost.toFixed(2)}</span>
                      <span className="mc-mono">${t.out.toFixed(2)}</span>
                      <b className={`mc-mono ${t.pnl >= 0 ? "up" : "down"}`}>{money(t.pnl)} · {pct(t.pnl / t.cost * 100, 2)}</b>
                      <span className="st5-exit" style={{ color, borderColor: color }}>{label}</span>
                    </div>
                  );
                })}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- wizard

const STEPS = ["Type", "Coins", "Signal", "Risk"];
type Kind = "entry" | "screen" | "filter" | "exit";
type Draft = { fam: string; cond: string; r: Rule };
const newDraft = (): Draft => ({ fam: "ma", cond: "price_ema:above", r: ruleFrom("price_ema:above", "self", 60) });

type AiDraftNote = { text: string; explain: string; by: string };
type DraftOut = { policy: Policy | null; explain: string; errors: string[]; by: string };

/// "Describe it in words": the AI fills in the setup form from the person's
/// description. Nothing is saved or started; the form opens for them to check.
function DescribeBox({ onDraft, inline = false }: { onDraft: (p: Policy, ai: AiDraftNote) => void; inline?: boolean }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [open, setOpen] = useState(inline);
  const go = async () => {
    setBusy(true); setErr("");
    try {
      const out = await invoke<DraftOut>("hl_ai_draft", { text });
      if (!out.policy) { setErr(out.errors.join(" ") || "The AI could not build this. Try describing it more plainly."); return; }
      onDraft(out.policy, { text, explain: out.explain, by: out.by });
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  };
  if (!open) return (
    <button className="mc-panel hl-describe-cta" onClick={() => setOpen(true)}>
      <span className="hl-describe-ic" aria-hidden="true">✦</span>
      <span className="mc-grow"><b>Describe a strategy in words</b><small>The AI fills in the setup for you. You check every step before it starts.</small></span>
      <span className="hl-faint">Write ›</span>
    </button>
  );
  return (
    <section className={`mc-panel hl-describe ${inline ? "inline" : ""}`}>
      <div className="mc-termhead"><div className="mc-hud">✦ Describe it in words · the AI fills in the steps</div>{!inline && <button className="mc-capedit" onClick={() => { setOpen(false); setErr(""); }}>Close</button>}</div>
      <textarea value={text} maxLength={3000} rows={3} disabled={busy} autoFocus={!inline}
        placeholder="e.g. Buy ETH when RSI on the 1h drops below 30 while the 4h trend is up. Stop 3%, take profit 6%, $200 a trade."
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && text.trim().length >= 10 && !busy) go(); }} />
      <div className="hl-describe-foot">
        <span className="hl-faint">Coins, signals, timeframes, stop-loss, target, size, leverage (1x up to your max on the Account page), or "let the AI decide each trade". It starts on paper and is not saved until you press Save.</span>
        <button className="mc-btn go" disabled={busy || text.trim().length < 10} onClick={go}>{busy ? "Building…" : "Build with AI"}</button>
      </div>
      {busy && <div className="hl-faint hl-wait">Asking the AI chosen in Settings. This can take up to a minute…</div>}
      {err && <div className="mc-err" role="alert">{err}</div>}
    </section>
  );
}

function Wizard({ markets, marketErr, onRetryMarkets, initial, id, ai: aiIn, liveNow = 0, onDone, onCancel }: { markets: Market[]; marketErr: string; onRetryMarkets: () => void; initial: Policy | null; id: number | null; ai?: AiDraftNote; liveNow?: number; onDone: (msg?: string) => void; onCancel: () => void }) {
  // Where its new trades go; paper unless chosen. Switched right after saving.
  const [tradeNet, setTradeNet] = useState<"paper" | "testnet" | "mainnet">(netOf(liveNow));
  const [mainTyped, setMainTyped] = useState("");
  const [wizLim, setWizLim] = useState<Record<"testnet" | "mainnet", number | null>>({ testnet: null, mainnet: null });
  const readWizLim = () => (["testnet", "mainnet"] as const).forEach((n) => invoke<{ per_trade_usd: number }>("hl_live_limits", { net: n }).then((l) => setWizLim((x) => ({ ...x, [n]: l.per_trade_usd }))).catch(() => {}));
  useEffect(() => { readWizLim(); }, []);
  const [ai, setAi] = useState<AiDraftNote | undefined>(aiIn);
  const [maxLev, setMaxLev] = useState(3);
  useEffect(() => { invoke<number>("hl_hand_max_leverage").then(setMaxLev).catch(() => {}); }, []);
  const tradable = useMemo(() => markets.filter((m) => m.tradable).map((m) => m.coin), [markets]);
  const [pol, setPol] = useState<Policy>(() => (initial ? { ...initial, check_every_min: initial.check_every_min || 1 } : { name: PRESETS[0].name, setups: PRESETS[0].build(tradable), size_usd: 500, leverage: 1, check_every_min: 1 }));
  // An AI draft opens on the last step, where the whole setup and anything
  // still wrong are shown; every step is one click back.
  const [step, setStep] = useState(ai ? STEPS.length : initial ? 2 : 1);
  const [aiShown, setAiShown] = useState(!!ai);
  const [goal, setGoal] = useState(initial ? -1 : 0);
  const [sel, setSel] = useState(0);
  const [adding, setAdding] = useState<Kind | null>(null);
  const [draft, setDraft] = useState<Draft>(newDraft);
  const [addSrc, setAddSrc] = useState("self");
  const [addTf, setAddTf] = useState(60);
  const [addFSrc, setAddFSrc] = useState("TOTAL");
  const [addFTf, setAddFTf] = useState(240);
  const [showFilter, setShowFilter] = useState(false);
  const [moreExit, setMoreExit] = useState(false);
  const [showTable, setShowTable] = useState(false);
  const [check, setCheck] = useState<CheckOut | null>(null);
  const [checking, setChecking] = useState(false);
  const [atr, setAtr] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState("");
  const [coinFilter, setCoinFilter] = useState("");
  const [ais, setAis] = useState<AiSources | null>(null);
  useEffect(() => { invoke<AiSources>("hl_ai_sources").then(setAis).catch(() => {}); }, []);
  const aiName = (id: string) => { if (!ais) return id; const x = ais.list.find((s) => s.id === (id === "auto" ? ais.auto : id)); return x ? `${x.label}${x.id === "local" ? "" : ` (${x.model})`}` : id; };
  const aiPicker = (v: string, on: (v: string) => void, label: string) => (
    <select value={v} onChange={(e) => on(e.target.value)} aria-label={label}>
      <option value="auto">Auto: {ais ? aiName("auto") : "as in Settings"}</option>
      {(ais?.list ?? []).map((s) => <option key={s.id} value={s.id}>{s.label}{s.id === "local" ? ` · ${s.model}` : ` · ${s.model}`}</option>)}
    </select>
  );
  const seq = useRef(0);
  const [perTradeCap, setPerTradeCap] = useState<number | null>(null);
  useEffect(() => { invoke<{ limits: { per_trade_usd: number } }>("hl_limits").then((v) => setPerTradeCap(v.limits.per_trade_usd)).catch(() => {}); }, []);

  const st = pol.setups[Math.min(sel, pol.setups.length - 1)];
  const i = Math.min(sel, pol.setups.length - 1);
  const upd = (f: (p: Policy) => void) => setPol((prev) => { const n = clone(prev); f(n); return n; });
  const updS = (f: (s: Setup) => void) => upd((p) => f(p.setups[i]));
  const mk = (c: string) => markets.find((m) => m.coin === c);

  // Ask the engine which rules are true now, a moment after the last edit.
  useEffect(() => {
    if (step < 2) return;
    setChecking(true);
    const mine = ++seq.current;
    const t = window.setTimeout(() => {
      // Only the newest answer counts: an older, slower check must not
      // overwrite the result of the edit that came after it.
      invoke<CheckOut>("hl_check", { policy: pol })
        .then((c) => { if (mine === seq.current) { setCheck(c); setErr(""); } })
        .catch((e) => { if (mine === seq.current) setErr(String(e)); })
        .finally(() => { if (mine === seq.current) setChecking(false); });
    }, 700);
    return () => window.clearTimeout(t);
  }, [pol, step]);

  // The automatic (ATR) stop, measured on real candles for the dollar figure.
  const atrKey = st.exit.stop_kind === "atr" ? `${st.mode === "screen" ? st.markets[0] : st.legs[0].coin}|${st.exit.atr_tf}|${st.exit.atr_k}|${st.exit.atr_len ?? 14}|${st.exit.atr_ma ?? "sma"}` : "";
  useEffect(() => {
    if (!atrKey) { setAtr(null); return; }
    const [coin, tf, k, len, kind] = atrKey.split("|");
    invoke<Candle[]>("hl_candles", { src: `${coin}/USD`, tf: +tf, limit: atrNeed(+len, kind) }).then((c) => setAtr(atrPct(c, +k, +len, kind))).catch(() => setAtr(null));
  }, [atrKey]);

  const out: SetupOut | undefined = check?.setups[i];
  const stopPct = st.exit.stop_kind === "atr" ? (atr ?? 0) : st.exit.stop;

  const statusOf = (r: Rule, kind: Kind): { pill?: ReactNode; val?: string } => {
    if (!out) return { pill: <span className="hl-rst">{checking ? "checking…" : "—"}</span> };
    if (kind === "screen") { const n = out.per.filter((p) => p.results.find((x) => x.id === r.id)?.pass).length; return { pill: <span className={`hl-rst ${n ? "p" : ""}`}>{n} of {out.per.length} coins</span> }; }
    const x = (kind === "filter" ? out.filt : kind === "exit" ? out.per[0]?.exits : out.per[0]?.results)?.find((y) => y.id === r.id);
    if (!x) return { pill: <span className="hl-rst">{checking ? "checking…" : "—"}</span> };
    return { pill: <span className={`hl-rst ${x.pass ? "p" : ""}`} title={x.val}>{x.pass ? "✓ true now" : "✗ not yet"}</span>, val: x.val };
  };

  // ------------------------------------------------ mode switching
  const setMode = (v: Mode) => updS((s) => {
    const cur = s.mode; if (cur === v) return;
    if (cur === "screen") { s.rules = s.rules.concat(s.filters); s.filters = []; if (!tradable.includes(s.legs[0].coin)) s.legs[0].coin = tradable[0] ?? "BTC"; }
    if (cur === "pair") { const self = s.legs[0].coin + "/USD"; s.legs = [{ ...s.legs[0], weight_pct: 100 }]; s.rules.concat(s.exit.rules).forEach((r) => { if (r.src === self) r.src = "self"; }); }
    if (v === "pair") addLeg(s);
    if (v === "screen") {
      const own: Rule[] = [], fixed: Rule[] = [];
      const me = s.legs[0].coin;
      s.rules.forEach((r) => { if (r.src === me || r.src === me + "/USD") r.src = "self"; (r.src === "self" ? own : fixed).push(r); });
      s.rules = own; s.filters = fixed; s.markets = tradable.slice();
      if (fixed.length) setShowFilter(true);
    }
    s.mode = v;
  });
  const addLeg = (s: Setup) => {
    const used = new Set(s.legs.map((l) => l.coin));
    s.rules.concat(s.exit.rules).forEach((r) => { if (r.src === "self") r.src = s.legs[0].coin + "/USD"; });
    if (s.legs.length === 1) s.legs[0].weight_pct = 50;
    s.legs.push(leg(s.legs[0].side === "long" ? "short" : "long", tradable.find((c) => !used.has(c)) ?? "ETH", s.legs.length === 1 ? 50 : 25));
  };
  const addSrcFor = (s: Setup) => { const v = addSrc === "__pair" ? "ETH/BTC" : addSrc; return v === "self" && s.legs.length > 1 ? `${s.legs[0].coin}/${s.legs[1].coin}` : v; };

  // ------------------------------------------------ rule editing
  const findRule = (s: Setup, id: number) => s.rules.concat(s.filters, s.exit.rules).find((r) => r.id === id);
  const setParam = (id: number, k: string, raw: string) => {
    // "is within" with no gap would never be true: start it at 5 %.
    const fix = (r: Rule) => { if (k === "op" && raw === "within" && !Number(r.p.gap)) r.p.gap = 5; };
    if (id === -1) { setDraft((d) => { const n = clone(d); n.r.p[k] = coerce(n.r, k, raw); fix(n.r); return n; }); return; }
    updS((s) => { const r = findRule(s, id); if (r) { r.p[k] = coerce(r, k, raw); fix(r); } });
  };
  const coerce = (r: Rule, k: string, raw: string): number | string => {
    const d = CATALOG[r.type].params[k];
    if (!d || d.t === "sel") return raw;
    // 0 is a real value (e.g. "any gap"); only an empty or bad entry falls back.
    let v = Math.min(d.max, Math.max(d.min, raw.trim() === "" || isNaN(Number(raw)) ? d.d : Number(raw)));
    if ((r.type === "ema_cross" || r.type === "macd") && k === "fast" && v >= Number(r.p.slow)) v = Number(r.p.slow) - 1;
    if ((r.type === "ema_cross" || r.type === "macd") && k === "slow" && v <= Number(r.p.fast)) v = Number(r.p.fast) + 1;
    return v;
  };
  const setRule = (id: number, f: (r: Rule) => void) => updS((s) => { const r = findRule(s, id); if (r) f(r); });
  const removeRule = (id: number) => updS((s) => { s.rules = s.rules.filter((r) => r.id !== id); s.filters = s.filters.filter((r) => r.id !== id); s.exit.rules = s.exit.rules.filter((r) => r.id !== id); });

  const num = (r: Rule, k: string) => { const d = CATALOG[r.type].params[k]; if (!d || d.t !== "num") return null;
    return <input className="hl-num" type="number" min={d.min} max={d.max} step={d.min < 1 ? 0.5 : 1} defaultValue={String(r.p[k] ?? d.d)} key={`${r.id}-${k}-${r.p[k]}`} aria-label={d.l} title={d.l} onBlur={(e) => setParam(r.id, k, e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }} />; };
  const sel_ = (r: Rule, k: string) => { const d = CATALOG[r.type].params[k]; if (!d || d.t !== "sel") return null;
    return <select value={String(r.p[k] ?? d.d)} aria-label={d.l} onChange={(e) => setParam(r.id, k, e.target.value)}>{d.o.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>; };
  const W = ({ children }: { children: ReactNode }) => <span className="hl-w">{children}</span>;
  const ruleEditor = (r: Rule) => {
    const T = MA_NAME[String(r.p.ma ?? "ema")] ?? "EMA";
    switch (r.type) {
      case "rsi": return <><div className="hl-redit"><span>RSI</span>{sel_(r, "op")}{num(r, "value")}</div><div className="hl-rset">RSI length {num(r, "period")} candles · source {sel_(r, "source")}</div></>;
      case "ema_cross": return r.p.op === "within"
        ? <><div className="hl-redit">{sel_(r, "ma")}{num(r, "fast")}{sel_(r, "op")}{num(r, "gap")}<W>% of</W><span>{T}</span>{num(r, "slow")}</div><div className="hl-rset">Source {sel_(r, "source")}</div></>
        : <><div className="hl-redit">{sel_(r, "ma")}{num(r, "fast")}{sel_(r, "op")}<span>{T}</span>{num(r, "slow")}</div><div className="hl-rset">Source {sel_(r, "source")}{!String(r.p.op).startsWith("crosses") && <> · by at least {num(r, "gap")}% (0 = any gap)</>}</div></>;
      case "price_ema": return <><div className="hl-redit"><span>Price</span>{sel_(r, "op")}{sel_(r, "ma")}{num(r, "period")}</div><div className="hl-rset">Source {sel_(r, "source")} · by at least {num(r, "gap")}% (0 = any gap)</div></>;
      case "adx": return <><div className="hl-redit">{sel_(r, "op")}{(r.p.op === "adx_above" || r.p.op === "adx_below") && num(r, "value")}</div><div className="hl-rset">DMI settings: DI length {num(r, "len")} · ADX smoothing {num(r, "smooth")}</div></>;
      case "ma_slope": return <><div className="hl-redit">{sel_(r, "ma")}{num(r, "period")}{sel_(r, "op")}{num(r, "value")}<W>% over the last</W>{num(r, "n")}<W>candles</W></div><div className="hl-rset">Source {sel_(r, "source")} · 0% = simply rising / falling</div></>;
      case "macd": return <><div className="hl-redit"><span>MACD</span>{sel_(r, "op")}</div><div className="hl-rset">MACD settings: fast {num(r, "fast")} slow {num(r, "slow")} signal {num(r, "signal")} · MA {sel_(r, "osc_ma")} signal MA {sel_(r, "sig_ma")} · source {sel_(r, "source")}</div></>;
      case "bollinger": return <><div className="hl-redit">{sel_(r, "op")}{r.p.op !== "squeeze" && <span>of the Bollinger Bands</span>}</div><div className="hl-rset">Bands: length {num(r, "period")} candles, width {num(r, "mult")} std dev · basis {sel_(r, "basis")} · source {sel_(r, "source")}{r.p.op === "squeeze" && <> · narrowest in {num(r, "sq_n")} candles</>}</div></>;
      case "volume": return <div className="hl-redit"><span>Volume is at least</span>{num(r, "value")}<W>% of the average of the last</W>{num(r, "period")}<W>candles</W></div>;
      case "breakout": return <div className="hl-redit"><span>{r.when === "live" ? "Price" : "Close"} breaks above the highest high of the last</span>{num(r, "n")}<W>candles</W></div>;
      case "breakdown": return <div className="hl-redit"><span>{r.when === "live" ? "Price" : "Close"} breaks below the lowest low of the last</span>{num(r, "n")}<W>candles</W></div>;
    }
    const keys = Object.keys(CATALOG[r.type].params);
    return <><div className="hl-redit"><span>{cap(describe(r))}</span></div>{keys.length > 0 && <div className="hl-rset">Settings: {keys.map((k) => <label key={k}>{(CATALOG[r.type].params[k] as { l: string }).l} {num(r, k)}</label>)}</div>}</>;
  };

  const coinOptions = useMemo(() => markets.slice(0, 40).map((m) => m.coin), [markets]);
  const srcOptions = (s: Setup, cur: string, noOwn: boolean) => (
    <>
      {!noOwn && (s.legs.length > 1
        ? <optgroup label="Your pair"><option value={`${s.legs[0].coin}/${s.legs[1].coin}`}>{s.legs[0].coin} compared with {s.legs[1].coin}</option></optgroup>
        : <optgroup label="The coin you trade"><option value="self">{s.mode === "screen" ? "The coin it bought" : `${s.legs[0].coin} (the coin you trade)`}</option></optgroup>)}
      <optgroup label="Other coins">{coinOptions.map((c) => <option key={c} value={`${c}/USD`}>{c}</option>)}{cur.endsWith("/USD") && !coinOptions.includes(cur.slice(0, -4)) && <option value={cur}>{cur.slice(0, -4)}</option>}</optgroup>
      <optgroup label="Compare two coins">{isPair(cur) && <option value={cur}>{cur.replace("/", " compared with ")}</option>}<option value="__pair">Pick two coins…</option></optgroup>
      <optgroup label="Whole market (built from top coins)">{Object.keys(INDEXES).map((k) => <option key={k} value={k}>{cap(INDEXES[k])}</option>)}</optgroup>
    </>
  );
  const pairPick = (src: string, onSet: (v: string) => void) => {
    const [a, b] = src.split("/");
    const o = coinOptions.map((c) => <option key={c} value={c}>{c}</option>);
    return <div className="hl-pairrow"><select value={a} onChange={(e) => e.target.value !== b && onSet(`${e.target.value}/${b}`)} aria-label="Coin">{o}</select><span>priced in</span><select value={b} onChange={(e) => e.target.value !== a && onSet(`${a}/${e.target.value}`)} aria-label="Priced in">{o}</select></div>;
  };

  const ruleCard = (r: Rule, n: string, kind: Kind) => {
    const s = statusOf(r, kind);
    return (
      <div className="hl-rule" key={r.id}>
        <div className="hl-rchead">
          <span className="hl-rnum">{n}</span><span className="hl-lbl">Chart</span>
          {kind === "screen"
            ? <span className="hl-own">Each coin's own chart</span>
            : <select value={r.src} aria-label="Chart" onChange={(e) => setRule(r.id, (x) => { x.src = e.target.value === "__pair" ? "ETH/BTC" : e.target.value; })}>{srcOptions(st, r.src, kind === "filter")}</select>}
          <select className="hl-tf" value={r.tf} aria-label="Timeframe" onChange={(e) => setRule(r.id, (x) => { x.tf = +e.target.value; })}>{TF_LIST.map((m) => <option key={m} value={m}>{TF[m]}</option>)}</select>
          <span className="hl-sp" />{s.pill}
          <button className="hl-x" aria-label="Remove rule" onClick={() => removeRule(r.id)}>×</button>
        </div>
        {kind !== "screen" && isPair(r.src) && pairPick(r.src, (v) => setRule(r.id, (x) => { x.src = v; }))}
        {ruleEditor(r)}
        <div className="hl-rcfoot">
          <span className="hl-lbl">Check</span>
          <select value={r.when} aria-label="When to check" onChange={(e) => setRule(r.id, (x) => { x.when = e.target.value as Rule["when"]; })}>{WHEN.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>
          {r.when === "within" && <><input className="hl-num" type="number" min={2} max={20} defaultValue={r.within} key={`w${r.id}${r.within}`} aria-label="Number of candles" onBlur={(e) => setRule(r.id, (x) => { x.within = Math.max(2, Math.min(20, +e.target.value || 3)); })} /><span>closes</span></>}
          {s.val && <span className="hl-now">now: {s.val}</span>}
        </div>
      </div>
    );
  };

  const FAM_SHORT: Record<string, string> = { ma: "Moving average", trend: "Trend / ADX", rsi: "RSI", macd: "MACD", bollinger: "Bollinger", volume: "Volume", breakout: "Breakout", pattern: "Pattern" };
  const adder = (kind: Kind) => {
    const list = kind === "exit" ? st.exit.rules : kind === "filter" ? st.filters : st.rules;
    const label = { entry: "Add rule", screen: "Add rule", filter: "Add market filter", exit: "Add exit rule" }[kind];
    const open = adding === kind || (!list.length && (kind === "entry" || kind === "screen"));
    if (!open) return <button className="kb-btn hl-addbtn" onClick={() => { setDraft(newDraft()); setAdding(kind); }}>+ {label}</button>;
    const fam = FAMILIES.find((f) => f[0] === draft.fam)!;
    const src = kind === "filter" ? (addFSrc === "__pair" ? "ETH/BTC" : addFSrc) : kind === "screen" ? "self" : addSrcFor(st);
    const tf = kind === "filter" ? addFTf : addTf;
    const setTf = kind === "filter" ? setAddFTf : setAddTf;
    const preview: Rule = { ...draft.r, src, tf };
    const keys = Object.keys(CATALOG[draft.r.type].params).filter((k) => k !== "op" && !CATALOG[draft.r.type].params[k].adv);
    const dr = { ...draft.r, id: -1 };
    const add = () => {
      const r: Rule = { ...clone(draft.r), id: nextId(), src, tf };
      updS((s) => { (kind === "exit" ? s.exit.rules : kind === "filter" ? s.filters : s.rules).push(r); });
      setAdding(null);
    };
    return (
      <div className="hl-add2">
        <div className="hl-add2-h">{label}</div>
        <div className="hl-add2-row"><span>Chart</span>
          <div className="hl-add2-ctl">
            {kind === "screen" ? <span className="hl-own">Each coin's own chart</span>
              : kind === "filter" ? <select value={addFSrc} onChange={(e) => setAddFSrc(e.target.value)} aria-label="Market chart">{srcOptions(st, addFSrc, true)}</select>
              : <select value={addSrcFor(st)} onChange={(e) => setAddSrc(e.target.value)} aria-label="Chart">{srcOptions(st, addSrcFor(st), false)}</select>}
            {kind !== "screen" && isPair(src) && pairPick(src, (v) => (kind === "filter" ? setAddFSrc : setAddSrc)(v))}
          </div>
        </div>
        <div className="hl-add2-row"><span>Timeframe</span>
          <div className="hl-chips">{TF_LIST.map((m) => <button key={m} className={`hl-chip sm ${tf === m ? "on" : ""}`} onClick={() => setTf(m)}>{TF[m]}</button>)}</div>
        </div>
        <div className="hl-add2-row"><span>Indicator</span>
          <div className="hl-chips">{FAMILIES.map(([v]) => <button key={v} className={`hl-chip sm ${draft.fam === v ? "on" : ""}`} onClick={() => { const f = FAMILIES.find((x) => x[0] === v)!; setDraft({ fam: f[0], cond: f[2][0][0], r: { ...ruleFrom(f[2][0][0], "self", 60), when: draft.r.when, within: draft.r.within } }); }}>{FAM_SHORT[v] ?? v}</button>)}</div>
        </div>
        <div className="hl-add2-row"><span>Condition</span>
          {fam[2].length > 6
            ? <select value={draft.cond} aria-label="Condition" onChange={(e) => setDraft((d) => ({ ...d, cond: e.target.value, r: { ...ruleFrom(e.target.value, "self", 60), when: d.r.when, within: d.r.within } }))}>{fam[2].map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>
            : <div className="hl-chips">{fam[2].map(([v, l]) => <button key={v} className={`hl-chip sm ${draft.cond === v ? "on" : ""}`} onClick={() => setDraft((d) => ({ ...d, cond: v, r: { ...ruleFrom(v, "self", 60), when: d.r.when, within: d.r.within } }))}>{l}</button>)}</div>}
        </div>
        {keys.length > 0 && (
          <div className="hl-add2-row"><span>Settings</span>
            <div className="hl-add2-ctl">{keys.map((k) => <label key={k} className="hl-set">{(CATALOG[dr.type].params[k] as { l: string }).l}{num(dr, k) ?? sel_(dr, k)}</label>)}</div>
          </div>
        )}
        <div className="hl-add2-row"><span>Check</span>
          <div className="hl-chips">
            {WHEN.map(([v]) => <button key={v} className={`hl-chip sm ${draft.r.when === v ? "on" : ""}`} onClick={() => setDraft((d) => ({ ...d, r: { ...d.r, when: v } }))}>{v === "close" ? "At candle close" : v === "live" ? "Live" : "Any of last"}</button>)}
            {draft.r.when === "within" && <label className="hl-set"><input className="hl-num" type="number" min={2} max={20} defaultValue={draft.r.within} onBlur={(e) => setDraft((d) => ({ ...d, r: { ...d.r, within: Math.max(2, Math.min(20, +e.target.value || 3)) } }))} aria-label="Number of candles" /> closes</label>}
          </div>
        </div>
        <div className="hl-dprev">{cap(plainMid(preview, st, kind === "exit"))}</div>
        <div className="hl-addbar">
          {(list.length > 0 || kind === "exit" || kind === "filter") && <button className="kb-btn" onClick={() => setAdding(null)}>Cancel</button>}
          <button className="kb-btn primary" onClick={add}>Add</button>
        </div>
      </div>
    );
  };

  const [editing, setEditing] = useState<number | null>(null);
  const ruleRow = (r: Rule, n: string, kind: Kind) => {
    if (editing === r.id) return (
      <div key={r.id} className="hl-redit-wrap">
        {ruleCard(r, n, kind)}
        <div className="hl-row"><button className="kb-btn sm primary" onClick={() => setEditing(null)}>Done</button></div>
      </div>
    );
    const s = statusOf(r, kind);
    const chart = kind === "screen" || r.src === "self" ? "" : `${chartName(r.src)} · `;
    const timing = r.when === "live" ? " · live" : r.when === "within" ? ` · any of last ${r.within}` : "";
    return (
      <div className="hl-rrow" key={r.id}>
        <span className="hl-rnum">{n}</span>
        <span className="hl-rtf mono">{TF[r.tf]}</span>
        <span className="hl-rtx">{chart}{cap(describe(r))}{timing}</span>
        {s.pill}
        <button className="hl-op-mini" onClick={() => setEditing(r.id)}>Edit</button>
        <button className="hl-x" aria-label="Remove rule" onClick={() => removeRule(r.id)}>×</button>
      </div>
    );
  };

  // ------------------------------------------------ steps
  const isAi = !!st.ai_pick;
  const [tryOut, setTryOut] = useState<PickOut | null>(null);
  const [trying, setTrying] = useState(false);
  const [tryErr, setTryErr] = useState("");
  const noAi = !!ais && !ais.local_ready && ais.list.length === 1;
  const chipBtn = (on: boolean, label: ReactNode, onClick: () => void, extra = "", key?: string | number) =>
    <button key={key ?? String(label)} className={`hl-chip ${extra} ${on ? "on" : ""}`} aria-pressed={on} onClick={onClick}>{label}</button>;

  const startAi = () => {
    if (isAi) return;
    setGoal(-2); setSel(0);
    setPol((p) => ({ ...p, name: "AI trader", ai: null, check_every_min: Math.max(15, p.check_every_min),
      setups: [{ mode: "screen", legs: [leg("long", "BTC")], markets: tradable.slice(0, 20), max_open: 1, rules: [], filters: [], require: "all", at_least: 2, exit: EXIT({ stop: 3, target: 0 }), ai_pick: AI_PICK(Math.max(5, Math.round(p.size_usd * p.leverage * 0.03))) }] }));
  };
  const startRules = (k: number) => { const g = PRESETS[k]; setGoal(k); setSel(0); setEditing(null); setAdding(null); setPol((p) => ({ ...p, name: g.name, setups: g.build(tradable) })); };

  // 1 · Type
  const stepGoal = () => (
    <>
      {id === null && (
        <>
          <DescribeBox inline onDraft={(p, note) => { setPol({ ...p, check_every_min: p.check_every_min || 1 }); setGoal(-1); setSel(0); setAi(note); setAiShown(true); setStep(STEPS.length); }} />
          <div className="hl-or"><span>or set it up yourself</span></div>
        </>
      )}
      <p className="hl-q">How should it trade?</p>
      <div className="hl-bigseg">
        <button className={isAi ? "on" : ""} onClick={startAi}><b>AI trades for you <span className="hl-pill on">AI</span></b><small>You write instructions. AI picks coin, side, stop and target.</small></button>
        <button className={!isAi ? "on" : ""} onClick={() => { if (isAi) startRules(0); }}><b>My own rules</b><small>Indicator rules you set. No AI.</small></button>
      </div>
      {!isAi && (
        <>
          <div className="hl-lbl2">Start from</div>
          <div className="hl-chips">{PRESETS.map((g, k) => chipBtn(k === goal, g.name, () => startRules(k), "", k))}</div>
          {goal >= 0 && <p className="hl-note">{PRESETS[goal].desc}</p>}
        </>
      )}
    </>
  );

  // 2 · Coins
  const coinPicker = (multi: boolean) => {
    const notional = pol.size_usd * pol.leverage;
    const chosen = multi ? st.markets : [st.legs[0].coin];
    const pool = multi ? markets : markets.filter((m) => m.tradable);
    const list = pool.filter((m) => !coinFilter || m.coin.toLowerCase().includes(coinFilter.toLowerCase())).slice(0, 60);
    return (
      <>
        <div className="hl-h">
          <b>{multi ? `Coins · ${st.markets.length} selected` : "Coin"}</b>
          <span className="hl-hctl">
            {multi && <>
              <button className="hl-link" onClick={() => updS((s) => { s.markets = tradable.slice(0, 10); })}>Top 10</button>
              <button className="hl-link" onClick={() => updS((s) => { s.markets = tradable.slice(0, 20); })}>Top 20</button>
              <button className="hl-link" onClick={() => updS((s) => { s.markets = tradable.slice(); })}>All liquid</button>
              <button className="hl-link" onClick={() => updS((s) => { s.markets = []; })}>Clear</button>
            </>}
            <input className="hl-search sm" placeholder="Find" value={coinFilter} onChange={(e) => setCoinFilter(e.target.value)} aria-label="Find a coin" />
          </span>
        </div>
        {markets.length === 0 && <p className="hl-note">{marketErr ? <>Coin list did not load: {marketErr} <button className="hl-link" onClick={onRetryMarkets}>Retry</button> (it also retries every 10 s)</> : "Loading coins from Hyperliquid…"}</p>}
        <div className="hl-chips">{list.map((m) => { const on = chosen.includes(m.coin), ok = m.max_trade_usd >= notional;
          return <button key={m.coin} className={`hl-chip ${on ? "on" : ""} ${ok ? "" : "thin"}`} aria-pressed={on} title={ok ? `${m.coin} · max trade ${fmtUsd(m.max_trade_usd)}` : `Too thin for ${usd(notional)}`}
            onClick={() => updS((s) => { if (multi) s.markets = on ? s.markets.filter((x) => x !== m.coin) : [...s.markets, m.coin]; else s.legs[0].coin = m.coin; })}>{m.coin}</button>; })}</div>
        {multi && <p className="hl-note">Dashed = too thin for your size, skipped.</p>}
      </>
    );
  };
  const stepTrade = () => (
    <>
      {isAi ? <p className="hl-q">Which coins may the AI trade?</p> : (
        <>
          <p className="hl-q">What does it trade?</p>
          <div className="hl-chips">{([["one", "One coin"], ["pair", "Pair"], ["screen", "Screener"]] as [Mode, string][]).map(([v, l]) => chipBtn(st.mode === v, l, () => setMode(v), "", v))}</div>
          {st.mode !== "pair" && (
            <>
              <div className="hl-lbl2">Direction</div>
              <div className="hl-chips">
                {chipBtn(st.legs[0].side === "long", "▲ Long", () => updS((s) => { s.legs[0].side = "long"; }), "long")}
                {chipBtn(st.legs[0].side === "short", "▼ Short", () => updS((s) => { s.legs[0].side = "short"; }), "short")}
              </div>
            </>
          )}
        </>
      )}
      {st.mode === "pair" && (
        <>
          <div className="hl-lbl2">Legs</div>
          {st.legs.map((l, k) => (
            <div className="hl-legrow" key={k}>
              <select value={l.side} className={l.side} aria-label="Side" onChange={(e) => updS((s) => { s.legs[k].side = e.target.value as Side; })}><option value="long">Long</option><option value="short">Short</option></select>
              <select value={l.coin} aria-label="Coin" onChange={(e) => updS((s) => { s.legs[k].coin = e.target.value; })}>{tradable.map((c) => <option key={c}>{c}</option>)}</select>
              <input className="hl-num" type="number" min={5} max={100} step={5} defaultValue={l.weight_pct} key={`lw${k}${l.weight_pct}`} aria-label="Share of size %" onBlur={(e) => updS((s) => { s.legs[k].weight_pct = Math.max(5, Math.min(100, +e.target.value || 5)); })} /><span className="hl-faint">% of size</span>
              {st.legs.length > 2 && <button className="hl-x" onClick={() => updS((s) => { s.legs.splice(k, 1); })} aria-label="Remove leg">×</button>}
            </div>))}
          {(() => { const ls = st.legs.filter((l) => l.side === "long").reduce((a, l) => a + l.weight_pct, 0), ss = st.legs.filter((l) => l.side === "short").reduce((a, l) => a + l.weight_pct, 0), dup = new Set(st.legs.map((l) => l.coin)).size !== st.legs.length;
            return dup ? <div className="hl-warn">Each coin can be in only one leg.</div> : !ls || !ss ? <div className="hl-warn">A pair needs a long leg and a short leg.</div> : ls !== ss ? <div className="hl-warn">Net {ls > ss ? "long" : "short"} by {Math.abs(ls - ss)}% of the size.</div> : null; })()}
          <div className="hl-row"><button className="kb-btn sm" disabled={st.legs.length >= 4} onClick={() => updS(addLeg)}>+ Add leg</button></div>
        </>
      )}
      {st.mode === "one" && coinPicker(false)}
      {st.mode === "screen" && coinPicker(true)}
      {st.mode === "screen" && (
        <>
          <div className="hl-lbl2">Hold up to</div>
          <div className="hl-chips">{([[1, "1"], [2, "2"], [3, "3"], [5, "5"], [10, "10"], [0, "All"]] as [number, string][]).map(([v, l]) => chipBtn(st.max_open === v, l, () => updS((s) => { s.max_open = v; }), "", v))}</div>
        </>
      )}
    </>
  );

  // 3 · Signal
  const needEditor = () => st.rules.length < 2 ? null : (
    <div className="hl-inl">Trade when
      <select value={st.require} onChange={(e) => updS((s) => { s.require = e.target.value as Setup["require"]; })} aria-label="How many rules must pass"><option value="all">all</option><option value="atleast">at least</option></select>
      {st.require === "atleast" && <input className="hl-num" type="number" min={1} max={st.rules.length} defaultValue={Math.min(st.at_least, st.rules.length)} key={`al${st.at_least}`} onBlur={(e) => updS((s) => { s.at_least = Math.max(1, Math.min(9, +e.target.value || 1)); })} aria-label="Minimum rules" />}
      <span>{st.require === "atleast" ? `of ${st.rules.length} are true` : "are true"}</span>
    </div>
  );
  const checkRow = () => (
    <div className="hl-inl">Check every
      <div className="hl-chips">{CHECK_CHOICES.filter(([v]) => !isAi || v >= 5).map(([v, l]) => chipBtn(pol.check_every_min === v, l, () => upd((p) => { p.check_every_min = v; }), "sm", v))}</div>
    </div>
  );
  const screenTable = () => {
    if (!out || !st.rules.length) return null;
    const dir = st.legs[0].side === "long" ? 1 : -1, picked = new Set(out.orders.map((o) => o.coin));
    const rows = out.per.slice().sort((a, b) => (b.passed - a.passed) || dir * (b.strength - a.strength));
    return (
      <>
        <button className="hl-link" onClick={() => setShowTable(!showTable)}>{showTable ? "▾" : "▸"} Results now · {out.per.filter((p) => p.hit).length} of {out.per.length} coins pass</button>
        {showTable && <div className="hl-scroll"><table className="hl-table">
          <thead><tr><th>Coin</th>{st.rules.map((r, k) => <th key={r.id} className="c" title={describe(r)}>{k + 1}</th>)}<th className="r">vs BTC 7d</th><th>Result</th></tr></thead>
          <tbody>{rows.map((p) => (
            <tr key={p.coin} className={picked.has(p.coin) ? "top" : ""}>
              <td><b>{p.coin}</b></td>
              {st.rules.map((r) => { const x = p.results.find((y) => y.id === r.id); return <td key={r.id} className={`c ${x?.pass ? "p" : "f"}`} title={x?.val}>{x?.pass ? "✓" : "✗"}</td>; })}
              <td className="r mono">{p.coin === "BTC" || !p.hit ? "—" : pct(p.strength)}</td>
              <td>{picked.has(p.coin) ? <span className={`hl-side ${st.legs[0].side}`}>{st.legs[0].side === "long" ? "▲ Buys" : "▼ Shorts"}</span>
                : p.hit && p.thin ? <span className="hl-pill">too thin</span> : p.hit && !out.filt_ok ? <span className="hl-pill">filter says wait</span> : p.hit ? <span className="hl-pill">passes</span> : <span className="hl-faint">no</span>}</td>
            </tr>))}</tbody>
        </table></div>}
      </>
    );
  };
  const stepEnter = () => {
    if (st.ai_pick) {
      const ap = st.ai_pick;
      return (
        <>
          <p className="hl-q">Tell the AI what to look for</p>
          <textarea className="hl-idea" rows={5} maxLength={2000} value={ap.brief} aria-label="Instructions for the AI" onChange={(e) => { const v = e.target.value; updS((s) => { if (s.ai_pick) s.ai_pick.brief = v; }); }}
            placeholder="e.g. Trade with the 4h trend. Buy pullbacks to the 1h EMA 20, short rallies into the 1h EMA 50. Skip coins that moved over 15% today." />
          <p className="hl-q" style={{ marginTop: 12 }}>Main chart</p>
          <div className="hl-row">
            {([[5, "5m"], [15, "15m"], [60, "1h"], [240, "4h"]] as const).map(([tf, name]) => chipBtn((ap.main_tf ?? 15) === tf, name, () => updS((s) => { if (s.ai_pick) s.ai_pick.main_tf = tf; }), "", tf))}
          </div>
          <p className="hl-faint" style={{ marginTop: 4 }}>
            For every coin the AI gets RSI, EMA 9/20/50/200, SMA 200, MACD, Bollinger, ATR, volume and the recent high/low on the timeframes below, plus the recent candles of this chart. Stops are sized from its ATR.
          </p>
          <div className="hl-aisees">
            <div className="hl-h"><b>What the AI sees</b></div>
            <div className="hl-lbl2">Each coin's chart</div>
            <div className="hl-chips">
              {([[5, "5m"], [15, "15m"], [60, "1h"], [240, "4h"], [1440, "1D"]] as const).map(([tf, name]) => {
                const tfs = ap.coin_tfs ?? [15, 60, 240], on = tfs.includes(tf);
                return <button key={tf} className={`hl-chip sm ${on ? "on" : ""}`} aria-pressed={on} disabled={on && tfs.length === 1}
                  onClick={() => updS((s) => { if (!s.ai_pick) return; const cur = s.ai_pick.coin_tfs ?? [15, 60, 240]; s.ai_pick.coin_tfs = on ? cur.filter((x) => x !== tf) : [...cur, tf].sort((a, b) => a - b); })}>{name}</button>;
              })}
            </div>
            <div className="hl-lbl2">Recent candles of the main chart</div>
            <div className="hl-chips">{[20, 40, 80].map((n) => <button key={n} className={`hl-chip sm ${(ap.rows ?? 40) === n ? "on" : ""}`} aria-pressed={(ap.rows ?? 40) === n} onClick={() => updS((s) => { if (s.ai_pick) s.ai_pick.rows = n; })}>{n}</button>)}</div>
            <div className="hl-lbl2">This agent's last closed trades</div>
            <div className="hl-chips">{[[0, "Off"], [5, "5"], [10, "10"], [20, "20"]].map(([n, l]) => <button key={n} className={`hl-chip sm ${(ap.history_n ?? 10) === n ? "on" : ""}`} aria-pressed={(ap.history_n ?? 10) === n} onClick={() => updS((s) => { if (s.ai_pick) s.ai_pick.history_n = n as number; })}>{l}</button>)}</div>
            {(ap.history_n ?? 10) > 0 && <p className="hl-faint">Each trade with why it opened, how it ended (target, stop, AI or you), P&amp;L and time held, plus a win/loss tally, so the AI can learn from them. Your limits still apply.</p>}
            <div className="hl-h" style={{ marginTop: 8 }}><b style={{ fontSize: 13 }}>Market data</b>
              <span className="hl-hctl">{chipBtn(ap.market !== false, "On", () => updS((s) => { if (s.ai_pick) { s.ai_pick.market = true; if (!s.ai_pick.market_charts?.length) s.ai_pick.market_charts = MARKET_CHARTS_DEFAULT.map((c) => ({ ...c })); } }), "sm")}{chipBtn(ap.market === false, "Off", () => updS((s) => { if (s.ai_pick) s.ai_pick.market = false; }), "sm")}</span>
            </div>
            {ap.market !== false ? (
              <>
                {(ap.market_charts ?? MARKET_CHARTS_DEFAULT).map((c, k) => (
                  <div key={k} className="hl-mrow">
                    <select value={c.src} aria-label={`Market chart ${k + 1}`} onChange={(e) => { const v = e.target.value; updS((s) => { if (!s.ai_pick) return; const l = (s.ai_pick.market_charts ?? MARKET_CHARTS_DEFAULT).map((x) => ({ ...x })); l[k].src = v; s.ai_pick.market_charts = l; }); }}>
                      {[...new Set([c.src, "BTC/USD", "ETH/USD", "SOL/USD", "TOTAL", "TOTAL2", "BTC.D", "USDT.D", "ETH/BTC", ...tradable.slice(0, 20).map((x) => `${x}/USD`)])].map((v) => <option key={v} value={v}>{chartName(v)}</option>)}
                    </select>
                    <div className="hl-chips">{([[15, "15m"], [60, "1h"], [240, "4h"], [1440, "1D"], [5, "5m"]] as const).map(([tf, name]) => <button key={tf} className={`hl-chip sm ${c.tf === tf ? "on" : ""}`} aria-pressed={c.tf === tf} onClick={() => updS((s) => { if (!s.ai_pick) return; const l = (s.ai_pick.market_charts ?? MARKET_CHARTS_DEFAULT).map((x) => ({ ...x })); l[k].tf = tf; s.ai_pick.market_charts = l; })}>{name}</button>)}</div>
                    <button className="hl-x" aria-label="Remove market chart" onClick={() => updS((s) => { if (!s.ai_pick) return; const l = (s.ai_pick.market_charts ?? MARKET_CHARTS_DEFAULT).filter((_, j) => j !== k); s.ai_pick.market_charts = l; if (!l.length) s.ai_pick.market = false; })}>×</button>
                  </div>
                ))}
                {(ap.market_charts ?? MARKET_CHARTS_DEFAULT).length < 4 && <button className="kb-btn sm" onClick={() => updS((s) => { if (!s.ai_pick) return; const l = (s.ai_pick.market_charts ?? MARKET_CHARTS_DEFAULT).map((x) => ({ ...x })); const free = ["BTC/USD", "TOTAL", "BTC.D", "USDT.D", "ETH/BTC", "TOTAL2"].find((x) => !l.some((y) => y.src === x)) ?? "ETH/USD"; l.push({ src: free, tf: 240 }); s.ai_pick.market_charts = l; })}>+ Add market chart</button>}
                <div className="hl-row"><span className="hl-faint">For each market chart send:</span>{chipBtn(!ap.market_full, "Summary", () => updS((s) => { if (s.ai_pick) s.ai_pick.market_full = false; }), "sm")}{chipBtn(!!ap.market_full, "Summary + 24 candles", () => updS((s) => { if (s.ai_pick) s.ai_pick.market_full = true; }), "sm")}</div>
                {(ap.market_charts ?? MARKET_CHARTS_DEFAULT).some((c) => c.tf === 5)
                  ? <p className="hl-warn">5m market charts refresh every 5 minutes; TOTAL, BTC.D and USDT.D cost about 10 Hyperliquid requests each time. 1h or higher is cheaper and steadier.</p>
                  : <p className="hl-faint">Cached until each candle closes. Used for new trades and for reviews of open trades.</p>}
              </>
            ) : <p className="hl-faint">Off: the AI sees only each coin's own charts.</p>}
            {(() => {
              const per = 30 + (ap.coin_tfs ?? [15, 60, 240]).length * 22 + (ap.rows ?? 40) * 9;
              const mk = ap.market !== false ? (ap.market_charts ?? MARKET_CHARTS_DEFAULT).length * (ap.market_full ? 256 : 40) : 0;
              const hist = (ap.history_n ?? 10) * 45;
              return <p className="hl-faint">Question size: about {(220 + per * (ap.max_coins || 12) + mk + hist).toLocaleString()} words for new trades ({ap.max_coins || 12} coins), {(260 + per + mk + hist).toLocaleString()} for a review.</p>;
            })()}
          </div>
          <div className="hl-row">
            {aiPicker(ap.source, (v) => updS((s) => { if (s.ai_pick) s.ai_pick.source = v; }), "Which AI")}
            <button className="kb-btn" disabled={trying || ap.brief.trim().length < 10} onClick={() => { setTrying(true); setTryErr(""); setTryOut(null); invoke<PickOut>("hl_ai_pick_now", { policy: pol, setup: i }).then(setTryOut).catch((e) => setTryErr(String(e))).finally(() => setTrying(false)); }}>{trying ? "Asking…" : "Try now"}</button>
            <span className="hl-faint">Nothing is traded.</span>
          </div>
          {noAi && <div className="hl-warn">No AI connected. Add a key or the local model in <b>Settings</b>.</div>}
          {tryErr && <div className="hl-warn">{tryErr}</div>}
          {tryOut && (
            <div className="hl-tryout">
              {tryOut.picks.length === 0 ? <div><b>No trade right now.</b> <span className="hl-faint">{tryOut.note}</span></div>
                : tryOut.picks.map((x) => (
                  <div key={x.coin} className="hl-pick">
                    <div><span className={`hl-side ${x.side}`}>{x.side === "long" ? "▲ Long" : "▼ Short"}</span> <b>{x.coin}</b> <span className="mono hl-faint">stop {x.stop_pct.toFixed(1)}% · {x.target_pct ? `target ${x.target_pct.toFixed(1)}%` : "no target"}</span></div>
                    <div className="hl-faint">{x.reason}</div>
                  </div>))}
              <div className="hl-faint">{tryOut.by} · looked at {tryOut.shown.length} coins{tryOut.fixed.length ? ` · adjusted: ${tryOut.fixed.join("; ")}` : ""}</div>
            </div>
          )}
          {checkRow()}
        </>
      );
    }
    const n = st.rules.length, screen = st.mode === "screen", p0 = out?.per[0];
    const fopen = showFilter || st.filters.length > 0;
    return (
      <>
        <p className="hl-q">When should it {screen ? (st.legs[0].side === "long" ? "buy a coin" : "short a coin") : "trade"}?</p>
        {st.rules.map((r, k) => ruleRow(r, String(k + 1), screen ? "screen" : "entry"))}
        {adder(screen ? "screen" : "entry")}
        {needEditor()}
        {!screen && n > 0 && p0 && <div className={p0.ok ? "hl-ok" : "hl-faint"}>{p0.ok ? "✓ True now: it would trade this candle." : `${p0.passed} of ${n} true now (needs ${p0.need}).`}</div>}
        {screen && (
          <>
            <button className="hl-link" onClick={() => setShowFilter(!showFilter)}>{fopen ? "▾" : "▸"} Market filter (optional){st.filters.length ? ` · ${st.filters.length} in use` : ""}</button>
            {fopen && (
              <div className="hl-fbox">
                {st.filters.map((r, k) => ruleRow(r, `M${k + 1}`, "filter"))}
                {st.filters.length > 0 && out && <div className={out.filt_ok ? "hl-ok" : "hl-warn"}>{out.filt_ok ? "Filter true now." : "Filter not true now: nothing is bought."}</div>}
                {adder("filter")}
              </div>
            )}
          </>
        )}
        {checkRow()}
        {screen && screenTable()}
      </>
    );
  };

  // 4 · Risk
  const save = async (start: boolean) => {
    setSaving(true); setErr("");
    let saved: number;
    try { saved = await invoke<number>("hl_save_agent", { policy: pol, id, start }); }
    catch (e) { setErr(String(e)); setSaving(false); return; }
    if (tradeNet !== netOf(liveNow)) {
      try {
        await invoke("hl_set_live", { id: id ?? saved, net: tradeNet, confirm: tradeNet === "mainnet" ? "MAINNET" : undefined });
      } catch (e) {
        setSaving(false);
        onDone(`Saved, but it stays on ${netOf(liveNow)}: ${String(e)}`);
        return;
      }
    }
    setSaving(false);
    onDone(tradeNet === "paper" ? undefined : `Saved. New trades of ${pol.name} are real orders on Hyperliquid ${tradeNet}${tradeNet === "mainnet" ? " with real money" : ""}.`);
  };
  const otherInput = (label: string, cur: number | null, on: boolean, set: (v: number) => void, suffix: string, aria: string) => (
    <label className={`hl-other ${on ? "on" : ""}`}>{label}<input className="hl-num" type="number" min={0} step={0.1} defaultValue={on && cur !== null ? cur : ""} key={`${aria}${on ? cur : "x"}`} placeholder="—" aria-label={aria}
      onBlur={(e) => { const v = +e.target.value; if (e.target.value !== "" && v > 0) set(v); }} onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }} />{suffix}</label>
  );
  const stepExit = () => {
    const x = st.exit, liq = liqMove(pol.leverage), notional = pol.size_usd * pol.leverage;
    const sizeOn = [100, 250, 500, 1000].includes(pol.size_usd);
    const tooBig = st.mode === "screen" ? [] : st.legs.filter((l) => { const m = mk(l.coin); return m ? notional * l.weight_pct / 100 > m.max_trade_usd : false; }).map((l) => l.coin);
    const sizeBlock = (
      <>
        <div className="hl-h"><b>Trade on</b><span className="hl-faint">{tradeNet === "paper" ? "simulated, no orders" : tradeNet === "testnet" ? "real orders, test USDC" : "real orders, real money"}</span></div>
        <div className="hl-chips" role="radiogroup" aria-label="Where its trades go">
          {(["paper", "testnet", "mainnet"] as const).map((n) => {
            const pairOnly = n !== "paper" && pol.setups.some((x) => x.mode === "pair");
            return (
              <button key={n} type="button" role="radio" aria-checked={tradeNet === n} disabled={pairOnly}
                title={pairOnly ? "Pair agents trade on paper only for now (one position per coin on Hyperliquid)" : undefined}
                className={`hl-chip hl-netchip ${n} ${tradeNet === n ? "on" : ""}`} onClick={() => { setTradeNet(n); setMainTyped(""); }}>
                {n === "paper" ? "Paper" : n === "testnet" ? "Testnet" : "Mainnet"}
              </button>
            );
          })}
        </div>
        {tradeNet !== "paper" && (() => {
          const lim = wizLim[tradeNet];
          const notional = pol.size_usd * pol.leverage;
          return (
            <div className={`hl-netbox ${tradeNet}`}>
              <div>Per-trade limit on {tradeNet}: <b>{lim === null ? "…" : usd(lim)}</b>{lim !== null && pol.size_usd <= lim ? " · this size fits" : ""}</div>
              {lim !== null && pol.size_usd > lim && (
                <div className="hl-netwarn">{usd(pol.size_usd)} is above that limit, so it would not move to {tradeNet}. Pick a size of {usd(lim)} or less below, or
                  <button type="button" className="mc-btn sm" style={{ marginLeft: 8 }} onClick={async () => { try { const l = await invoke<{ per_trade_usd: number; daily_loss_usd: number; weekly_loss_usd: number }>("hl_live_limits", { net: tradeNet }); await invoke("hl_set_live_limits", { net: tradeNet, limits: { ...l, per_trade_usd: Math.ceil(pol.size_usd) } }); readWizLim(); } catch (e) { setErr(String(e)); } }}>raise the {tradeNet} limit to {usd(pol.size_usd)}</button>
                </div>
              )}
              {notional < 11 && <div className="hl-netwarn">Size × leverage is {usd(notional)}; Hyperliquid's smallest order is $10 (use $11 or more).</div>}
              <div className="hl-faint">Each trade's stop-loss is placed on Hyperliquid. The trading key must be approved on {tradeNet} (Account page).</div>
              {tradeNet === "mainnet" && netOf(liveNow) !== "mainnet" && (
                <label className="hl-typeconfirm">Real money: type <b>MAINNET</b> to confirm <input value={mainTyped} onChange={(e) => setMainTyped(e.target.value.trim())} placeholder="MAINNET" spellCheck={false} /></label>
              )}
            </div>
          );
        })()}
        <div className="hl-h"><b>Size per trade</b><span className="hl-faint">{tradeNet === "paper" ? "paper money" : tradeNet === "testnet" ? "test USDC" : "your USDC"}</span></div>
        <div className="hl-chips">
          {[100, 250, 500, 1000].map((v) => chipBtn(pol.size_usd === v, usd(v), () => upd((p) => { p.size_usd = v; }), "", v))}
          {otherInput("Other $", pol.size_usd, !sizeOn, (v) => upd((p) => { p.size_usd = Math.max(10, Math.min(100000, Math.round(v))); }), "", "Other size in dollars")}
          <span className="hl-gap" />
          <label className="hl-levpick" title={`1x to ${maxLev}x (your max on the Account page)`}>Leverage
            <select value={pol.leverage} onChange={(e) => { const v = Number(e.target.value); upd((p) => { const r = p.leverage / v; p.setups.forEach((s) => { if (s.exit.stop_kind === "pct") s.exit.stop = +(s.exit.stop * r).toFixed(4); s.exit.target = +(s.exit.target * r).toFixed(4); }); p.leverage = v; }); }}>
              {levSteps(Math.max(maxLev, pol.leverage)).map((v) => <option key={v} value={v}>{v}x{v > 3 ? " ⚠" : ""}</option>)}
            </select>
          </label>
        </div>
        {pol.leverage > 3 && <div className="hl-warn">{pol.leverage}x: a {(100 / pol.leverage).toFixed(1)}% move against a trade wipes out its margin. Stops are kept well inside that; markets with a lower cap on Hyperliquid trade at their cap.</div>}
        {perTradeCap !== null && pol.size_usd > perTradeCap && <div className="hl-warn">Over your per-trade limit of {usd(perTradeCap)} (Mission control).</div>}
        {tooBig.length > 0 && <div className="hl-warn">Too big for {tooBig.join(", ")}: lower the size.</div>}
      </>
    );
    if (st.ai_pick) {
      const ap = st.ai_pick, capPct = aiStopCap(ap, pol.size_usd, pol.leverage), byLoss = ap.max_loss_usd / notional * 100;
      const lossOn = [10, 25, 50, 100].includes(ap.max_loss_usd);
      return (
        <>
          {sizeBlock}
          <div className="hl-h"><b>Max loss per trade</b><span className="mono hl-faint">stop ≤ {capPct.toFixed(1)}%</span></div>
          <div className="hl-chips">
            {[10, 25, 50, 100].map((v) => chipBtn(ap.max_loss_usd === v, `$${v}`, () => updS((s) => { if (s.ai_pick) s.ai_pick.max_loss_usd = v; }), "", v))}
            {otherInput("Other $", ap.max_loss_usd, !lossOn, (v) => updS((s) => { if (s.ai_pick) s.ai_pick.max_loss_usd = Math.max(1, Math.round(v)); }), "", "Other max loss in dollars")}
          </div>
          {byLoss < 0.5 ? <div className="hl-warn">Too small for this size: the stop would be under 0.5%.</div>
            : byLoss > capPct + 0.01 ? <div className="hl-warn">Capped at {capPct.toFixed(1)}% to stay clear of liquidation at {pol.leverage}x.</div> : null}
          <p className="hl-note">The AI sets each stop and target within this.</p>
          <div className="hl-aisees">
            <div className="hl-h"><b>Look after open trades</b>
              <span className="hl-hctl">{chipBtn(ap.review !== false, "On", () => updS((s) => { if (s.ai_pick) s.ai_pick.review = true; }), "sm")}{chipBtn(ap.review === false, "Off", () => updS((s) => { if (s.ai_pick) s.ai_pick.review = false; }), "sm")}</span>
            </div>
            {ap.review !== false ? (
              <>
                <div className="hl-lbl2">Review each open trade every</div>
                <div className="hl-chips">{[5, 15, 30, 60].map((m) => chipBtn((ap.review_every_min ?? 15) === m, m < 60 ? `${m} min` : "1 hour", () => updS((s) => { if (s.ai_pick) s.ai_pick.review_every_min = m; }), "sm", m))}</div>
                <div className="hl-may">
                  <div className="yes"><i>✓</i>Keep the trade as it is</div>
                  <div className="yes"><i>✓</i>Tighten the stop <small>toward the price only</small></div>
                  <div className="yes"><i>✓</i>Close the trade now</div>
                  <div className="no"><i>✕</i>Move the stop further away <small>never</small></div>
                  <div className="no"><i>✕</i>Change the target or add to the trade <small>not in this version</small></div>
                </div>
                <p className="hl-faint">A new stop stays at least 0.3% from the price. No answer changes nothing. Reviews also run when the kill switch is on.</p>
              </>
            ) : <p className="hl-faint">Off: open trades keep the stop and target the AI chose when it opened them.</p>}
          </div>
        </>
      );
    }
    // Stop and target are shown as a share of the trade (what you lose or
    // make), like Hyperliquid's TP/SL; the engine stores the price move.
    const lev = pol.leverage, near = (a: number, b: number) => Math.abs(a - b) < 0.01;
    const loss = notional * stopPct / 100, gain = notional * x.target / 100;
    const stopT = +(stopPct * lev).toFixed(2), tgtT = +(x.target * lev).toFixed(2);
    const ratio = stopPct > 0 ? x.target / stopPct : 0;
    const setStop = (t: number) => updS((s) => { const keep = [1.5, 2, 3].find((m) => Math.abs(ratio - m) < 0.02); s.exit.stop_kind = "pct"; s.exit.stop = +(Math.max(0.2 * lev, Math.min(50, t)) / lev).toFixed(4); if (keep) s.exit.target = +(s.exit.stop * keep).toFixed(4); });
    const stopStd = x.stop_kind === "pct" && [2, 3, 5, 10].some((v) => near(stopT, v));
    const tpStd = !x.target || [1.5, 2, 3].some((m) => Math.abs(ratio - m) < 0.02);
    return (
      <>
        {sizeBlock}
        <div className="hl-h"><b>Stop-loss <span className="hl-faint">· % of the trade</span></b><span className="mono down">{stopPct > 0 ? `−${usd(loss, 2)}` : "…"}</span></div>
        <div className="hl-chips">
          {[2, 3, 5, 10].map((v) => chipBtn(x.stop_kind === "pct" && near(stopT, v), `${v}%`, () => setStop(v), "", v))}
          {otherInput("Custom", stopT, x.stop_kind === "pct" && !stopStd, setStop, "%", "Custom stop, percent of the trade")}
          {x.stop_kind === "atr" && chipBtn(true, `Auto · ${stopPct ? (stopPct * lev).toFixed(1) + "%" : "…"}`, () => {}, "", "atr")}
        </div>
        {x.stop_kind === "atr" && (
          <div className="hl-rset">Auto stop: {x.atr_k} × ATR · length <input className="hl-num" type="number" min={2} max={100} defaultValue={x.atr_len ?? 14} key={`atrlen${x.atr_len}`} aria-label="ATR length" onBlur={(e) => updS((s) => { s.exit.atr_len = Math.max(2, Math.min(100, Math.round(+e.target.value) || 14)); })} />
            {" "}smoothing <select value={x.atr_ma ?? "sma"} aria-label="ATR smoothing" onChange={(e) => updS((s) => { s.exit.atr_ma = e.target.value; })}>{[["rma", "RMA"], ["sma", "SMA"], ["ema", "EMA"], ["wma", "WMA"]].map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>
            {" "}on the {TFP[x.atr_tf] ?? `${x.atr_tf}-minute`} chart</div>
        )}
        {stopPct > 0 && stopPct >= liq * 0.6 && <div className="hl-warn">Too close to liquidation at {pol.leverage}x: pick a smaller stop or lower leverage.</div>}
        {lev > 1 && stopPct > 0 && <p className="hl-note">At {lev}x that is a {stopPct.toFixed(2)}% price move.</p>}
        <div className="hl-h"><b>Take profit <span className="hl-faint">· % of the trade</span></b><span className="mono up">{x.target ? `+${usd(gain, 2)}` : "—"}</span></div>
        <div className="hl-chips">
          {([[0, "None"], [1.5, "1.5× stop"], [2, "2× stop"], [3, "3× stop"]] as [number, string][]).map(([m, l]) => chipBtn(m === 0 ? !x.target : Math.abs(ratio - m) < 0.02 && !!x.target, l, () => updS((s) => { s.exit.target = m === 0 ? 0 : +(stopPct * m).toFixed(2); }), "", l))}
          {otherInput("Custom", tgtT, !!x.target && !tpStd, (v) => updS((s) => { s.exit.target = +(Math.min(500, v) / lev).toFixed(4); }), "%", "Custom target, percent of the trade")}
        </div>
        {st.mode === "pair" && <p className="hl-note">For a pair, stop and target use both legs combined.</p>}
        <button className="hl-link" onClick={() => setMoreExit(!moreExit)}>{moreExit ? "▾" : "▸"} More exits (optional){x.trail || x.max_h || x.rules.length ? " · in use" : ""}</button>
        {moreExit && (
          <div className="hl-fbox">
            <div className="hl-inl"><span className="hl-lblw">Trailing stop</span><div className="hl-chips">{[0, 2, 3, 5].map((v) => chipBtn(x.trail === v, v ? `${v}%` : "Off", () => updS((s) => { s.exit.trail = v; }), "sm", v))}</div></div>
            <div className="hl-inl"><span className="hl-lblw">Close after</span><div className="hl-chips">{([[0, "Never"], [24, "24 h"], [72, "3 days"], [168, "7 days"]] as [number, string][]).map(([v, l]) => chipBtn(x.max_h === v, l, () => updS((s) => { s.exit.max_h = v; }), "sm", v))}</div></div>
            <div className="hl-lblw">Close early when</div>
            {x.rules.map((r, k) => ruleRow(r, `X${k + 1}`, "exit"))}
            {out?.per[0]?.exits.some((e) => e.pass) && <div className="hl-warn">An exit rule is true now, so no trade opens until it is false.</div>}
            {adder("exit")}
          </div>
        )}
        <div className="hl-h"><b>AI second opinion</b>
          <span className="hl-chips">{chipBtn(!pol.ai, "Off", () => upd((p) => { p.ai = null; }), "sm", "aioff")}{chipBtn(!!pol.ai, "On", () => upd((p) => { p.ai = p.ai ?? { source: "auto", timeout_secs: 30, on_no_answer: "skip" }; }), "sm", "aion")}</span>
        </div>
        {pol.ai && (
          <div className="hl-row">
            {aiPicker(pol.ai.source, (v) => upd((p) => { if (p.ai) p.ai.source = v; }), "Which AI")}
            <span className="hl-faint">If no answer</span>
            <select value={pol.ai.on_no_answer} onChange={(e) => upd((p) => { if (p.ai) p.ai.on_no_answer = e.target.value as "skip" | "trade"; })} aria-label="If the AI does not answer"><option value="skip">skip</option><option value="trade">trade anyway</option></select>
            {noAi && <span className="hl-faint">· no AI connected yet</span>}
          </div>
        )}
      </>
    );
  };

  // The live summary beside the form.
  const sumRows = (): [string, string][] => {
    const coins = st.mode === "screen" ? st.markets : st.legs.map((l) => l.coin);
    const coinTxt = coins.length ? (coins.length > 4 ? `${coins.slice(0, 4).join(", ")} +${coins.length - 4}` : coins.join(", ")) : "None yet";
    const type = isAi ? "AI trades for you" : `${st.mode === "one" ? "One coin" : st.mode === "pair" ? "Pair" : "Screener"}${st.mode !== "pair" ? ` · ${st.legs[0].side === "long" ? "Long" : "Short"}` : ""}`;
    const hold = st.mode === "screen" ? ` · hold ${st.max_open || "all"}` : "";
    const brief = st.ai_pick?.brief.trim() ?? "";
    const nr = st.rules.length;
    const sig = `${isAi ? (brief ? `“${brief.slice(0, 60)}${brief.length > 60 ? "…" : ""}”` : "Your instructions") : nr ? `${nr} rule${nr > 1 ? "s" : ""}${nr > 1 ? (st.require === "all" ? ", all true" : `, ${Math.min(st.at_least, nr)} true`) : ""}` : "No rules yet"} · every ${everyText(pol.check_every_min)}`;
    const notional = pol.size_usd * pol.leverage;
    const risk = st.ai_pick
      ? `Max loss $${st.ai_pick.max_loss_usd} a trade (stop ≤ ${aiStopCap(st.ai_pick, pol.size_usd, pol.leverage).toFixed(1)}%)${st.ai_pick.review !== false ? ` · AI reviews open trades every ${st.ai_pick.review_every_min ?? 15} min` : ""}`
      : `Stop −${stopPct ? (stopPct * pol.leverage).toFixed(1) : "…"}% (−${usd(notional * stopPct / 100, 2)})${st.exit.target ? ` · target +${(st.exit.target * pol.leverage).toFixed(1)}% (+${usd(notional * st.exit.target / 100, 2)})` : " · no target"}`;
    const size = `${usd(pol.size_usd)} at ${pol.leverage}x${pol.ai && !isAi ? " · AI 2nd opinion" : ""}`;
    return [["TYPE", type], ["COINS", coinTxt + hold], ["SIGNAL", sig], ["RISK", risk], ["SIZE", size]];
  };

  // ------------------------------------------------ charts beside the form
  const charts = useMemo(() => {
    const keys: { src: string; tf: number; rules: [Rule, string, Kind][] }[] = [];
    const lead = st.mode === "screen" ? (st.markets[0] ?? "BTC") : st.legs[0].coin;
    const add = (r: Rule, label: string, kind: Kind) => {
      const src = r.src === "self" ? `${lead}/USD` : r.src;
      let k = keys.find((x) => x.src === src && x.tf === r.tf);
      if (!k) { k = { src, tf: r.tf, rules: [] }; keys.push(k); }
      k.rules.push([r, label, kind]);
    };
    st.rules.forEach((r, k) => add(r, String(k + 1), st.mode === "screen" ? "screen" : "entry"));
    st.filters.forEach((r, k) => add(r, `M${k + 1}`, "filter"));
    st.exit.rules.forEach((r, k) => add(r, `X${k + 1}`, "exit"));
    return keys;
  }, [st]);

  const linesOf = (rs: Rule[]): Line[] => {
    const out: Line[] = [];
    rs.forEach((r) => {
      const kind = String(r.p.ma ?? "ema"), source = String(r.p.source ?? "close");
      const ps = r.type === "ema_cross" ? [Number(r.p.fast), Number(r.p.slow)] : r.type === "price_ema" || r.type === "ma_slope" ? [Number(r.p.period)] : [];
      ps.forEach((p) => { if (!out.find((l) => l.kind === kind && l.period === p && l.source === source)) out.push({ kind, period: p, source }); });
    });
    return out.slice(0, 3);
  };

  const body = step === 1 ? stepGoal() : step === 2 ? stepTrade() : step === 3 ? stepEnter() : stepExit();
  const errors = check?.errors ?? [];
  return (
    <div className="hl">
      <div className="kb-pagehead">
        <div><h1>{id === null ? "New agent" : `Edit · ${pol.name}`}</h1></div>
        <button className="kb-btn" onClick={onCancel}>Back to agents</button>
      </div>
      {ai && aiShown && (
        <div className="hl-aidraft" role="status">
          <span className="hl-describe-ic" aria-hidden="true">✦</span>
          <div className="mc-grow">
            <b>Drafted by AI{ai.by ? ` (${ai.by})` : ""} from your words.</b> Check each step (Type, Coins, Signal, Risk) before you start it. It runs on paper.
            {ai.explain && <p>{ai.explain}</p>}
            <small className="hl-faint">You wrote: “{ai.text.length > 220 ? `${ai.text.slice(0, 220)}…` : ai.text}”</small>
          </div>
          <button className="mc-link" onClick={() => setAiShown(false)} aria-label="Dismiss">✕</button>
        </div>
      )}
      <div className="hl-wiz">
        <section className="kb-card hl-form">
          <nav className="hl-stepper" aria-label="Setup steps">{STEPS.map((n, k) => (
            <button key={n} className={k + 1 === step ? "cur" : k + 1 < step ? "done" : ""} aria-current={k + 1 === step ? "step" : undefined} onClick={() => setStep(k + 1)}><span>{k + 1 < step ? "✓" : k + 1}</span>{n}</button>))}</nav>
          {step >= 2 && pol.setups.length > 1 && (
            <div className="hl-chips">{pol.setups.map((s, k) => <button key={k} className={`hl-chip ${k === i ? "on" : ""}`} onClick={() => setSel(k)}>Setup {k + 1} · {setupTitle(s)}</button>)}
              <button className="kb-btn sm" onClick={() => { upd((p) => { p.setups = [p.setups[i]]; }); setSel(0); }}>Keep only setup {i + 1}</button></div>
          )}
          <div className="hl-stepbody">{body}</div>
          {step === STEPS.length && (
            <div className="hl-finish">
              <label className="hl-name">Name <input value={pol.name} maxLength={60} onChange={(e) => { const v = e.target.value; setPol((p) => ({ ...p, name: v })); }} /></label>
              {check?.halted && <div className="hl-warn">Kill switch is on: it won't open trades until you turn it off.</div>}
              {errors.length > 0 && <div className="hl-err">{errors.map((e, k) => <div key={k}>{e}</div>)}</div>}
            </div>
          )}
          {err && <div className="hl-err">{err}</div>}
          <div className="hl-stepnav">
            {step > 1 ? <button className="kb-btn" onClick={() => setStep(step - 1)}>Back</button> : <span />}
            {step < STEPS.length
              ? <button className="kb-btn primary" onClick={() => setStep(step + 1)}>Next</button>
              : <span className="hl-row">
                  {id === null && <button className="kb-btn" disabled={saving} onClick={() => save(false)}>Save paused</button>}
                  <button className="kb-btn primary big" disabled={saving || (tradeNet === "mainnet" && netOf(liveNow) !== "mainnet" && mainTyped !== "MAINNET") || (tradeNet !== "paper" && wizLim[tradeNet] !== null && pol.size_usd > (wizLim[tradeNet] ?? 0))} onClick={() => save(id === null)}>{saving ? "Saving…" : id === null ? `Start on ${tradeNet}` : tradeNet !== netOf(liveNow) ? `Save and move to ${tradeNet}` : "Save changes"}</button>
                </span>}
          </div>
        </section>
        <aside className="hl-side-col">
          <section className="kb-card hl-pad hl-sum">
            <div className="hl-sum-h"><b>{pol.name || "New agent"}</b><span className="hl-paper">PAPER</span></div>
            {sumRows().map(([k, v]) => <div key={k} className="hl-sum-row"><span>{k}</span><b>{v}</b></div>)}
            {checking && step > 1 && <span className="hl-faint">Checking live data…</span>}
          </section>
          {step >= 3 && !isAi && charts.map((k) => (
            <section className="kb-card hl-pad" key={`${k.src}|${k.tf}`}>
              <HlChart src={k.src} tf={k.tf} lines={linesOf(k.rules.map((x) => x[0]))}
                chips={<div className="hl-cconds">{k.rules.map(([r, label, kind]) => { const s = statusOf(r, kind); return <span key={r.id} className="hl-cc"><b className="mono">{label}</b><span className={`hl-ek ${kind === "exit" ? "close" : kind === "filter" ? "wait" : "open"}`}>{kind === "exit" ? "EXIT" : kind === "filter" ? "FILTER" : "ENTRY"}</span>{cap(describe(r))}{s.pill}</span>; })}</div>} />
            </section>
          ))}
        </aside>
      </div>
    </div>
  );
}
