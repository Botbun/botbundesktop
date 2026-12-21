import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "./invoke";
import { every } from "./poll";
import { fxOn, setFx } from "./Backdrop";
import HlAgents from "./hl/HlAgents";
import HlMarkets from "./hl/HlMarkets";
import HlPerformance from "./hl/HlPerformance";
import HlMission from "./hl/HlMission";
import HlPortfolio from "./hl/HlPortfolio";
import HlAiHistory from "./hl/HlAiHistory";
import HlStrip from "./hl/HlStrip";
import HlWallet from "./hl/HlWallet";
import HlSearch from "./hl/HlSearch";
import HlTradeBox from "./hl/HlTradeBox";
import HlRailPositions from "./hl/HlRailPositions";
import HlWelcome from "./hl/HlWelcome";
import HlPassword from "./hl/HlPassword";
import HlSettingsTrading from "./hl/HlSettingsTrading";
import { SettingsPanel, settingsGroupOf, type RowId, Unlock, LegalGate, type LockState } from "./Sidebar";
import { followTheme, isDark, readTheme, setTheme, type ThemePref } from "./theme";
import "./Trading.css";
import "./Board.css";
import botbunLogo from "./assets/botbun-logo.png";

/// BotBun's main window.
///
/// First run is BotBun's own: the welcome (HlWelcome), the Terms, then the
/// app password (HlPassword, skippable once). After that the app password lock
/// guards the window: the lock screen, "Lock the app", the lock button and the
/// "App unlocked" strip (the user, 2026-11-28). The swap app's setup wizard,
/// token wallet, markets and chat that this file once drew were removed on
/// 2026-12-01.

type View = "control" | "studio" | "performance" | "market" | "portfolio" | "wallets" | "settings" | "aihistory";

const TITLES: Record<View, string> = {
  control: "Home",
  studio: "Agents",
  performance: "Positions",
  market: "Markets",
  portfolio: "Positions",
  wallets: "Account",
  aihistory: "Agent history",
  settings: "Settings",
};

const short = (a: string) => (a && a.length > 12 ? `${a.slice(0, 6)}…${a.slice(-4)}` : a);
function hue(s: string): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) % 360;
  return h;
}

function Avatar({ addr }: { addr: string }) {
  const h = hue(addr);
  return (
    <span
      className="kb-avatar"
      style={{ background: `linear-gradient(135deg, hsl(${h} 80% 55%), hsl(${(h + 60) % 360} 75% 45%))` }}
    >
      {addr.slice(2, 4)}
    </span>
  );
}

function Seg<T extends string>({ opts, value, onChange }: { opts: [T, string][]; value: T; onChange: (v: T) => void }) {
  return (
    <div className="kb-seg" role="group">
      {opts.map(([v, l]) => (
        <button key={v} aria-pressed={v === value} onClick={() => onChange(v)}>
          {l}
        </button>
      ))}
    </div>
  );
}

