// The chart-agent model shared by the setup form, the agent list and the
// charts. It mirrors `src-tauri/src/hl/policy.rs` field for field: what the
// form builds is exactly what the engine runs.

export type Side = "long" | "short";
export type Mode = "one" | "pair" | "screen";
export type When = "close" | "live" | "within";

export type Rule = { id: number; src: string; tf: number; type: string; p: Record<string, number | string>; when: When; within: number };
export type Leg = { side: Side; coin: string; weight_pct: number };
export type Exit = { stop_kind: "pct" | "atr"; stop: number; atr_k: number; atr_tf: number; atr_len?: number; atr_ma?: string; target: number; trail: number; max_h: number; rules: Rule[] };
export type ChartPick = { src: string; tf: number };
export type AiPick = {
  brief: string; source: string; stop_min: number; stop_max: number; target_max: number; timeout_secs: number; max_coins: number; max_loss_usd: number; main_tf?: number;
  /** What the AI sees: timeframes of each coin, candles of the main chart, market charts. */
  coin_tfs?: number[]; rows?: number; market?: boolean; market_charts?: ChartPick[]; market_full?: boolean;
  /** The AI reviews each open trade every `review_every_min`: hold, tighten the stop, or close. */
  review?: boolean; review_every_min?: number;
  /** How many of the agent's last closed trades the AI sees (0 = none). */
  history_n?: number;
};
export const MARKET_CHARTS_DEFAULT: ChartPick[] = [{ src: "BTC/USD", tf: 240 }, { src: "TOTAL", tf: 1440 }, { src: "BTC.D", tf: 240 }, { src: "USDT.D", tf: 240 }];
export const AI_PICK = (maxLoss = 15): AiPick => ({ brief: "", source: "auto", stop_min: 0.5, stop_max: 5, target_max: 0, timeout_secs: 60, max_coins: 12, max_loss_usd: maxLoss, main_tf: 15, coin_tfs: [15, 60, 240], rows: 40, market: true, market_charts: MARKET_CHARTS_DEFAULT.map((c) => ({ ...c })), market_full: false, review: true, review_every_min: 15, history_n: 10 });
/// Widest stop the AI may use (mirrors `AiPick::stop_cap`).
export const aiStopCap = (ap: AiPick, size: number, lev: number) => Math.min(ap.max_loss_usd > 0 ? (ap.max_loss_usd / (size * lev)) * 100 : ap.stop_max, (1 / Math.max(1, lev) - 0.01) * 100 * 0.6 * 0.95);
export type Pick = { coin: string; side: Side; stop_pct: number; target_pct: number; reason: string };
export type PickOut = { picks: Pick[]; note: string; by: string; shown: string[]; fixed: string[] };
export type Setup = { mode: Mode; legs: Leg[]; markets: string[]; max_open: number; rules: Rule[]; filters: Rule[]; require: "all" | "atleast"; at_least: number; exit: Exit; ai_pick?: AiPick | null };
export type AiGate = { source: string; timeout_secs: number; on_no_answer: "skip" | "trade" };
export type Policy = { name: string; setups: Setup[]; size_usd: number; leverage: number; check_every_min: number; ai?: AiGate | null };
export type AiSource = { id: string; label: string; model: string };
export type AiSources = { list: AiSource[]; auto: string; local_running: boolean; local_ready: boolean };
export const CHECK_CHOICES: [number, string][] = [[1, "1 min"], [5, "5 min"], [15, "15 min"], [60, "1 hour"]];
export const everyText = (m: number) => (m >= 60 ? `${m / 60} hour` : `${m} minute${m > 1 ? "s" : ""}`);

export type Market = {
  coin: string; mark: number; mid: number; oracle: number; prev_day: number; change_24h_pct: number; volume_24h: number;
  open_interest_usd: number; funding_hourly: number; max_leverage: number; tradable: boolean; max_trade_usd: number;
};
export type Candle = { t: number; o: number; h: number; l: number; c: number; v: number };
export type RuleOut = { id: number; chart: string; pass: boolean; val: string };
export type PerCoin = { coin: string; results: RuleOut[]; exits: RuleOut[]; passed: number; total: number; need: number; hit: boolean; ok: boolean; thin: boolean; strength: number };
export type SetupOut = { per: PerCoin[]; filt: RuleOut[]; filt_ok: boolean; orders: { coin: string; side: Side; weight_pct: number }[] };
export type CheckOut = { errors: string[]; setups: SetupOut[]; halted: boolean };

