// Indicator maths for the charts and the ATR preview. Mirrors
// `src-tauri/src/hl/eval.rs` (the engine): same seeds, same smoothing,
// same names as TradingView.
import type { Candle } from "./model";

export function sma(v: number[], p: number): number[] {
  const out = new Array(v.length).fill(NaN);
  let s = 0;
  for (let i = 0; i < v.length; i++) { s += v[i]; if (i >= p) s -= v[i - p]; if (i >= p - 1) out[i] = s / p; }
  return out;
}
export function ema(v: number[], p: number): number[] {
  const out = new Array(v.length).fill(NaN);
  if (p < 1 || v.length < p) return out;
  let e = v.slice(0, p).reduce((a, b) => a + b, 0) / p;
  out[p - 1] = e;
  const k = 2 / (p + 1);
  for (let i = p; i < v.length; i++) { e = v[i] * k + e * (1 - k); out[i] = e; }
  return out;
}
/** Wilder's average, TradingView's "SMMA (RMA)". */
export function rma(v: number[], p: number): number[] {
  const out = new Array(v.length).fill(NaN);
  if (p < 1 || v.length < p) return out;
  let e = v.slice(0, p).reduce((a, b) => a + b, 0) / p;
  out[p - 1] = e;
  for (let i = p; i < v.length; i++) { e = (e * (p - 1) + v[i]) / p; out[i] = e; }
  return out;
}
export function wma(v: number[], p: number): number[] {
  const out = new Array(v.length).fill(NaN);
  const den = (p * (p + 1)) / 2;
  for (let i = p - 1; i < v.length; i++) { let s = 0; for (let j = 0; j < p; j++) s += v[i + 1 - p + j] * (j + 1); out[i] = s / den; }
  return out;
}
export function vwma(v: number[], vol: number[], p: number): number[] {
  const out = sma(v, p);
  for (let i = p - 1; i < v.length; i++) { let a = 0, b = 0; for (let j = i + 1 - p; j <= i; j++) { a += v[j] * (vol[j] ?? 0); b += vol[j] ?? 0; } if (b > 0) out[i] = a / b; }
  return out;
}
function afterNan(v: number[], f: (x: number[]) => number[]): number[] {
  const out = new Array(v.length).fill(NaN);
  const s = v.findIndex((x) => !isNaN(x));
  if (s >= 0) f(v.slice(s)).forEach((x, j) => { out[s + j] = x; });
  return out;
}
export function hma(v: number[], p: number): number[] {
  p = Math.max(2, p);
  const a = wma(v, Math.floor(p / 2)), b = wma(v, p);
  return afterNan(a.map((x, i) => 2 * x - b[i]), (x) => wma(x, Math.max(1, Math.floor(Math.sqrt(p)))));
}
export function ma(kind: string, v: number[], vol: number[], p: number): number[] {
  switch (kind) {
    case "sma": return sma(v, p);
    case "wma": return wma(v, p);
    case "hma": return hma(v, p);
    case "vwma": return vwma(v, vol, p);
    case "rma": return rma(v, p);
    default: return ema(v, p);
  }
}
export function source(c: Candle[], s: string): number[] {
  return c.map((x) => s === "open" ? x.o : s === "high" ? x.h : s === "low" ? x.l : s === "hl2" ? (x.h + x.l) / 2 : s === "hlc3" ? (x.h + x.l + x.c) / 3 : s === "ohlc4" ? (x.o + x.h + x.l + x.c) / 4 : x.c);
}
/** Candles an ATR stop needs (mirrors `eval::atr_need`). */
export const atrNeed = (len: number, kind: string) => Math.max(40, (kind === "rma" ? Math.max(len * 8, 80) : kind === "ema" ? Math.max(len * 5, 80) : len + 2) + 2);
/** k × ATR as a percent of the last close (mirrors `eval::atr_pct_with`). */
export function atrPct(c: Candle[], k: number, len: number, kind: string): number | null {
  const n = c.length;
  if (len < 1 || n < len + 2) return null;
  const tr = c.slice(1).map((x, j) => Math.max(x.h - x.l, Math.abs(x.h - c[j].c), Math.abs(x.l - c[j].c)));
  const a = ma(kind, tr, [], len)[tr.length - 1];
  return isNaN(a) ? null : (k * a) / c[n - 1].c * 100;
}
