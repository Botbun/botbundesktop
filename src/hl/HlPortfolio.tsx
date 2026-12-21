import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { cachedAgents, loadAgents } from "./cache";
import HlLiveBook from "./HlLiveBook";
import { fmtPx, liqMove, pct, usd, type Policy, type Side } from "./model";
import "../MissionControl.css";
import "./hl.css";

type Pos = {
  id: number; agent_id: number; setup_idx: number; grp: string; coin: string; side: Side; qty: number; entry_px: number; margin: number; leverage: number;
  stop_pct: number; target_pct: number; trail_pct: number; max_h: number; best_pnl_pct: number; opened_ts: number; fees: number; funding: number;
  mark: number; pnl: number; pnl_pct: number; stop_px: number; target_px: number | null;
  ai_moves?: number; ai_note?: string; stop0_pct?: number | null; ai_review_ts?: number;
};
type AgentView = { id: number; name: string; policy: Policy; running: boolean; start_usd: number; realised_pnl: number; fees: number; funding: number; open: Pos[]; unrealised: number; equity: number; trades: number; wins: number };

const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;
const held = (ts: number) => { const m = Math.max(1, Math.round((Date.now() - ts) / 60000)); return m < 90 ? `${m} min` : m < 2880 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`; };
const COLORS = ["#3CF0FF", "#B86BFF", "#4DFFB4", "#FFC24B", "#FF6B8A", "#6B8AFF", "#C7D4E8"];

/// The paper portfolio across every Hyperliquid agent: totals, open positions
/// and each agent's own account.
export default function HlPortfolio({ onAgents }: { onAgents: () => void }) {
  const [agents, setAgents] = useState<AgentView[] | null>(() => cachedAgents<AgentView>());
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState("");
  type Sec = "paper" | "testnet" | "mainnet";
  const [sec, setSecRaw] = useState<Sec>(() => { try { const v = localStorage.getItem("hl:pos-sec"); return v === "testnet" || v === "mainnet" ? v : "paper"; } catch { return "paper"; } });
  const setSec = (v: Sec) => { setSecRaw(v); try { localStorage.setItem("hl:pos-sec", v); } catch { /* fine */ } };
  const [counts, setCounts] = useState({ tAgent: 0, tHand: 0, mAgent: 0, mHand: 0 });
  const setCount = (k: keyof typeof counts) => (n: number) => setCounts((c) => (c[k] === n ? c : { ...c, [k]: n }));

  const load = () => loadAgents<AgentView>().then((a) => { setAgents(a); setErr(""); }).catch((e) => setErr(String(e)));
  useEffect(() => {
    load();
    const t = window.setInterval(load, 5_000);
    const un = listen("hl-sweep", () => load());
    return () => { window.clearInterval(t); un.then((f) => f()); };
  }, []);

  const close = async (grp: string) => {
    setBusy(grp); setErr("");
    try { await invoke("hl_close_group", { grp }); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); }
  };

  const list = agents ?? [];
  const positions = list.flatMap((a) => a.open.map((p) => ({ ...p, agent: a.name })));
  const start = list.reduce((s, a) => s + a.start_usd, 0);
  const equity = list.reduce((s, a) => s + a.equity, 0);
  const margin = positions.reduce((s, p) => s + p.margin, 0);
  const openPnl = list.reduce((s, a) => s + a.unrealised, 0);
  const realised = list.reduce((s, a) => s + a.realised_pnl, 0);
  const fees = list.reduce((s, a) => s + a.fees, 0);
  const funding = list.reduce((s, a) => s + a.funding, 0);
  const exposure = positions.reduce((s, p) => s + p.qty * p.mark, 0);
  // Allocation: position value by coin.
  const byCoin = new Map<string, number>();
  positions.forEach((p) => byCoin.set(p.coin, (byCoin.get(p.coin) ?? 0) + p.qty * p.mark));
  const alloc = [...byCoin.entries()].sort((a, b) => b[1] - a[1]);
  let acc = 0;

  // Trades grouped as the engine closes them: a pair's two legs are one trade.
  const groups: { grp: string; agent: string; legs: typeof positions }[] = [];
  positions.forEach((p) => { const g = groups.find((x) => x.grp === p.grp); if (g) g.legs.push(p); else groups.push({ grp: p.grp, agent: p.agent, legs: [p] }); });
  const freeCash = equity - openPnl - margin;

  return (
    <div className="mc hl-pos">
      <div className="hl-possec" role="tablist" aria-label="Which trades">
        {([
          ["paper", "Paper", groups.length],
          ["testnet", "Testnet", counts.tAgent + counts.tHand],
          ["mainnet", "Mainnet · real money", counts.mAgent + counts.mHand],
        ] as [Sec, string, number][]).map(([k, label, n]) => (
          <button key={k} role="tab" aria-selected={sec === k} className={`${sec === k ? "on" : ""} ${k}`} onClick={() => setSec(k)}>
            {label}<em>{n}</em>
          </button>
        ))}
      </div>
      {err && <div className="mc-err" role="alert">{err}<button onClick={() => setErr("")} aria-label="Dismiss">✕</button></div>}

      {(["testnet", "mainnet"] as const).map((n) => (
        <div key={n} className="hl-possec-body" hidden={sec !== n}>
          <HlLiveBook net={n} agents={list} onAgents={onAgents} onCount={setCount(n === "mainnet" ? "mAgent" : "tAgent")} />
        </div>
      ))}

      <div className="hl-possec-body" hidden={sec !== "paper"}>
      {!agents ? (
        <div className="hl-sumcards hl-wait">
          {["Paper equity", "Open P&L", "Realised P&L", "Margin in use"].map((l) => <div key={l} className="mc-panel"><span className="mc-hud">{l}</span><b className="mc-mono">—</b><em>loading…</em></div>)}
        </div>
      ) : (
        <div className="hl-sumcards">
        <div className="mc-panel"><span className="mc-hud">Paper equity</span><b className="mc-mono">{usd(equity, 2)}</b><em className={equity - start >= 0 ? "up" : "down"}>{money(equity - start)} · {start ? pct((equity / start - 1) * 100, 2) : "—"}</em></div>
        <div className="mc-panel"><span className="mc-hud">Open P&amp;L</span><b className={`mc-mono ${openPnl >= 0 ? "up" : "down"}`}>{money(openPnl)}</b><em>{positions.length} open position{positions.length === 1 ? "" : "s"}</em></div>
        <div className="mc-panel"><span className="mc-hud">Realised P&amp;L</span><b className={`mc-mono ${realised >= 0 ? "up" : "down"}`}>{money(realised)}</b><em>after fees · fees {usd(fees, 2)} · funding {usd(funding, 2)}</em></div>
        <div className="mc-panel"><span className="mc-hud">Margin in use</span><b className="mc-mono">{usd(margin, 2)}</b><em>free cash {usd(freeCash, 2)} · value {usd(exposure, 2)}</em></div>
      </div>
      )}

      <div className="hl-pfgrid">
        <section className="hl-pos-list">
          {!agents ? <div className="mc-panel mc-muted hl-wait">Loading your paper trades…</div> : groups.length === 0 ? (
            <div className="mc-panel hl-pos-empty">No open trades. When an agent's rules are true it opens one here, with its stop-loss already set. <button className="mc-btn sm go" onClick={onAgents}>Open Agents</button></div>
          ) : (
            <div className="mc-panel hl-trows">
              <div className="hl-trow hl-trow-head mc-hud"><span>Trade</span><span>Stop → price → target</span><span>Size · entry · held</span><span className="r">P&amp;L</span><span /></div>
              {groups.map((g) => {
                const pnl = g.legs.reduce((s, p) => s + p.pnl, 0);
                return (
                  <div key={g.grp} className={`hl-tgrp ${pnl >= 0 ? "win" : "loss"} ${g.legs.length > 1 ? "pair" : ""}`}>
                    {g.legs.map((p, li) => {
                      const liq = p.entry_px * (1 - (p.side === "long" ? 1 : -1) * liqMove(p.leverage) / 100);
                      const right = p.target_px ?? p.entry_px + (p.entry_px - p.stop_px);
                      const frac = (v: number) => Math.max(0, Math.min(1, (v - p.stop_px) / ((right - p.stop_px) || 1)));
                      const fe = frac(p.entry_px), fm = frac(p.mark);
                      return (
                        <div key={p.id} className="hl-trow">
                          <div className="hl-tr-id">
                            <span className={`hl-side ${p.side}`}>{p.side === "long" ? "▲" : "▼"}</span>
                            <b>{p.coin}</b><span className="hl-faint">{p.leverage}x</span>
                            {li === 0 && <small title={g.agent}>{g.agent}{g.legs.length > 1 ? " · pair" : ""}</small>}
                            {!!p.ai_moves && <small className="hl-aimoved" title={`Last AI note: ${p.ai_note ?? ""}${p.stop0_pct != null ? ` · first stop ${fmtPx(p.entry_px * (1 - (p.side === "long" ? 1 : -1) * p.stop0_pct / 100))}` : ""}`}>◈ stop moved by AI {p.ai_moves}×</small>}
                          </div>
                          <div className="hl-range sm" title={`Stop ${fmtPx(p.stop_px)} (−${p.stop_pct.toFixed(1)}%) · entry ${fmtPx(p.entry_px)} · now ${fmtPx(p.mark)}${p.target_px ? ` · target ${fmtPx(p.target_px)} (+${p.target_pct.toFixed(1)}%)` : " · no target"}${p.leverage > 1 ? ` · liq. ${fmtPx(liq)}` : ""}`}>
                            <span className="down mc-mono">{fmtPx(p.stop_px)}</span>
                            <div className="hl-range-bar">
                              <i className="hl-range-fill" style={{ left: `${Math.min(fe, fm) * 100}%`, width: `${Math.abs(fm - fe) * 100}%`, background: p.pnl >= 0 ? "#4DFFB4" : "#FF6B8A" }} />
                              <i className="hl-range-entry" style={{ left: `${fe * 100}%` }} />
                              <i className="hl-range-mark" style={{ left: `${fm * 100}%` }} />
                            </div>
                            <span className="up mc-mono">{p.target_px ? fmtPx(p.target_px) : "—"}</span>
                          </div>
                          <div className="hl-tr-facts mc-mono" title={`Funding ${usd(p.funding, 4)}${p.trail_pct ? ` · trail ${p.trail_pct}%` : ""}`}>
                            <span>{usd(p.qty * p.mark, 0)} · {fmtPx(p.entry_px)}</span>
                            <small>{held(p.opened_ts)} · now {fmtPx(p.mark)}</small>
                          </div>
                          <div className={`hl-tr-pnl mc-mono ${p.pnl >= 0 ? "up" : "down"}`}>{money(p.pnl)}<small>{pct(p.pnl_pct, 2)}</small></div>
                          <div className="hl-tr-act">
                            {li === 0 && <button className="mc-btn sm" disabled={busy === g.grp} onClick={() => close(g.grp)}>{busy === g.grp ? "…" : g.legs.length > 1 ? "Close pair" : "Close"}</button>}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
          )}
          <p className="mc-muted hl-pos-note">Stop-loss and target are checked against Hyperliquid's mark price every 20 seconds. P&amp;L includes the opening fee and funding paid so far. Closing by hand fills at the mid price minus 0.05 %, with the 0.045 % fee.</p>
        </section>

        <aside className="hl-side-col">
          <section className="mc-panel">
            <div className="mc-hud">Allocation</div>
            {alloc.length === 0 ? <div className="mc-muted" style={{ fontSize: 13, padding: "18px 0" }}>Nothing open.</div> : (
              <div className="hl-alloc">
                <svg width="120" height="120" viewBox="0 0 42 42" aria-label="Allocation by coin">
                  {alloc.map(([c, v], k) => { const share = v / exposure * 100, off = 25 - acc; acc += share;
                    return <circle key={c} cx="21" cy="21" r="15.9" fill="none" stroke={COLORS[k % COLORS.length]} strokeWidth="6" strokeDasharray={`${share} ${100 - share}`} strokeDashoffset={off} />; })}
                </svg>
                <div className="hl-alloc-l">{alloc.map(([c, v], k) => <div key={c}><i style={{ background: COLORS[k % COLORS.length] }} /><b>{c}</b><span className="mc-mono">{usd(v)} · {(v / exposure * 100).toFixed(0)}%</span></div>)}</div>
              </div>
            )}
          </section>
          <section className="mc-panel">
            <div className="mc-hud">By agent</div>
            <div className="hl-accts">
              {list.map((a) => (
                <div key={a.id} className="hl-acct">
                  <div className="hl-row" style={{ justifyContent: "space-between" }}><b>{a.name}</b><span className={`st4-state ${a.running ? "on" : ""}`}>{a.running ? "Running" : "Off"}</span></div>
                  <div className="hl-accrow mc-mono"><span>equity {usd(a.equity, 2)}</span><span className={a.equity - a.start_usd >= 0 ? "up" : "down"}>{money(a.equity - a.start_usd)}</span></div>
                  <div className="mc-muted" style={{ fontSize: 11.5 }}>{a.open.length} open · {a.trades} closed{a.trades ? ` · ${Math.round(a.wins / a.trades * 100)}% won` : ""}</div>
                </div>
              ))}
              {list.length === 0 && <div className="mc-muted" style={{ fontSize: 13 }}>No agents yet.</div>}
            </div>
          </section>
        </aside>
      </div>
      </div>
    </div>
  );
}
