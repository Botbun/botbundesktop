// Settings > Trading for BotBun: the limits for each of the three places
// an agent can trade (paper, Hyperliquid testnet, Hyperliquid mainnet) and the
// leverage cap. It replaces the swap app's rows (RPC, buy limits, settle
// token, proposals), none of which apply to Hyperliquid perps.
import { useEffect, useState } from "react";
import { invoke } from "../invoke";
import "../MissionControl.css";
import "./hl.css";

type Net = "paper" | "testnet" | "mainnet";
type Limits = { per_trade_usd: number; daily_open_usd: number; weekly_open_usd: number; daily_loss_usd: number; weekly_loss_usd: number };
type LimitsView = { limits: Limits; usage: { opened_today: number; opened_week: number; pnl_today: number; pnl_week: number } };
type LiveLim = { per_trade_usd: number; daily_loss_usd: number; weekly_loss_usd: number };

const MAX_LEVERAGE = 50;
const money = (n: number, d = 0) => `$${n.toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d })}`;

export default function HlSettingsTrading() {
  const [tab, setTab] = useState<Net>("paper");
  const [paper, setPaper] = useState<LimitsView | null>(null);
  const [live, setLive] = useState<Partial<Record<"testnet" | "mainnet", LiveLim>>>({});
  const [used, setUsed] = useState<Partial<Record<"testnet" | "mainnet", [number, number]>>>({});
  const [saved, setSaved] = useState<Record<string, boolean>>({});
  const [lev, setLev] = useState<number | null>(null);
  const [editP, setEditP] = useState<Limits | null>(null);
  const [editL, setEditL] = useState<LiveLim | null>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");

  const load = () => {
    invoke<LimitsView>("hl_limits").then(setPaper).catch(() => {});
    (["testnet", "mainnet"] as const).forEach((n) => {
      invoke<LiveLim>("hl_live_limits", { net: n }).then((l) => setLive((x) => ({ ...x, [n]: l }))).catch(() => {});
      invoke<[number, number]>("hl_live_usage", { net: n }).then((u) => setUsed((x) => ({ ...x, [n]: u }))).catch(() => {});
    });
    invoke<Record<string, boolean>>("hl_live_limits_saved").then(setSaved).catch(() => {});
    invoke<number>("hl_hand_max_leverage").then(setLev).catch(() => {});
  };
  useEffect(() => {
    load();
    const t = window.setInterval(load, 30_000);
    return () => window.clearInterval(t);
  }, []);
  const done = (msg: string) => { setErr(""); setNote(msg); window.setTimeout(() => setNote(""), 2000); load(); };
  const bar = (u: number, cap: number, bad: boolean) => <span className="hl-bar"><i style={{ width: `${Math.min(100, cap ? (u / cap) * 100 : 0)}%`, background: bad ? "#FF5C7A" : "#3CF0FF" }} /></span>;

  const L = tab === "paper" ? null : live[tab];
  const U = tab === "paper" ? null : used[tab];

  return (
    <div className="kb-setlist">
      <div className="kb-setline hl-set-limits">
        <div className="mc-grow">
          <b>Limits</b>
          <small>
            Caps for all agents together, separately for each place they can trade. A trade that would break a limit is not
            opened; stop-losses always work. Days and weeks are UTC; weeks start on Monday.
          </small>
          <div className="hl-limtabs" role="tablist" aria-label="Limits for" style={{ marginTop: 10 }}>
            {(["paper", "testnet", "mainnet"] as const).map((n) => (
              <button key={n} role="tab" aria-selected={tab === n} className={`${tab === n ? "on" : ""} ${n}`}
                onClick={() => { setTab(n); setEditP(null); setEditL(null); setErr(""); }}>
                {n === "paper" ? "Paper" : n === "testnet" ? "Testnet" : "Mainnet · real money"}{n !== "paper" && !saved[n] ? " ·" : ""}
              </button>
            ))}
          </div>

          {tab === "paper" && paper && !editP && (() => {
            const P = paper.limits, u = paper.usage, lossD = Math.max(0, -u.pnl_today), lossW = Math.max(0, -u.pnl_week);
            return (
              <div className="hl-limrows mc-mono">
                <div><span>Per trade</span><b>{money(P.per_trade_usd)}</b></div>
                <div><span>Opened today</span><b>{money(u.opened_today)} / {money(P.daily_open_usd)}</b>{bar(u.opened_today, P.daily_open_usd, false)}</div>
                <div><span>Opened this week</span><b>{money(u.opened_week)} / {money(P.weekly_open_usd)}</b>{bar(u.opened_week, P.weekly_open_usd, false)}</div>
                <div><span>Loss today</span><b className={lossD ? "down" : ""}>{money(lossD, 2)} / {money(P.daily_loss_usd)}</b>{bar(lossD, P.daily_loss_usd, true)}</div>
                <div><span>Loss this week</span><b className={lossW ? "down" : ""}>{money(lossW, 2)} / {money(P.weekly_loss_usd)}</b>{bar(lossW, P.weekly_loss_usd, true)}</div>
                <div className="hl-row"><button className="mc-btn sm" onClick={() => setEditP({ ...P })}>Edit paper limits</button></div>
              </div>
            );
          })()}
          {tab === "paper" && editP && (
            <div className="hl-limedit">
              {([["per_trade_usd", "Per trade"], ["daily_open_usd", "Opened per day"], ["weekly_open_usd", "Opened per week"], ["daily_loss_usd", "Daily loss limit"], ["weekly_loss_usd", "Weekly loss limit"]] as [keyof Limits, string][]).map(([k, l]) => (
                <label key={k}><span>{l}</span>$<input type="text" inputMode="decimal" value={String(editP[k])} onChange={(e) => { const v = Number(e.target.value.replace(/[^0-9.]/g, "")); setEditP({ ...editP, [k]: isFinite(v) ? v : 0 }); }} /></label>
              ))}
              <div className="hl-row">
                <button className="mc-btn sm go" onClick={() => invoke<LimitsView>("hl_set_limits", { limits: editP }).then((v) => { setPaper(v); setEditP(null); done("Paper limits saved"); }).catch((e) => setErr(String(e)))}>Save paper limits</button>
                <button className="mc-btn sm" onClick={() => setEditP(null)}>Cancel</button>
              </div>
            </div>
          )}

          {tab !== "paper" && L && !editL && (() => {
            const lossD = Math.max(0, -(U?.[0] ?? 0)), lossW = Math.max(0, -(U?.[1] ?? 0));
            return (
              <div className="hl-limrows mc-mono">
                <div><span>Most per trade</span><b>{money(L.per_trade_usd)}</b></div>
                <div><span>Loss today</span><b className={lossD ? "down" : ""}>{money(lossD, 2)} / {money(L.daily_loss_usd)}</b>{bar(lossD, L.daily_loss_usd, true)}</div>
                <div><span>Loss this week</span><b className={lossW ? "down" : ""}>{money(lossW, 2)} / {money(L.weekly_loss_usd)}</b>{bar(lossW, L.weekly_loss_usd, true)}</div>
                <div className="mc-muted" style={{ fontSize: 11.5, fontFamily: "inherit" }}>
                  {saved[tab] ? "Set by you." : "Default, not set by you yet."} Agents on {tab} bigger than the per-trade limit cannot trade there. Stop orders on Hyperliquid always stay in place.
                </div>
                <div className="hl-row"><button className="mc-btn sm" onClick={() => setEditL({ ...L })}>Edit {tab} limits</button></div>
              </div>
            );
          })()}
          {tab !== "paper" && editL && (
            <div className="hl-limedit">
              {([["per_trade_usd", "Most per trade"], ["daily_loss_usd", "Daily loss limit"], ["weekly_loss_usd", "Weekly loss limit"]] as [keyof LiveLim, string][]).map(([k, l]) => (
                <label key={k}><span>{l}</span>$<input type="text" inputMode="decimal" value={String(editL[k])} onChange={(e) => { const v = Number(e.target.value.replace(/[^0-9.]/g, "")); setEditL({ ...editL, [k]: isFinite(v) ? v : 0 }); }} /></label>
              ))}
              {tab === "mainnet" && <div className="hl-netwarn" style={{ fontSize: 11.5 }}>Mainnet is real money. Start small; raise it once the agents behave as you expect.</div>}
              <div className="hl-row">
                <button className="mc-btn sm go" onClick={() => invoke<LiveLim>("hl_set_live_limits", { net: tab, limits: editL }).then((v) => { setLive((x) => ({ ...x, [tab]: v })); setEditL(null); done(`${tab === "mainnet" ? "Mainnet" : "Testnet"} limits saved`); }).catch((e) => setErr(String(e)))}>Save {tab} limits</button>
                <button className="mc-btn sm" onClick={() => setEditL(null)}>Cancel</button>
              </div>
            </div>
          )}
        </div>
      </div>

      <div className="kb-setline">
        <div>
          <b>Most leverage</b>
          <small>
            The highest leverage any agent or hand order may use, on testnet and mainnet. Never above the coin's own maximum on
            Hyperliquid. Paper agents follow it too.
          </small>
        </div>
        <div className="kb-inline">
          <select className="kb-input kb-select" aria-label="Most leverage" value={lev ?? 3}
            onChange={(e) => invoke<number>("hl_set_hand_max_leverage", { value: Number(e.target.value) }).then((v) => { setLev(v); done(`Leverage cap ${v}x`); }).catch((er) => setErr(String(er)))}>
            {Array.from({ length: MAX_LEVERAGE }, (_, i) => i + 1).map((x) => <option key={x} value={x}>{x}x{x === 3 ? " (default)" : ""}</option>)}
          </select>
        </div>
      </div>

      {(err || note) && <p className={err ? "hl-err" : "kb-fine"} role="status" style={{ margin: "6px 0 0" }}>{err || note}</p>}
    </div>
  );
}
