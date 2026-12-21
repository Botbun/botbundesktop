// The Positions tab of the Trade panel: every open Hyperliquid position, by
// network (mainnet, testnet, paper), compact, with Close. The full view is
// the Positions page.
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { cachedAgents, loadAgents } from "./cache";
import { fmtPx, lastStatus, liveStatus, usd } from "./model";
import type { LiveTrade } from "./HlLive";
import "./hl.css";

type Net = "mainnet" | "testnet";
type LivePos = { coin: string; side: "long" | "short"; size: number; entry_px: number; mark_px: number; value: number; pnl: number; roe_pct: number; leverage: number };
type St = { network: string; account: string | null; positions: LivePos[]; error: string | null; account_value: number; spot_usdc: number; unified: boolean; trade_free: number };
type PaperPos = { grp: string; coin: string; side: "long" | "short"; leverage: number; entry_px: number; mark: number; pnl: number; pnl_pct: number; qty: number };
type AgentLite = { id: number; name: string; open: PaperPos[] };
type Row = { key: string; net: Net | "paper"; coin: string; side: "long" | "short"; lev: number; who: string; entry: number; mark: number; value: number; pnl: number; pct: number; close: () => Promise<unknown> };

const money = (x: number) => `${x >= 0 ? "+" : "-"}$${Math.abs(x).toFixed(2)}`;

export default function HlRailPositions({ onPositions, onCount }: { onPositions: () => void; onCount?: (n: number) => void }) {
  const [live, setLive] = useState<Record<Net, St | null>>(() => ({ mainnet: lastStatus<St>("mainnet"), testnet: lastStatus<St>("testnet") }));
  const [trades, setTrades] = useState<LiveTrade[]>([]);
  const [agents, setAgents] = useState<AgentLite[] | null>(() => cachedAgents<AgentLite>());
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");

  const load = () => {
    (["mainnet", "testnet"] as const).forEach((n) => liveStatus<St>(n).then((x) => { if (!x.error) setLive((l) => ({ ...l, [n]: x })); }).catch(() => {}));
    invoke<LiveTrade[]>("hl_live_trades").then(setTrades).catch(() => {});
    loadAgents<AgentLite>().then(setAgents).catch(() => {});
  };
  useEffect(() => {
    load();
    const t = window.setInterval(load, 15_000);
    const un = listen("hl-sweep", () => load());
    return () => { window.clearInterval(t); un.then((f) => f()); };
  }, []);

  const rows: Row[] = [];
  for (const n of ["mainnet", "testnet"] as const) {
    for (const p of live[n]?.positions ?? []) {
      const t = trades.find((x) => x.network === n && x.coin === p.coin);
      rows.push({
        key: `${n}:${p.coin}`, net: n, coin: p.coin, side: p.side, lev: Math.round(p.leverage), who: t ? t.agent : "manual",
        entry: p.entry_px, mark: p.mark_px, value: p.value, pnl: p.pnl, pct: p.roe_pct,
        close: () => (t ? invoke("hl_live_trade_close", { grp: t.grp }) : invoke("hl_live_close", { coin: p.coin, net: n })),
      });
    }
  }
  const seen = new Set<string>();
  for (const a of agents ?? []) {
    for (const p of a.open) {
      rows.push({
        key: `paper:${p.grp}:${p.coin}`, net: "paper", coin: p.coin, side: p.side, lev: p.leverage, who: a.name,
        entry: p.entry_px, mark: p.mark, value: p.qty * p.mark, pnl: p.pnl, pct: p.pnl_pct,
        close: seen.has(p.grp) ? async () => {} : () => invoke("hl_close_group", { grp: p.grp }),
      });
      seen.add(p.grp);
    }
  }
  useEffect(() => { onCount?.(rows.length); }, [rows.length]); // eslint-disable-line react-hooks/exhaustive-deps

  const act = async (r: Row) => { setBusy(r.key); setErr(""); try { await r.close(); } catch (e) { setErr(String(e)); } finally { setBusy(""); load(); } };
  const groups: [Net | "paper", string][] = [["mainnet", "Mainnet · real money"], ["testnet", "Testnet"], ["paper", "Paper"]];
  const value = (n: Net) => { const s = live[n]; return s ? (s.unified ? s.account_value + s.spot_usdc : s.account_value) : null; };

  return (
    <div className="hl-railpos">
      <div className="hl-railpos-top">
        <div><span>Mainnet</span><b className="mc-mono">{value("mainnet") === null ? "—" : usd(value("mainnet")!, 2)}</b></div>
        <div><span>Testnet</span><b className="mc-mono">{value("testnet") === null ? "—" : usd(value("testnet")!, 2)}</b></div>
        <div><span>Open</span><b className="mc-mono">{rows.length}</b></div>
      </div>
      {err && <div className="mc-err" role="alert">{err}</div>}
      {rows.length === 0 && <p className="hl-faint" style={{ textAlign: "center", fontSize: 13 }}>No open positions. Trades from agents and from the Trade tab show here.</p>}
      {groups.map(([n, label]) => {
        const mine = rows.filter((r) => r.net === n);
        if (!mine.length) return null;
        return (
          <section key={n} className="hl-railpos-grp">
            <div className="hl-railpos-h"><span className={`hl-livetag sm ${n}`}>{label}</span><span className="hl-faint">{mine.length}</span></div>
            {mine.map((r) => (
              <div key={r.key} className="hl-railpos-row">
                <span className={`hl-side ${r.side}`}>{r.side === "long" ? "▲" : "▼"}</span>
                <div className="hl-railpos-id"><b>{r.coin} <span className="hl-faint">{r.lev}x</span></b><small>{r.who}</small></div>
                <div className="hl-railpos-px mc-mono"><span>{usd(r.value, 0)}</span><small>{fmtPx(r.entry)} → {fmtPx(r.mark)}</small></div>
                <div className={`hl-railpos-pnl mc-mono ${r.pnl >= 0 ? "up" : "down"}`}>{money(r.pnl)}<small>{r.pct >= 0 ? "+" : ""}{r.pct.toFixed(2)}%</small></div>
                <button className="mc-btn sm" disabled={busy === r.key} onClick={() => act(r)}>{busy === r.key ? "…" : "Close"}</button>
              </div>
            ))}
          </section>
        );
      })}
      <button className="mc-link" style={{ alignSelf: "center" }} onClick={onPositions}>Open the Positions page ›</button>
    </div>
  );
}
