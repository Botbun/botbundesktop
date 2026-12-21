import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { cachedFills, loadFills } from "./cache";
import { fmtPx, usd } from "./model";
import "./hl.css";

type Fill = { id: number; agent_id: number; agent: string; grp: string; coin: string; action: "open" | "close"; side: "long" | "short"; px: number; qty: number; notional: number; fee: number; pnl: number | null; reason: string; ts: number };
type Trip = { grp: string; agent: string; agent_id: number; legs: string; opened: number; closed: number; pnl: number; reason: string; entry: string; exit: string };

const day = (ts: number) => new Date(ts).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

/// Paper results of every agent: closed trades, and P&L over time.
export default function HlPerformance() {
  const [fills, setFills] = useState<Fill[] | null>(() => cachedFills<Fill>());
  const [err, setErr] = useState("");
  const [agent, setAgent] = useState<number | 0>(0);

  useEffect(() => {
    const load = () => loadFills<Fill>().then(setFills).catch((e) => setErr(String(e)));
    load();
    const un = listen("hl-sweep", load);
    return () => { un.then((f) => f()); };
  }, []);

  const trips = useMemo(() => {
    const by = new Map<string, Fill[]>();
    (fills ?? []).forEach((f) => { const l = by.get(f.grp) ?? []; l.push(f); by.set(f.grp, l); });
    const out: Trip[] = [];
    by.forEach((fs, grp) => {
      const closes = fs.filter((f) => f.action === "close"), opens = fs.filter((f) => f.action === "open");
      if (!closes.length || closes.length < opens.length) return;
      out.push({
        grp, agent: fs[0].agent, agent_id: fs[0].agent_id,
        legs: opens.map((f) => `${f.side === "long" ? "▲" : "▼"} ${f.coin}`).join(" + "),
        opened: Math.min(...opens.map((f) => f.ts)), closed: Math.max(...closes.map((f) => f.ts)),
        pnl: closes.reduce((a, f) => a + (f.pnl ?? 0), 0), reason: closes[0].reason,
        entry: opens.map((f) => fmtPx(f.px)).join(" / "), exit: closes.map((f) => fmtPx(f.px)).join(" / "),
      });
    });
    return out.sort((a, b) => b.closed - a.closed);
  }, [fills]);

  const agents = useMemo(() => { const m = new Map<number, string>(); trips.forEach((t) => m.set(t.agent_id, t.agent)); return [...m.entries()]; }, [trips]);
  const shown = trips.filter((t) => !agent || t.agent_id === agent);
  const total = shown.reduce((a, t) => a + t.pnl, 0), wins = shown.filter((t) => t.pnl > 0).length;

  // One line: cumulative realised P&L of the trades shown (all agents, or the
  // one picked), oldest first. Drawn in a stretched SVG; text is HTML so it
  // stays readable at any window width.
  const W = 1000, H = 260;
  const pts = (() => {
    let acc = 0;
    const list = shown.slice().sort((a, b) => a.closed - b.closed).map((t) => ({ t: t.closed, v: (acc += t.pnl) }));
    return list.length ? [{ t: list[0].t - Math.max(1, (list[list.length - 1].t - list[0].t) * 0.02), v: 0 }, ...list] : [];
  })();
  const t0 = pts.length ? pts[0].t : 0, t1 = pts.length ? pts[pts.length - 1].t : 1;
  const lo = Math.min(0, ...pts.map((p) => p.v)), hi = Math.max(0, ...pts.map((p) => p.v));
  const span = hi - lo || 1, vmin = lo - span * 0.12, vmax = hi + span * 0.12;
  const X = (t: number) => (t1 > t0 ? ((t - t0) / (t1 - t0)) * W : W);
  const Y = (v: number) => ((vmax - v) / (vmax - vmin)) * H;
  const pct = (y: number) => `${(y / H) * 100}%`;
  const last = pts.length ? pts[pts.length - 1] : null;
  const good = (last?.v ?? 0) >= 0;
  const col = good ? "#4DFFB4" : "#FF6B8A";
  const line = pts.map((p, i) => `${i ? "L" : "M"}${X(p.t).toFixed(1)} ${Y(p.v).toFixed(1)}`).join(" ");
  const area = pts.length ? `${line} L${X(t1).toFixed(1)} ${Y(0).toFixed(1)} L${X(t0).toFixed(1)} ${Y(0).toFixed(1)} Z` : "";
  const ticks = [vmax - (vmax - vmin) * 0.08, (vmax + vmin) / 2, vmin + (vmax - vmin) * 0.08];
  const shortDay = (ts: number) => new Date(ts).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

  return (
    <div className="hl">
      <div className="kb-pagehead">
        <div><h1>Trade history</h1><p>Paper results of your Hyperliquid agents, after fees and funding.</p></div>
        {agents.length > 1 && <select value={agent} onChange={(e) => setAgent(+e.target.value)} aria-label="Agent"><option value={0}>All agents</option>{agents.map(([id, n]) => <option key={id} value={id}>{n}</option>)}</select>}
      </div>
      {err && <div className="hl-err">{err}</div>}
      <section className="kb-card hl-pad">
        <div className="hl-stats">
          <div><span>Closed trades</span><b>{shown.length}</b></div>
          <div><span>Won</span><b>{shown.length ? `${Math.round(wins / shown.length * 100)}%` : "—"}</b></div>
          <div><span>Net P&amp;L</span><b className={total >= 0 ? "up" : "down"}>{total >= 0 ? "+" : ""}{usd(total, 2)}</b></div>
          <div><span>Best · worst</span><b>{shown.length ? `${usd(Math.max(...shown.map((t) => t.pnl)), 2)} · ${usd(Math.min(...shown.map((t) => t.pnl)), 2)}` : "—"}</b></div>
        </div>
        {pts.length > 1 ? (
          <div className="hl-pl">
            <div className="hl-pl-axis">
              {ticks.map((v, i) => <span key={i} style={{ top: pct(Y(v)) }}>{v >= 0 ? "" : "-"}${Math.abs(v).toFixed(Math.abs(v) < 10 ? 2 : 0)}</span>)}
            </div>
            <div className="hl-pl-plot">
              <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={`Cumulative paper P&L, now ${usd(last?.v ?? 0, 2)}`}>
                <defs>
                  <linearGradient id="hlplfill" x1="0" x2="0" y1="0" y2="1">
                    <stop offset="0" stopColor={col} stopOpacity={good ? 0.28 : 0.04} />
                    <stop offset="1" stopColor={col} stopOpacity={good ? 0.02 : 0.26} />
                  </linearGradient>
                </defs>
                {ticks.map((v, i) => <line key={i} x1={0} x2={W} y1={Y(v)} y2={Y(v)} stroke="rgba(143,163,191,0.12)" vectorEffect="non-scaling-stroke" />)}
                <path d={area} fill="url(#hlplfill)" />
                <line x1={0} x2={W} y1={Y(0)} y2={Y(0)} stroke="rgba(143,163,191,0.55)" strokeDasharray="5 5" vectorEffect="non-scaling-stroke" />
                <path d={line} fill="none" stroke={col} strokeWidth={2.4} strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
              </svg>
              <span className="hl-pl-zero" style={{ top: pct(Y(0)) }}>$0</span>
              {pts.slice(1).map((p, i) => (
                <i key={i} className={`hl-pl-dot ${p.v - pts[i].v >= 0 ? "up" : "down"}`} style={{ left: `${(X(p.t) / W) * 100}%`, top: pct(Y(p.v)) }}
                  title={`${shortDay(p.t)} · trade ${p.v - pts[i].v >= 0 ? "+" : ""}${usd(p.v - pts[i].v, 2)} · total ${usd(p.v, 2)}`} />
              ))}
              {last && <span className="hl-pl-end" style={{ top: pct(Y(last.v)), color: col, borderColor: col }}>{last.v >= 0 ? "+" : ""}{usd(last.v, 2)}</span>}
            </div>
            <div className="hl-pl-x"><span>{shortDay(pts[1].t)}</span><span>{agent ? agents.find(([id]) => id === agent)?.[1] ?? "" : "All agents"} · cumulative paper P&amp;L</span><span>{shortDay(t1)}</span></div>
          </div>
        ) : <p className="hl-note">{fills ? "No closed trades yet. Start an agent on paper and its results appear here." : "Loading…"}</p>}
      </section>
      {shown.length > 0 && (
        <section className="kb-card hl-pad">
          <div className="hl-scroll tall"><table className="hl-table">
            <thead><tr><th>Closed</th><th>Agent</th><th>Trade</th><th className="r">Entry</th><th className="r">Exit</th><th className="r">P&amp;L</th><th>Why it closed</th></tr></thead>
            <tbody>{shown.map((t) => (
              <tr key={t.grp}><td>{day(t.closed)}</td><td>{t.agent}</td><td>{t.legs}</td><td className="r mono">{t.entry}</td><td className="r mono">{t.exit}</td>
                <td className={`r mono ${t.pnl >= 0 ? "up" : "down"}`}>{t.pnl >= 0 ? "+" : ""}{usd(t.pnl, 2)}</td><td>{t.reason}</td></tr>))}</tbody>
          </table></div>
        </section>
      )}
    </div>
  );
}
