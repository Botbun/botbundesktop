// The Testnet and Mainnet tabs of the Positions page, laid out exactly like
// the Paper tab: summary cards, the trade table (stop → price → target), the
// allocation ring and the agents on that network. Rows are the positions on
// the Hyperliquid account; an agent's own trades are named after the agent,
// the rest are "manual". Stops and targets are the ones on the exchange.
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { fmtPx, lastStatus, liveStatus, netOf, usd, type Policy } from "./model";
import type { LiveTrade } from "./HlLive";
import "./hl.css";

type Net = "testnet" | "mainnet";
type Pos = { coin: string; side: "long" | "short"; size: number; entry_px: number; mark_px: number; value: number; pnl: number; roe_pct: number; liq_px: number | null; leverage: number; margin: number };
type Ord = { coin: string; side: string; px: number; sz: number; oid: number; kind: string; trigger_px: number | null; reduce_only: boolean };
type St = { network: string; account: string | null; approval: { name: string } | null; account_value: number; margin_used: number; trade_free: number; unified: boolean; spot_usdc: number; positions: Pos[]; orders: Ord[]; error: string | null };
type Bal = { coin: string; total: number; hold: number };
type AgentLite = { id: number; name: string; running: boolean; live?: number; policy: Policy };

const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;
const held = (ts: number) => { const m = Math.max(1, Math.round((Date.now() - ts) / 60000)); return m < 90 ? `${m} min` : m < 2880 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`; };
const COLORS = ["#3CF0FF", "#B86BFF", "#4DFFB4", "#FFC24B", "#FF6B8A", "#6B8AFF", "#C7D4E8"];

export default function HlLiveBook({ net, agents, onAgents, onCount }: { net: Net; agents: AgentLite[]; onAgents: () => void; onCount?: (n: number) => void }) {
  const [st, setSt] = useState<St | null>(() => lastStatus<St>(net));
  const [trades, setTrades] = useState<LiveTrade[]>([]);
  const [bals, setBals] = useState<Bal[]>([]);
  const [names, setNames] = useState<Map<string, string>>(new Map());
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");

  const load = () => {
    liveStatus<St>(net).then((x) => { if (x.network === net && !x.error) setSt(x); else if (x.error) setErr(`Could not read Hyperliquid ${net}: ${x.error}`); }).catch((e) => setErr(String(e)));
    invoke<LiveTrade[]>("hl_live_trades").then((r) => setTrades(r.filter((t) => t.network === net))).catch(() => {});
    invoke<Bal[]>("hl_spot_balances", { net }).then(setBals).catch(() => setBals([]));
  };
  useEffect(() => {
    load();
    const t = window.setInterval(load, 15_000);
    const un = listen("hl-sweep", () => load());
    return () => { window.clearInterval(t); un.then((f) => f()); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [net]);
  useEffect(() => {
    if (st?.orders.some((o) => o.coin.startsWith("@")) && names.size === 0) {
      invoke<{ spot: { coin: string; name: string }[] }>("hl_trade_markets", { net }).then((m) => setNames(new Map(m.spot.map((s) => [s.coin, s.name])))).catch(() => {});
    }
  }, [st, net, names.size]);

  const positions = st?.positions ?? [];
  const exchangeTrig = (coin: string, word: string) => st?.orders.find((o) => o.coin === coin && o.reduce_only && o.trigger_px && o.kind.toLowerCase().includes(word))?.trigger_px ?? null;
  const rows = positions.map((p) => {
    const t = trades.find((x) => x.coin === p.coin);
    const stop = exchangeTrig(p.coin, "stop") ?? t?.stop_px ?? null;
    const target = exchangeTrig(p.coin, "take") ?? t?.target_px ?? null;
    return { p, t, stop, target };
  });
  const orders = (st?.orders ?? []).filter((o) => !(o.reduce_only && o.trigger_px && positions.some((p) => p.coin === o.coin)));
  const spotHeld = bals.filter((b) => b.coin !== "USDC" && b.total > 0);
  useEffect(() => { onCount?.(rows.length + orders.length); }, [rows.length, orders.length]); // eslint-disable-line react-hooks/exhaustive-deps

  const openPnl = positions.reduce((s, p) => s + p.pnl, 0);
  const exposure = positions.reduce((s, p) => s + p.value, 0);
  const value = st ? (st.unified ? st.account_value + st.spot_usdc : st.account_value) : 0;
  const byCoin = new Map<string, number>();
  positions.forEach((p) => byCoin.set(p.coin, (byCoin.get(p.coin) ?? 0) + p.value));
  const alloc = [...byCoin.entries()].sort((a, b) => b[1] - a[1]);
  let acc = 0;
  const onNet = agents.filter((a) => netOf(a.live) === net);
  const manual = rows.filter((r) => !r.t).length;

  const act = async (k: string, f: () => Promise<unknown>) => { setBusy(k); setErr(""); try { await f(); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); } };
  const word = net === "mainnet" ? "Mainnet · real money" : "Testnet · test USDC";

  return (
    <>
      <header className="hl-pos-top">
        <div className="mc-hud" style={{ color: net === "mainnet" ? "#FF8FA6" : "#FFC24B" }}>Hyperliquid {word}{st?.account ? ` · ${st.account.slice(0, 6)}…${st.account.slice(-4)}` : ""}{st && !st.approval ? " · trading key not approved here" : ""}</div>
        <button className="mc-btn sm" onClick={onAgents}>Open Agents</button>
      </header>
      {err && <div className="mc-err" role="alert">{err}<button onClick={() => setErr("")} aria-label="Dismiss">✕</button></div>}

      {!st ? (
        <div className="hl-sumcards hl-wait">
          {["Account value", "Open P&L", "Free to trade", "Margin in use"].map((l) => <div key={l} className="mc-panel"><span className="mc-hud">{l}</span><b className="mc-mono">—</b><em>reading Hyperliquid…</em></div>)}
        </div>
      ) : (
        <div className="hl-sumcards">
          <div className="mc-panel"><span className="mc-hud">Account value</span><b className="mc-mono">{usd(value, 2)}</b><em>{st.unified ? "unified: Spot + Perps" : "Perps"}{net === "testnet" ? " · test USDC" : ""}</em></div>
          <div className="mc-panel"><span className="mc-hud">Open P&amp;L</span><b className={`mc-mono ${openPnl >= 0 ? "up" : "down"}`}>{money(openPnl)}</b><em>{positions.length} open position{positions.length === 1 ? "" : "s"}</em></div>
          <div className="mc-panel"><span className="mc-hud">Free to trade</span><b className="mc-mono">{usd(st.trade_free, 2)}</b><em>for new positions</em></div>
          <div className="mc-panel"><span className="mc-hud">Margin in use</span><b className="mc-mono">{usd(st.margin_used, 2)}</b><em>value {usd(exposure, 2)}{orders.length ? ` · ${orders.length} open order${orders.length === 1 ? "" : "s"}` : ""}</em></div>
        </div>
      )}

      <div className="hl-pfgrid">
        <section className="hl-pos-list">
          {!st ? <div className="mc-panel mc-muted hl-wait">Reading your {net} trades…</div> : rows.length === 0 ? (
            <div className="mc-panel hl-pos-empty">No open trades on {net}. Agents switched to {net === "mainnet" ? "Mainnet" : "Testnet"} and trades you place from the Trade button show here. <button className="mc-btn sm go" onClick={onAgents}>Open Agents</button></div>
          ) : (
            <div className="mc-panel hl-trows">
              <div className="hl-trow hl-trow-head mc-hud"><span>Trade</span><span>Stop → price → target</span><span>Size · entry · held</span><span className="r">P&amp;L</span><span /></div>
              {rows.map(({ p, t, stop, target }) => {
                const lo = stop ?? (p.liq_px ?? p.entry_px * (p.side === "long" ? 0.9 : 1.1));
                const right = target ?? p.entry_px + (p.entry_px - lo);
                const frac = (v: number) => Math.max(0, Math.min(1, (v - lo) / ((right - lo) || 1)));
                const fe = frac(p.entry_px), fm = frac(p.mark_px);
                const k = `${net}:${p.coin}`;
                return (
                  <div key={k} className={`hl-tgrp ${p.pnl >= 0 ? "win" : "loss"}`}>
                    <div className="hl-trow">
                      <div className="hl-tr-id">
                        <span className={`hl-side ${p.side}`}>{p.side === "long" ? "▲" : "▼"}</span>
                        <b>{p.coin}</b><span className="hl-faint">{Math.round(p.leverage)}x</span>
                        <small title={t ? `Agent: ${t.agent}` : "Placed by hand"}>{t ? t.agent : "manual"}</small>
                        {!!t?.ai_moves && <small className="hl-aimoved" title={t.ai_note}>◈ stop moved by AI {t.ai_moves}×</small>}
                        {!stop && <small className="down">no stop on the exchange</small>}
                      </div>
                      <div className="hl-range sm" title={`Stop ${stop ? fmtPx(stop) : "none"} · entry ${fmtPx(p.entry_px)} · now ${fmtPx(p.mark_px)}${target ? ` · target ${fmtPx(target)}` : " · no target"}${p.liq_px ? ` · liq. ${fmtPx(p.liq_px)}` : ""}`}>
                        <span className="down mc-mono">{stop ? fmtPx(stop) : "—"}</span>
                        <div className="hl-range-bar">
                          <i className="hl-range-fill" style={{ left: `${Math.min(fe, fm) * 100}%`, width: `${Math.abs(fm - fe) * 100}%`, background: p.pnl >= 0 ? "#4DFFB4" : "#FF6B8A" }} />
                          <i className="hl-range-entry" style={{ left: `${fe * 100}%` }} />
                          <i className="hl-range-mark" style={{ left: `${fm * 100}%` }} />
                        </div>
                        <span className="up mc-mono">{target ? fmtPx(target) : "—"}</span>
                      </div>
                      <div className="hl-tr-facts mc-mono" title={`Margin ${usd(p.margin, 2)}${p.liq_px ? ` · liquidation ${fmtPx(p.liq_px)}` : ""}`}>
                        <span>{usd(p.value, 0)} · {fmtPx(p.entry_px)}</span>
                        <small>{t ? held(t.opened_ts) : "—"} · now {fmtPx(p.mark_px)}</small>
                      </div>
                      <div className={`hl-tr-pnl mc-mono ${p.pnl >= 0 ? "up" : "down"}`}>{money(p.pnl)}<small>{p.roe_pct >= 0 ? "+" : ""}{p.roe_pct.toFixed(2)}%</small></div>
                      <div className="hl-tr-act">
                        <button className="mc-btn sm" disabled={busy === k} onClick={() => act(k, () => (t ? invoke("hl_live_trade_close", { grp: t.grp }) : invoke("hl_live_close", { coin: p.coin, net })))}>{busy === k ? "…" : "Close"}</button>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
          {orders.length > 0 && (
            <div className="mc-panel hl-trows">
              <div className="hl-trow hl-trow-head mc-hud hl-ordhead"><span>Open order</span><span>Type</span><span>Size</span><span className="r">Price</span><span /></div>
              {orders.map((o) => {
                const k = `${net}:o${o.oid}`;
                return (
                  <div key={k} className="hl-trow hl-ordrow">
                    <div className="hl-tr-id"><span className={`hl-side ${o.side === "buy" ? "long" : "short"}`}>{o.side === "buy" ? "▲" : "▼"}</span><b>{names.get(o.coin) ?? o.coin}</b><small>{o.reduce_only ? "reduce only" : o.side}</small></div>
                    <span className="mc-mono hl-faint">{o.kind}</span>
                    <span className="mc-mono">{o.sz}</span>
                    <span className="mc-mono r">{fmtPx(o.trigger_px ?? o.px)}</span>
                    <div className="hl-tr-act"><button className="mc-btn sm" disabled={busy === k} onClick={() => act(k, () => invoke("hl_trade_cancel", { coin: o.coin, oid: o.oid, net }))}>{busy === k ? "…" : "Cancel"}</button></div>
                  </div>
                );
              })}
            </div>
          )}
          <p className="mc-muted hl-pos-note">Real positions on Hyperliquid {net}. Stops and targets sit on the exchange and work even when this PC is off. P&amp;L and ROE are Hyperliquid's own.{spotHeld.length ? ` Spot held: ${spotHeld.map((b) => `${+b.total.toFixed(6)} ${b.coin}`).join(" · ")}.` : ""}</p>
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
            <div className="mc-hud">On {net}</div>
            <div className="hl-accts">
              {onNet.map((a) => {
                const mine = rows.filter((r) => r.t?.agent_id === a.id);
                const pnl = mine.reduce((s, r) => s + r.p.pnl, 0);
                return (
                  <div key={a.id} className="hl-acct">
                    <div className="hl-row" style={{ justifyContent: "space-between" }}><b>{a.name}</b><span className={`st4-state ${a.running ? "on" : ""}`}>{a.running ? "Running" : "Off"}</span></div>
                    <div className="hl-accrow mc-mono"><span>{usd(a.policy.size_usd)} × {a.policy.leverage}x</span><span className={pnl >= 0 ? "up" : "down"}>{mine.length ? money(pnl) : ""}</span></div>
                    <div className="mc-muted" style={{ fontSize: 11.5 }}>{mine.length} open</div>
                  </div>
                );
              })}
              <div className="hl-acct">
                <div className="hl-row" style={{ justifyContent: "space-between" }}><b>Manual</b><span className="st4-state">by you</span></div>
                <div className="mc-muted" style={{ fontSize: 11.5 }}>{manual} open · from the Trade button or Hyperliquid</div>
              </div>
              {onNet.length === 0 && <div className="mc-muted" style={{ fontSize: 12.5 }}>No agent trades on {net}. Switch one on the Agents page.</div>}
            </div>
          </section>
        </aside>
      </div>
    </>
  );
}
