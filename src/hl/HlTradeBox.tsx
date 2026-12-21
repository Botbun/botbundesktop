// The trade box: hand orders on Hyperliquid, perps and spot. Used in the
// side panel (in place of the old Swap box) and beside the chart on a
// market page. Orders go through `hl_trade_place`; every new perp position
// gets a stop on the exchange, leverage stays 1x–3x, and the per-trade
// limit applies (the mainnet one on mainnet).
import { useEffect, useMemo, useState } from "react";
import { invoke } from "../invoke";
import { fmtPx, lastStatus, levSteps, liveStatus, MAXLEV_EVENT, usd } from "./model";
import "./hl.css";

type Net = "testnet" | "mainnet";
type Mkt = "perp" | "spot";
type Kind = "market" | "limit" | "pro";
type Pro = "stop_market" | "stop_limit" | "scale" | "twap";
type PerpM = { coin: string; asset: number; sz_decimals: number; max_leverage: number; mid: number };
type SpotM = { name: string; base: string; coin: string; asset: number; sz_decimals: number; mid: number; volume_24h: number };
type Pos = { coin: string; side: "long" | "short"; size: number; entry_px: number; mark_px: number; pnl: number; liq_px: number | null; leverage: number; margin: number };
type Ord = { coin: string; side: string; px: number; sz: number; oid: number; kind: string; trigger_px: number | null; reduce_only: boolean };
type Status = { network: string; error?: string | null; account: string | null; approval: { name: string } | null; fee_ok?: boolean | null; trade_free: number; unified: boolean; positions: Pos[]; orders: Ord[] };
type Bal = { coin: string; total: number; hold: number };

const NET_KEY = "hl:account-net";
const COIN_EVENT = "hl:trade-coin";
const readNet = (): Net => { try { return localStorage.getItem(NET_KEY) === "mainnet" ? "mainnet" : "testnet"; } catch { return "testnet"; } };
const readCoin = () => { try { return localStorage.getItem("hl:trade-coin") || "BTC"; } catch { return "BTC"; } };

/// Tell the side panel's trade box which coin the market page shows.
export function followCoin(coin: string) {
  try { localStorage.setItem("hl:trade-coin", coin); } catch { /* not remembered */ }
  window.dispatchEvent(new CustomEvent(COIN_EVENT, { detail: coin }));
}

const PRO_LABEL: Record<Pro, string> = { stop_market: "Stop market", stop_limit: "Stop limit", scale: "Scale", twap: "TWAP" };
const TIFS: [string, string][] = [["Gtc", "Good till cancelled"], ["Ioc", "Fill now or cancel"], ["Alo", "Post only (maker)"]];

