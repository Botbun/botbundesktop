import { useEffect, useMemo, useRef, useState } from "react";
import { CandlestickSeries, ColorType, CrosshairMode, HistogramSeries, LineSeries, createChart, type IChartApi, type ISeriesApi, type SeriesType, type UTCTimestamp } from "lightweight-charts";
import { invoke } from "../invoke";
import { fmtPx, fmtUsd, pct, type Candle, type Market } from "./model";
import "../MissionControl.css";
import "./hl.css";
import HlTradeBox, { followCoin } from "./HlTradeBox";

// ------------------------------------------------------------------ maths
// The same indicator maths the agents use (src-tauri/src/hl/eval.rs).
const ema = (v: number[], p: number) => { const o = new Array(v.length).fill(NaN); if (v.length < p) return o; let e = v.slice(0, p).reduce((a, b) => a + b, 0) / p; o[p - 1] = e; const k = 2 / (p + 1); for (let i = p; i < v.length; i++) { e = v[i] * k + e * (1 - k); o[i] = e; } return o; };
const sma = (v: number[], p: number) => { const o = new Array(v.length).fill(NaN); let s = 0; for (let i = 0; i < v.length; i++) { s += v[i]; if (i >= p) s -= v[i - p]; if (i >= p - 1) o[i] = s / p; } return o; };
const rsi = (c: number[], p: number) => { const o = new Array(c.length).fill(NaN); if (c.length <= p) return o; let g = 0, l = 0; for (let i = 1; i <= p; i++) { const d = c[i] - c[i - 1]; if (d > 0) g += d; else l -= d; } g /= p; l /= p; const val = (g: number, l: number) => (l === 0 ? 100 : 100 - 100 / (1 + g / l)); o[p] = val(g, l); for (let i = p + 1; i < c.length; i++) { const d = c[i] - c[i - 1]; g = (g * (p - 1) + Math.max(d, 0)) / p; l = (l * (p - 1) + Math.max(-d, 0)) / p; o[i] = val(g, l); } return o; };
const macd = (c: number[]) => { const a = ema(c, 12), b = ema(c, 26), line = c.map((_, i) => a[i] - b[i]); const f = line.findIndex((x) => !isNaN(x)); const sig = new Array(c.length).fill(NaN); if (f >= 0) ema(line.slice(f), 9).forEach((x, i) => (sig[f + i] = x)); return { line, sig, hist: line.map((x, i) => x - sig[i]) }; };
const boll = (c: number[], p = 20, m = 2) => { const mid = sma(c, p), up: number[] = [], lo: number[] = []; for (let i = 0; i < c.length; i++) { if (isNaN(mid[i])) { up.push(NaN); lo.push(NaN); continue; } let s = 0; for (let j = i - p + 1; j <= i; j++) s += (c[j] - mid[i]) ** 2; const sd = Math.sqrt(s / p); up.push(mid[i] + m * sd); lo.push(mid[i] - m * sd); } return { mid, up, lo }; };

const IND = [
  ["ema20", "EMA 20"], ["ema50", "EMA 50"], ["ema200", "EMA 200"], ["sma50", "SMA 50"], ["sma200", "SMA 200"],
  ["boll", "Bollinger 20,2"], ["vol", "Volume"], ["rsi", "RSI 14"], ["macd", "MACD 12,26,9"],
] as const;
type Ind = (typeof IND)[number][0];
const COLORS: Record<string, string> = { ema20: "#3CF0FF", ema50: "#FFC24B", ema200: "#B86BFF", sma50: "#4DFFB4", sma200: "#FF8FA4", boll: "#8FA3BF" };
const TFS: [number, string][] = [[1, "1m"], [5, "5m"], [15, "15m"], [60, "1h"], [240, "4h"], [1440, "1D"]];
const readInd = (): Ind[] => { try { const x = JSON.parse(localStorage.getItem("hl:chart-ind") || "null"); if (Array.isArray(x)) return x; } catch { /* default */ } return ["ema20", "ema50", "vol", "rsi"]; };