export const TF: Record<number, string> = { 1: "1m", 5: "5m", 15: "15m", 30: "30m", 60: "1h", 120: "2h", 240: "4h", 720: "12h", 1440: "1d", 10080: "1w" };
export const TFP: Record<number, string> = { 1: "1-minute", 5: "5-minute", 15: "15-minute", 30: "30-minute", 60: "1-hour", 120: "2-hour", 240: "4-hour", 720: "12-hour", 1440: "daily", 10080: "weekly" };
export const TF_LIST = [1, 5, 15, 30, 60, 120, 240, 720, 1440, 10080];
export const INDEXES: Record<string, string> = {
  TOTAL: "total market cap (TOTAL)", TOTAL2: "market cap without BTC (TOTAL2)", "BTC.D": "BTC dominance (BTC.D)", "USDT.D": "USDT dominance (USDT.D)",
};
export const WHEN: [When, string][] = [["close", "at candle close"], ["live", "live, before the candle closes"], ["within", "at any of the last"]];

/** `adv`: a TradingView-style detail, set on the rule card rather than in "Add rule". */
type Param = { t: "num"; d: number; min: number; max: number; l: string; adv?: boolean } | { t: "sel"; d: string; o: [string, string][]; l: string; adv?: boolean };
/** Moving-average types, by their TradingView names. */
export const MA_OPTS: [string, string][] = [["ema", "EMA"], ["sma", "SMA"], ["wma", "WMA"], ["hma", "HMA (Hull)"], ["vwma", "VWMA"], ["rma", "SMMA (RMA)"]];
export const MA_NAME: Record<string, string> = { ema: "EMA", sma: "SMA", wma: "WMA", hma: "HMA", vwma: "VWMA", rma: "SMMA" };
const SRC_OPTS: [string, string][] = [["close", "close"], ["open", "open"], ["high", "high"], ["low", "low"], ["hl2", "hl2"], ["hlc3", "hlc3"], ["ohlc4", "ohlc4"]];
const SRC: Param = { t: "sel", l: "Source", d: "close", o: SRC_OPTS, adv: true };
export const CATALOG: Record<string, { label: string; params: Record<string, Param> }> = {
  rsi: { label: "RSI", params: { op: { t: "sel", l: "op", d: "above", o: [["above", "is above"], ["below", "is below"], ["crosses_above", "crosses above"], ["crosses_below", "crosses below"]] }, value: { t: "num", d: 50, min: 1, max: 99, l: "Level" }, period: { t: "num", d: 14, min: 2, max: 100, l: "Length" }, source: SRC } },
  ema_cross: { label: "Moving average vs moving average", params: { ma: { t: "sel", l: "Type", d: "ema", o: MA_OPTS }, fast: { t: "num", d: 20, min: 2, max: 499, l: "Fast" }, slow: { t: "num", d: 50, min: 3, max: 500, l: "Slow" }, op: { t: "sel", l: "op", d: "above", o: [["above", "is above"], ["below", "is below"], ["crosses_above", "crosses above"], ["crosses_below", "crosses below"], ["within", "is within"]] }, source: SRC, gap: { t: "num", d: 0, min: 0, max: 50, l: "Gap %", adv: true } } },
  price_ema: { label: "Price vs moving average", params: { ma: { t: "sel", l: "Type", d: "ema", o: MA_OPTS }, op: { t: "sel", l: "op", d: "above", o: [["above", "is above"], ["below", "is below"]] }, period: { t: "num", d: 50, min: 2, max: 500, l: "Period" }, source: SRC, gap: { t: "num", d: 0, min: 0, max: 50, l: "Gap %", adv: true } } },
  adx: { label: "ADX / DMI", params: { op: { t: "sel", l: "op", d: "adx_above", o: [["adx_above", "ADX is above"], ["adx_below", "ADX is below"], ["di_bull", "+DI is above −DI"], ["di_bear", "−DI is above +DI"]] }, value: { t: "num", d: 25, min: 5, max: 80, l: "Level" }, len: { t: "num", d: 14, min: 2, max: 100, l: "DI length" }, smooth: { t: "num", d: 14, min: 2, max: 100, l: "ADX smoothing" } } },
  ma_slope: { label: "Moving average slope", params: { ma: { t: "sel", l: "Type", d: "ema", o: MA_OPTS }, period: { t: "num", d: 21, min: 2, max: 500, l: "Period" }, op: { t: "sel", l: "op", d: "rising", o: [["rising", "rose more than"], ["falling", "fell more than"]] }, value: { t: "num", d: 1, min: 0, max: 50, l: "Change %" }, n: { t: "num", d: 10, min: 1, max: 100, l: "Over candles" }, source: SRC } },
  macd: { label: "MACD", params: { fast: { t: "num", d: 12, min: 2, max: 50, l: "Fast" }, slow: { t: "num", d: 26, min: 3, max: 100, l: "Slow" }, signal: { t: "num", d: 9, min: 2, max: 50, l: "Signal" }, op: { t: "sel", l: "op", d: "hist_turns_up", o: [["hist_turns_up", "histogram turns positive"], ["hist_turns_down", "histogram turns negative"], ["above_signal", "line is above its signal"], ["below_signal", "line is below its signal"]] }, osc_ma: { t: "sel", l: "MA type", d: "ema", o: [["ema", "EMA"], ["sma", "SMA"]], adv: true }, sig_ma: { t: "sel", l: "Signal MA type", d: "ema", o: [["ema", "EMA"], ["sma", "SMA"]], adv: true }, source: SRC } },
  bollinger: { label: "Bollinger Bands", params: { period: { t: "num", d: 20, min: 5, max: 200, l: "Length" }, mult: { t: "num", d: 2, min: 0.5, max: 5, l: "Width (std dev)" }, op: { t: "sel", l: "op", d: "below_lower", o: [["below_lower", "Close is below the lower band"], ["above_upper", "Close is above the upper band"], ["squeeze", "Bands squeeze (narrowest in recent candles)"]] }, basis: { t: "sel", l: "Basis", d: "sma", o: MA_OPTS, adv: true }, source: SRC, sq_n: { t: "num", d: 50, min: 10, max: 200, l: "Squeeze lookback", adv: true } } },
  volume: { label: "Volume", params: { value: { t: "num", d: 150, min: 50, max: 1000, l: "At least %" }, period: { t: "num", d: 20, min: 3, max: 100, l: "Average of last" } } },
  breakout: { label: "Breakout", params: { n: { t: "num", d: 20, min: 5, max: 100, l: "Last candles" } } },
  breakdown: { label: "Breakdown", params: { n: { t: "num", d: 20, min: 5, max: 100, l: "Last candles" } } },
  higher_lows: { label: "Higher lows", params: { n: { t: "num", d: 30, min: 10, max: 100, l: "Window" }, count: { t: "num", d: 3, min: 2, max: 5, l: "Lows" } } },
  lower_highs: { label: "Lower highs", params: { n: { t: "num", d: 30, min: 10, max: 100, l: "Window" }, count: { t: "num", d: 3, min: 2, max: 5, l: "Highs" } } },
  double_bottom: { label: "Double bottom", params: { n: { t: "num", d: 40, min: 15, max: 120, l: "Window" }, tol: { t: "num", d: 3, min: 0.5, max: 10, l: "Match %" } } },
  double_top: { label: "Double top", params: { n: { t: "num", d: 40, min: 15, max: 120, l: "Window" }, tol: { t: "num", d: 3, min: 0.5, max: 10, l: "Match %" } } },
  bull_flag: { label: "Bull flag", params: { pole: { t: "num", d: 8, min: 3, max: 30, l: "Pole candles" }, gain: { t: "num", d: 6, min: 1, max: 100, l: "Pole %" }, flag: { t: "num", d: 6, min: 3, max: 20, l: "Flag candles" } } },
  bear_flag: { label: "Bear flag", params: { pole: { t: "num", d: 8, min: 3, max: 30, l: "Drop candles" }, gain: { t: "num", d: 6, min: 1, max: 100, l: "Drop %" }, flag: { t: "num", d: 6, min: 3, max: 20, l: "Flag candles" } } },
  engulfing: { label: "Bullish engulfing", params: {} },
  bear_engulfing: { label: "Bearish engulfing", params: {} },
  hammer: { label: "Hammer", params: { drop: { t: "num", d: 5, min: 2, max: 20, l: "Falling candles" } } },
  shooting_star: { label: "Shooting star", params: { drop: { t: "num", d: 5, min: 2, max: 20, l: "Rising candles" } } },
};

