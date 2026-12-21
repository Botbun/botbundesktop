import { useEffect, useState } from "react";
import { invoke } from "../invoke";
import { fmtUsd } from "./model";
import "./hl.css";

type Src = { requests: number; errors: number; last_ok_ms: number; last_error: string; last_error_ms: number; last_latency_ms: number };
type Sources = {
  stats: { hyperliquid: Src; coingecko: Src; candle_series_cached: number; supply_age_secs: number | null; total_cap: number | null; supply_coins: number; budget_left: number; budget_per_min: number };
  markets: number; tradable: number; hyperliquid_ok: boolean; hyperliquid_error: string; hyperliquid_ms: number; coingecko_ok: boolean; coingecko_error: string;
};

const ago = (ms: number) => { if (!ms) return "not yet"; const s = Math.max(0, (Date.now() - ms) / 1000); return s < 90 ? `${Math.round(s)} s ago` : s < 5400 ? `${Math.round(s / 60)} min ago` : `${Math.round(s / 3600)} h ago`; };

/// The two places market data comes from, whether they answer, and what each
/// one is used for. Both are free and need no key or account.
export default function HlSources({ embedded = false }: { embedded?: boolean }) {
  const [s, setS] = useState<Sources | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const load = (probe: boolean) => {
    setBusy(probe);
    invoke<Sources>("hl_sources", { probe }).then((x) => { setS(x); setErr(""); }).catch((e) => setErr(String(e))).finally(() => setBusy(false));
  };
  useEffect(() => { load(false); const t = window.setInterval(() => load(false), 15_000); return () => window.clearInterval(t); }, []);

  const hl = s?.stats.hyperliquid, cg = s?.stats.coingecko;
  return (
    <div className="hl">
      <div className="kb-pagehead">
        <div>
          {!embedded && <h1>Data sources</h1>}
          <p>Where BotBun gets its prices and charts. Both are free public APIs: no key, no account, nothing to connect.</p>
        </div>
        <button className="kb-btn primary" disabled={busy} onClick={() => load(true)}>{busy ? "Testing…" : "Test both now"}</button>
      </div>
      {err && <div className="hl-err">{err}</div>}

      <section className="kb-card hl-pad">
        <div className="hl-row" style={{ justifyContent: "space-between" }}>
          <div><h2 className="hl-h2">Hyperliquid</h2><div className="hl-faint">api.hyperliquid.xyz/info · public, read-only</div></div>
          {s && <span className={`hl-pill ${s.hyperliquid_ok ? "on" : "bad"}`}>{s.hyperliquid_ok ? "Connected" : "Not answering"}</span>}
        </div>
        {s && !s.hyperliquid_ok && <div className="hl-err">{s.hyperliquid_error}</div>}
        <div className="hl-stats">
          <div><span>Markets live</span><b>{s ? s.markets : "…"}</b></div>
          <div><span>Tradable (≥ $20M / 24 h)</span><b>{s ? s.tradable : "…"}</b></div>
          <div><span>Response time</span><b>{hl?.last_latency_ms ? `${hl.last_latency_ms} ms` : "…"}</b></div>
          <div><span>Last answer</span><b>{hl ? ago(hl.last_ok_ms) : "…"}</b></div>
          <div><span>Requests · errors</span><b>{hl ? `${hl.requests} · ${hl.errors}` : "…"}</b></div>
          <div><span>Charts in memory</span><b>{s?.stats.candle_series_cached ?? "…"}</b></div>
          <div><span>Request budget left</span><b>{s ? `${Math.round(s.stats.budget_left)} / ${s.stats.budget_per_min}` : "…"}</b></div>
        </div>
        <ul className="hl-uses">
          <li><b>Prices</b> for paper fills, stop-losses and targets (mark and mid price).</li>
          <li><b>Candles</b> for every rule: 5m, 15m, 1h, 4h and 1d, up to 5,000 per chart. A chart is fetched again only when a new candle closes, or about every minute for rules checked live.</li>
          <li><b>Rate limit respected.</b> Hyperliquid allows 1,200 request weight per minute per computer. BotBun spends at most 1,000: scans ask for one chart per second and never touch the last 200, which stay free for the chart you are looking at and for stop-loss price checks.</li>
          <li><b>Funding, open interest and 24 h volume</b>: funding is charged on paper trades every hour; volume decides which coins can be traded and the largest trade size (0.1 % of 24 h volume).</li>
        </ul>
        {hl?.errors ? <p className="hl-note">Last error {ago(hl.last_error_ms)}: {hl.last_error}</p> : null}
      </section>

      <section className="kb-card hl-pad">
        <div className="hl-row" style={{ justifyContent: "space-between" }}>
          <div><h2 className="hl-h2">CoinGecko</h2><div className="hl-faint">api.coingecko.com · free public endpoints</div></div>
          {s && (s.stats.supply_age_secs === null && !cg?.requests
            ? <span className="hl-pill">Used when needed</span>
            : <span className={`hl-pill ${s.coingecko_ok ? "on" : "bad"}`}>{s.coingecko_ok ? "Connected" : "Not answering"}</span>)}
        </div>
        {s && !s.coingecko_ok && <div className="hl-err">{s.coingecko_error}</div>}
        <div className="hl-stats">
          <div><span>Whole-market cap</span><b>{s?.stats.total_cap ? fmtUsd(s.stats.total_cap) : "—"}</b></div>
          <div><span>Coins with supply</span><b>{s?.stats.supply_coins || "—"}</b></div>
          <div><span>Updated</span><b>{s?.stats.supply_age_secs != null ? `${Math.round(s.stats.supply_age_secs / 60)} min ago` : "not yet"}</b></div>
          <div><span>Requests · errors</span><b>{cg ? `${cg.requests} · ${cg.errors}` : "…"}</b></div>
        </div>
        <ul className="hl-uses">
          <li>Only for the <b>whole-market charts</b>: TOTAL, TOTAL2, BTC.D and USDT.D. The app builds them from the largest coins' Hyperliquid candles × their circulating supply, scaled to CoinGecko's total market cap. Refreshed every 6 hours.</li>
          <li>Direction rules (for example "TOTAL is above EMA 50") are reliable; the exact level can differ from TradingView's.</li>
        </ul>
        {cg?.errors ? <p className="hl-note">Last error {ago(cg.last_error_ms)}: {cg.last_error}</p> : null}
      </section>

      <section className="kb-card hl-pad">
        <h2 className="hl-h2">Not used</h2>
        <p className="hl-note">No web pages are scraped, no keys or accounts are needed, and nothing about your agents is sent anywhere. TradingView alerts as an entry signal are planned for later. The GMGN, Telegram and DEX data of the app this was copied from are not used by Hyperliquid agents.</p>
      </section>
    </div>
  );
}
