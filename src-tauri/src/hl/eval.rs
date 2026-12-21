//! Rules against real Hyperliquid candles.
//!
//! The same code answers two questions: the setup form's "is this rule true
//! right now?", and the engine's "should this agent open a trade?". One
//! implementation means the ticks people see while building an agent are the
//! ticks the agent acts on.

use super::api::{now_ms, Candle, Client, Market};
use super::policy::{Mode, Rule, Setup, Side, When, INDEXES};
use serde::Serialize;
use std::collections::HashMap;

const NAN: f64 = f64::NAN;

// ---------------------------------------------------------------- indicators

pub fn ema_s(v: &[f64], p: usize) -> Vec<f64> {
    let mut out = vec![NAN; v.len()];
    if p == 0 || v.len() < p {
        return out;
    }
    let mut e = v[..p].iter().sum::<f64>() / p as f64;
    out[p - 1] = e;
    let k = 2.0 / (p as f64 + 1.0);
    for i in p..v.len() {
        e = v[i] * k + e * (1.0 - k);
        out[i] = e;
    }
    out
}

pub fn sma_s(v: &[f64], p: usize) -> Vec<f64> {
    let mut out = vec![NAN; v.len()];
    if p == 0 {
        return out;
    }
    let mut s = 0.0;
    for i in 0..v.len() {
        s += v[i];
        if i >= p {
            s -= v[i - p];
        }
        if i + 1 >= p {
            out[i] = s / p as f64;
        }
    }
    out
}

/// Weighted moving average (TradingView `ta.wma`).
pub fn wma_s(v: &[f64], p: usize) -> Vec<f64> {
    let mut out = vec![NAN; v.len()];
    if p == 0 {
        return out;
    }
    let den = (p * (p + 1)) as f64 / 2.0;
    for i in p.saturating_sub(1)..v.len() {
        if i + 1 < p {
            continue;
        }
        let mut s = 0.0;
        for j in 0..p {
            s += v[i + 1 - p + j] * (j + 1) as f64;
        }
        out[i] = s / den;
    }
    out
}

/// Wilder's moving average, "SMMA (RMA)" in TradingView (`ta.rma`): seeded
/// with the SMA, then 1/p of each new value.
pub fn rma_s(v: &[f64], p: usize) -> Vec<f64> {
    let mut out = vec![NAN; v.len()];
    if p == 0 || v.len() < p {
        return out;
    }
    let mut e = v[..p].iter().sum::<f64>() / p as f64;
    out[p - 1] = e;
    for i in p..v.len() {
        e = (e * (p as f64 - 1.0) + v[i]) / p as f64;
        out[i] = e;
    }
    out
}

/// Volume-weighted moving average (`ta.vwma`). On charts without volume
/// (indexes, two-coin ratios) it is the plain SMA.
pub fn vwma_s(v: &[f64], vol: &[f64], p: usize) -> Vec<f64> {
    let mut out = sma_s(v, p);
    if p == 0 || vol.len() != v.len() {
        return out;
    }
    for i in p.saturating_sub(1)..v.len() {
        if i + 1 < p {
            continue;
        }
        let (mut a, mut b) = (0.0, 0.0);
        for j in i + 1 - p..=i {
            a += v[j] * vol[j];
            b += vol[j];
        }
        if b > 0.0 {
            out[i] = a / b;
        }
    }
    out
}

/// Apply `f` to the part of `v` after its leading NaNs.
fn after_nan(v: &[f64], f: impl Fn(&[f64]) -> Vec<f64>) -> Vec<f64> {
    let mut out = vec![NAN; v.len()];
    if let Some(s) = v.iter().position(|x| !x.is_nan()) {
        for (j, x) in f(&v[s..]).into_iter().enumerate() {
            out[s + j] = x;
        }
    }
    out
}

/// Hull moving average (`ta.hma`).
pub fn hma_s(v: &[f64], p: usize) -> Vec<f64> {
    let p = p.max(2);
    let (a, b) = (wma_s(v, p / 2), wma_s(v, p));
    let d: Vec<f64> = a.iter().zip(&b).map(|(x, y)| 2.0 * x - y).collect();
    after_nan(&d, |x| wma_s(x, ((p as f64).sqrt().floor() as usize).max(1)))
}

/// The moving-average types the form offers, by their TradingView names.
pub const MA_KINDS: [&str; 6] = ["ema", "sma", "wma", "hma", "vwma", "rma"];