export const FAMILIES: [string, string, [string, string][]][] = [
  ["ma", "Moving average (EMA / SMA)", [["price_ema:above", "Price is above the moving average"], ["price_ema:below", "Price is below the moving average"], ["ema_cross:above", "Fast MA is above slow MA"], ["ema_cross:below", "Fast MA is below slow MA"], ["ema_cross:crosses_above", "Fast MA crosses above slow MA"], ["ema_cross:crosses_below", "Fast MA crosses below slow MA"]]],
  ["rsi", "RSI", [["rsi:above", "RSI is above a level"], ["rsi:below", "RSI is below a level"], ["rsi:crosses_above", "RSI crosses above a level"], ["rsi:crosses_below", "RSI crosses below a level"]]],
  ["macd", "MACD", [["macd:hist_turns_up", "Histogram turns positive"], ["macd:hist_turns_down", "Histogram turns negative"], ["macd:above_signal", "MACD line is above its signal line"], ["macd:below_signal", "MACD line is below its signal line"]]],
  ["bollinger", "Bollinger Bands", [["bollinger:below_lower", "Close is below the lower band"], ["bollinger:above_upper", "Close is above the upper band"], ["bollinger:squeeze", "Bands squeeze (narrowest in recent candles)"]]],
  ["trend", "Trend strength (ADX / slope)", [["adx:adx_above", "ADX is above a level (strong trend)"], ["adx:adx_below", "ADX is below a level (no trend)"], ["adx:di_bull", "+DI is above −DI (buyers lead)"], ["adx:di_bear", "−DI is above +DI (sellers lead)"], ["ma_slope:rising", "Moving average is rising"], ["ma_slope:falling", "Moving average is falling"]]],
  ["volume", "Volume", [["volume:", "Volume is above its average"]]],
  ["breakout", "Breakout / breakdown", [["breakout:", "Close breaks above the recent high"], ["breakdown:", "Close breaks below the recent low"]]],
  ["pattern", "Chart pattern", [["higher_lows:", "Higher lows"], ["lower_highs:", "Lower highs"], ["double_bottom:", "Double bottom"], ["double_top:", "Double top"], ["bull_flag:", "Bull flag"], ["bear_flag:", "Bear flag"], ["engulfing:", "Bullish engulfing"], ["bear_engulfing:", "Bearish engulfing"], ["hammer:", "Hammer"], ["shooting_star:", "Shooting star"]]],
];
const RSI_LEVEL: Record<string, number> = { above: 50, below: 50, crosses_above: 30, crosses_below: 70 };

