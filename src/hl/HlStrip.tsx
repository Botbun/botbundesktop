import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { loadAgents } from "./cache";

type AgentView = { open: { pnl: number }[]; unrealised: number };

/// The "Positions" and "Open P&L" chips in the top bar, for Hyperliquid paper
/// positions.
export default function HlStrip() {
  const [n, setN] = useState(0);
  const [pnl, setPnl] = useState(0);
  useEffect(() => {
    const load = () => loadAgents<AgentView>().then((a) => {
      setN(a.reduce((s, x) => s + x.open.length, 0));
      setPnl(a.reduce((s, x) => s + x.unrealised, 0));
    }).catch(() => {});
    load();
    const t = window.setInterval(load, 10_000);
    const un = listen("hl-sweep", load);
    return () => { window.clearInterval(t); un.then((f) => f()); };
  }, []);
  return (
    <>
      <span>Positions <b>{n}</b></span>
      <span>Open P&amp;L <b className={pnl > 0 ? "up" : pnl < 0 ? "down" : ""}>{pnl >= 0 ? "+" : "-"}${Math.abs(pnl).toFixed(2)}</b></span>
    </>
  );
}