// Settings → General: how long BotBun may sit idle before it locks itself.
// Longer (looser) asks for the password, as the backend does; shorter never.
// "Never" is not offered. Agents keep trading while the app is locked.
const AUTO_LOCK_CHOICES: [string, string][] = [["5", "5 min"], ["15", "15 min"], ["30", "30 min"], ["60", "1 hour"], ["240", "4 hours"], ["1440", "24 hours"]];
function AutoLockLine() {
  type Cfg = { minutes: number; keep_armed: boolean };
  const [cfg, setCfg] = useState<Cfg | null>(null);
  const [want, setWant] = useState<number | null>(null);
  const [pw, setPw] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    invoke<Cfg>("trader_auto_lock").then((c) => { setCfg(c); setWant(c.minutes); }).catch(() => {});
  }, []);
  if (!cfg || want === null) return null;
  const opts: [string, string][] = AUTO_LOCK_CHOICES.some(([v]) => Number(v) === cfg.minutes)
    ? AUTO_LOCK_CHOICES
    : [...AUTO_LOCK_CHOICES, [String(cfg.minutes), cfg.minutes === 0 ? "Off" : `${cfg.minutes} min`]];
  const changed = want !== cfg.minutes;
  const looser = changed && (cfg.minutes !== 0 && want > cfg.minutes);
  const label = (m: number) => opts.find(([v]) => Number(v) === m)?.[1] ?? `${m} min`;
  const save = () =>
    invoke<Cfg>("trader_set_auto_lock", { minutes: want, keepArmed: cfg.keep_armed, password: pw })
      .then((c) => { setCfg(c); setWant(c.minutes); setPw(""); setMsg({ ok: true, text: `Saved: locks after ${label(c.minutes)} idle.` }); })
      .catch((e) => setMsg({ ok: false, text: String(e) }));
  return (
    <div className="kb-setline">
      <div>
        <b>Auto-lock</b>
        <small>
          Locks BotBun after this long with no mouse or keyboard in it, and asks for your password to open it again.
          Agents keep trading while it is locked. Now: {cfg.minutes === 0 ? "off" : `after ${label(cfg.minutes)} idle`}.
        </small>
        {msg && <small style={{ color: msg.ok ? "#4DFFB4" : "#FF6B8A" }}>{msg.text}</small>}
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "flex-end" }}>
        <Seg opts={opts} value={String(want)} onChange={(v) => { setWant(Number(v)); setMsg(null); }} />
        {changed && (
          <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
            {looser && (
              <input
                className="kb-input"
                type="password"
                placeholder="Password, to lock less often"
                aria-label="Password, to lock less often"
                value={pw}
                onChange={(e) => setPw(e.target.value)}
                onKeyDown={(e) => { if (e.key === "Enter" && pw) save(); }}
                style={{ width: 230 }}
              />
            )}
            <button className="kb-btn sm primary" disabled={looser && !pw} onClick={save}>Save</button>
            <button className="kb-btn sm" onClick={() => { setWant(cfg.minutes); setPw(""); setMsg(null); }}>Cancel</button>
          </div>
        )}
      </div>
    </div>
  );
}

/// Updates, only when asked for. Checking contacts the official release page;
/// installing verifies the download against the key built into BotBun, then
/// closes and reopens the app.
function UpdateLine() {
  const [version, setVersion] = useState("");
  const [found, setFound] = useState<string | null>(null);
  const [busy, setBusy] = useState<"" | "check" | "install">("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    getVersion().then(setVersion).catch(() => {});
  }, []);
  const check = () => {
    setBusy("check");
    setMsg(null);
    invoke<string | null>("trader_check_update")
      .then((v) => {
        setFound(v);
        setMsg(v ? { ok: true, text: `Version ${v} is available.` } : { ok: true, text: "You have the latest version." });
      })
      .catch((e) => setMsg({ ok: false, text: String(e) }))
      .finally(() => setBusy(""));
  };
  const install = () => {
    setBusy("install");
    setMsg({ ok: true, text: "Downloading and checking the update. BotBun will close and reopen." });
    invoke("trader_install_update")
      .catch((e) => {
        setMsg({ ok: false, text: String(e) });
        setBusy("");
      });
  };
  return (
    <div className="kb-setline">
      <div>
        <b>Updates</b>
        <small>
          {version ? `This is BotBun ${version}. ` : ""}BotBun never checks by itself. Checking contacts the official
          release page on GitHub. Installing closes BotBun for a moment: agents pause until it reopens, and stops already
          on Hyperliquid stay in place.
        </small>
        {msg && <small style={{ color: msg.ok ? "#4DFFB4" : "#FF6B8A" }}>{msg.text}</small>}
      </div>
      <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
        {found && (
          <button className="kb-btn sm primary" disabled={busy !== ""} onClick={install}>
            {busy === "install" ? "Installing..." : `Install ${found}`}
          </button>
        )}
        <button className="kb-btn sm" disabled={busy !== ""} onClick={check}>
          {busy === "check" ? "Checking..." : "Check for updates"}
        </button>
      </div>
    </div>
  );
}