/// Any of `MA_KINDS`; an unknown name is the EMA.
pub fn ma_s(kind: &str, v: &[f64], vol: &[f64], p: usize) -> Vec<f64> {
    match kind {
        "sma" => sma_s(v, p),
        "wma" => wma_s(v, p),
        "hma" => hma_s(v, p),
        "vwma" => vwma_s(v, vol, p),
        "rma" => rma_s(v, p),
        _ => ema_s(v, p),
    }
}

/// Candles a moving average needs before its value settles (to within a
/// tiny fraction of one computed on the full history, as TradingView does).
pub fn ma_warmup(kind: &str, p: usize) -> usize {
    match kind {
        "sma" | "wma" | "vwma" => p + 2,
        "hma" => p + (p as f64).sqrt() as usize + 3,
        "rma" => (p * 8).max(80),
        _ => (p * 5).max(80),
    }
}

/// The price a line is drawn from (TradingView's "Source").
pub const SOURCES: [&str; 7] = ["close", "open", "high", "low", "hl2", "hlc3", "ohlc4"];

pub fn source(c: &[Candle], s: &str) -> Vec<f64> {
    c.iter()
        .map(|x| match s {
            "open" => x.o,
            "high" => x.h,
            "low" => x.l,
            "hl2" => (x.h + x.l) / 2.0,
            "hlc3" => (x.h + x.l + x.c) / 3.0,
            "ohlc4" => (x.o + x.h + x.l + x.c) / 4.0,
            _ => x.c,
        })
        .collect()
}

pub struct Dmi {
    pub plus: Vec<f64>,
    pub minus: Vec<f64>,
    pub adx: Vec<f64>,
}

/// ADX and the directional lines, as TradingView's `ta.dmi(diLen, adxSmoothing)`.
pub fn dmi_s(c: &[Candle], di_len: usize, smooth: usize) -> Dmi {
    let n = c.len();
    let (mut plus, mut minus, mut adx) = (vec![NAN; n], vec![NAN; n], vec![NAN; n]);
    if n < 3 || di_len == 0 || smooth == 0 {
        return Dmi { plus, minus, adx };
    }
    let (mut tr, mut pdm, mut mdm) = (Vec::with_capacity(n - 1), Vec::with_capacity(n - 1), Vec::with_capacity(n - 1));
    for i in 1..n {
        let up = c[i].h - c[i - 1].h;
        let down = c[i - 1].l - c[i].l;
        pdm.push(if up > down && up > 0.0 { up } else { 0.0 });
        mdm.push(if down > up && down > 0.0 { down } else { 0.0 });
        tr.push((c[i].h - c[i].l).max((c[i].h - c[i - 1].c).abs()).max((c[i].l - c[i - 1].c).abs()));
    }
    let (t, p, m) = (rma_s(&tr, di_len), rma_s(&pdm, di_len), rma_s(&mdm, di_len));
    let mut dx = vec![NAN; n - 1];
    for j in 0..n - 1 {
        if t[j].is_nan() || t[j] <= 0.0 {
            continue;
        }
        let (a, b) = (100.0 * p[j] / t[j], 100.0 * m[j] / t[j]);
        plus[j + 1] = a;
        minus[j + 1] = b;
        let sum = a + b;
        dx[j] = (a - b).abs() / if sum == 0.0 { 1.0 } else { sum };
    }
    for (j, x) in after_nan(&dx, |v| rma_s(v, smooth)).into_iter().enumerate() {
        adx[j + 1] = 100.0 * x;
    }
    Dmi { plus, minus, adx }
}

/// Wilder's RSI.
pub fn rsi_s(cl: &[f64], p: usize) -> Vec<f64> {
    let mut out = vec![NAN; cl.len()];
    if p == 0 || cl.len() <= p {
        return out;
    }
    let (mut g, mut l) = (0.0, 0.0);
    for i in 1..=p {
        let d = cl[i] - cl[i - 1];
        if d > 0.0 { g += d } else { l -= d }
    }
    g /= p as f64;
    l /= p as f64;
    let val = |g: f64, l: f64| if l == 0.0 { 100.0 } else { 100.0 - 100.0 / (1.0 + g / l) };
    out[p] = val(g, l);
    for i in p + 1..cl.len() {
        let d = cl[i] - cl[i - 1];
        g = (g * (p as f64 - 1.0) + d.max(0.0)) / p as f64;
        l = (l * (p as f64 - 1.0) + (-d).max(0.0)) / p as f64;
        out[i] = val(g, l);
    }
    out
}

pub struct Macd {
    pub line: Vec<f64>,
    pub sig: Vec<f64>,
    pub hist: Vec<f64>,
}

