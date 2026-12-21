import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { fmtPx, usd } from "./model";
import "./hl.css";

/// An open live trade (testnet in this build), as `hl_live_trades` returns it.
export type LiveTrade = {
  id: number; agent_id: number; agent: string; grp: string; coin: string; side: "long" | "short"; size: number; entry_px: number; margin: number; leverage: number;
  stop_px: number; target_px: number | null; opened_ts: number; ai_moves: number; ai_note: string; stop0_px: number | null; mark: number; pnl: number; network: string;
};
type LiveLimits = { per_trade_usd: number; daily_loss_usd: number; weekly_loss_usd: number };

const held = (ts: number) => { const m = Math.max(1, Math.round((Date.now() - ts) / 60000)); return m < 90 ? `${m} min` : m < 2880 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`; };
const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;

/// Live trades on the Positions page: real orders on Hyperliquid, apart from paper.
export function LiveTrades({ net, onCount }: { net?: "testnet" | "mainnet"; onCount?: (n: number) => void } = {}) {
  const [allRows, setRows] = useState<LiveTrade[] | null>(null);
  const rows = allRows && net ? allRows.filter((r) => r.network === net) : allRows;
  useEffect(() => { if (rows) onCount?.(rows.length); }, [rows?.length]); // eslint-disable-line react-hooks/exhaustive-deps
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");
  const load = () => invoke<LiveTrade[]>("hl_live_trades").then(setRows).catch((e) => setErr(String(e)));
  useEffect(() => {
    load();
    const t = window.setInterval(load, 10_000);
    const un = listen("hl-sweep", () => load());
    return () => { window.clearInterval(t); un.then((f) => f()); };
  }, []);
  if (!rows || rows.length === 0) return err ? <div className="mc-err" role="alert">{err}</div> : null;
  const close = async (grp: string) => {
    setBusy(grp); setErr("");
    try { await invoke("hl_live_trade_close", { grp }); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); }
  };
  return (
    <section className="mc-panel hl-livebox">
      <div className="hl-livebox-h"><span className={`hl-livetag ${rows.some((r) => r.network === "mainnet") ? "mainnet" : "testnet"}`}>LIVE</span><b>{net ? "Agent trades" : "Real orders on Hyperliquid"} · {rows.length}</b><span className="mc-muted">Stops and targets sit on the exchange and work even when this PC is off.</span></div>
      {err && <div className="mc-err" role="alert">{err}</div>}
      {rows.map((r) => (
        <div key={r.grp} className="hl-trow hl-liverow">
          <div className="hl-tr-id">
            <span className={`hl-side ${r.side}`}>{r.side === "long" ? "▲" : "▼"}</span><b>{r.coin}</b><span className="hl-faint">{r.leverage}x</span>
            <small>{r.agent} · <span className={`hl-livetag sm ${r.network}`}>{r.network === "mainnet" ? "REAL" : "TEST"}</span></small>
            {!!r.ai_moves && <small className="hl-aimoved" title={r.ai_note}>◈ stop moved by AI {r.ai_moves}×</small>}
          </div>
          <div className="hl-range sm" title={`Stop ${fmtPx(r.stop_px)} on Hyperliquid${r.stop0_px ? ` (first ${fmtPx(r.stop0_px)})` : ""}`}>
            <span className="down mc-mono">{fmtPx(r.stop_px)}</span>
            <span className="mc-mono hl-faint" style={{ textAlign: "center" }}>{fmtPx(r.entry_px)} → {fmtPx(r.mark)}</span>
            <span className="up mc-mono">{r.target_px ? fmtPx(r.target_px) : "—"}</span>
          </div>
          <div className="hl-tr-facts mc-mono"><span>{usd(r.margin, 0)} margin · {r.size} {r.coin}</span><small>{held(r.opened_ts)}</small></div>
          <div className={`hl-tr-pnl mc-mono ${r.pnl >= 0 ? "up" : "down"}`}>{money(r.pnl)}<small>on Hyperliquid</small></div>
          <div className="hl-tr-act"><button className="mc-btn sm" disabled={busy === r.grp} onClick={() => close(r.grp)}>{busy === r.grp ? "…" : "Close"}</button></div>
        </div>
      ))}
    </section>
  );
}

/// Limits for real money, on the Account page.
export function LiveLimitsCard({ net = "testnet" }: { net?: "testnet" | "mainnet" }) {
  const [l, setL] = useState<LiveLimits | null>(null);
  const [edit, setEdit] = useState<LiveLimits | null>(null);
  const [use, setUse] = useState<[number, number]>([0, 0]);
  const [err, setErr] = useState("");
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    invoke<LiveLimits>("hl_live_limits", { net }).then(setL).catch((e) => setErr(String(e)));
    invoke<[number, number]>("hl_live_usage", { net }).then(setUse).catch(() => {});
  }, [net]);
  if (!l) return null;
  const v = edit ?? l;
  const lossD = Math.max(0, -use[0]), lossW = Math.max(0, -use[1]);
  const tiles: { k: keyof LiveLimits; label: string; hint: string; used?: number; step: number }[] = [
    { k: "per_trade_usd", label: "Per trade", hint: "Most margin one trade may use", step: 5 },
    { k: "daily_loss_usd", label: "Loss per day", hint: "Then no new trades until tomorrow (UTC)", used: lossD, step: 5 },
    { k: "weekly_loss_usd", label: "Loss per week", hint: "Then none until Monday (UTC)", used: lossW, step: 10 },
  ];
  const presets: [string, LiveLimits][] = net === "mainnet"
    ? [["Starter", { per_trade_usd: 10, daily_loss_usd: 5, weekly_loss_usd: 20 }], ["Normal", { per_trade_usd: 20, daily_loss_usd: 10, weekly_loss_usd: 30 }], ["Bigger", { per_trade_usd: 50, daily_loss_usd: 25, weekly_loss_usd: 100 }]]
    : [["Small", { per_trade_usd: 20, daily_loss_usd: 10, weekly_loss_usd: 30 }], ["Normal", { per_trade_usd: 50, daily_loss_usd: 25, weekly_loss_usd: 75 }], ["Big", { per_trade_usd: 500, daily_loss_usd: 100, weekly_loss_usd: 300 }]];
  const set = (k: keyof LiveLimits, x: number) => setEdit({ ...v, [k]: Math.max(1, Math.round(x)) });
  const save = () => invoke<LiveLimits>("hl_set_live_limits", { limits: v, net }).then((x) => { setL(x); setEdit(null); setErr(""); setSaved(true); window.setTimeout(() => setSaved(false), 2500); }).catch((e) => setErr(String(e)));
  return (
    <section className={`hl-lim3 ${net}`}>
      <div className="hl-lim3-h">
        <b>Limits</b><span className="hl-info" tabIndex={0} title={`Limits only stop new trades on ${net}; stops on Hyperliquid always work.`}>ⓘ</span>
        <div className="mc-grow" />
        {saved && <span className="up" style={{ fontSize: 12 }}>Saved ✓</span>}
        {!edit ? <button className="mc-btn sm" onClick={() => setEdit({ ...l })}>Edit</button> : <>
          {presets.map(([name, p]) => <button key={name} className={`htb-chip ${v.per_trade_usd === p.per_trade_usd && v.daily_loss_usd === p.daily_loss_usd && v.weekly_loss_usd === p.weekly_loss_usd ? "on" : ""}`} onClick={() => setEdit({ ...p })}>{name} · ${p.per_trade_usd}</button>)}
        </>}
      </div>
      {err && <div className="mc-err" role="alert">{err}</div>}
      <div className="hl-lim3-grid">
        {tiles.map((t) => (
          <div key={t.k} className="hl-lim3-tile">
            <span className="hl-lim3-label">{t.label}</span>
            {edit ? (
              <div className="hl-lim3-step">
                <button aria-label={`Lower ${t.label}`} onClick={() => set(t.k, v[t.k] - t.step)}>−</button>
                <label className="hl-lim3-in"><span>$</span><input type="text" inputMode="numeric" value={String(v[t.k])} onFocus={(e) => e.target.select()} onChange={(e) => { const d = e.target.value.replace(/[^0-9]/g, ""); if (d) set(t.k, Number(d)); }} aria-label={t.label} /></label>
                <button aria-label={`Raise ${t.label}`} onClick={() => set(t.k, v[t.k] + t.step)}>+</button>
              </div>
            ) : <b className="hl-lim3-val mc-mono">${v[t.k].toFixed(0)}</b>}
            {t.used !== undefined ? (
              <>
                <span className="hl-lim3-bar"><i style={{ width: `${Math.min(100, v[t.k] ? t.used / v[t.k] * 100 : 0)}%` }} /></span>
                <span className="hl-faint">{`$${t.used.toFixed(2)} lost ${t.k === "daily_loss_usd" ? "today" : "this week"}`}</span>
              </>
            ) : <span className="hl-faint">{t.hint}</span>}
          </div>
        ))}
      </div>
      {edit && (
        <div className="hl-row">
          <button className="mc-btn sm go" onClick={save}>Save {net} limits</button>
          <button className="mc-btn sm" onClick={() => setEdit(null)}>Cancel</button>
          {net === "mainnet" && <span className="hl-faint" style={{ fontSize: 12 }}>Real money: start small, raise it once agents behave as you expect.</span>}
        </div>
      )}
    </section>
  );
}

type AcctPos = { coin: string; side: "long" | "short"; size: number; entry_px: number; mark_px: number; value: number; pnl: number; roe_pct: number; liq_px: number | null; leverage: number; margin: number };
type AcctOrd = { coin: string; side: string; px: number; sz: number; oid: number; kind: string; trigger_px: number | null; reduce_only: boolean };
type AcctSt = { network: string; account: string | null; positions: AcctPos[]; orders: AcctOrd[]; error: string | null; account_value: number; margin_used: number; trade_free: number; unified: boolean; spot_usdc: number; approval: { name: string } | null };
type SpotBal = { coin: string; total: number; hold: number };
type NetW = "mainnet" | "testnet";

/// Everything else open on the Hyperliquid account (both networks): trades
/// placed by hand in BotBun or on Hyperliquid itself, open orders, and
/// spot holdings. Agent trades are listed above by LiveTrades.
export function AccountTrades({ net: only, onCount }: { net?: NetW; onCount?: (n: number) => void } = {}) {
  const [data, setData] = useState<{ net: NetW; st: AcctSt; spot: SpotBal[]; names: Map<string, string> }[]>([]);
  const [agentKeys, setAgentKeys] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");
  const load = async () => {
    const out: { net: NetW; st: AcctSt; spot: SpotBal[]; names: Map<string, string> }[] = [];
    for (const net of only ? [only] : (["mainnet", "testnet"] as const)) {
      try {
        const st = await invoke<AcctSt>("hl_live_status", { net });
        if (!st.account) continue;
        const spot = await invoke<SpotBal[]>("hl_spot_balances", { net }).catch(() => [] as SpotBal[]);
        let names = new Map<string, string>();
        if (st.orders.some((o) => o.coin.startsWith("@"))) {
          const m = await invoke<{ spot: { coin: string; name: string }[] }>("hl_trade_markets", { net }).catch(() => ({ spot: [] }));
          names = new Map(m.spot.map((s) => [s.coin, s.name]));
        }
        out.push({ net, st, spot, names });
      } catch (e) { setErr(String(e)); }
    }
    setData(out);
    invoke<LiveTrade[]>("hl_live_trades").then((r) => setAgentKeys(new Set(r.map((x) => `${x.network}:${x.coin}`)))).catch(() => {});
  };
  useEffect(() => {
    load();
    const t = window.setInterval(load, 15_000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const act = async (k: string, f: () => Promise<unknown>) => { setBusy(k); setErr(""); try { await f(); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); } };

  const blocks = data
    .map((d) => ({
      ...d,
      pos: d.st.positions.filter((p) => !agentKeys.has(`${d.net}:${p.coin}`)),
      ords: d.st.orders.filter((o) => !agentKeys.has(`${d.net}:${o.coin}`)),
      held: d.spot.filter((b) => b.coin !== "USDC" && b.total > 0),
    }))
    .filter((d) => only || d.pos.length || d.ords.length || d.held.length);
  const count = blocks.reduce((n, d) => n + d.pos.length + d.ords.filter((o) => !(o.reduce_only && o.trigger_px && d.pos.some((p) => p.coin === o.coin))).length, 0);
  useEffect(() => { onCount?.(count); }, [count]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!blocks.length) return err ? <div className="mc-err" role="alert">{err}</div> : null;
  return (
    <section className="mc-panel hl-livebox hl-acctbox">
      <div className="hl-livebox-h"><span className="hl-livetag">ACCOUNT</span><b>Your own trades on Hyperliquid</b><span className="mc-muted">Placed by hand, here or on Hyperliquid. Stops and targets shown are the ones on the exchange.</span></div>
      {err && <div className="mc-err" role="alert">{err}</div>}
      {blocks.map((d) => (
        <div key={d.net} className="hl-acctnet">
          {!only && <div className="hl-acctnet-h"><span className={`hl-livetag sm ${d.net}`}>{d.net === "mainnet" ? "MAINNET · REAL" : "TESTNET"}</span></div>}
          {d.pos.length === 0 && d.ords.length === 0 && <div className="hl-acctord"><span className="hl-faint">No hand-placed positions or orders on {d.net}. Use the Trade button to place one.</span></div>}
          {d.pos.map((p) => {
            const trig = d.st.orders.filter((o) => o.coin === p.coin && o.reduce_only && o.trigger_px);
            const stop = trig.find((o) => o.kind.toLowerCase().includes("stop"))?.trigger_px ?? null;
            const target = trig.find((o) => o.kind.toLowerCase().includes("take"))?.trigger_px ?? null;
            const k = `${d.net}:${p.coin}`;
            return (
              <div key={k} className="hl-trow hl-liverow">
                <div className="hl-tr-id"><span className={`hl-side ${p.side}`}>{p.side === "long" ? "▲" : "▼"}</span><b>{p.coin}</b><span className="hl-faint">{Math.round(p.leverage)}x</span><small>manual</small></div>
                <div className="hl-range sm">
                  <span className="down mc-mono">{stop ? fmtPx(stop) : "no stop"}</span>
                  <span className="mc-mono hl-faint" style={{ textAlign: "center" }}>{fmtPx(p.entry_px)} → {fmtPx(p.mark_px)}</span>
                  <span className="up mc-mono">{target ? fmtPx(target) : "—"}</span>
                </div>
                <div className="hl-tr-facts mc-mono"><span>{usd(p.value, 2)} · {p.size} {p.coin}</span><small>margin {usd(p.margin, 2)}{p.liq_px ? ` · liq ${fmtPx(p.liq_px)}` : ""}</small></div>
                <div className={`hl-tr-pnl mc-mono ${p.pnl >= 0 ? "up" : "down"}`}>{money(p.pnl)}<small>{p.roe_pct.toFixed(2)}% ROE</small></div>
                <div className="hl-tr-act"><button className="mc-btn sm" disabled={busy === k} onClick={() => act(k, () => invoke("hl_live_close", { coin: p.coin, net: d.net }))}>{busy === k ? "…" : "Close"}</button></div>
              </div>
            );
          })}
          {d.ords.filter((o) => !(o.reduce_only && o.trigger_px && d.pos.some((p) => p.coin === o.coin))).map((o) => {
            const k = `${d.net}:o${o.oid}`;
            return (
              <div key={k} className="hl-acctord">
                <span><b>{d.names.get(o.coin) ?? o.coin}</b> {o.kind} {o.side} {o.sz}{o.reduce_only ? " · reduce only" : ""} @ <span className="mc-mono">{fmtPx(o.trigger_px ?? o.px)}</span></span>
                <button className="mc-btn sm" disabled={busy === k} onClick={() => act(k, () => invoke("hl_trade_cancel", { coin: o.coin, oid: o.oid, net: d.net }))}>{busy === k ? "…" : "Cancel"}</button>
              </div>
            );
          })}
          {d.held.length > 0 && <div className="hl-acctord"><span className="hl-faint">Spot held: {d.held.map((b) => `${+b.total.toFixed(6)} ${b.coin}`).join(" · ")}</span></div>}
        </div>
      ))}
    </section>
  );
}