let uid = Date.now() % 1_000_000;
export const nextId = () => ++uid;

export function defaults(type: string): Record<string, number | string> {
  const o: Record<string, number | string> = {};
  for (const [k, v] of Object.entries(CATALOG[type].params)) o[k] = v.d;
  return o;
}
export function ruleFrom(cond: string, src: string, tf: number): Rule {
  const [type, op] = cond.split(":");
  const p = defaults(type);
  if (op) p.op = op;
  if (type === "rsi" && op) p.value = RSI_LEVEL[op];
  return { id: nextId(), src, tf, type, p, when: "close", within: 3 };
}
export const R = (src: string, tf: number, type: string, p: Record<string, number | string> = {}): Rule =>
  ({ id: nextId(), src, tf, type, p: { ...defaults(type), ...p }, when: "close", within: 3 });

export const EXIT = (x: Partial<Exit> = {}): Exit => ({ stop_kind: "pct", stop: 5, atr_k: 2, atr_tf: 60, atr_len: 14, atr_ma: "rma", target: 10, trail: 0, max_h: 0, rules: [], ...x });
export const SETUP = (legs: Leg[], rules: Rule[], x: Partial<Setup> = {}): Setup =>
  ({ mode: legs.length > 1 ? "pair" : "one", legs, markets: [], max_open: 1, rules, filters: [], require: "all", at_least: 2, exit: EXIT(), ...x });