/// TradingView's own symbol for a Hyperliquid coin (Binance USDT perps).
const tvSymbol = (coin: string) => {
  const base = coin.startsWith("k") && coin.length > 2 && coin[1] === coin[1].toUpperCase() ? `1000${coin.slice(1)}` : coin;
  return `BINANCE:${base}USDT.P`;
};

function LwChart({ coin, tf, inds }: { coin: string; tf: number; inds: Ind[] }) {
  const box = useRef<HTMLDivElement>(null);
  const chart = useRef<IChartApi | null>(null);
  const series = useRef<Record<string, ISeriesApi<SeriesType>>>({});
  const [data, setData] = useState<Candle[] | null>(null);
  const [err, setErr] = useState("");
  const fitted = useRef(false);

  useEffect(() => {
    let live = true;
    setData(null); fitted.current = false;
    const load = () => invoke<Candle[]>("hl_chart", { coin, tf, limit: 600 }).then((c) => { if (live) { setData(c); setErr(""); } }).catch((e) => live && setErr(String(e)));
    load();
    const t = window.setInterval(load, tf <= 5 ? 5_000 : 15_000);
    return () => { live = false; window.clearInterval(t); };
  }, [coin, tf]);

  // Build the chart and its series when the coin, timeframe or indicators change.
  useEffect(() => {
    if (!box.current) return;
    const c = createChart(box.current, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: "#8FA3BF", fontFamily: "JetBrains Mono, Consolas, monospace", fontSize: 11, panes: { separatorColor: "rgba(255,255,255,0.08)", enableResize: true } },
      grid: { vertLines: { color: "rgba(255,255,255,0.04)" }, horzLines: { color: "rgba(255,255,255,0.04)" } },
      crosshair: { mode: CrosshairMode.Normal },
      rightPriceScale: { borderColor: "rgba(255,255,255,0.1)" },
      timeScale: { borderColor: "rgba(255,255,255,0.1)", timeVisible: tf < 1440, secondsVisible: false, rightOffset: 6 },
    });
    const s: Record<string, ISeriesApi<SeriesType>> = {};
    s.candles = c.addSeries(CandlestickSeries, { upColor: "#26d39a", downColor: "#ff5c7a", wickUpColor: "#26d39a", wickDownColor: "#ff5c7a", borderVisible: false });
    for (const k of ["ema20", "ema50", "ema200", "sma50", "sma200"] as const) if (inds.includes(k)) s[k] = c.addSeries(LineSeries, { color: COLORS[k], lineWidth: 2, priceLineVisible: false, lastValueVisible: false, title: k.toUpperCase().replace(/(\d+)/, " $1") });
    if (inds.includes("boll")) for (const k of ["bu", "bm", "bl"]) s[k] = c.addSeries(LineSeries, { color: COLORS.boll, lineWidth: 1, lineStyle: k === "bm" ? 0 : 2, priceLineVisible: false, lastValueVisible: false });
    if (inds.includes("vol")) { s.vol = c.addSeries(HistogramSeries, { priceFormat: { type: "volume" }, priceScaleId: "vol", lastValueVisible: false, priceLineVisible: false }); s.vol.priceScale().applyOptions({ scaleMargins: { top: 0.8, bottom: 0 } }); }
    let pane = 1;
    if (inds.includes("rsi")) { s.rsi = c.addSeries(LineSeries, { color: "#B86BFF", lineWidth: 2, priceLineVisible: false, title: "RSI 14" }, pane); s.rsi.createPriceLine({ price: 70, color: "rgba(255,92,122,0.5)", lineStyle: 2, axisLabelVisible: false, lineWidth: 1, title: "" }); s.rsi.createPriceLine({ price: 30, color: "rgba(38,211,154,0.5)", lineStyle: 2, axisLabelVisible: false, lineWidth: 1, title: "" }); pane++; }
    if (inds.includes("macd")) { s.mh = c.addSeries(HistogramSeries, { priceLineVisible: false, lastValueVisible: false }, pane); s.ml = c.addSeries(LineSeries, { color: "#3CF0FF", lineWidth: 1, priceLineVisible: false, lastValueVisible: false, title: "MACD" }, pane); s.ms = c.addSeries(LineSeries, { color: "#FFC24B", lineWidth: 1, priceLineVisible: false, lastValueVisible: false, title: "signal" }, pane); pane++; }
    const panes = c.panes();
    for (let i = 1; i < panes.length; i++) panes[i].setHeight(110);
    chart.current = c; series.current = s; fitted.current = false;
    return () => { c.remove(); chart.current = null; series.current = {}; };
  }, [coin, tf, inds.join(",")]);

  // Feed the data.
  useEffect(() => {
    const s = series.current, c = chart.current;
    if (!data || !c || !s.candles) return;
    const t = (x: Candle) => Math.floor(x.t / 1000) as UTCTimestamp;
    const cl = data.map((x) => x.c);
    const line = (arr: number[]) => data.map((x, i) => (isNaN(arr[i]) ? { time: t(x) } : { time: t(x), value: arr[i] }));
    s.candles.setData(data.map((x) => ({ time: t(x), open: x.o, high: x.h, low: x.l, close: x.c })));
    const per: Record<string, number[]> = { ema20: ema(cl, 20), ema50: ema(cl, 50), ema200: ema(cl, 200), sma50: sma(cl, 50), sma200: sma(cl, 200) };
    for (const k of Object.keys(per)) if (s[k]) s[k].setData(line(per[k]));
    if (s.bu) { const b = boll(cl); s.bu.setData(line(b.up)); s.bm.setData(line(b.mid)); s.bl.setData(line(b.lo)); }
    if (s.vol) s.vol.setData(data.map((x) => ({ time: t(x), value: x.v * x.c, color: x.c >= x.o ? "rgba(38,211,154,0.35)" : "rgba(255,92,122,0.35)" })));
    if (s.rsi) s.rsi.setData(line(rsi(cl, 14)));
    if (s.mh) { const m = macd(cl); s.mh.setData(data.map((x, i) => (isNaN(m.hist[i]) ? { time: t(x) } : { time: t(x), value: m.hist[i], color: m.hist[i] >= 0 ? "rgba(38,211,154,0.6)" : "rgba(255,92,122,0.6)" }))); s.ml.setData(line(m.line)); s.ms.setData(line(m.sig)); }
    if (!fitted.current && data.length) { c.timeScale().setVisibleLogicalRange({ from: Math.max(0, data.length - 140), to: data.length + 5 }); fitted.current = true; }
  }, [data, inds.join(",")]);

  return (
    <div className="hl-lw">
      <div ref={box} className="hl-lwbox" />
      {!data && <div className="hl-lwmsg">{err ? `No candles: ${err}` : "Loading Hyperliquid candles…"}</div>}
    </div>
  );
}

