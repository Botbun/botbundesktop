import { useEffect, useMemo, useState } from "react";
import { invoke } from "../invoke";
import HlTradeView from "./HlTradeView";
import { fmtPx, fmtUsd, pct, type Market } from "./model";
import "./hl.css";

type Sort = "volume_24h" | "change_24h_pct" | "open_interest_usd" | "funding_hourly";

/// A coin picked in the top-bar search before this page was on screen.
const pending = () => { const w = window as unknown as { __hlOpenCoin?: string | null }; const c = w.__hlOpenCoin ?? null; w.__hlOpenCoin = null; return c; };

/// Every live Hyperliquid perp; picking one opens its full trading view.
export default function HlMarkets({ onWallet }: { onWallet: () => void }) {
  const [rows, setRows] = useState<Market[] | null>(null);
  const [err, setErr] = useState("");
  const [q, setQ] = useState("");
  const [onlyTradable, setOnlyTradable] = useState(false);
  const [sort, setSort] = useState<Sort>("volume_24h");
  const [pick, setPick] = useState<string | null>(pending);

  useEffect(() => {
    const load = () => invoke<Market[]>("hl_markets").then((m) => { setRows(m); setErr(""); }).catch((e) => setErr(String(e)));
    load();
    const t = window.setInterval(load, 15_000);
    const open = (e: Event) => { setPick((e as CustomEvent<string>).detail); pending(); };
    window.addEventListener("hl-open-coin", open);
    return () => { window.clearInterval(t); window.removeEventListener("hl-open-coin", open); };
  }, []);

  const view = useMemo(() => {
    const list = (rows ?? []).filter((m) => (!onlyTradable || m.tradable) && (!q || m.coin.toLowerCase().includes(q.toLowerCase())));
    return list.sort((a, b) => (sort === "change_24h_pct" || sort === "funding_hourly" ? Math.abs(b[sort]) - Math.abs(a[sort]) : b[sort] - a[sort]));
  }, [rows, q, onlyTradable, sort]);

  if (pick) return <HlTradeView coin={pick} markets={rows ?? []} onBack={() => setPick(null)} onWallet={onWallet} onPick={setPick} />;

  return (
    <div className="hl">
      <div className="kb-pagehead">
        <div>
          <h1>Markets</h1>
          <p>Hyperliquid perpetuals, live. Click a coin for its full chart and order panel. Coins with at least $20M of 24-hour volume can be traded by an agent; the rest can still be read as a chart in a rule.</p>
        </div>
      </div>
      {err && <div className="hl-err">Hyperliquid did not answer: {err}</div>}
      <section className="kb-card hl-pad">
        <div className="hl-row">
          <input className="hl-search" placeholder="Find a coin" value={q} onChange={(e) => setQ(e.target.value)} />
          <label className="hl-check"><input type="checkbox" checked={onlyTradable} onChange={(e) => setOnlyTradable(e.target.checked)} /> Tradable only</label>
          <select value={sort} onChange={(e) => setSort(e.target.value as Sort)} aria-label="Sort by">
            <option value="volume_24h">Sort: 24 h volume</option><option value="open_interest_usd">Sort: open interest</option>
            <option value="change_24h_pct">Sort: biggest move</option><option value="funding_hourly">Sort: highest funding</option>
          </select>
          <span className="hl-faint">{rows ? `${rows.length} markets` : "Loading…"}</span>
        </div>
        <div className="hl-scroll tall"><table className="hl-table click">
          <thead><tr><th>Coin</th><th className="r">Price</th><th className="r">24 h</th><th className="r">24 h volume</th><th className="r">Open interest</th><th className="r">Funding / h (APR)</th><th className="r">Max lev.</th><th className="r">Max trade</th><th></th></tr></thead>
          <tbody>{view.map((m) => (
            <tr key={m.coin} onClick={() => setPick(m.coin)} title={`Open ${m.coin}`}>
              <td><b>{m.coin}</b></td>
              <td className="r mono">{fmtPx(m.mark)}</td>
              <td className={`r mono ${m.change_24h_pct >= 0 ? "up" : "down"}`}>{pct(m.change_24h_pct)}</td>
              <td className="r mono">{fmtUsd(m.volume_24h)}</td>
              <td className="r mono">{fmtUsd(m.open_interest_usd)}</td>
              <td className={`r mono ${m.funding_hourly > 0 ? "down" : "up"}`}>{(m.funding_hourly * 100).toFixed(4)}% <span className="hl-faint">({(m.funding_hourly * 100 * 24 * 365).toFixed(1)}%)</span></td>
              <td className="r mono">{m.max_leverage}x</td>
              <td className="r mono">{m.tradable ? fmtUsd(m.max_trade_usd) : "—"}</td>
              <td>{m.tradable ? <span className="hl-pill on">Tradable</span> : <span className="hl-pill">Chart only</span>}</td>
            </tr>))}</tbody>
        </table></div>
      </section>
    </div>
  );
}