pub fn macd_s(cl: &[f64], fast: usize, slow: usize, sig: usize) -> Macd {
    macd_with(cl, fast, slow, sig, "ema", "ema")
}

/// MACD with TradingView's "Oscillator MA type" and "Signal line MA type"
/// (EMA or SMA each).
pub fn macd_with(cl: &[f64], fast: usize, slow: usize, sig: usize, osc: &str, sig_ma: &str) -> Macd {
    let m = |v: &[f64], p| if osc == "sma" { sma_s(v, p) } else { ema_s(v, p) };
    let (a, b) = (m(cl, fast), m(cl, slow));
    let line: Vec<f64> = a.iter().zip(&b).map(|(x, y)| x - y).collect();
    let s = after_nan(&line, |x| if sig_ma == "sma" { sma_s(x, sig) } else { ema_s(x, sig) });
    let hist = line.iter().zip(&s).map(|(x, y)| x - y).collect();
    Macd { line, sig: s, hist }
}

pub struct Bands {
    pub up: Vec<f64>,
    pub lo: Vec<f64>,
    pub bw: Vec<f64>,
}

pub fn boll_s(cl: &[f64], p: usize, m: f64) -> Bands {
    boll_with(cl, &[], p, m, "sma")
}

/// Bollinger Bands with TradingView's "Basis MA type". As in TradingView the
/// width is the standard deviation of the source over `p` candles, whatever
/// the basis.
pub fn boll_with(cl: &[f64], vol: &[f64], p: usize, m: f64, basis: &str) -> Bands {
    let mean = sma_s(cl, p);
    let mid = ma_s(basis, cl, vol, p);
    let (mut up, mut lo, mut bw) = (vec![NAN; cl.len()], vec![NAN; cl.len()], vec![NAN; cl.len()]);
    for i in 0..cl.len() {
        if mid[i].is_nan() || mean[i].is_nan() {
            continue;
        }
        let var = cl[i + 1 - p..=i].iter().map(|x| (x - mean[i]).powi(2)).sum::<f64>() / p as f64;
        let sd = var.sqrt();
        up[i] = mid[i] + m * sd;
        lo[i] = mid[i] - m * sd;
        bw[i] = 4.0 * sd / mid[i];
    }
    Bands { up, lo, bw }
}

/// k × ATR(14) as a percent of the last close, averaged with a simple mean.
pub fn atr_pct(c: &[Candle], k: f64) -> Option<f64> {
    atr_pct_with(c, k, 14, "sma")
}

/// k × ATR as a percent of the last close. `ma` is TradingView's ATR
/// "Smoothing": rma (its default), sma, ema or wma.
pub fn atr_pct_with(c: &[Candle], k: f64, len: usize, ma: &str) -> Option<f64> {
    let n = c.len();
    if len == 0 || n < len + 2 {
        return None;
    }
    let tr: Vec<f64> = (0..n)
        .map(|i| if i == 0 { c[0].h - c[0].l } else { (c[i].h - c[i].l).max((c[i].h - c[i - 1].c).abs()).max((c[i].l - c[i - 1].c).abs()) })
        .collect();
    // The first true range has no previous close; leave it out, as the old
    // simple average did.
    let a = *ma_s(ma, &tr[1..], &[], len).last()?;
    if a.is_nan() {
        return None;
    }
    Some(k * a / c[n - 1].c * 100.0)
}

/// Candles to fetch for an ATR stop.
pub fn atr_need(len: usize, ma: &str) -> usize {
    (ma_warmup(ma, len) + 2).max(40)
}

fn pivots_low(c: &[Candle], from: isize, to: isize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut j = from.max(2);
    while j <= to - 2 {
        let u = j as usize;
        let l = c[u].l;
        if l < c[u - 1].l && l < c[u - 2].l && l <= c[u + 1].l && l <= c[u + 2].l {
            out.push(u);
        }
        j += 1;
    }
    out
}

fn pct(x: f64) -> String {
    // Two decimals near zero, so "just below" never reads as "-0.0%".
    if x.abs() < 1.0 {
        format!("{}{:.2}%", if x >= 0.0 { "+" } else { "" }, x)
    } else {
        format!("{}{:.1}%", if x >= 0.0 { "+" } else { "" }, x)
    }
}

// ---------------------------------------------------------------- conditions

#[derive(Clone, Debug, Serialize)]
pub struct Res {
    pub pass: bool,
    pub val: String,
}

fn res(pass: bool, val: impl Into<String>) -> Res {
    Res { pass, val: val.into() }
}