export default function HlTradeBox({ coin: fixedCoin, onWallet }: { coin?: string; onWallet?: () => void }) {
  const [net, setNetRaw] = useState<Net>(readNet);
  const [mkt, setMkt] = useState<Mkt>("perp");
  const [coin, setCoin] = useState(fixedCoin ?? readCoin());
  const [spotName, setSpotName] = useState("HYPE/USDC");
  const [side, setSide] = useState<"buy" | "sell">("buy");
  const [kind, setKind] = useState<Kind>("market");
  const [pro, setPro] = useState<Pro>("stop_market");
  const [lev, setLev] = useState(2);
  const [cross, setCross] = useState(false);
  const [unit, setUnit] = useState<"usd" | "coin">("usd");
  const [size, setSize] = useState(10);
  const [limitPx, setLimitPx] = useState(0);
  const [triggerPx, setTriggerPx] = useState(0);
  const [tif, setTif] = useState("Gtc");
  const [reduce, setReduce] = useState(false);
  const [sl, setSl] = useState(10);
  const [useTp, setUseTp] = useState(true);
  const [tp, setTp] = useState(20);
  const [scaleFrom, setScaleFrom] = useState(0);
  const [scaleTo, setScaleTo] = useState(0);
  const [scaleN, setScaleN] = useState(5);
  const [twapMin, setTwapMin] = useState(30);
  const [twapRand, setTwapRand] = useState(false);
  const [perps, setPerps] = useState<PerpM[]>([]);
  const [spots, setSpots] = useState<SpotM[]>([]);
  const [st, setSt] = useState<Status | null>(() => lastStatus<Status>(readNet()));
  const [bals, setBals] = useState<Bal[]>([]);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; lines: string[] } | null>(null);
  const [twaps, setTwaps] = useState<{ coin: string; id: number }[]>([]);
  const [maxLev, setMaxLev] = useState(3);
  useEffect(() => {
    const load = () => invoke<number>("hl_hand_max_leverage").then(setMaxLev).catch(() => {});
    load();
    window.addEventListener(MAXLEV_EVENT, load);
    return () => window.removeEventListener(MAXLEV_EVENT, load);
  }, []);

  const main = net === "mainnet";
  const spot = mkt === "spot";
  const setNet = (n: Net) => { setNetRaw(n); setSt(lastStatus<Status>(n)); setMsg(null); setConfirm(false); try { localStorage.setItem(NET_KEY, n); } catch { /* fine */ } };

  // Follow the market page's coin (side panel only).
  useEffect(() => {
    if (fixedCoin) { setCoin(fixedCoin); return; }
    const on = (e: Event) => { const c = (e as CustomEvent<string>).detail; if (c) { setCoin(c); setMkt("perp"); } };
    window.addEventListener(COIN_EVENT, on);
    return () => window.removeEventListener(COIN_EVENT, on);
  }, [fixedCoin]);

  useEffect(() => {
    let live = true;
    const load = () => {
      invoke<{ perps: PerpM[]; spot: SpotM[] }>("hl_trade_markets", { net, withSpot: mkt === "spot" }).then((m) => { if (live) { setPerps(m.perps); if (mkt === "spot") setSpots(m.spot); } }).catch(() => {});
    };
    load();
    const t = window.setInterval(load, 60_000);
    return () => { live = false; window.clearInterval(t); };
  }, [net, mkt]);
  const [feeBusy, setFeeBusy] = useState(false);
  const approveFee = async () => {
    setFeeBusy(true); setMsg(null);
    try { await invoke<number>("hl_builder_approve", { net }); } catch (e) { setMsg({ ok: false, lines: [String(e)] }); } finally { setFeeBusy(false); loadAcct(); }
  };
  const loadAcct = () => {
    liveStatus<Status>(net).then((x) => { if (x.network === net && (!x.error || !st)) setSt(x); }).catch(() => {});
    invoke<Bal[]>("hl_spot_balances", { net }).then(setBals).catch(() => setBals([]));
  };
  useEffect(() => {
    loadAcct();
    const t = window.setInterval(loadAcct, 8_000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [net]);
  useEffect(() => { setConfirm(false); }, [net, mkt, coin, spotName, side, kind, pro, size, lev]);

  const pm = perps.find((m) => m.coin === coin);
  const sm = spots.find((m) => m.name === spotName);
  const mid = spot ? sm?.mid ?? 0 : pm?.mid ?? 0;
  const base = spot ? sm?.base ?? "" : coin;
  const wireCoin = spot ? sm?.coin ?? "" : coin;
  const levCap = Math.max(1, Math.min(maxLev, pm?.max_leverage ?? maxLev));
  const levNow = spot ? 1 : Math.min(lev, levCap);
  // Stops in % of margin that the exchange checks allow at this leverage:
  // 0.3% of price at least, and well clear of liquidation.
  const slMin = +(0.3 * levNow).toFixed(1);
  const slMax = Math.floor(Math.min(50, (1 / levNow - 0.01) * 100 * 0.6) * levNow * 10) / 10;
  const connected = !!(st?.account && st?.approval);
  const holding = bals.find((b) => b.coin === base);
  const usdcSpot = bals.find((b) => b.coin === "USDC");
  const avail = spot ? (side === "buy" ? (st?.unified ? st.trade_free : Math.max(0, (usdcSpot?.total ?? 0) - (usdcSpot?.hold ?? 0))) : Math.max(0, (holding?.total ?? 0) - (holding?.hold ?? 0))) : st?.trade_free ?? 0;
  const proKind = kind === "pro" ? pro : kind;
  const needsLimit = kind === "limit" || (kind === "pro" && pro === "stop_limit");
  const needsTrigger = kind === "pro" && (pro === "stop_market" || pro === "stop_limit");
  const refPx = needsLimit && limitPx > 0 ? limitPx : needsTrigger && triggerPx > 0 ? triggerPx : kind === "pro" && pro === "scale" && scaleFrom > 0 && scaleTo > 0 ? (scaleFrom + scaleTo) / 2 : mid;
  // Size: "usd" is margin for perps and USDC for spot; "coin" is the coin amount.
  const notional = unit === "usd" ? size * levNow : size * refPx;
  const margin = notional / levNow;
  const coinAmt = refPx > 0 ? notional / refPx : 0;
  const opening = !reduce && (!spot || side === "buy");
  const slPricePct = sl / levNow;
  const tpPricePct = tp / levNow;
  const dir = side === "buy" ? 1 : -1;
  const slPx = refPx * (1 - dir * slPricePct / 100);
  const tpPx = refPx * (1 + dir * tpPricePct / 100);
  const liq = !spot && levNow > 1 ? refPx * (1 - dir * (1 / levNow - 0.01)) : null;
  const fee = notional * (spot ? 0.0007 : 0.00045);
  const isTwap = kind === "pro" && pro === "twap";
  const minNeeded = isTwap ? 100 : kind === "pro" && pro === "scale" ? 10 * scaleN : 10;
  const tooSmall = notional < minNeeded;
  const pos = st?.positions.find((p) => p.coin === wireCoin);
  const spotNames = useMemo(() => new Map(spots.map((s) => [s.coin, s.name])), [spots]);
  const myOrders = (st?.orders ?? []).filter((o) => o.coin === wireCoin);

  const pickPct = (p: number) => {
    if (spot && side === "sell") { setUnit("coin"); setSize(+(avail * p / 100).toFixed(sm?.sz_decimals ?? 4)); }
    else { setUnit("usd"); setSize(Math.floor(avail * p / 100 * 100) / 100); }
  };
  const toggleUnit = () => {
    if (unit === "usd") { setUnit("coin"); setSize(+coinAmt.toFixed((spot ? sm?.sz_decimals : pm?.sz_decimals) ?? 4)); }
    else { setUnit("usd"); setSize(+margin.toFixed(2)); }
  };

  const place = async () => {
    if (main && !confirm) { setConfirm(true); return; }
    setConfirm(false); setBusy(true); setMsg(null);
    try {
      const req = {
        market: mkt, coin: spot ? spotName : coin, side,
        size_usd: unit === "usd" ? size : null, size_coin: unit === "coin" ? size : null,
        leverage: levNow, cross: !spot && cross, kind: proKind,
        limit_px: needsLimit ? limitPx || null : null, trigger_px: needsTrigger ? triggerPx || null : null,
        tif: needsLimit || (kind === "pro" && pro === "scale") ? tif : null,
        reduce_only: !spot && reduce,
        stop_pct: !spot && !reduce ? +slPricePct.toFixed(3) : null,
        target_pct: !spot && !reduce && useTp && tp > 0 ? +tpPricePct.toFixed(3) : null,
        scale_from: scaleFrom || null, scale_to: scaleTo || null, scale_n: scaleN,
        twap_minutes: twapMin, twap_random: twapRand,
      };
      const lines = await invoke<string[]>("hl_trade_place", { req, net });
      setMsg({ ok: true, lines });
      const id = lines.map((l) => /TWAP running .*\(id (\d+)\)/.exec(l)?.[1]).find(Boolean);
      if (id) setTwaps((t) => [...t, { coin: wireCoin, id: Number(id) }]);
    } catch (e) { setMsg({ ok: false, lines: [String(e)] }); } finally { setBusy(false); loadAcct(); }
  };
  const act = async (f: () => Promise<unknown>) => { setBusy(true); try { await f(); } catch (e) { setMsg({ ok: false, lines: [String(e)] }); } finally { setBusy(false); loadAcct(); } };

  const sideWord = spot ? (side === "buy" ? "Buy" : "Sell") : side === "buy" ? "Long" : "Short";
  const goLabel = busy ? "Sending…" : !connected ? "Connect first" : tooSmall ? `Minimum ${usd(minNeeded)}${isTwap ? " for TWAP" : kind === "pro" && pro === "scale" ? ` (${scaleN} × $10)` : ""}` : confirm ? `Confirm: ${sideWord} ${usd(notional, 2)} with REAL money` : `${sideWord} ${usd(notional, 2)} ${base}${main ? " · real money" : " · testnet"}`;

  return (
    <div className="htb">
      <div className="htb-top">
        <div className="htb-seg" role="tablist" aria-label="Market type">
          {(["perp", "spot"] as const).map((m) => <button key={m} role="tab" aria-selected={mkt === m} className={mkt === m ? "on" : ""} onClick={() => { setMkt(m); setMsg(null); if (m === "spot" && kind === "pro" && pro !== "twap") setKind("market"); }}>{m === "perp" ? "Perps" : "Spot"}</button>)}
        </div>
        <div className="htb-seg sm" role="tablist" aria-label="Network">
          {(["testnet", "mainnet"] as const).map((n) => <button key={n} role="tab" aria-selected={net === n} className={`${net === n ? "on" : ""} ${n}`} onClick={() => net !== n && setNet(n)}>{n === "testnet" ? "Testnet" : "Mainnet"}</button>)}
        </div>
      </div>

      <label className="htb-coin">
        <span className="htb-sr">Market</span>
        {spot ? (
          <select value={spotName} onChange={(e) => setSpotName(e.target.value)}>
            {!sm && <option value={spotName}>{spotName}</option>}
            {spots.map((s) => <option key={s.coin} value={s.name}>{s.name}</option>)}
          </select>
        ) : (
          <select value={coin} disabled={!!fixedCoin} onChange={(e) => setCoin(e.target.value)}>
            {!pm && <option value={coin}>{coin}-USD</option>}
            {perps.map((p) => <option key={p.coin} value={p.coin}>{p.coin}-USD</option>)}
          </select>
        )}
        <b className="mc-mono">{mid ? fmtPx(mid) : "—"}</b>
      </label>
      {!spot && !pm && perps.length > 0 && <div className="mc-err">{coin} is not a perp market on Hyperliquid {net}.</div>}

      {!st ? (
        <div className="htb-connect"><span className="hl-wait"><i />Reading your Hyperliquid account…</span></div>
      ) : !connected ? (
        <div className="htb-connect">
          <b>Connect Hyperliquid to trade</b>
          <p>One click on the Account page. BotBun's Agent Wallet (made on this PC) can place orders for you but cannot withdraw.</p>
          {onWallet && <button className="mc-btn go" onClick={onWallet}>Open Account</button>}
        </div>
      ) : (
        <>
          {!spot && (
            <div className="htb-row2">
              <button className="htb-chip" onClick={() => setCross(!cross)} title="Cross shares margin across positions; isolated keeps this one's margin separate">{cross ? "Cross" : "Isolated"}</button>
              <label className="htb-lev"><span className="htb-sr">Leverage</span>
                <select value={levNow} onChange={(e) => { const v = Number(e.target.value); setLev(v); setSl((x) => Math.min(Math.max(x, +(0.3 * v).toFixed(1)), Math.floor(Math.min(50, (1 / v - 0.01) * 60) * v))); }}>
                  {levSteps(levCap).map((v) => <option key={v} value={v}>{v}x{v > 3 ? " ⚠" : ""}</option>)}
                </select>
              </label>
            </div>
          )}

          {!spot && levNow > 3 && <div className="htb-warn">{levNow}x: a {(100 / levNow).toFixed(1)}% move against you loses the whole margin. Max is set on the Account page ({maxLev}x{pm && pm.max_leverage < maxLev ? `; ${coin} allows ${pm.max_leverage}x` : ""}).</div>}
          <div className="htb-side">
            <button className={side === "buy" ? "on buy" : ""} aria-pressed={side === "buy"} onClick={() => setSide("buy")}>{spot ? "Buy" : "▲ Long"}</button>
            <button className={side === "sell" ? "on sell" : ""} aria-pressed={side === "sell"} onClick={() => setSide("sell")}>{spot ? "Sell" : "▼ Short"}</button>
          </div>

          <div className="htb-tabs" role="tablist" aria-label="Order type">
            {(["market", "limit", "pro"] as const).map((k) => <button key={k} role="tab" aria-selected={kind === k} className={kind === k ? "on" : ""} onClick={() => { setKind(k); if (k === "pro" && spot) setPro("twap"); }}>{k === "market" ? "Market" : k === "limit" ? "Limit" : "Pro"}</button>)}
          </div>
          {kind === "pro" && (
            <div className="htb-chips">
              {(spot ? (["twap"] as Pro[]) : (["stop_market", "stop_limit", "scale", "twap"] as Pro[])).map((p) => <button key={p} className={`htb-chip ${pro === p ? "on" : ""}`} onClick={() => setPro(p)}>{PRO_LABEL[p]}</button>)}
            </div>
          )}

          <div className="htb-kv"><span>Available</span><b className="mc-mono">{spot && side === "sell" ? `${avail.toFixed(sm?.sz_decimals ?? 4)} ${base}` : `${usd(avail, 2)}`}</b></div>
          {pos && <div className="htb-kv"><span>Position</span><b className={`mc-mono ${pos.side === "long" ? "up" : "down"}`}>{pos.side} {pos.size} {coin}</b></div>}

          {needsTrigger && (
            <label className="htb-in"><span>Trigger price</span><input type="number" value={triggerPx || ""} placeholder={mid ? String(mid) : ""} onChange={(e) => setTriggerPx(Number(e.target.value))} /></label>
          )}
          {needsLimit && (
            <label className="htb-in"><span>Limit price</span><input type="number" value={limitPx || ""} placeholder={mid ? String(mid) : ""} onChange={(e) => setLimitPx(Number(e.target.value))} /><button className="htb-mini" onClick={() => mid && setLimitPx(mid)}>Mid</button></label>
          )}
          {kind === "pro" && pro === "scale" && (
            <div className="htb-grid3">
              <label className="htb-in"><span>From</span><input type="number" value={scaleFrom || ""} placeholder={mid ? String(+(mid * (side === "buy" ? 0.98 : 1.02)).toPrecision(5)) : ""} onChange={(e) => setScaleFrom(Number(e.target.value))} /></label>
              <label className="htb-in"><span>To</span><input type="number" value={scaleTo || ""} placeholder={mid ? String(+(mid * (side === "buy" ? 0.95 : 1.05)).toPrecision(5)) : ""} onChange={(e) => setScaleTo(Number(e.target.value))} /></label>
              <label className="htb-in"><span>Orders</span><input type="number" min={2} max={20} value={scaleN} onChange={(e) => setScaleN(Math.max(2, Math.min(20, Number(e.target.value) || 2)))} /></label>
            </div>
          )}
          {isTwap && (
            <div className="htb-grid2">
              <label className="htb-in"><span>Run for (min)</span><input type="number" min={5} max={1440} value={twapMin} onChange={(e) => setTwapMin(Number(e.target.value))} /></label>
              <label className="htb-check"><input type="checkbox" checked={twapRand} onChange={(e) => setTwapRand(e.target.checked)} />Randomize</label>
            </div>
          )}

          <label className="htb-in big">
            <span>{spot ? (side === "buy" ? "Spend" : "Sell") : "Margin"}</span>
            <input type="number" min={0} value={size || ""} onChange={(e) => setSize(Number(e.target.value))} />
            <button className="htb-mini" onClick={toggleUnit} title="Switch between USD and coin">{unit === "usd" ? "USD" : base} ⇄</button>
          </label>
          <div className="htb-pcts">{[10, 25, 50, 100].map((p) => <button key={p} onClick={() => pickPct(p)}>{p === 100 ? "Max" : `${p}%`}</button>)}</div>

          {(needsLimit || (kind === "pro" && pro === "scale")) && (
            <div className="htb-row2"><span className="htb-faint">Time in force</span><div className="htb-seg sm">{TIFS.map(([k, t]) => <button key={k} title={t} className={tif === k ? "on" : ""} onClick={() => setTif(k)}>{k.toUpperCase()}</button>)}</div></div>
          )}

          {!spot && (
            <>
              <label className="htb-check"><input type="checkbox" checked={reduce} onChange={(e) => setReduce(e.target.checked)} />Reduce only (close part or all, never open)</label>
              {!reduce && (
                <div className="htb-tpsl">
                  <label className="htb-in"><span className="down">Stop-loss (required)</span><input type="number" min={1} step={1} value={sl} onChange={(e) => setSl(Number(e.target.value))} /><em>% of margin</em></label>
                  <div className="htb-faint">at <b className="mc-mono">{refPx ? fmtPx(slPx) : "—"}</b> · you lose about {usd(margin * sl / 100, 2)}{(sl < slMin || sl > slMax) && <b className="down"> · at {levNow}x use {slMin}%–{slMax}%</b>}</div>
                  <label className="htb-in"><span className="up"><input type="checkbox" checked={useTp} onChange={(e) => setUseTp(e.target.checked)} /> Take-profit</span><input type="number" min={1} step={1} value={tp} disabled={!useTp} onChange={(e) => setTp(Number(e.target.value))} /><em>% of margin</em></label>
                  {useTp && <div className="htb-faint">at <b className="mc-mono">{refPx ? fmtPx(tpPx) : "—"}</b> · you win about {usd(margin * tp / 100, 2)}</div>}
                  {(isTwap || kind === "pro") && <div className="htb-faint">{kind === "pro" && pro !== "twap" && pro !== "scale" ? "Stop entries" : PRO_LABEL[pro]} fill later: BotBun puts the stop and target on Hyperliquid within 20 s of the fill, while the app is open.</div>}
                </div>
              )}
            </>
          )}

          <dl className="htb-sum mc-mono">
            {spot ? (
              <>
                <div><dt>You {side === "buy" ? "pay" : "sell"}</dt><dd>{side === "buy" ? usd(notional, 2) : `${coinAmt.toFixed(sm?.sz_decimals ?? 4)} ${base}`}</dd></div>
                <div><dt>You get about</dt><dd>{side === "buy" ? `${coinAmt.toFixed(sm?.sz_decimals ?? 4)} ${base}` : usd(notional, 2)}</dd></div>
              </>
            ) : (
              <>
                <div><dt>Position size</dt><dd>{usd(notional, 2)} · {coinAmt.toFixed(pm?.sz_decimals ?? 4)} {coin}</dd></div>
                <div><dt>Margin used</dt><dd>{usd(margin, 2)}</dd></div>
                <div><dt>Liquidation price</dt><dd>{liq ? fmtPx(liq) : "none at 1x"}</dd></div>
              </>
            )}
            <div><dt>Fee (taker)</dt><dd>{usd(fee, 3)}</dd></div>
            {kind === "market" && <div><dt>Max slippage</dt><dd>1%</dd></div>}
          </dl>

          {st.fee_ok === false && !reduce ? (
            // New trades wait for the fee approval: one click, signed by the
            // user's own wallet in the browser, like connecting.
            <>
              <button className="htb-go fee" disabled={feeBusy} onClick={approveFee}>{feeBusy ? "Waiting for your wallet…" : `Approve BotBun fee · ${net}`}</button>
              <p className="htb-faint center">{feeBusy ? "Sign in the browser tab that just opened; this turns into the trade button by itself." : "One signature in your browser, no gas. 0.04% of each fill on perpetuals, 0.4% on spot."}</p>
            </>
          ) : (
          <button className={`htb-go ${side}${confirm ? " confirm" : ""}`} disabled={busy || !mid || tooSmall || !(size > 0) || (opening && !spot && !reduce && !(sl > 0))} onClick={place}>{goLabel}</button>
          )}
          {confirm && <button className="htb-mini wide" onClick={() => setConfirm(false)}>Cancel</button>}
          {msg && <div className={msg.ok ? "hl-result mc-mono" : "mc-err"}>{msg.lines.map((l, k) => <div key={k}>{l}</div>)}</div>}

          {(pos || myOrders.length > 0 || twaps.length > 0) && (
            <div className="htb-mine">
              {pos && <div className="htb-kv"><span>{pos.side} {pos.size} @ {fmtPx(pos.entry_px)}</span><b className={pos.pnl >= 0 ? "up" : "down"}>{pos.pnl >= 0 ? "+" : ""}{usd(pos.pnl, 2)}</b><button className="htb-mini" disabled={busy} onClick={() => act(() => invoke("hl_live_close", { coin, net }))}>Close</button></div>}
              {myOrders.map((o) => <div key={o.oid} className="htb-kv"><span>{o.kind} {o.side} {o.sz}{o.reduce_only ? " · reduce" : ""} @ {fmtPx(o.trigger_px ?? o.px)}</span><button className="htb-mini" disabled={busy} onClick={() => act(() => invoke("hl_trade_cancel", { coin: o.coin, oid: o.oid, net }))}>Cancel</button></div>)}
              {twaps.map((t) => <div key={t.id} className="htb-kv"><span>TWAP {spotNames.get(t.coin) ?? t.coin} · id {t.id}</span><button className="htb-mini" disabled={busy} onClick={() => act(() => invoke("hl_twap_cancel", { coin: t.coin, twapId: t.id, net }).then(() => setTwaps((x) => x.filter((y) => y.id !== t.id))))}>Stop TWAP</button></div>)}
            </div>
          )}
          <p className="htb-faint center">Signed on this PC by your Agent Wallet. It can't withdraw. {isTwap ? "TWAP orders carry no BotBun fee." : `BotBun fee: ${spot ? "0.4%" /* live::BUILDER_SPOT */ : "0.04%" /* live::BUILDER_PERP */} of each fill.`}</p>
        </>
      )}
    </div>
  );
}