// The menu, in the order a new user goes through it. Open positions, Tokens,
// AI chat, the old Strategies list and Activity are still reachable (the rail's
// Positions tab, Market's "all tokens", Ask BotBun, Strategies' "New strategy",
// Mission control's terminal) but are not menu entries of their own: twelve
// entries made the app look harder than it is.
const NAV: [View, string, string][] = [
  ["control", "Home", "M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1z"],
  ["studio", "Agents", "M12 3l8 4.5v9L12 21l-8-4.5v-9zM12 8v8M8 12h8"],
  ["market", "Markets", "M4 19V5M4 19h16M8 15l3-4 3 2 5-6"],
  ["portfolio", "Positions", "M4 7h16v12H4zM8 7V5h8v2M4 12h16"],
  ["wallets", "Account", "M4 7h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4zM4 7V6a2 2 0 0 1 2-2h10M16 13.5h.01"],
  ["settings", "Settings", "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 2v3M12 19v3M4.2 4.2l2.1 2.1M17.7 17.7l2.1 2.1M2 12h3M19 12h3M4.2 19.8l2.1-2.1M17.7 6.3l2.1-2.1"],
];

/// Six entries (design: artifact "BotBun Pages"). Research and Data sources
/// are no longer menu entries but their views still exist: Data sources opens
/// from Mission control and Settings > Data; Performance is the History tab of
/// Positions. Nothing was removed from the app.
const NAV_GROUPS: [string, View[]][] = [
  ["main", ["control", "studio", "market", "portfolio", "wallets"]],
  ["", ["settings"]],
];

function Svg({ d, size = 18 }: { d: string; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.9} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={d} />
    </svg>
  );
}

// ---------------------------------------------------------------------------
// Root