/// Closed candles a rule needs before it can be judged.
pub fn warmup(r: &Rule) -> usize {
    let n = match r.kind.as_str() {
        "rsi" => (r.int("period", 14) * 10).max(80),
        "ema_cross" => ma_warmup(&r.s("ma", "ema"), r.int("slow", 50)).max(ma_warmup(&r.s("ma", "ema"), r.int("fast", 20))),
        "price_ema" => ma_warmup(&r.s("ma", "ema"), r.int("period", 50)),
        "macd" => ma_warmup(&r.s("osc_ma", "ema"), r.int("slow", 26)) + ma_warmup(&r.s("sig_ma", "ema"), r.int("signal", 9)),
        "bollinger" => ma_warmup(&r.s("basis", "sma"), r.int("period", 20)) + if r.s("op", "") == "squeeze" { r.int("sq_n", 50) + 2 } else { 2 },
        "adx" => ma_warmup("rma", r.int("len", 14)) + ma_warmup("rma", r.int("smooth", 14)),
        "ma_slope" => ma_warmup(&r.s("ma", "ema"), r.int("period", 21)) + r.int("n", 10),
        "volume" => r.int("period", 20) + 2,
        "breakout" | "breakdown" => r.int("n", 20) + 2,
        "higher_lows" | "lower_highs" | "double_bottom" | "double_top" => r.int("n", 30) + 4,
        "bull_flag" | "bear_flag" => r.int("pole", 8) + r.int("flag", 6) + 3,
        "hammer" | "shooting_star" => r.int("drop", 5) + 3,
        _ => 3,
    };
    n.clamp(10, 2500) + 2
}

fn mirror_of(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "breakdown" => "breakout",
        "lower_highs" => "higher_lows",
        "double_top" => "double_bottom",
        "bear_flag" => "bull_flag",
        "bear_engulfing" => "engulfing",
        "shooting_star" => "hammer",
        _ => return None,
    })
}

/// Judge one rule on the last candle of `c` (already trimmed to what may be
/// looked at).
pub fn judge(r: &Rule, c: &[Candle]) -> Res {
    if c.len() < warmup(r) {
        return res(false, format!("not enough history ({} of {} candles)", c.len(), warmup(r)));
    }
    if let Some(base) = mirror_of(&r.kind) {
        // Bearish patterns are the bullish ones on the inverted chart.
        let inv: Vec<Candle> = c.iter().map(|x| Candle { t: x.t, o: 1.0 / x.o, h: 1.0 / x.l, l: 1.0 / x.h, c: 1.0 / x.c, v: x.v }).collect();
        let mut m = r.clone();
        m.kind = base.to_string();
        let out = judge_base(&m, &inv);
        return res(out.pass, if out.pass { "pattern found".to_string() } else { "no pattern".to_string() });
    }
    judge_base(r, c)
}

