import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../invoke";
import { cachedAgents, loadAgents } from "./cache";
import { AiReplies } from "./HlMission";
import { setupTitle, type Policy } from "./model";
import "../MissionControl.css";
import "./hl.css";

type AgentLite = { id: number; name: string; running: boolean; live?: number; policy: Policy };
type ScanRow = { ts: number; setup_idx: number; checked: number; passed: number; best: string; ms: number };
type LogLine = { agent_id: number; agent: string; ts: number; kind: string; text: string };
type Tab = "scans" | "activity" | "ai";
type Kind = "all" | "pick" | "review" | "check";
const KINDS: [Kind, string][] = [["all", "All"], ["pick", "New-trade picks"], ["review", "Open-trade reviews"], ["check", "Second opinions"]];
const KIND_COLOR: Record<string, string> = { open: "#4DFFB4", close: "#FF6B8A", wait: "#FFC24B", skip: "#FFC24B", create: "#3CF0FF", edit: "#B86BFF", switch: "#B86BFF", ai: "#B86BFF" };
const PAGE = 100;

const usesAi = (a: AgentLite) => !!a.policy.ai || a.policy.setups.some((s) => !!s.ai_pick);
const when = (ts: number) => new Date(ts).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" });

/// One agent's history on its own page: every scan, everything it did, and
/// every AI question and reply. Home's ▾ details stay short and link here.
/// Read only.
export default function HlAiHistory({ agentId, onBack }: { agentId: number | null; onBack: () => void }) {
  const [agents, setAgents] = useState<AgentLite[] | null>(() => cachedAgents<AgentLite>());
  const [sel, setSel] = useState<number | null>(agentId);
  const [tab, setTab] = useState<Tab>("scans");
  const [kind, setKind] = useState<Kind>("all");
  const [tick, setTick] = useState(0);
  const [scans, setScans] = useState<ScanRow[] | null>(null);
  const [events, setEvents] = useState<LogLine[] | null>(null);
  const [shown, setShown] = useState(PAGE);
  const [what, setWhat] = useState<"all" | "trades" | "waits">("all");

  useEffect(() => {
    const load = () => loadAgents<AgentLite>().then(setAgents).catch(() => {});
    load();
    const un = listen("hl-sweep", () => { load(); setTick((n) => n + 1); });
    return () => { un.then((f) => f()); };
  }, []);
  useEffect(() => { if (agentId !== null) setSel(agentId); }, [agentId]);

  const list = agents ?? [];
  const cur = list.find((a) => a.id === sel) ?? list[0] ?? null;
  const ai = cur ? usesAi(cur) : false;
  const t = tab === "ai" && !ai ? "scans" : tab;

  useEffect(() => {
    if (!cur) return;
    if (t === "scans") invoke<ScanRow[]>("hl_scans", { agentId: cur.id, limit: 2000 }).then(setScans).catch(() => setScans([]));
    if (t === "activity") invoke<LogLine[]>("hl_events_all", { limit: 5000 }).then((r) => setEvents(r.filter((x) => x.agent_id === cur.id))).catch(() => setEvents([]));
  }, [cur?.id, t, tick]);
  useEffect(() => { setShown(PAGE); }, [cur?.id, t, what]);

  const evs = (events ?? []).filter((l) => what === "all" || (what === "trades" ? ["open", "close"].includes(l.kind) : ["wait", "skip"].includes(l.kind)));
  const more = (n: number) => n > shown && <button className="mc-btn sm hl-hist-more" onClick={() => setShown(shown + PAGE)}>Show {Math.min(PAGE, n - shown)} more ({n - shown} left)</button>;

  return (
    <div className="mc hl-aihist">
      <header className="hl-pos-top">
        <div>
          <div className="mc-hud">Agent history</div>
          <h1 style={{ margin: "4px 0 0", fontSize: 24 }}>{cur ? <>History of <span className="hl-hist-name">“{cur.name}”</span></> : "Agent history"}</h1>
          {cur && <div className="hl-hist-sub">{cur.policy.setups.map((s) => setupTitle(s)).join(" + ")} · {cur.running ? "Running" : "Off"} · {cur.live === 2 ? "LIVE (mainnet, real money)" : cur.live === 1 ? "LIVE (testnet)" : "Paper"}</div>}
        </div>
        <button className="mc-btn sm" onClick={onBack}>Back to Home</button>
      </header>
      {!agents ? <div className="mc-panel mc-muted hl-wait">Loading…</div> : list.length === 0 ? (
        <div className="mc-panel mc-muted">No agents yet.</div>
      ) : (
        <>
          <div className="mc-panel hl-aihist-bar">
            <div className="hl-chips hl-hist-agents" role="group" aria-label="Agent"><span className="hl-hist-lbl">Agent:</span>
              {list.map((a) => <button key={a.id} className={`hl-chip ${cur?.id === a.id ? "on" : ""}`} aria-pressed={cur?.id === a.id} onClick={() => setSel(a.id)}>{a.name}{a.running ? "" : " · off"}</button>)}
            </div>
            <div className="hl-postabs" role="tablist" aria-label="History">
              <button role="tab" aria-selected={t === "scans"} className={t === "scans" ? "on" : ""} onClick={() => setTab("scans")}>Scans</button>
              <button role="tab" aria-selected={t === "activity"} className={t === "activity" ? "on" : ""} onClick={() => setTab("activity")}>Activity</button>
              {ai && <button role="tab" aria-selected={t === "ai"} className={t === "ai" ? "on" : ""} onClick={() => setTab("ai")}>AI replies</button>}
            </div>
          </div>

          {cur && t === "scans" && (
            <section className="mc-panel">
              {!scans ? <div className="mc-muted hl-wait">Loading scans…</div> : scans.length === 0 ? <div className="mc-muted">No scans yet.</div> : (
                <>
                  <div className="mc-hud">{scans.length >= 2000 ? "Latest 2,000 scans" : `${scans.length.toLocaleString()} scans`} · {scans.reduce((s, r) => s + r.checked, 0).toLocaleString()} coin checks · {scans.reduce((s, r) => s + r.passed, 0).toLocaleString()} passes</div>
                  <div className="hl-scroll"><table className="hl-table hl-hist-table">
                    <thead><tr><th>When</th>{cur.policy.setups.length > 1 && <th>Setup</th>}<th className="r">Coins checked</th><th className="r">Passed</th><th>Best</th><th className="r">Took</th></tr></thead>
                    <tbody>{scans.slice(0, shown).map((r) => (
                      <tr key={`${r.ts}-${r.setup_idx}`}><td className="mono">{when(r.ts)}</td>{cur.policy.setups.length > 1 && <td>{r.setup_idx + 1}</td>}<td className="r mono">{r.checked}</td><td className={`r mono ${r.passed ? "up" : ""}`}>{r.passed}</td><td>{r.best || "—"}</td><td className="r mono">{(r.ms / 1000).toFixed(1)} s</td></tr>
                    ))}</tbody>
                  </table></div>
                  {more(scans.length)}
                </>
              )}
            </section>
          )}

          {cur && t === "activity" && (
            <section className="mc-panel">
              <div className="hl-chips" role="group" aria-label="Show">
                {([["all", "All"], ["trades", "Trades"], ["waits", "Waiting"]] as const).map(([k, l]) => <button key={k} className={`hl-chip sm ${what === k ? "on" : ""}`} aria-pressed={what === k} onClick={() => setWhat(k)}>{l}</button>)}
              </div>
              {!events ? <div className="mc-muted hl-wait">Loading activity…</div> : evs.length === 0 ? <div className="mc-muted">Nothing yet.</div> : (
                <div className="mc-log mc-mono hl-hist-log">
                  {evs.slice(0, shown).map((l, k) => (
                    <div key={k} className="mc-line"><span className="t">{when(l.ts)}</span>{" "}<b style={{ color: KIND_COLOR[l.kind] ?? "#3CF0FF" }}>{l.kind.toUpperCase()}</b> <span>{l.text}</span></div>
                  ))}
                </div>
              )}
              {more(evs.length)}
            </section>
          )}

          {cur && t === "ai" && (
            <section className="mc-panel">
              <div className="hl-chips" role="group" aria-label="Show">
                {KINDS.map(([k, l]) => <button key={k} className={`hl-chip sm ${kind === k ? "on" : ""}`} aria-pressed={kind === k} onClick={() => setKind(k)}>{l}</button>)}
              </div>
              {cur.policy.setups.map((_, i) => (
                <div key={i}>
                  {cur.policy.setups.length > 1 && <div className="mc-hud" style={{ margin: "6px 0" }}>Setup {i + 1}</div>}
                  <AiReplies agentId={cur.id} idx={i} tick={tick} kind={kind === "all" ? undefined : kind} start={25} />
                </div>
              ))}
            </section>
          )}
        </>
      )}
    </div>
  );
}