// ------------------------------------------------------------------ order panel

// ------------------------------------------------------------------ view

export default function HlTradeView({ coin, markets, onBack, onWallet, onPick }: { coin: string; markets: Market[]; onBack: () => void; onWallet: () => void; onPick: (c: string) => void }) {
  const m = markets.find((x) => x.coin === coin);
  const [tf, setTf] = useState(() => { try { return Number(localStorage.getItem("hl:chart-tf")) || 60; } catch { return 60; } });
  const [inds, setInds] = useState<Ind[]>(readInd);
  const [tab, setTab] = useState<"lw" | "tv">("tv");
  const [showInd, setShowInd] = useState(false);
  useEffect(() => { try { localStorage.setItem("hl:chart-tf", String(tf)); localStorage.setItem("hl:chart-ind", JSON.stringify(inds)); } catch { /* not remembered */ } }, [tf, inds]);
  useEffect(() => { followCoin(coin); }, [coin]);
  const toggle = (k: Ind) => setInds((x) => (x.includes(k) ? x.filter((y) => y !== k) : [...x, k]));
  const tvUrl = useMemo(() => {
    const iv = tf === 1440 ? "D" : String(tf);
    // TradingView's current Advanced Chart widget (the one with the drawing
    // toolbar on the left): its settings travel in the URL hash as JSON.
    const cfg = { autosize: true, symbol: tvSymbol(coin), interval: iv, timezone: "Etc/UTC", theme: "dark", style: "1", locale: "en",
      allow_symbol_change: true, hide_side_toolbar: false, hide_top_toolbar: false, withdateranges: true, save_image: true, calendar: false,
      backgroundColor: "#0b1220", support_host: "https://www.tradingview.com" };
    return `https://www.tradingview-widget.com/embed-widget/advanced-chart/?locale=en#${encodeURIComponent(JSON.stringify(cfg))}`;
  }, [coin, tf]);

  return (
    <div className="hl-tv-wrap">
      <div className="hl-tv-head">
        <button className="mc-btn sm" onClick={onBack}>‹ All markets</button>
        <select className="hl-tv-coin" value={coin} onChange={(e) => onPick(e.target.value)} aria-label="Coin">{markets.map((x) => <option key={x.coin} value={x.coin}>{x.coin}-USD</option>)}</select>
        {m && <>
          <div className="hl-tv-stat big"><b className="mc-mono">{fmtPx(m.mark)}</b></div>
          <div className="hl-tv-stat"><span>24h change</span><b className={`mc-mono ${m.change_24h_pct >= 0 ? "up" : "down"}`}>{pct(m.change_24h_pct, 2)}</b></div>
          <div className="hl-tv-stat"><span>Oracle</span><b className="mc-mono">{fmtPx(m.oracle)}</b></div>
          <div className="hl-tv-stat"><span>24h volume</span><b className="mc-mono">{fmtUsd(m.volume_24h)}</b></div>
          <div className="hl-tv-stat"><span>Open interest</span><b className="mc-mono">{fmtUsd(m.open_interest_usd)}</b></div>
          <div className="hl-tv-stat"><span>Funding / 1h</span><b className={`mc-mono ${m.funding_hourly > 0 ? "down" : "up"}`}>{(m.funding_hourly * 100).toFixed(4)}%</b></div>
          <div className="hl-tv-stat"><span>Max lev.</span><b className="mc-mono">{m.max_leverage}x</b></div>
          {m.tradable ? <span className="hl-pill on">Agents can trade</span> : <span className="hl-pill">Chart only for agents</span>}
        </>}
      </div>
      <div className="hl-tv-main">
        <section className="mc-panel hl-tv-chart">
          <div className="hl-tv-bar">
            <div className="mc-seg">{TFS.map(([v, l]) => <button key={v} className={tf === v ? "on" : ""} onClick={() => setTf(v)}>{l}</button>)}</div>
            {tab === "lw" && <div className="hl-ind-wrap"><button className="mc-btn sm" onClick={() => setShowInd(!showInd)}>ƒx Indicators ({inds.length})</button>
              {showInd && <div className="hl-ind-menu">{IND.map(([k, l]) => <label key={k}><input type="checkbox" checked={inds.includes(k)} onChange={() => toggle(k)} />{l}</label>)}</div>}</div>}
            <div className="mc-grow" />
            <div className="mc-seg"><button className={tab === "lw" ? "on" : ""} onClick={() => setTab("lw")}>Hyperliquid chart</button><button className={tab === "tv" ? "on" : ""} onClick={() => setTab("tv")}>TradingView</button></div>
          </div>
          {tab === "lw" ? <LwChart coin={coin} tf={tf} inds={inds} /> : (
            <div className="hl-tv-frame">
              <iframe id="hl-tv" title={`${coin} TradingView chart`} src={tvUrl} />
              <div className="hl-faint" style={{ fontSize: 11.5, padding: "6px 2px 0" }}>TradingView chart with all its indicators and drawing tools. Its data is {tvSymbol(coin).replace("BINANCE:", "Binance ")} (close to, not the same as, Hyperliquid's price); change the symbol in the chart's top-left if this coin is listed elsewhere.</div>
            </div>
          )}
        </section>
        <HlTradeBox coin={coin} onWallet={onWallet} />
      </div>
    </div>
  );
}