fn judge_base(r: &Rule, c: &[Candle]) -> Res {
    let i = c.len() - 1;
    let cl: Vec<f64> = c.iter().map(|x| x.c).collect();
    let vol: Vec<f64> = c.iter().map(|x| x.v).collect();
    // TradingView's "Source": the price the indicator is computed from.
    let sv = source(c, &r.s("source", "close"));
    let op = r.s("op", "above");
    match r.kind.as_str() {
        "rsi" => {
            let s = rsi_s(&sv, r.int("period", 14));
            let (v, u, lvl) = (s[i], s[i - 1], r.num("value", 50.0));
            let pass = match op.as_str() {
                "above" => v > lvl,
                "below" => v < lvl,
                "crosses_above" => u <= lvl && v > lvl,
                _ => u >= lvl && v < lvl,
            };
            res(pass, format!("RSI {v:.1} (was {u:.1})"))
        }
        "ema_cross" => {
            let kind = r.s("ma", "ema");
            let (fp, sp) = (r.int("fast", 20), r.int("slow", 50));
            let (f, s) = (ma_s(&kind, &sv, &vol, fp), ma_s(&kind, &sv, &vol, sp));
            // Distance between the two lines, in % of the slow one; "above"
            // and "below" can ask for a minimum gap, "within" for a maximum.
            let gap = r.num("gap", 0.0).max(0.0);
            let d = (f[i] / s[i] - 1.0) * 100.0;
            let pass = match op.as_str() {
                "above" => f[i] > s[i] && d >= gap,
                "below" => f[i] < s[i] && -d >= gap,
                "within" => d.abs() <= gap,
                "crosses_above" => f[i - 1] <= s[i - 1] && f[i] > s[i],
                _ => f[i - 1] >= s[i - 1] && f[i] < s[i],
            };
            let t = kind.to_uppercase();
            res(pass, format!("{t}{fp} {} vs {t}{sp}", pct((f[i] / s[i] - 1.0) * 100.0)))
        }
        "price_ema" => {
            let kind = r.s("ma", "ema");
            let p = r.int("period", 50);
            let e = ma_s(&kind, &sv, &vol, p);
            let d = (cl[i] / e[i] - 1.0) * 100.0;
            let gap = r.num("gap", 0.0).max(0.0);
            res(if op == "above" { d > 0.0 && d >= gap } else { d < 0.0 && -d >= gap }, format!("close {} vs {}{p}", pct(d), kind.to_uppercase()))
        }
        "macd" => {
            let m = macd_with(&sv, r.int("fast", 12), r.int("slow", 26), r.int("signal", 9), &r.s("osc_ma", "ema"), &r.s("sig_ma", "ema"));
            let (h, hp) = (m.hist[i], m.hist[i - 1]);
            let pass = match op.as_str() {
                "hist_turns_up" => hp <= 0.0 && h > 0.0,
                "hist_turns_down" => hp >= 0.0 && h < 0.0,
                "above_signal" => m.line[i] > m.sig[i],
                _ => m.line[i] < m.sig[i],
            };
            res(pass, format!("histogram {:.1} bp, was {:.1}", h / cl[i] * 1e4, hp / cl[i] * 1e4))
        }
        "bollinger" => {
            let b = boll_with(&sv, &vol, r.int("period", 20), r.num("mult", 2.0), &r.s("basis", "sma"));
            match op.as_str() {
                "squeeze" => {
                    let sq = r.int("sq_n", 50).clamp(10, 200);
                    let mn = b.bw[i + 1 - sq..=i].iter().filter(|x| !x.is_nan()).fold(f64::INFINITY, |a, &x| a.min(x));
                    res(b.bw[i] <= mn * 1.08, format!("width {:.1}%, {sq}-candle low {:.1}%", b.bw[i] * 100.0, mn * 100.0))
                }
                "below_lower" => res(cl[i] < b.lo[i], format!("close {} vs lower band", pct((cl[i] / b.lo[i] - 1.0) * 100.0))),
                _ => res(cl[i] > b.up[i], format!("close {} vs upper band", pct((cl[i] / b.up[i] - 1.0) * 100.0))),
            }
        }
        "adx" => {
            let m = dmi_s(c, r.int("len", 14), r.int("smooth", 14));
            let (a, pl, mi) = (m.adx[i], m.plus[i], m.minus[i]);
            if a.is_nan() || pl.is_nan() {
                return res(false, "not enough history");
            }
            let lvl = r.num("value", 25.0);
            let pass = match op.as_str() {
                "adx_below" => a < lvl,
                "di_bull" => pl > mi,
                "di_bear" => mi > pl,
                _ => a > lvl,
            };
            res(pass, format!("ADX {a:.1}, +DI {pl:.1}, -DI {mi:.1}"))
        }
        "ma_slope" => {
            let kind = r.s("ma", "ema");
            let (p, n) = (r.int("period", 21), r.int("n", 10));
            let m = ma_s(&kind, &sv, &vol, p);
            if i < n || m[i - n].is_nan() || m[i].is_nan() {
                return res(false, "not enough history");
            }
            let sl = (m[i] / m[i - n] - 1.0) * 100.0;
            let v = r.num("value", 1.0);
            res(if op == "falling" { sl < -v } else { sl > v }, format!("{}{p} {} over {n} candles", kind.to_uppercase(), pct(sl)))
        }
        "volume" => {
            let p = r.int("period", 20);
            let s: f64 = c[i - p..i].iter().map(|x| x.v).sum();
            if s <= 0.0 {
                return res(false, "this chart has no volume");
            }
            let ratio = c[i].v / (s / p as f64) * 100.0;
            res(ratio >= r.num("value", 150.0), format!("volume {ratio:.0}% of average"))
        }
        "breakout" => {
            let n = r.int("n", 20);
            let hh = c[i - n..i].iter().fold(f64::NEG_INFINITY, |a, x| a.max(x.h));
            res(c[i].c > hh, format!("close {} vs {n}-candle high", pct((c[i].c / hh - 1.0) * 100.0)))
        }
        "higher_lows" => {
            let (n, count) = (r.int("n", 30), r.int("count", 3));
            let all = pivots_low(c, i as isize - n as isize, i as isize);
            let pv = &all[all.len().saturating_sub(count)..];
            let ok = pv.len() == count && pv.windows(2).all(|w| c[w[1]].l > c[w[0]].l);
            res(ok, if pv.len() < count { format!("{} swing lows found", pv.len()) } else if ok { format!("{count} rising lows") } else { "lows not rising".into() })
        }
        "double_bottom" => {
            let (n, tol) = (r.int("n", 40), r.num("tol", 3.0));
            let pv = pivots_low(c, i as isize - n as isize, i as isize - 3);
            let win_low = c[i - n..i].iter().fold(f64::INFINITY, |a, x| a.min(x.l));
            let mut best: Option<f64> = None;
            for a in 0..pv.len() {
                for b in a + 1..pv.len() {
                    let (pa, pb) = (pv[a], pv[b]);
                    if pb - pa < 5 {
                        continue;
                    }
                    let (la, lb) = (c[pa].l, c[pb].l);
                    if (la - lb).abs() / la.min(lb) * 100.0 > tol || la.min(lb) > win_low * (1.0 + tol / 100.0) {
                        continue;
                    }
                    best = Some(c[pa..=pb].iter().fold(f64::NEG_INFINITY, |m, x| m.max(x.h)));
                }
            }
            match best {
                None => res(false, "no matching pair of lows"),
                Some(neck) => res(c[i].c > neck, format!("close {} vs neckline", pct((c[i].c / neck - 1.0) * 100.0))),
            }
        }
        "bull_flag" => {
            let (pole, flag, gain_min) = (r.int("pole", 8), r.int("flag", 6), r.num("gain", 6.0));
            let f0 = i - flag;
            let p0 = f0 - pole;
            let gain = (c[f0 - 1].c / c[p0].o - 1.0) * 100.0;
            let fh = c[f0..i].iter().fold(f64::NEG_INFINITY, |a, x| a.max(x.h));
            let fl = c[f0..i].iter().fold(f64::INFINITY, |a, x| a.min(x.l));
            let rg = (fh / fl - 1.0) * 100.0;
            res(gain >= gain_min && rg <= gain / 2.0 && c[i].c > fh, format!("pole {}, flag range {rg:.1}%", pct(gain)))
        }
        "engulfing" => {
            let (a, b) = (c[i - 1], c[i]);
            let ok = a.c < a.o && b.c > b.o && b.o <= a.c && b.c >= a.o;
            res(ok, if ok { "green body covers the red one" } else { "last two candles don't match" })
        }
        "hammer" => {
            let b = c[i];
            let body = (b.c - b.o).abs();
            let lower = b.o.min(b.c) - b.l;
            let upper = b.h - b.o.max(b.c);
            let drop = r.int("drop", 5);
            let fell = c[i - 1].c < c[i - 1 - drop].c;
            let ok = lower >= 2.0 * body && upper <= body.max((b.h - b.l) * 0.15) && fell;
            res(ok, format!("lower wick {:.1}Ã— body{}", if body > 0.0 { lower / body } else { 99.0 }, if fell { "" } else { ", no prior drop" }))
        }
        _ => res(false, "unknown signal"),
    }
}