export const leg = (side: Side, coin: string, w = 100): Leg => ({ side, coin, weight_pct: w });

const FLIP_TYPE: Record<string, string> = { breakout: "breakdown", higher_lows: "lower_highs", double_bottom: "double_top", bull_flag: "bear_flag", engulfing: "bear_engulfing", hammer: "shooting_star" };
for (const [a, b] of Object.entries(FLIP_TYPE)) FLIP_TYPE[b] = a;
const FLIP_OP: Record<string, string> = { crosses_above: "crosses_below", crosses_below: "crosses_above", above: "below", below: "above", hist_turns_up: "hist_turns_down", hist_turns_down: "hist_turns_up", above_signal: "below_signal", below_signal: "above_signal", below_lower: "above_upper", above_upper: "below_lower", squeeze: "squeeze", di_bull: "di_bear", di_bear: "di_bull", rising: "falling", falling: "rising" };
export function mirrorRule(r: Rule): Rule {
  const p = { ...r.p };
  if (typeof p.op === "string") p.op = FLIP_OP[p.op] ?? p.op;
  if (r.type === "rsi") p.value = 100 - Number(p.value);
  return { ...r, id: nextId(), type: FLIP_TYPE[r.type] ?? r.type, p };
}

export const cap = (x: string) => (x ? x[0].toUpperCase() + x.slice(1) : x);
export const isPair = (src: string) => src.includes("/") && !src.endsWith("/USD");

