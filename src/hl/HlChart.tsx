import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "../invoke";
import { type Candle, fmtPx, TFP, chartName, MA_NAME } from "./model";
import { ma, source } from "./ind";

export type Line = { kind: string; period: number; source?: string };

/// Candles of one chart, with optional moving-average lines, drawn as SVG.
export default function HlChart({ src, tf, lines = [], show = 80, height = 220, chips }: { src: string; tf: number; lines?: Line[]; show?: number; height?: number; chips?: ReactNode }) {
  const [c, setC] = useState<Candle[] | null>(null);
  const [err, setErr] = useState("");
  const longest = Math.max(0, ...lines.map((l) => l.period));
  useEffect(() => {
    let live = true;
    const load = () => invoke<Candle[]>("hl_candles", { src, tf, limit: show + longest * 5 + 5 })
      .then((x) => { if (live) { setC(x); setErr(""); } })
      .catch((e) => { if (live) setErr(String(e)); });
    load();
    const t = window.setInterval(load, 60_000);
    return () => { live = false; window.clearInterval(t); };
  }, [src, tf, show, longest]);

  const W = 640, H = height, padR = 64, padT = 10, padB = 16;
  let body: ReactNode = <text x={10} y={24} fill="var(--faint)" fontSize="12">{err ? `No data: ${err}` : "Loading candles…"}</text>;
  if (c && c.length > 2) {
    const n = c.length, off = Math.max(0, n - show), view = c.slice(off);
    const vols = c.map((x) => x.v);
    const series = lines.map((l) => ({ l, s: ma(l.kind, source(c, l.source ?? "close"), vols, l.period) }));
    let hi = Math.max(...view.map((x) => x.h)), lo = Math.min(...view.map((x) => x.l));
    series.forEach(({ s }) => s.slice(off).forEach((v) => { if (!isNaN(v)) { hi = Math.max(hi, v); lo = Math.min(lo, v); } }));
    const span = hi - lo || hi * 0.01; hi += span * 0.06; lo -= span * 0.06;
    const cw = (W - padR) / view.length, X = (i: number) => (i - off) * cw + cw / 2, Y = (v: number) => padT + (hi - v) / (hi - lo) * (H - padT - padB);
    const cols = ["var(--accent)", "var(--warn)", "var(--blue)"];
    body = (
      <>
        {[0, 1, 2, 3, 4].map((k) => { const v = lo + (hi - lo) * k / 4, y = Y(v); return <g key={k}><line x1={0} x2={W - padR} y1={y} y2={y} stroke="var(--line-soft)" /><text x={W - padR + 6} y={y + 4} fill="var(--faint)" fontSize="10" fontFamily="var(--kb-mono)">{fmtPx(v)}</text></g>; })}
        {view.map((x, j) => { const i = off + j, up = x.c >= x.o, col = up ? "var(--up)" : "var(--err)";
          return <g key={x.t}><line x1={X(i)} x2={X(i)} y1={Y(x.h)} y2={Y(x.l)} stroke={col} /><rect x={X(i) - cw * 0.34} y={Y(Math.max(x.o, x.c))} width={cw * 0.68} height={Math.max(1, Math.abs(Y(x.o) - Y(x.c)))} fill={col} /></g>; })}
        {series.map(({ l, s }, k) => (
          <g key={k}>
            <polyline points={s.slice(off).map((v, j) => isNaN(v) ? "" : `${X(off + j)},${Y(v)}`).filter(Boolean).join(" ")} fill="none" stroke={cols[k % 3]} strokeWidth={1.6} />
            {!isNaN(s[n - 1]) && <text x={X(n - 1) - 4} y={Y(s[n - 1]) - 6} textAnchor="end" fill={cols[k % 3]} fontSize="10" fontFamily="var(--kb-mono)">{MA_NAME[l.kind] ?? l.kind.toUpperCase()}{l.period}</text>}
          </g>
        ))}
        <text x={W - padR - 4} y={H - 3} textAnchor="end" fill="var(--faint)" fontSize="10" fontFamily="var(--kb-mono)">last price {fmtPx(c[n - 1].c)} ▲</text>
      </>
    );
  }
  return (
    <div className="hl-chart">
      <div className="hl-chart-head"><b>{chartName(src)} · {TFP[tf] ?? `${tf}m`} chart</b><span>Hyperliquid</span></div>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${chartName(src)} candlestick chart`}>{body}</svg>
      {chips}
    </div>
  );
}