// ---------------------------------------------------------------- charts

/// The chart a rule reads, resolved for one traded coin.
pub fn resolve(src: &str, sym: &str) -> String {
    if src == "self" { format!("{sym}/USD") } else { src.to_string() }
}

/// Candles for any chart a rule can name: a coin, two coins compared, or a
/// market index built from the top coins.
pub async fn chart(api: &Client, src: &str, tf: u32, need: usize, live: bool) -> Result<Vec<Candle>, String> {
    if let Some(c) = src.strip_suffix("/USD") {
        return api.candles(c, tf, need, live).await;
    }
    if INDEXES.contains(&src) {
        return index(api, src, tf, need, live).await;
    }
    let (a, b) = src.split_once('/').ok_or_else(|| format!("unknown chart {src}"))?;
    let (ca, cb) = (api.candles(a, tf, need, live).await?, api.candles(b, tf, need, live).await?);
    let by_t: HashMap<i64, Candle> = cb.into_iter().map(|x| (x.t, x)).collect();
    Ok(ca
        .into_iter()
        .filter_map(|x| {
            let y = by_t.get(&x.t)?;
            let (o, c) = (x.o / y.o, x.c / y.c);
            Some(Candle { t: x.t, o, c, h: o.max(c), l: o.min(c), v: 0.0 })
        })
        .collect())
}

const STABLES: [&str; 8] = ["USDT", "USDC", "DAI", "USDE", "FDUSD", "USDS", "PYUSD", "TUSD"];