export function describe(r: Rule): string {
  // A missing setting reads as the engine's default for it, never "NaN".
  const p = r.p, n = (k: string) => { const v = p[k] ?? (CATALOG as Record<string, { params: Record<string, { d?: unknown }> }>)[r.type]?.params[k]?.d; return Number(v); };
  const T = MA_NAME[String(p.ma ?? "ema")] ?? String(p.ma).toUpperCase();
  const live = r.when === "live";
  const on = p.source && p.source !== "close" ? ` of ${p.source}` : "";
  switch (r.type) {
    case "rsi": return `RSI(${n("period")}${on}) ${({ crosses_above: "crosses above", crosses_below: "crosses below", below: "is below", above: "is above" } as Record<string, string>)[String(p.op)]} ${n("value")}`;
    case "ema_cross": {
      const g = n("gap") || 0;
      if (p.op === "within") return `${T} ${n("fast")} is within ${g}% of ${T} ${n("slow")}${on}`;
      if (String(p.op).startsWith("crosses")) return `${T} ${n("fast")} crosses ${String(p.op).slice(8)} ${T} ${n("slow")}${on}`;
      return `${T} ${n("fast")} is ${p.op} ${T} ${n("slow")}${g ? ` by at least ${g}%` : ""}${on}`;
    }
    case "price_ema": { const g = n("gap") || 0; return `price is ${g ? `at least ${g}% ` : ""}${p.op} ${T} ${n("period")}${on}`; }
    case "adx": { const L = `(${n("len")}, ${n("smooth")})`; return ({ adx_above: `ADX${L} is above ${n("value")}`, adx_below: `ADX${L} is below ${n("value")}`, di_bull: `+DI is above −DI${L}`, di_bear: `−DI is above +DI${L}` } as Record<string, string>)[String(p.op)]; }
    case "ma_slope": { const v = n("value"); return `${T} ${n("period")}${on} ${p.op === "falling" ? (v ? `fell more than ${v}%` : "is falling") : (v ? `rose more than ${v}%` : "is rising")} over ${n("n")} candles`; }
    case "macd": { const mt = [p.osc_ma, p.sig_ma].some((x) => x === "sma") ? `, ${String(p.osc_ma ?? "ema").toUpperCase()}/${String(p.sig_ma ?? "ema").toUpperCase()}` : ""; const M = `MACD(${n("fast")}, ${n("slow")}, ${n("signal")}${mt}${on})`; return ({ hist_turns_up: `${M} histogram turns positive`, hist_turns_down: `${M} histogram turns negative`, above_signal: `${M} line is above its signal`, below_signal: `${M} line is below its signal` } as Record<string, string>)[String(p.op)]; }
    case "bollinger": { const bs = p.basis && p.basis !== "sma" ? `, ${MA_NAME[String(p.basis)] ?? p.basis} basis` : ""; const B = `(${n("period")} candles, ${n("mult")} std dev${bs}${on})`; const w = live ? "price" : "close"; return ({ below_lower: `${w} is below the lower Bollinger Band ${B}`, above_upper: `${w} is above the upper Bollinger Band ${B}`, squeeze: `Bollinger Bands ${B} are the narrowest in ${p.sq_n ?? 50} candles (squeeze)` } as Record<string, string>)[String(p.op)]; }
    case "volume": return `volume is at least ${n("value")}% of the ${n("period")}-candle average`;
    case "breakout": return `${live ? "price" : "close"} breaks above the highest high of the last ${n("n")} candles`;
    case "breakdown": return `${live ? "price" : "close"} breaks below the lowest low of the last ${n("n")} candles`;
    case "higher_lows": return `the last ${n("count")} swing lows in ${n("n")} candles are each higher`;
    case "lower_highs": return `the last ${n("count")} swing highs in ${n("n")} candles are each lower`;
    case "double_bottom": return `a double bottom (lows within ${n("tol")}%) in ${n("n")} candles, closing above its neckline`;
    case "double_top": return `a double top (highs within ${n("tol")}%) in ${n("n")} candles, closing below its neckline`;
    case "bull_flag": return `a bull flag: ${n("gain")}%+ up over ${n("pole")} candles, a ${n("flag")}-candle pause, then a close above it`;
    case "bear_flag": return `a bear flag: ${n("gain")}%+ down over ${n("pole")} candles, a ${n("flag")}-candle pause, then a close below it`;
    case "engulfing": return "a green candle fully covers the previous red one";
    case "bear_engulfing": return "a red candle fully covers the previous green one";
    case "hammer": return `a hammer after ${n("drop")} falling candles`;
    case "shooting_star": return `a shooting star after ${n("drop")} rising candles`;
  }
  return r.type;
}
export const timing = (r: Rule) => (r.when === "live" ? " (live, before the candle closes)" : r.when === "within" ? ` (at any of the last ${r.within} candle closes)` : "");

export function plainSrc(src: string, st: Setup, exit = false): string {
  if (src === "self") return st.mode === "screen" ? (exit ? "the coin it bought" : "each coin") : st.legs[0].coin;
  if (INDEXES[src]) return src;
  if (isPair(src)) { const [a, b] = src.split("/"); return `${a} compared with ${b}`; }
  return src.replace("/USD", "");
}
export const plainMid = (r: Rule, st: Setup, exit = false) => `${describe(r)} on ${plainSrc(r.src, st, exit)} (${TFP[r.tf]} chart)${timing(r)}`;
export const chartName = (src: string) => (INDEXES[src] ? cap(INDEXES[src]) : isPair(src) ? src.replace("/", " compared with ") : src.replace("/USD", ""));