export default function Board() {
  const [view, setView] = useState<View>("control");
  // The Settings row a screen asked for ("settings:ai"), opened on arrival.
  const [settingsRow, setSettingsRow] = useState<RowId>("");
  // The account chip's menu: Account, Positions, lock.
  const [walletMenu, setWalletMenu] = useState(false);
  // Which agent the AI history page opens on.
  const [aiAgent, setAiAgent] = useState<number | null>(null);
  // The Hyperliquid account shown on the sidebar chip (read only).
  // hl_live_status asks Hyperliquid when an account is saved, so it is read
  // rarely: on start, every 5 minutes, and when the user leaves the Account page.
  const [hlAcct, setHlAcct] = useState<{ network: string; account: string | null; agent: string | null; approval: { name: string; valid_until_ms: number } | null; fee_ok?: boolean | null } | null>(null);
  // Mainnet when the key is approved there, else testnet.
  type HlAcct = { network: string; account: string | null; agent: string | null; approval: { name: string; valid_until_ms: number } | null; fee_ok?: boolean | null };
  // A read that failed (Hyperliquid slow or unreachable) keeps the last
  // known state and tries again shortly, instead of showing "not approved".
  // "down" while Hyperliquid does not answer: the saved account is still shown,
  // with "can't reach Hyperliquid", never "not connected".
  const [hlReach, setHlReach] = useState<"checking" | "ok" | "down">("checking");
  // What this computer has saved, read without the network: shown at once.
  const readHlSaved = (): Promise<void> =>
    invoke<{ account: string | null; agent: string | null; mainnet: HlAcct["approval"]; testnet: HlAcct["approval"] }>("hl_live_saved")
      .then((s) => setHlAcct((prev) => (prev && prev.account === s.account && prev.agent === s.agent && prev.approval ? prev : { network: s.mainnet ? "mainnet" : "testnet", account: s.account, agent: s.agent, approval: s.mainnet ?? s.testnet })))
      .catch(() => {});
  const readHlAcct = (): Promise<void> =>
    invoke<HlAcct & { error?: string | null }>("hl_live_status", { net: "mainnet" })
      .then((m) => (m.error ? Promise.reject(m.error) : m.approval ? m : invoke<HlAcct & { error?: string | null }>("hl_live_status", { net: "testnet" })))
      .then((x) => { if (x.error) throw x.error; setHlAcct(x); setHlReach("ok"); })
      .catch(() => { setHlReach("down"); readHlSaved(); window.setTimeout(readHlAcct, 30_000); });
  useEffect(() => {
    readHlSaved();
    readHlAcct();
    const t = window.setInterval(readHlAcct, 300_000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return localStorage.getItem("botbun:board-side") === "1";
    } catch {
      return false;
    }
  });
  // The trade panel: closed unless wanted. The agents trade; a person opens it
  // to trade by hand.
  const [railOpen, setRailOpenRaw] = useState(() => {
    try {
      return localStorage.getItem("botbun:rail") === "1";
    } catch {
      return false;
    }
  });
  const setRailOpen = (v: boolean) => {
    setRailOpenRaw(v);
    try {
      localStorage.setItem("botbun:rail", v ? "1" : "0");
    } catch {
      // Remembered for this session only.
    }
  };
  const [themePref, setThemePref] = useState<ThemePref>(readTheme());
  const [, setThemeTick] = useState(0);

  const [lock, setLock] = useState<LockState | null>(null);
  const [railTab, setRailTab] = useState<"trade" | "pos">("trade");
  const [railCount, setRailCount] = useState(0);

  // The gates. `null` until the first answer, so nothing that trades is drawn
  // on a guess.
  const [termsOk, setTermsOk] = useState<boolean | null>(null);
  const [setupOk, setSetupOk] = useState<boolean | null>(null);
  // The onboarding steps already recorded (e.g. "welcome", "app_password").
  const [setupSteps, setSetupSteps] = useState<string[]>([]);

  // An answer that cannot be read falls through - an unreadable record is not
  // a reason to lock somebody out of an app they already agreed to - and the
  // backend refuses live trading on unaccepted terms regardless.
  const loadGate = () => {
    invoke<{ accepted: boolean }>("legal_state")
      .then((l) => setTermsOk(l.accepted))
      .catch(() => setTermsOk(true));
    invoke<{ done: boolean; steps: string[] }>("trader_onboarding")
      .catch(() => null)
      .then((o) => {
        // BotBun's first run is its own welcome, then the terms, then the
        // app password.
        const done = !o || o.done || (o.steps ?? []).includes("welcome");
        // Past the welcome but never recorded as finished (an install that
        // began in the old wizard): record it, so nothing else reopens setup.
        if (o && !o.done && done) invoke("trader_onboarding_done").catch(() => {});
        setSetupSteps(o?.steps ?? []);
        setSetupOk(done);
      });
  };

  // Local reads, cheap enough to repeat while the window is watched.
  const load = () => {
    loadGate();
    invoke<LockState>("trader_lock_state").then(setLock).catch(() => {});
  };

  useEffect(() => {
    load();
    const stop = every(load, 30_000);
    const un = [listen("trader-locked", () => setLock((l) => (l ? { ...l, unlocked: false } : l)))];
    const unTheme = followTheme(() => {
      setThemePref(readTheme());
      setThemeTick((n) => n + 1);
    });
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onMq = () => setThemeTick((n) => n + 1);
    mq.addEventListener("change", onMq);
    // Coming back to this window is when the gates' answers matter.
    const onBack = () => {
      if (document.visibilityState !== "hidden") loadGate();
    };
    window.addEventListener("focus", onBack);
    document.addEventListener("visibilitychange", onBack);
    return () => {
      stop();
      un.forEach((p) => p.then((f) => f()).catch(() => {}));
      unTheme();
      mq.removeEventListener("change", onMq);
      window.removeEventListener("focus", onBack);
      document.removeEventListener("visibilitychange", onBack);
    };
  }, []);

  const go = (v: View) => {
    if (view === "wallets" && v !== "wallets") { readHlSaved(); readHlAcct(); }
    setView(v);
    window.scrollTo({ top: 0 });
  };
  const lockNow = () =>
    invoke("trader_lock")
      .then(() => setLock((l) => (l ? { ...l, unlocked: false } : l)))
      .catch(() => {});

  // --- Gates -------------------------------------------------------------

  // Nothing that trades is drawn until the gates have answered.
  if (termsOk === null || setupOk === null || lock === null) {
    return (
      <div className="kb kb-gate">
        <p className="kb-muted">Reading this machine's setup…</p>
      </div>
    );
  }
  // Step 1: the welcome.
  if (!setupOk) {
    return (
      <div className="kb kb-gate kb-setupgate">
        <HlWelcome
          onStart={() => {
            invoke("trader_onboarding_step", { step: "welcome" }).catch(() => {});
            invoke("trader_onboarding_done").catch(() => {});
            setSetupOk(true);
            load();
          }}
        />
      </div>
    );
  }
  // The terms, above the lock: agreeing needs no password.
  if (!termsOk) {
    return (
      <div className="kb kb-gate kb-setupgate">
        <div className="sb sb-setupwide kb-setuphost">
          <LegalGate onAgree={() => load()} />
        </div>
      </div>
    );
  }
  // Step 2 after the Terms: the app password (the user, 2026-12-01). Asked
  // once; "Skip" records the step too, and Settings > Security sets it later.
  if (!lock.configured && !setupSteps.includes("app_password")) {
    return (
      <div className="kb kb-gate kb-setupgate">
        <HlPassword onDone={() => load()} />
      </div>
    );
  }
  // The app password lock.
  if (lock.configured && !lock.unlocked) {
    return (
      <div className="kb kb-gate">
        <div className="kb-gatecard">
          <Unlock onDone={() => load()} />
        </div>
      </div>
    );
  }

  // --- Frame -------------------------------------------------------------

  const navView: View = view === "performance" ? "portfolio" : view === "aihistory" ? "studio" : view;
  const crumb = TITLES[view];
  const dark = isDark();

  return (
    <div className={`kb${collapsed ? " collapsed" : ""}`}>
      <aside className="kb-side" aria-label="BotBun">
        <div className="kb-brand">
          <img src={botbunLogo} alt="" width={40} height={40} style={{ objectFit: "contain" }} />
          <div>
            <b className="bb-word">BOT<span>BUN</span></b>
            <small>Chart agents on Hyperliquid · paper</small>
          </div>
        </div>
        <nav className="kb-nav" aria-label="Views">
          {NAV_GROUPS.map(([group, views]) => (
            <div key={group || "end"} className={`kb-navgroup${group ? "" : " end"}`}>
              {group && group !== "main" && <div className="kb-navlabel">{group}</div>}
              {NAV.filter(([v]) => views.includes(v)).map(([v, label, d]) => (
                <button key={v} title={label} aria-current={navView === v ? "page" : undefined} onClick={() => go(v)}>
                  <Svg d={d} size={19} />
                  <span>{label}</span>
                </button>
              ))}
            </div>
          ))}
        </nav>
        <div className="kb-sidefoot">
          {walletMenu && (
            <>
              <div className="kb-wmback" onClick={() => setWalletMenu(false)} aria-hidden="true" />
              <div className="kb-wmenu" role="menu" aria-label="Wallet">
                <div className="kb-wmhead">
                  <span className="kb-fine">Hyperliquid · {hlAcct?.network ?? "testnet"}</span>
                  <b className="kb-mono">{hlAcct?.account ? `${hlAcct.account.slice(0, 10)}…${hlAcct.account.slice(-8)}` : "Not connected"}</b>
                  <small className="kb-fine">{hlAcct?.account ? (hlAcct.approval ? (hlReach === "down" ? "Agent Wallet approved · can't reach Hyperliquid, retrying" : hlAcct.fee_ok === false ? "Agent Wallet approved · fee not approved yet" : "Agent Wallet approved") : "Agent Wallet not approved") : "paper trading only"}</small>
                </div>
                {(
                  [
                    ["Account & Agent Wallet", () => go("wallets")],
                    ["Positions", () => go("portfolio")],
                    ["Lock the app", lockNow],
                  ] as [string, () => void][]
                ).map(([label, act]) => (
                  <button
                    key={label}
                    role="menuitem"
                    className="kb-wmitem"
                    onClick={() => {
                      setWalletMenu(false);
                      act();
                    }}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </>
          )}
          <button
            className="kb-sidewallet"
            onClick={() => setWalletMenu((v) => !v)}
            title="Hyperliquid account, and the wallet menu"
            aria-haspopup="menu"
            aria-expanded={walletMenu}
          >
            {hlAcct?.account ? <Avatar addr={hlAcct.account} /> : <span className="kb-avatar hl-chiphex" aria-hidden="true" />}
            <span>
              <small className="hl-chiplbl">HYPERLIQUID</small>
              <b className="kb-mono">{hlAcct?.account ? short(hlAcct.account) : "Paper account"}</b>
              <small className={hlAcct?.account && hlAcct.approval && hlAcct.fee_ok !== false && hlReach !== "down" ? "hl-chipok" : "hl-chipwarn"} title={hlReach === "down" ? "Your account is saved, but Hyperliquid is not answering. Check your internet connection, and that security software (antivirus or firewall) is not blocking BotBun. Retrying every 30 seconds." : undefined}>
                {hlAcct?.account ? (hlAcct.approval ? (hlReach === "down" ? "can't reach Hyperliquid · retrying" : hlAcct.fee_ok === false ? `${hlAcct.network} · approve fee` : `${hlAcct.network} · connected`) : `${hlAcct.network} · not approved`) : "Not connected"}
              </small>
            </span>
          </button>
          <button
            className="kb-sidelink"
            onClick={() => {
              const next = !collapsed;
              setCollapsed(next);
              try {
                localStorage.setItem("botbun:board-side", next ? "1" : "0");
              } catch {
                // Not remembered; still applied.
              }
            }}
            title={collapsed ? "Expand" : "Collapse"}
          >
            <Svg d={collapsed ? "M9 6l6 6-6 6" : "M15 6l-6 6 6 6"} size={16} />
            <span>Collapse</span>
          </button>
        </div>
      </aside>

      <div className="kb-content">
        <header className="kb-top">
          <div className="kb-crumb">{crumb}</div>
          <div className="kb-topright">
            <button
              className={`kb-pillbtn kb-tradebtn${railOpen ? " on" : ""}`}
              onClick={() => setRailOpen(!railOpen)}
              title={railOpen ? "Hide the trade panel" : "Trade by hand, see positions"}
              aria-pressed={railOpen}
            >
              <Svg d="M7 17 17 7M9 7h8v8" size={15} />
              {railOpen ? "Hide trade" : "Trade"}
            </button>
            <span className="kb-pillbtn" title="All agents trade Hyperliquid perps (paper)">● <b>Hyperliquid</b></span>
            <HlSearch
              onOpen={(coin) => {
                (window as unknown as { __hlOpenCoin?: string }).__hlOpenCoin = coin;
                window.dispatchEvent(new CustomEvent("hl-open-coin", { detail: coin }));
                go("market");
              }}
            />
            <button
              className="kb-iconbtn"
              title={dark ? "Switch to light" : "Switch to dark"}
              aria-label="Switch theme"
              onClick={() => {
                const next: ThemePref = dark ? "light" : "dark";
                setTheme(next);
                setThemePref(next);
              }}
            >
              <Svg d={dark ? "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM12 1v2M12 21v2M4.2 4.2l1.4 1.4M18.4 18.4l1.4 1.4M1 12h2M21 12h2M4.2 19.8l1.4-1.4M18.4 5.6l1.4-1.4" : "M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"} size={17} />
            </button>
            <button className="kb-iconbtn" title="Lock the app" aria-label="Lock the app" onClick={lockNow}>
              <Svg d="M6 11h12v10H6zM8 11V8a4 4 0 0 1 8 0v3" size={17} />
            </button>
          </div>
        </header>

        <div className="kb-strip" role="status">
          <span>
            Hyperliquid <b>paper</b>
          </span>
          <span>
            App <b>{lock?.unlocked ? "unlocked" : lock?.configured ? "locked" : "no password"}</b>
          </span>
          <HlStrip />
        </div>

        <div className={`kb-shell${railOpen ? "" : " norail"}`}>
          <main className="kb-page">
            {view === "control" && <HlMission onAgents={() => go("studio")} onSources={() => { setSettingsRow("sources"); go("settings"); }} onAiSettings={() => { setSettingsRow("ai"); go("settings"); }} onAccount={() => go("wallets")} onAiHistory={(id) => { setAiAgent(id); go("aihistory"); }} onPositions={(n) => { try { localStorage.setItem("hl:pos-sec", n); } catch { /* opens on its last tab */ } go("portfolio"); }} />}
            {view === "aihistory" && <HlAiHistory agentId={aiAgent} onBack={() => go("control")} />}
            {view === "studio" && <HlAgents onPositions={() => go("portfolio")} onAiHistory={(id) => { setAiAgent(id); go("aihistory"); }} />}
            {view === "market" && <HlMarkets onWallet={() => go("wallets")} />}
            {(view === "portfolio" || view === "performance") && (
              <div className="hl-postabs" role="tablist" aria-label="Positions">
                <button role="tab" aria-selected={view === "portfolio"} className={view === "portfolio" ? "on" : ""} onClick={() => go("portfolio")}>Open trades</button>
                <button role="tab" aria-selected={view === "performance"} className={view === "performance" ? "on" : ""} onClick={() => go("performance")}>History &amp; P&amp;L</button>
              </div>
            )}
            {view === "performance" && <HlPerformance />}
            {view === "wallets" && <HlWallet />}
            {view === "portfolio" && <HlPortfolio onAgents={() => go("studio")} />}
            {view === "settings" && (
              <SettingsView
                startOn={settingsRow}
                onStarted={() => setSettingsRow("")}
                themePref={themePref}
                onTheme={(p) => {
                  setTheme(p);
                  setThemePref(p);
                  setThemeTick((n) => n + 1);
                }}
              />
            )}
          </main>

          <aside className="kb-rail" aria-label="Trade and positions" hidden={!railOpen}>
            <section className="kb-card kb-railcard">
              <div className="kb-railtabs" role="tablist">
                <button role="tab" aria-selected={railTab === "trade"} onClick={() => setRailTab("trade")}>
                  Trade
                </button>
                <button role="tab" aria-selected={railTab === "pos"} onClick={() => setRailTab("pos")}>
                  Positions {railCount > 0 && <span className="kb-count">{railCount}</span>}
                </button>
                <button className="kb-railclose" aria-label="Close the trade panel" title="Close the trade panel" onClick={() => setRailOpen(false)}>
                  {"✕"}
                </button>
              </div>
              <div className="kb-railbody" hidden={railTab !== "trade"}>
                <HlTradeBox onWallet={() => go("wallets")} />
              </div>
              <div className="kb-railbody" hidden={railTab !== "pos"}>
                <HlRailPositions onPositions={() => go("portfolio")} onCount={setRailCount} />
              </div>
            </section>
          </aside>
        </div>
      </div>
    </div>
  );
}

/// The Settings page's sections: key, name, one-line hint, icon, what it covers.
const SETTING_SECTIONS: [string, string, string, string, string][] = [
  ["general", "General", "Theme, auto-lock and updates", "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 2v3M12 19v3M2 12h3M19 12h3", "How the app looks, auto-lock, and updates."],
  ["trading", "Trading", "Limits and leverage", "M4 18 9 12l4 3 7-8M15 7h5v5", "Per-trade and loss limits for paper, Hyperliquid testnet and Hyperliquid mainnet, and the most leverage any trade may use."],
  ["ai", "AI", "Who answers, and on what", "M12 3l1.8 4.7L18.5 9.5l-4.7 1.8L12 16l-1.8-4.7L5.5 9.5l4.7-1.8z", "The AI that picks trades for AI-trader agents, and gives the second opinion. Use a cloud key, or a free model on this PC."],
  ["security", "Security", "Terms you accepted", "M6 11h12v9H6zM8 11V7a4 4 0 0 1 8 0v4", "The Terms and Privacy Policy you accepted. Hyperliquid's trading key is on the Account page, encrypted by Windows; no private key is ever asked for."],
  ["activity-logs", "Activity logs", "Everything, kept", "M4 6h16M4 12h16M4 18h10", "What the app did, recorded in a tamper-evident file on this computer."],
  ["data", "Data", "Where prices come from", "M12 4c4.4 0 8 1.3 8 3s-3.6 3-8 3-8-1.3-8-3 3.6-3 8-3zM4 7v10c0 1.7 3.6 3 8 3s8-1.3 8-3V7", "Where market data comes from."],
];

function SettingsView({
  themePref,
  onTheme,
  startOn,
  onStarted,
}: {
  themePref: ThemePref;
  onTheme: (p: ThemePref) => void;
  /// A row to open on arrival, when another screen pointed at one.
  startOn?: RowId;
  onStarted?: () => void;
}) {
  const [fx, setFxOn] = useState(fxOn);
  // The section on screen: the one a screen sent you to, else the last one
  // you looked at, else General.
  const [sec, setSec] = useState<string>(() => {
    const sent = startOn ? settingsGroupOf(startOn) : undefined;
    if (sent) return sent;
    try {
      const last = localStorage.getItem("botbun:settings-section");
      if (last && SETTING_SECTIONS.some(([k]) => k === last)) return last;
    } catch {
      // Not remembered; General.
    }
    return "general";
  });
  useEffect(() => {
    const sent = startOn ? settingsGroupOf(startOn) : undefined;
    if (sent) setSec(sent);
  }, [startOn]);
  const pick = (k: string) => {
    setSec(k);
    try {
      localStorage.setItem("botbun:settings-section", k);
    } catch {
      // Still shown; just not remembered.
    }
  };
  const cur = SETTING_SECTIONS.find(([k]) => k === sec) ?? SETTING_SECTIONS[0];

  return (
    <>
      <div className="kb-pagehead">
        <div>
          <h1>Settings</h1>
          <p>Stored on this computer only.</p>
        </div>
      </div>
      <div className="kb-setlayout">
        <nav className="kb-setnav" aria-label="Settings sections">
          {SETTING_SECTIONS.map(([k, label, hint, d]) => (
            <button key={k} aria-current={sec === k ? "page" : undefined} onClick={() => pick(k)}>
              <Svg d={d} size={18} />
              <span>
                <b>{label}</b>
                <small>{hint}</small>
              </span>
            </button>
          ))}
        </nav>
        <section className="kb-card kb-setbody" aria-label={cur[1]}>
          <div className="kb-sethead">
            <h2>{cur[1]}</h2>
            <p>{cur[4]}</p>
          </div>
          {sec === "general" ? (
            <div className="kb-setlist">
              <div className="kb-setline">
                <div>
                  <b>Theme</b>
                  <small>Applies to this window, the rail and the widget together.</small>
                </div>
                <Seg opts={[["light", "Light"], ["dark", "Dark"], ["system", "System"]]} value={themePref} onChange={onTheme} />
              </div>
              <div className="kb-setline">
                <div>
                  <b>Animated background</b>
                  <small>
                    A slow particle network and grid behind this window, in the dark theme. It never takes clicks and pauses
                    while the window is hidden. Turn it off on a slow computer.
                  </small>
                </div>
                <button
                  className={`st4-switch ${fx ? "on" : ""}`}
                  role="switch"
                  aria-checked={fx}
                  aria-label="Animated background"
                  onClick={() => {
                    setFx(!fx);
                    setFxOn(!fx);
                  }}
                >
                  <i />
                </button>
              </div>
              <AutoLockLine />
              <UpdateLine />
            </div>
          ) : sec === "trading" ? (
            <HlSettingsTrading />
          ) : (
            <div className="kb-setlist">
              <div className="kb-settingshost">
                <SettingsPanel page={sec} startOn={startOn} onStarted={onStarted} />
              </div>
            </div>
          )}
        </section>
      </div>
    </>
  );
}