/// TOTAL, TOTAL2, BTC.D and USDT.D, approximated from the largest coins that
/// trade on Hyperliquid, scaled so the latest value matches CoinGecko's
/// whole-market cap. Directions (above/below a moving average) are reliable;
/// the absolute level will not match TradingView exactly.
async fn index(api: &Client, name: &str, tf: u32, need: usize, live: bool) -> Result<Vec<Candle>, String> {
    let sup = api.supply().await?;
    let markets = api.markets().await?;
    let listed: Vec<String> = sup
        .order
        .iter()
        .filter(|s| !STABLES.contains(&s.as_str()) && markets.iter().any(|m| &m.coin == *s))
        .take(10)
        .cloned()
        .collect();
    if !listed.iter().any(|s| s == "BTC") {
        return Err("BTC is missing from the market index".into());
    }
    let mut series: Vec<(f64, Vec<Candle>)> = Vec::new();
    for s in &listed {
        if let Ok(c) = api.candles(s, tf, need, live).await {
            series.push((sup.supply[s], c));
        }
    }
    let btc_i = listed.iter().position(|s| s == "BTC").unwrap_or(0);
    let btc = series.get(btc_i).map(|x| x.1.clone()).unwrap_or_default();
    let maps: Vec<(f64, HashMap<i64, Candle>)> = series.iter().map(|(s, c)| (*s, c.iter().map(|x| (x.t, *x)).collect())).collect();
    let mut sums: Vec<(i64, [f64; 5], f64)> = Vec::new();
    for b in &btc {
        let mut acc = [0.0; 5];
        let mut ok = true;
        for (s, m) in &maps {
            match m.get(&b.t) {
                Some(x) => {
                    acc[0] += s * x.o;
                    acc[1] += s * x.h;
                    acc[2] += s * x.l;
                    acc[3] += s * x.c;
                    acc[4] += x.v * x.c;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            sums.push((b.t, acc, sup.supply["BTC"] * b.c));
        }
    }
    let last = sums.last().ok_or("no overlapping candles for the market index")?;
    let scale = sup.total_cap / last.1[3];
    let btc_by_t: HashMap<i64, Candle> = btc.iter().map(|x| (x.t, *x)).collect();
    let bs = sup.supply["BTC"];
    Ok(sums
        .iter()
        .map(|(t, a, _)| {
            let tot = [a[0] * scale, a[1] * scale, a[2] * scale, a[3] * scale];
            let b = btc_by_t[t];
            let (o, c) = match name {
                "TOTAL" => return Candle { t: *t, o: tot[0], h: tot[1], l: tot[2], c: tot[3], v: a[4] },
                "TOTAL2" => (tot[0] - bs * b.o, tot[3] - bs * b.c),
                "BTC.D" => (bs * b.o / tot[0] * 100.0, bs * b.c / tot[3] * 100.0),
                _ => (sup.usdt_cap / tot[0] * 100.0, sup.usdt_cap / tot[3] * 100.0),
            };
            Candle { t: *t, o, c, h: o.max(c), l: o.min(c), v: if name == "TOTAL2" { a[4] } else { 0.0 } }
        })
        .collect())
}

/// Candles a rule may look at now: closed ones only, unless it is checked live.
fn visible(mut c: Vec<Candle>, tf: u32, live: bool) -> Vec<Candle> {
    let now = now_ms();
    if !live {
        while c.last().map(|x| x.t + tf as i64 * 60_000 > now).unwrap_or(false) {
            c.pop();
        }
    }
    c
}

#[derive(Clone, Debug, Serialize)]
pub struct RuleOut {
    pub id: i64,
    pub chart: String,
    pub pass: bool,
    pub val: String,
}

pub async fn eval_rule(api: &Client, r: &Rule, sym: &str) -> RuleOut {
    let src = resolve(&r.src, sym);
    let live = r.when == When::Live;
    let need = warmup(r) + r.within as usize + 2;
    let out = match chart(api, &src, r.tf, need, live).await {
        Err(e) => res(false, format!("no data: {e}")),
        Ok(c) => {
            let c = visible(c, r.tf, live);
            let mut x = judge(r, &c);
            if r.when == When::Within && !x.pass {
                for k in 1..r.within.max(2) as usize {
                    if c.len() <= k {
                        break;
                    }
                    let y = judge(r, &c[..c.len() - k]);
                    if y.pass {
                        x = res(true, format!("{} Â· true {k} candle{} ago", y.val, if k > 1 { "s" } else { "" }));
                        break;
                    }
                }
            }
            x
        }
    };
    RuleOut { id: r.id, chart: src, pass: out.pass, val: out.val }
}

/// How much a coin rose (or fell) against BTC over 7 days, percent.
pub async fn strength(api: &Client, coin: &str) -> f64 {
    if coin == "BTC" {
        return 0.0;
    }
    let ret = |c: Vec<Candle>| -> Option<f64> {
        let c = visible(c, 240, false);
        let n = c.len();
        (n > 43).then(|| c[n - 1].c / c[n - 43].c - 1.0)
    };
    let a = api.candles(coin, 240, 60, false).await.ok().and_then(ret);
    let b = api.candles("BTC", 240, 60, false).await.ok().and_then(ret);
    match (a, b) {
        (Some(a), Some(b)) => (a - b) * 100.0,
        _ => 0.0,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PerCoin {
    pub coin: String,
    pub results: Vec<RuleOut>,
    pub exits: Vec<RuleOut>,
    pub passed: usize,
    pub total: usize,
    pub need: usize,
    pub hit: bool,
    pub ok: bool,
    pub thin: bool,
    pub strength: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Order {
    pub coin: String,
    pub side: Side,
    pub weight_pct: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SetupOut {
    pub per: Vec<PerCoin>,
    pub filt: Vec<RuleOut>,
    pub filt_ok: bool,
    pub orders: Vec<Order>,
    /// Screener: every coin that may be bought, best first (not cut to
    /// `max_open`), so the engine can skip coins it already holds and still
    /// fill the free slots with the next best.
    pub ranked: Vec<Order>,
}

/// Evaluate one setup now. `notional` is the full position size (margin Ã—
/// leverage); a screened coin whose volume cap is smaller is "thin" and is
/// never opened.
pub async fn evaluate_setup(api: &Client, s: &Setup, notional: f64, markets: &[Market], with_exits: bool) -> SetupOut {
    let targets: Vec<String> = if s.mode == Mode::Screen { s.markets.clone() } else { vec![s.legs[0].coin.clone()] };
    let mut filt = Vec::new();
    if s.mode == Mode::Screen {
        for r in &s.filters {
            filt.push(eval_rule(api, r, &targets[0]).await);
        }
    }
    let filt_ok = filt.iter().all(|x| x.pass);
    let mut per = Vec::new();
    for sym in &targets {
        let mut results = Vec::new();
        for r in &s.rules {
            results.push(eval_rule(api, r, sym).await);
        }
        let mut exits = Vec::new();
        if with_exits && s.mode != Mode::Screen {
            for r in &s.exit.rules {
                exits.push(eval_rule(api, r, sym).await);
            }
        }
        let passed = results.iter().filter(|x| x.pass).count();
        let total = results.len();
        let need = s.need();
        // An AI screener with no rules: every coin goes to the AI.
        let hit = (total > 0 && passed >= need) || (total == 0 && s.ai_pick.is_some());
        let mk = markets.iter().find(|m| &m.coin == sym);
        let thin = s.mode == Mode::Screen && mk.map(|m| m.max_trade_usd < notional).unwrap_or(true);
        // Ranking is only needed among coins that pass: skip the extra
        // request for the rest.
        let strength = if s.mode == Mode::Screen && hit && filt_ok { strength(api, sym).await } else { 0.0 };
        per.push(PerCoin { coin: sym.clone(), results, exits, passed, total, need, hit, ok: hit && filt_ok, thin, strength });
    }
    let mut orders = Vec::new();
    let mut ranked = Vec::new();
    match s.mode {
        Mode::Screen => {
            let dir = s.side().sign();
            let mut fire: Vec<&PerCoin> = per.iter().filter(|x| x.ok && !x.thin).collect();
            if s.ai_pick.is_some() {
                // The AI may go either way: the biggest movers against BTC first.
                fire.sort_by(|a, b| b.strength.abs().partial_cmp(&a.strength.abs()).unwrap_or(std::cmp::Ordering::Equal));
            } else {
                fire.sort_by(|a, b| (dir * (b.strength - a.strength)).partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal));
            }
            for x in &fire {
                ranked.push(Order { coin: x.coin.clone(), side: s.side(), weight_pct: 100.0 });
            }
            if s.max_open > 0 {
                fire.truncate(s.max_open as usize);
            }
            for x in fire {
                orders.push(Order { coin: x.coin.clone(), side: s.side(), weight_pct: 100.0 });
            }
        }
        _ => {
            if per.first().map(|x| x.ok).unwrap_or(false) {
                for l in &s.legs {
                    orders.push(Order { coin: l.coin.clone(), side: l.side, weight_pct: if s.mode == Mode::Pair { l.weight_pct } else { 100.0 } });
                }
            }
        }
    }
    SetupOut { per, filt, filt_ok, orders, ranked }
}