export const liqMove = (lev: number) => (1 / lev - 0.01) * 100;
export const usd = (x: number, d = 0) => (x < 0 ? "-" : "") + "$" + Math.abs(x).toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d });
export const fmtUsd = (x: number) => (x >= 1e9 ? "$" + (x / 1e9).toFixed(2) + "B" : x >= 1e6 ? "$" + (x / 1e6).toFixed(1) + "M" : x >= 1e3 ? "$" + (x / 1e3).toFixed(1) + "k" : usd(x));
export function fmtPx(x: number): string {
  const a = Math.abs(x);
  if (a >= 1e12) return (x / 1e12).toFixed(3) + "T";
  if (a >= 1e9) return (x / 1e9).toFixed(2) + "B";
  if (a >= 1000) return x.toFixed(1);
  if (a >= 1) return x.toFixed(3);
  if (a >= 0.01) return x.toFixed(5);
  return x.toPrecision(4);
}
export const pct = (x: number, d = 1) => `${x >= 0 ? "+" : ""}${x.toFixed(d)}%`;

export function setupTitle(s: Setup): string {
  if (s.mode === "screen" && s.ai_pick) return `AI trader · long or short · up to ${s.max_open || "all"} of ${s.markets.length} coins`;
  if (s.mode === "screen") return `Screener · ${cap(s.legs[0].side)} ${s.max_open ? (s.max_open === 1 ? `the ${s.legs[0].side === "long" ? "strongest" : "weakest"}` : `top ${s.max_open}`) : "every match"} of ${s.markets.length} coins`;
  return s.legs.map((l) => `${cap(l.side)} ${l.coin}`).join(" + ");
}

export function needText(s: Setup): string {
  const n = s.rules.length;
  if (n < 2) return "this is true";
  return s.require === "all" ? "all of these are true" : `at least ${Math.min(s.at_least, n)} of these ${n} are true`;
}

/// Plain-English description of a whole agent, for the Check step and the card.
export function summary(pol: Policy): string[] {
  return pol.setups.map((s, i) => {
    const pre = pol.setups.length > 1 ? `Setup ${i + 1}: ` : "";
    const trade = s.mode === "screen"
      ? `screens ${s.markets.length} coins on their own charts and ${s.legs[0].side === "long" ? "buys" : "shorts"} ${s.max_open === 1 ? `the ${s.legs[0].side === "long" ? "strongest" : "weakest"} one against BTC` : s.max_open ? `up to ${s.max_open}` : "every coin"} that passes`
      : s.legs.map((l) => `goes ${l.side} ${l.coin}${s.legs.length > 1 ? ` (${l.weight_pct}% of the size)` : ""}`).join(" and ");
    if (s.mode === "screen" && s.ai_pick) {
      const ap = s.ai_pick;
      return `${pre}AI trader: every ${everyText(pol.check_every_min)}, the AI looks at up to ${ap.max_coins} of your ${s.markets.length} coins and goes long or short on ${s.max_open === 1 ? "at most one" : s.max_open ? `up to ${s.max_open}` : "any"} that fit your instructions: "${ap.brief.trim()}". The AI sets each stop and target; no trade may lose more than $${ap.max_loss_usd} (a stop at most ${aiStopCap(ap, pol.size_usd, pol.leverage).toFixed(2)}% away).`;
    }
    const when = s.rules.length ? `when ${needText(s)}: ${s.rules.map((r) => plainMid(r, s)).join("; ")}` : "(no rules yet)";
    const filt = s.mode === "screen" && s.filters.length ? `, and only while ${s.filters.map((r) => plainMid(r, s)).join(" and ")}` : "";
    const x = s.exit, parts = [x.stop_kind === "atr" ? `a stop-loss of ${x.atr_k} × ATR(${x.atr_len ?? 14}, ${MA_NAME[x.atr_ma ?? "sma"] ?? "SMA"}) on the ${TFP[x.atr_tf]} chart` : `a ${x.stop}% stop-loss`];
    if (x.target) parts.push(`a ${x.target}% take-profit`);
    if (x.trail) parts.push(`a ${x.trail}% trailing stop`);
    if (x.max_h) parts.push(`a ${x.max_h}-hour time limit`);
    const early = x.rules.length ? `, or early when ${x.rules.map((r) => plainMid(r, s, true)).join(" or ")}` : "";
    return `${pre}The agent ${trade} ${when}${filt}. It closes with ${parts.join(", ")}${early}${s.mode === "pair" ? " (measured on both legs combined)" : ""}.`;
  });
}

export type Preset = { name: string; desc: string; build: (tradable: string[]) => Setup[] };
export const PRESETS: Preset[] = [
  { name: "Ride a trend", desc: "Long ETH while its trend and the whole market point up", build: () => [SETUP([leg("long", "ETH")], [R("self", 240, "ema_cross", { op: "above" }), R("self", 60, "rsi", { op: "above", value: 50 }), R("TOTAL", 240, "price_ema", { op: "above" })], { require: "atleast", at_least: 2, exit: EXIT({ stop: 5, target: 10, rules: [R("self", 60, "price_ema", { op: "below", period: 20 })] }) })] },
  { name: "Buy the dip", desc: "Long BTC when it is oversold but still in an uptrend", build: () => [SETUP([leg("long", "BTC")], [R("self", 240, "price_ema", { op: "above", period: 50 }), R("self", 60, "rsi", { op: "below", value: 35 })], { exit: EXIT({ stop: 4, target: 8 }) })] },
  { name: "Long the strong, short the weak", desc: "Long BTC and short ETH when ETH/BTC is weak", build: () => [SETUP([leg("long", "BTC", 50), leg("short", "ETH", 50)], [R("ETH/BTC", 240, "ema_cross", { op: "below" }), R("ETH/USD", 60, "rsi", { op: "below", value: 50 }), R("TOTAL", 240, "price_ema", { op: "below" })], { require: "atleast", at_least: 2, exit: EXIT({ stop: 4, target: 8, rules: [R("ETH/BTC", 240, "ema_cross", { op: "above" })] }) })] },
  { name: "Screener: find the strongest coin", desc: "Check every liquid coin on its own chart; buy the one that passes", build: (tradable) => [SETUP([leg("long", "BTC")], [R("self", 240, "ema_cross", { op: "above" }), R("self", 60, "rsi", { op: "above", value: 50 }), R("self", 15, "macd", { op: "above_signal" })], { mode: "screen", markets: tradable.slice(), max_open: 1, exit: EXIT({ stop: 5, target: 10, max_h: 48 }) })] },
  { name: "Start from scratch", desc: "Long ETH with no rules yet", build: () => [SETUP([leg("long", "ETH")], [])] },
];

export const clone = <T,>(x: T): T => JSON.parse(JSON.stringify(x));

/// Where an agent's new trades go (`hl_agents.live`): 0 paper, 1 Hyperliquid testnet, 2 mainnet.
export type NetWord = "paper" | "testnet" | "mainnet";
export const netOf = (live?: number | boolean | null): NetWord => (live === 2 ? "mainnet" : live === 1 || live === true ? "testnet" : "paper");
export const NET_TAG: Record<NetWord, string> = { paper: "PAPER", testnet: "LIVE · TESTNET", mainnet: "LIVE · MAINNET" };

/// Leverage steps offered for hand trades, up to the Account setting.
export const LEV_STEPS = [1, 2, 3, 5, 10, 20, 25, 40, 50];
export const levSteps = (max: number) => { const m = Math.max(1, Math.floor(max)); const l = LEV_STEPS.filter((x) => x <= m); if (!l.includes(m)) l.push(m); return l; };
export const MAXLEV_EVENT = "hl:max-leverage";

/// Short word for where an agent's new trades go.
export const NET_WORD: Record<NetWord, string> = { paper: "PAPER", testnet: "TESTNET", mainnet: "MAINNET" };

/// The last account reading from Hyperliquid, kept on this PC so every
/// screen shows your connection at once on start, then refreshes it.
type HasNet = { network: string; error?: string | null; account?: string | null };
export const lastStatus = <T,>(net: "mainnet" | "testnet"): T | null => {
  try { const v = localStorage.getItem(`hl:status:${net}`); return v ? (JSON.parse(v) as T) : null; } catch { return null; }
};
export const liveStatus = async <T extends HasNet>(net: "mainnet" | "testnet"): Promise<T> => {
  const { invoke } = await import("../invoke");
  const x = await invoke<T>("hl_live_status", { net });
  if (!x.error && x.account) { try { localStorage.setItem(`hl:status:${net}`, JSON.stringify(x)); } catch { /* not kept */ } }
  return x;
};
