import { createContext, useContext, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { invoke } from "./invoke";
import { every } from "./poll";
import HlSources from "./hl/HlSources";
import HlTradeBox from "./hl/HlTradeBox";
import HlRailPositions from "./hl/HlRailPositions";

// The cover page draws these at eight times the size the rail does, and the
// rail's 256px mark is visibly soft at that scale. Downscaled from the source
// art rather than shipped at full size: 1.5 MB of PNG for one screen that is
// seen once is 1.5 MB in every installer.
import botbunLogo from "./assets/botbun-logo.png";

/** Start moving the window, unless the press was meant for a control.
 *
 * `data-tauri-drag-region` does the same thing, but only when the press lands
 * on the element carrying it — and once the header filled with buttons there
 * was almost nothing left carrying it. Doing it here means the exclusion is
 * written down ("anything you could click") rather than implied by which
 * elements happened to get the attribute.
 */
function grabWindow(e: React.MouseEvent) {
  if (e.button !== 0) return;
  if ((e.target as HTMLElement).closest("button, input, select, a, code")) return;
  getCurrentWindow().startDragging().catch(() => {});
}

/** Press and move to drag the window; press and release to do the thing.
 *
 * For controls that fill their whole window, where `grabWindow` is no help
 * precisely because it refuses to drag from a control. The folded sliver is
 * thirty pixels wide and almost entirely a button: a 16px strip above it was
 * the only place that moved the window, which is a target nobody finds and
 * fewer people hit.
 *
 * The two gestures cannot simply both be bound. `startDragging` hands the
 * mouse to the window manager, and from that moment no mousemove, mouseup or
 * click reaches the page — so a click handler alongside it never fires, and
 * one that did would fire on every drag. Movement is what separates them:
 * past a few pixels it is a drag, and a release before that is a click.
 *
 * The threshold matters in one direction only. Too small and an unsteady hand
 * drags the window when it meant to open the rail; too large and a short
 * deliberate drag opens the rail instead of moving it. Four pixels is inside
 * the slop of a normal click and well under any intended movement.
 */
function pressToMoveOrOpen(open: () => void) {
  return (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    const x0 = e.clientX;
    const y0 = e.clientY;
    let dragging = false;

    const stop = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    const onMove = (m: MouseEvent) => {
      if (dragging) return;
      if (Math.abs(m.clientX - x0) + Math.abs(m.clientY - y0) < 4) return;
      dragging = true;
      // Released before the window manager takes over, so nothing is left
      // listening for events that will never arrive.
      stop();
      getCurrentWindow().startDragging().catch(() => {});
    };
    const onUp = () => {
      stop();
      if (!dragging) open();
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };
}

/// The right sidebar: portfolio, four tabs, and a conversation.
///
/// Built to the reference layout, with one difference that matters — every
/// number here is live. The reference ships hardcoded arrays (ETH $9,342.11,
/// PEPE +12.3%), which is right for a design file and the one thing not to
/// copy into a trading app: an invented price is indistinguishable from one
/// you could act on.
///
/// It is also self-contained. Choosing a token, swapping, or asking a question
/// happens here and stays here; nothing in this panel navigates the window
/// behind it. That is the point of a sidebar — you keep what you were doing.

export type LockState = { configured: boolean; unlocked: boolean };
/// A line of history, read from the tamper-evident ledger.
export type Activity = {
  ts: number;
  kind: string;
  what: string;
  detail: string;
  tx: string | null;
};
/// Is this the docked window, or the rail inside the full app?
///
/// The dock window is undecorated — no title bar, no close button, nothing to
/// drag — because it is meant to sit against the screen edge. Dock.tsx used to
/// supply that chrome itself; when the dock was pointed at this component
/// instead, the chrome went with it, leaving a window that could not be moved
/// and had no way back to the full app.
const DOCKED = typeof window !== "undefined" && window.location.hash === "#dock";


/// The width below which the dock is a sliver rather than a rail.
///
/// The folded window is thirty pixels wide. Nothing in this panel fits in
/// thirty pixels, and rendering it anyway produced a scrollbar with a corner
/// of a portfolio in it.
const SLIVER_MAX = 80;

/// The rail: the dock window (`#dock`), BotBun's compact side panel.
///
/// The token-trading rail this replaced (holdings, swaps, trending lists, the
/// chat) belonged to the swap app BotBun was copied from and is gone
/// (2026-12-01). What is left is the same trade panel and positions list as the
/// main window's Trade panel, behind the same gates: the Terms, and the app
/// password lock.
export default function Sidebar() {
  // Only the rail is a window of its own; inside the full app there is nothing
  // to place.
  useRememberPlacement(DOCKED);
  const [narrow, setNarrow] = useState(
    typeof window !== "undefined" && window.innerWidth < SLIVER_MAX
  );
  // `null` while unknown and while it cannot be read. Unknown is not "accepted"
  // - but it is also not a reason to block somebody out of an app they have
  // already agreed to, so a failed read falls through rather than trapping
  // them behind a screen that cannot load its own documents.
  const [legal, setLegal] = useState<LegalState | null>(null);
  const [lock, setLock] = useState<LockState | null>(null);
  // Why the lock state could not be read. The backend registers its state
  // during `setup`, and the window can finish loading first, so the first
  // answers are sometimes "state not managed": retried before it is reported.
  const [bootErr, setBootErr] = useState("");
  const bootTries = useRef(0);
  const [tab, setTab] = useState<"trade" | "pos">("trade");
  const [count, setCount] = useState(0);

  const bootFailed = (e: unknown) => {
    bootTries.current += 1;
    if (bootTries.current <= 12) {
      setTimeout(load, 400);
      return;
    }
    setBootErr(String(e));
  };

  const load = () => {
    invoke<LockState>("trader_lock_state")
      .then((s) => {
        setLock(s);
        bootTries.current = 0;
        setBootErr("");
      })
      .catch(bootFailed);
    // Asked on every start, not only the first: the versions on this build
    // are what matter, and a bump has to reach people who set up long ago.
    invoke<LegalState>("legal_state").then(setLegal).catch(() => setLegal(null));
  };
  useEffect(() => {
    const onResize = () => setNarrow(window.innerWidth < SLIVER_MAX);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    load();
    const stopLoad = every(load, 30_000);
    // The app locks itself (idle, or by hand in the other window). The rail
    // has to follow, or it sits there looking usable while the app is locked.
    const relock = listen("trader-locked", () =>
      setLock((l) => (l ? { ...l, unlocked: false } : l))
    );
    return () => {
      stopLoad();
      relock.then((f) => f());
    };
  }, []);

  // Folded to the screen edge. A tab, and the way back - which is the whole
  // job of a sliver: to be small and to still be a door.
  if (DOCKED && narrow) {
    return (
      <div className="sb-sliverwrap">
        {/* The whole sliver moves the window: drag it, or click it to open. */}
        <div className="sb-slivergrip" onMouseDown={grabWindow} title="Drag to move" />
        <button
          className="sb-sliver"
          title="Drag to move · click to open BotBun"
          onMouseDown={pressToMoveOrOpen(() => invoke("show_dock", { width: null }))}
        >
          <img className="sb-mark" src={botbunLogo} alt="" />
          <span className="sb-slivertext bb-word">BOT<span>BUN</span></span>
        </button>
      </div>
    );
  }

  // Nothing is shown until it is known. Unknown is not unlocked.
  if (lock === null) {
    return (
      <aside className="sb sb-setupwide">
        <section className="sb-panel sb-first">
          <div className="sb-firsthead">
            <span className="sb-wordmark">
              <img className="sb-mark" src={botbunLogo} alt="" />
              <b className="bb-word">BOT<span>BUN</span></b>
            </span>
            <span className="sb-winbtns">
              <span className="dim">{bootErr ? "stuck" : "starting"}</span>
              <WindowControls />
            </span>
          </div>
          {bootErr ? (
            <>
              <div className="sb-title">Could not read this machine's setup</div>
              <p className="sb-why warn">
                Nothing has changed and nothing is at risk: the app cannot yet tell whether it is locked. It will not open
                the trade panel until it can.
              </p>
              <p className="sb-err">{bootErr}</p>
              <button className="sb-primary sb-wide" onClick={load}>
                Try again
              </button>
            </>
          ) : (
            <p className="sb-empty">Reading this machine's setup…</p>
          )}
        </section>
      </aside>
    );
  }

  // Above the lock: agreeing to the terms does not need the app open, and a
  // locked user who has never accepted should not have to type a password to
  // reach a screen that then tells them they may not proceed.
  if (legal !== null && !legal.accepted) {
    return (
      <aside className="sb sb-setupwide">
        <LegalGate onAgree={() => setLegal({ ...legal, accepted: true })} />
      </aside>
    );
  }

  // The app password lock, the same as the main window's.
  if (lock.configured && !lock.unlocked) {
    return (
      <aside className="sb">
        <Unlock onDone={() => { setLock({ ...lock, unlocked: true }); load(); }} />
      </aside>
    );
  }

  return (
    <aside className="sb">
      {/* The title bar, because an undecorated window has none of its own.
          The empty space beside the lock-up is the handle. */}
      <header className="sb-top" onMouseDown={grabWindow}>
        <div className="sb-brand">
          <img src={botbunLogo} alt="" width={38} height={38} className="sb-hex" style={{ objectFit: "contain" }} />
          <span className="sb-lockup bb-word">BOT<span>BUN</span></span>
        </div>
        <div className="sb-topacts">
          {DOCKED && (
            <button className="sb-dockbtn" title="Open BotBun" onClick={() => invoke("show_main").catch(() => {})}>
              &#10530;
            </button>
          )}
          {/* Minimise means folding to the edge: the dock sets skipTaskbar,
              so there is no taskbar button to come back from. */}
          {DOCKED && (
            <button className="sb-dockbtn" title="Fold to the edge" onClick={() => invoke("collapse_dock")}>
              &#8211;
            </button>
          )}
          {DOCKED && (
            <button className="sb-dockbtn" title="Close to the tray" onClick={() => invoke("hide_dock")}>
              &#10005;
            </button>
          )}
        </div>
      </header>
      <section className="kb-card kb-railcard">
        <div className="kb-railtabs" role="tablist">
          <button role="tab" aria-selected={tab === "trade"} onClick={() => setTab("trade")}>
            Trade
          </button>
          <button role="tab" aria-selected={tab === "pos"} onClick={() => setTab("pos")}>
            Positions {count > 0 && <span className="kb-count">{count}</span>}
          </button>
        </div>
        <div className="kb-railbody" hidden={tab !== "trade"}>
          <HlTradeBox onWallet={() => invoke("show_main").catch(() => {})} />
        </div>
        <div className="kb-railbody" hidden={tab !== "pos"}>
          <HlRailPositions onPositions={() => invoke("show_main").catch(() => {})} onCount={setCount} />
        </div>
      </section>
    </aside>
  );
}

/// The lock screen.
///
/// The key is encrypted with the password and decrypted into memory for as
/// long as the wallet is unlocked, which now lasts until the window is put
/// away rather than until a timer runs out. There is no way past this and no
/// reset: without the password the
/// database holds noise, which is the property the password was chosen for.
/// Minimise and close-to-tray for the screens that come before the rail:
/// "starting" and "locked". The dock is undecorated and always on top, so
/// without these the only thing to do while it reads the machine's setup, or
/// while it waits for a password nobody has time to type yet, was to wait.
/// The same two commands setup uses, for the same reasons given there.
function WindowControls() {
  return (
    <>
      <button
        className="sb-setupmin"
        title="Minimise"
        onClick={() => invoke("setup_minimise").catch(() => {})}
      >
        <Ico d={ICON.minus} size={14} />
      </button>
      <button
        className="sb-setupmin"
        title="Close to the tray"
        onClick={() => invoke("hide_dock").catch(() => {})}
      >
        <Ico d={ICON.close} size={14} />
      </button>
    </>
  );
}

export function Unlock({ onDone }: { onDone: () => void }) {
  const [pw, setPw] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const go = async () => {
    if (!pw || busy) return;
    setBusy(true);
    setErr("");
    try {
      await invoke("trader_unlock", { password: pw });
      setPw("");
      onDone();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="sb-panel sb-first">
      <div className="sb-firsthead">
        <span className="sb-wordmark">
          <img className="sb-mark" src={botbunLogo} alt="" />
          <b className="bb-word">BOT<span>BUN</span></b>
        </span>
        <span className="sb-winbtns">
          <span className="dim">locked</span>
          <WindowControls />
        </span>
      </div>

      <div className="sb-title">Unlock BotBun</div>
      <p className="sb-empty">
        {"Enter your app password. Your agents keep running while the app is locked."}
      </p>

      <input
        type="password"
        autoFocus
        className="sb-addr"
        placeholder="Password"
        value={pw}
        onChange={(e) => setPw(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && go()}
      />

      {err && <p className="sb-err">{err}</p>}

      <button className="sb-primary sb-wide" disabled={busy || !pw} onClick={go}>
        {busy ? "Unlocking..." : "Unlock"}
      </button>

      {/* Said plainly rather than discovered. There is no recovery path by
          design, and someone who has lost the password needs to know that now
          rather than after another twenty attempts. */}
      <p className="sb-warn">
        {"There's no reset. If you forget it, the app's local data has to be cleared to get back in. Your money on Hyperliquid stays in your own wallet."}
      </p>
    </section>
  );
}

/// Where you are, what is left, and which of it you have to do.
///
/// A bare "3 of 6" says how far but not how far through *what*, and gives no
/// way to tell a step that must be done from one that need not be. This names
/// every step up front so the whole shape is visible before the first click.
/// Icons, drawn rather than fetched.
///
/// A stroked 24-grid set, inherited colour, so every one of them takes the
/// palette from whatever it sits in and none of them costs a request. The
/// alternative was an emoji per row, which renders differently on every
/// machine and cannot be made to match a border.
function Ico({ d, size = 18 }: { d: string; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={d} />
    </svg>
  );
}

const ICON = {
  lock: "M7 11V7a5 5 0 0 1 10 0v4M5 11h14v10H5z",
  eye: "M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7z M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  eyeOff: "M3 3l18 18M10.6 10.6a3 3 0 0 0 4.2 4.2M9.9 5.1A9.7 9.7 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-3.2 4M6.2 6.2A17 17 0 0 0 2 12s3.5 7 10 7c1.3 0 2.4-.2 3.5-.6",
  plus: "M12 5v14M5 12h14",
  download: "M12 3v12M7 11l5 5 5-5M5 21h14",
  globe: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c2.5 2.7 2.5 15.3 0 18-2.5-2.7-2.5-15.3 0-18z",
  key: "M15 7a4 4 0 1 1-3.5 5.9L4 20.4V22H2v-3l8.1-8.1A4 4 0 0 1 15 7z",
  coin: "M12 2v20M17 6.5C17 4.6 14.8 3 12 3S7 4.6 7 6.5 9.2 10 12 10s5 1.6 5 3.5-2.2 3.5-5 3.5-5-1.6-5-3.5",
  calendar: "M7 3v3M17 3v3M3 8h18M5 5h14v16H5z",
  chart: "M4 20V10M10 20V4M16 20v-7M22 20H2",
  cpu: "M9 3v2M15 3v2M9 19v2M15 19v2M3 9h2M3 15h2M19 9h2M19 15h2M5 5h14v14H5zM9 9h6v6H9z",
  cloud: "M6.5 19a4.5 4.5 0 0 1 .6-9 6 6 0 0 1 11.5 1.6A3.9 3.9 0 0 1 18 19z",
  shield: "M12 3l8 3v6c0 4.5-3.2 7.9-8 9-4.8-1.1-8-4.5-8-9V6z",
  info: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 11v5M12 7.5v.5",
  check: "M4 12.5 9.5 18 20 6.5",
  minus: "M5 12h14",
  arrow: "M4 12h15M13 6l6 6-6 6",
  spark: "M13 2 4 14h6l-1 8 9-12h-6z",
  code: "M9 7l-6 5 6 5M15 7l6 5-6 5",
  net: "M12 9a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5zM5 20a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5zM19 20a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5zM12 9v3M12 12H6.5A1.5 1.5 0 0 0 5 13.5V15M12 12h5.5a1.5 1.5 0 0 1 1.5 1.5V15",
  close: "M6 6l12 12M18 6L6 18",
  swap: "M7 4v13M7 4L4 7M7 4l3 3M17 20V7M17 20l-3-3M17 20l3-3",
  brain: "M9.5 3A3 3 0 0 0 7 7.6 3 3 0 0 0 6 13a3 3 0 0 0 2 2.8V18a3 3 0 0 0 4 2.8M14.5 3A3 3 0 0 1 17 7.6 3 3 0 0 1 18 13a3 3 0 0 1-2 2.8V18a3 3 0 0 1-4 2.8M12 4v16",
};

/// Open the window out while setup is on screen, and put it back after.
///
/// The rail is three hundred and eighty pixels against the edge of the screen,
/// which is right for watching a position and wrong for the half hour before
/// there is one — six steps, a key to write down, three limits to think about.
/// Only in the docked window; the full window is already large enough.
function useSetupWindow(cover?: boolean) {
  useEffect(() => {
    if (!DOCKED) return;
    invoke("setup_window", { wide: true, cover: !!cover }).catch(() => {});
    return () => {
      invoke("setup_window", { wide: false }).catch(() => {});
    };
  }, []);
}

type LegalDoc = {
  id: string;
  title: string;
  version: string;
  body: string;
  sha256: string;
  kind: string;
  effective_date: string;
  keccak256: string;
};

type LegalEntry = {
  terms_version: string;
  terms_sha256: string;
  privacy_version: string;
  privacy_sha256: string;
  app_version: string;
  at: number;
  matches_build: boolean;
};

type LegalState = {
  accepted: boolean;
  terms_version: string;
  privacy_version: string;
  at: number;
  superseded: boolean;
};

/// A document, whole, over the top of the screen that asked about it.
///
/// Not a link to a website: a local-first app that had to reach the internet
/// to show you its own terms would be contradicting their first clause. Not
/// inlined into the acceptance card either — seven thousand words in a panel
/// with three checkboxes under it is a scroll bar people drag to the bottom
/// without reading, which is worse than a link.
function LegalDocument({ doc, onClose }: { doc: LegalDoc; onClose: () => void }) {
  return (
    <div className="kv-docwrap" onClick={onClose}>
      <div className="kv-doc" onClick={(e) => e.stopPropagation()}>
        <div className="kv-dochead">
          <b>{doc.title}</b>
          <span className="dim">Version {doc.version}</span>
          <button className="sb-setupmin" onClick={onClose} title="Close">
            <Ico d={ICON.close} size={15} />
          </button>
        </div>
        <div className="kv-docbody">
          {doc.body.split("\n").map((line, i) => {
            if (line.startsWith("## ")) return <h3 key={i}>{line.slice(3)}</h3>;
            if (line.startsWith("# ")) return <h2 key={i}>{line.slice(2)}</h2>;
            if (line.startsWith("*") && line.endsWith("*"))
              return (
                <p className="kv-docnote" key={i}>
                  {line.slice(1, -1)}
                </p>
              );
            if (!line.trim()) return null;
            return <p key={i}>{line}</p>;
          })}
        </div>
        <div className="kv-docfoot">
          {/* The fingerprint of the text above, which is what the acceptance
              record stores. Shown because a record nobody can check against
              what they read is a record that asks to be taken on trust. */}
          <span className="dim">SHA-256 {doc.sha256.slice(0, 16)}…</span>
          <button className="sb-secondary" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}

/// The five things worth knowing before any of the rest of setup.
const LEGAL_POINTS = [
  {
    icon: ICON.key,
    title: "You are in control",
    sub: "Self-custodial. You hold the wallet, the keys and the funds — and nobody can recover them for you.",
  },
  {
    icon: ICON.chart,
    title: "Trading involves risk",
    sub: "Digital assets can lose some or all of their value. Nothing here guarantees a profit.",
    warn: true,
  },
  {
    icon: ICON.brain,
    title: "AI can make mistakes",
    sub: "Its analysis is assistance, not financial advice and not a prediction.",
  },
  {
    icon: ICON.swap,
    title: "Transactions may be irreversible",
    sub: "Check the token, network, amount, fees and permissions before you authorise anything.",
  },
  {
    icon: ICON.net,
    title: "External providers have their own policies",
    sub: "Connect an AI, RPC or data provider and that provider's own terms apply to it.",
  },
];

/// The wallet's idle auto-lock: off, or locked after so many minutes nobody
/// used a window. Loosening it asks for the password.
function AutoLockSetting() {
  const [cfg, setCfg] = useState<{ minutes: number; keep_armed: boolean } | null>(null);
  const [pw, setPw] = useState("");
  const [err, setErr] = useState("");
  const [saved, setSaved] = useState("");
  const [want, setWant] = useState<{ minutes: number; keep_armed: boolean } | null>(null);
  useEffect(() => {
    invoke<{ minutes: number; keep_armed: boolean }>("trader_auto_lock")
      .then((c) => {
        setCfg(c);
        setWant(c);
      })
      .catch(() => {});
  }, []);
  if (!cfg || !want) return null;
  const looser =
    (want.minutes === 0 && cfg.minutes !== 0) || (cfg.minutes !== 0 && want.minutes > cfg.minutes) || (want.keep_armed && !cfg.keep_armed);
  const changed = want.minutes !== cfg.minutes || want.keep_armed !== cfg.keep_armed;
  return (
    <div className="sb-autolock">
      <p className="sb-empty">
        <b>Auto-lock when idle.</b> After this long with no mouse or keyboard in BotBun, the key leaves memory: nothing else on
        this computer can read it out while you are away.
      </p>
      <select
        className="sb-addr"
        value={want.minutes}
        onChange={(e) => setWant({ ...want, minutes: Number(e.target.value) })}
        aria-label="Auto-lock after"
      >
        {[
          [5, "After 5 minutes idle"],
          [15, "After 15 minutes idle"],
          [30, "After 30 minutes idle"],
          [60, "After 1 hour idle"],
          [240, "After 4 hours idle"],
          [0, "Never (not recommended)"],
        ].map(([v, l]) => (
          <option key={v} value={v}>
            {l}
          </option>
        ))}
      </select>
      <label className="sb-check">
        <input type="checkbox" checked={want.keep_armed} onChange={(e) => setWant({ ...want, keep_armed: e.target.checked })} />
        <span>Stay unlocked while a Live strategy or a stop-loss still needs to sign (otherwise they pause until you unlock)</span>
      </label>
      {changed && looser && <Secret placeholder="Your password, to loosen the auto-lock" value={pw} onChange={setPw} />}
      {changed && (
        <button
          className="sb-secondary sb-wide"
          disabled={looser && !pw}
          onClick={() =>
            invoke<{ minutes: number; keep_armed: boolean }>("trader_set_auto_lock", {
              minutes: want.minutes,
              keepArmed: want.keep_armed,
              password: pw,
            })
              .then((c) => {
                setCfg(c);
                setWant(c);
                setPw("");
                setErr("");
                setSaved("Saved.");
              })
              .catch((e) => setErr(String(e)))
          }
        >
          Save auto-lock
        </button>
      )}
      {saved && !changed && <p className="sb-empty">{saved}</p>}
      {err && <p className="sb-err">{err}</p>}
    </div>
  );
}

/// Terms and privacy, before anything is created.
///
/// Placed here rather than at the end because everything after it makes
/// something: a password, a key, a wallet that can be funded. Consent obtained
/// after the thing it governs already exists is consent to a fait accompli.
function LegalStep({ onAgree }: { onAgree: () => void }) {
  const [docs, setDocs] = useState<LegalDoc[] | null>(null);
  const [showing, setShowing] = useState<LegalDoc | null>(null);
  const [prior, setPrior] = useState<LegalState | null>(null);
  const [past, setPast] = useState<LegalEntry[]>([]);
  // Three separate acknowledgements, none of them pre-ticked. A single box
  // covering all three is one click that stands for three different things.
  const [okTerms, setOkTerms] = useState(false);
  const [okPrivacy, setOkPrivacy] = useState(false);
  const [okSelf, setOkSelf] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  useEffect(() => {
    invoke<LegalDoc[]>("legal_documents").then(setDocs).catch(() => {});
    invoke<LegalState>("legal_state").then(setPrior).catch(() => {});
    invoke<LegalEntry[]>("legal_history").then(setPast).catch(() => {});
  }, []);

  const terms = docs?.find((d) => d.id === "terms");
  const privacy = docs?.find((d) => d.id === "privacy");
  // Offered, not agreed to. The MIT licence grants rights rather than asking
  // for them, so it gets a link and no checkbox.
  const license = docs?.find((d) => d.id === "license");
  const all = okTerms && okPrivacy && okSelf;

  return (
    <>
      {showing && <LegalDocument doc={showing} onClose={() => setShowing(null)} />}

      <div className="kv-eyebrow">
        <Ico d={ICON.shield} size={17} />
        Before you start
      </div>
      <h1 className="kv-steptitle">
        Please review and accept
        <br />
        the Terms of Use
      </h1>
      <p className="sb-lede">
        These cover how BotBun works, what to expect from it, and what stays your
        responsibility.
      </p>

      {prior?.superseded && (
        <p className="sb-why warn">
          <b>These documents have changed.</b> You accepted version {prior.terms_version}{" "}
          previously; this release carries {terms?.version ?? "a newer version"}. Please read
          them again before continuing.
        </p>
      )}

      <div className="kv-points">
        {LEGAL_POINTS.map((p) => (
          <div className={p.warn ? "kv-point warn" : "kv-point"} key={p.title}>
            <span className="kv-pointicon">
              <Ico d={p.icon} size={19} />
            </span>
            <span className="kv-pointtext">
              <b>{p.title}</b>
              <span>{p.sub}</span>
            </span>
          </div>
        ))}
      </div>

      <div className="kv-consents">
        <label className="kv-consent">
          <input type="checkbox" checked={okTerms} onChange={(e) => setOkTerms(e.target.checked)} />
          <span>
            I have read and agree to the{" "}
            <button
              type="button"
              className="kv-doclink"
              disabled={!terms}
              onClick={() => terms && setShowing(terms)}
            >
              Terms of Use
            </button>
            .
          </span>
          <button
            type="button"
            className="kv-viewdoc"
            disabled={!terms}
            onClick={() => terms && setShowing(terms)}
          >
            View
          </button>
        </label>

        <label className="kv-consent">
          <input
            type="checkbox"
            checked={okPrivacy}
            onChange={(e) => setOkPrivacy(e.target.checked)}
          />
          <span>
            I have read the{" "}
            <button
              type="button"
              className="kv-doclink"
              disabled={!privacy}
              onClick={() => privacy && setShowing(privacy)}
            >
              Privacy &amp; Local Data Policy
            </button>
            .
          </span>
          <button
            type="button"
            className="kv-viewdoc"
            disabled={!privacy}
            onClick={() => privacy && setShowing(privacy)}
          >
            View
          </button>
        </label>

        <label className="kv-consent">
          <input type="checkbox" checked={okSelf} onChange={(e) => setOkSelf(e.target.checked)} />
          <span>
            I control my wallet and am responsible for my trading decisions and the
            transactions I authorise.
          </span>
        </label>
      </div>

      {err && <p className="sb-err">{err}</p>}

      <button
        className="sb-primary sb-wide"
        disabled={!all || busy}
        onClick={() => {
          setBusy(true);
          setErr("");
          invoke("legal_accept")
            .then(onAgree)
            .catch((e) => setErr(String(e)))
            .finally(() => setBusy(false));
        }}
      >
        Agree and continue <Ico d={ICON.arrow} size={17} />
      </button>
      <button
        className="sb-secondary sb-wide"
        disabled={busy}
        onClick={() => invoke("legal_decline").catch(() => {})}
      >
        Decline and exit
      </button>

      {license && (
        <p className="sb-info">
          <Ico d={ICON.code} size={15} />
          <span>
            Source code is open under the{" "}
            <button type="button" className="kv-doclink" onClick={() => setShowing(license)}>
              MIT License
            </button>
            {" "}— read, modify and redistribute it. Nothing to agree to; it grants rights
            rather than asking for them.
          </span>
        </p>
      )}

      {past.length > 0 && (
        <div className="kv-history">
          <b>What you have accepted before</b>
          {past.map((e) => (
            <span key={e.at}>
              Terms v{e.terms_version} and Privacy v{e.privacy_version}
              {e.app_version && ` on BotBun ${e.app_version}`}
              {" · "}
              {new Date(e.at * 1000).toLocaleString()}
              {!e.matches_build && " · superseded"}
            </span>
          ))}
        </div>
      )}

      <p className="sb-foot plain">
        Terms v{terms?.version ?? "1.0"} · Privacy v{privacy?.version ?? "1.0"} · Recorded on
        this device only, never sent anywhere
      </p>
    </>
  );
}

/// The acceptance screen on its own, for somebody who is not in setup.
///
/// An upgrade is the case this exists for. Setup only runs once, so a user who
/// installed before these documents existed would go straight to the rail and
/// never be asked — and the same is true at every later version bump, when
/// everybody is an existing user. It wears the same shell as the step so that
/// it is recognisably the same screen either way.
export function LegalGate({ onAgree }: { onAgree: () => void }) {
  useSetupWindow();
  const card = useRef<HTMLElement | null>(null);
  const [tick, setTick] = useState(0);
  useFitToContent(card, [tick], SHELL_WIDTH);

  return (
    <section className="sb-panel sb-first sb-shell" ref={card}>
      <SetupAside />
      <div className="sb-main">
        <div className="sb-firsthead">
          <span className="sb-stepcount">Terms and privacy</span>
          <button
            className="sb-setupmin"
            title="Minimise"
            onClick={() => invoke("setup_minimise").catch(() => {})}
          >
            <Ico d={ICON.minus} size={15} />
          </button>
      {/* And a way out.
      
          Setup had minimise and nothing else, so the only exits were finishing
          it or the task manager — on a window with no frame of its own, which
          is why there was no close button to fall back on. It hides to the
          tray rather than quitting: stops keep running, and the tray icon
          brings the rail back. Nothing entered is lost, because each step is
          recorded as it is left. */}
          <button
            className="sb-setupmin"
            title="Close to the tray"
            onClick={() => invoke("hide_dock").catch(() => {})}
          >
            <Ico d={ICON.close} size={15} />
          </button>
        </div>
        {/* The card changes height as boxes are ticked and errors appear, and
            the window follows it. */}
        <div onClick={() => setTick((v) => v + 1)}>
          <LegalStep onAgree={onAgree} />
        </div>
      </div>
    </section>
  );
}

/// The brand panel that stands beside every step.
///
/// It is not decoration. Six screens of questions with nothing else on them is
/// six screens of an installer; the panel is what says which application is
/// asking, and it carries the four claims — self-custodial, local, open,
/// AI-assisted — that the questions are downstream of.
function SetupAside() {
  return (
    <aside className="sb-side">
      <img className="sb-sidebull" src={botbunLogo} alt="" />
      <b className="sb-sideword bb-word">BOT<span>BUN</span></b>
      <p className="sb-sidetitle">
        Chart agents for Hyperliquid perps.
        <br />
        <em>Your rules or your AI.</em>
      </p>
      <div className="sb-sidefeats">
        {[
          { icon: ICON.lock, a: "Your keys,", b: "your control", c: "The Agent Wallet can trade, never withdraw" },
          { icon: ICON.cpu, a: "Runs on", b: "your machine", c: "Local-first, AI included" },
          { icon: ICON.chart, a: "Paper first", b: "", c: "Live only when you switch an agent" },
          { icon: ICON.shield, a: "A stop on every trade", b: "", c: "Your rules or your AI decide when" },
        ].map((f) => (
          <div key={f.c}>
            <span className="sb-sideicon">
              <Ico d={f.icon} size={17} />
            </span>
            <span>
              <b>
                {f.a}
                {f.b && (
                  <>
                    {" "}
                    <br />
                    {f.b}
                  </>
                )}
              </b>
              <small>{f.c}</small>
            </span>
          </div>
        ))}
      </div>
      <p className="sb-sidefoot">
        Paper until
        <br />
        you switch.
      </p>
    </aside>
  );
}

/// The width caps the setup screens are drawn at, kept next to each other so
/// the window and the stylesheet cannot drift apart. They match `max-width` on
/// `.sb-shell` and on `.sb-setupwide .sb-first` respectively.
const SHELL_WIDTH = 1040;
/// Keep the window the size of the card in it.
///
/// One window height for every step meant it was chosen for the tallest, and
/// the short steps — connection is a title, two options and a button — sat in
/// the middle of five hundred pixels of black. Measured rather than guessed
/// per step, because the same step is two different heights depending on
/// whether a provider is expanded under it.
function useFitToContent(
  card: React.RefObject<HTMLElement | null>,
  deps: unknown[],
  // The screen's own width cap, in CSS pixels. Declared rather than measured:
  // see the note in `setup_fit` about why measuring it collapses the window.
  width?: number,
) {
  useEffect(() => {
    if (!DOCKED) return;
    const el = card.current;
    if (!el) return;
    const fit = () => {
      // The card's own size. There is no rim around it any more — the window
      // is transparent and the card is the whole of what is drawn — so a
      // margin here would be a margin of nothing.
      const h = Math.ceil(el.getBoundingClientRect().height);
      invoke("setup_fit", { width, height: h }).catch(() => {});
    };
    fit();
    // Content inside one step changes height on its own — an error line, a
    // provider's key field, the model list arriving — and none of those are a
    // step change.
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
}

/// A password field with a reveal.
///
/// Typing a password twice into fields neither of which can be read is how
/// somebody sets one they cannot reproduce — and here that costs the wallet,
/// because there is no reset. Shown only while held, so it is a deliberate
/// look rather than a password left on screen.
function Secret({
  value,
  onChange,
  placeholder,
  autoFocus,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  autoFocus?: boolean;
}) {
  const [shown, setShown] = useState(false);
  return (
    <div className="sb-secret">
      {/* Only drawn where there is room for it. In the rail the field is 300
          pixels wide and an icon inside it is 300 pixels of padding spent on
          decoration; the setup page styles it in. */}
      <span className="sb-secretlock">
        <Ico d={ICON.lock} size={15} />
      </span>
      <input
        type={shown ? "text" : "password"}
        autoFocus={autoFocus}
        className="sb-addr"
        placeholder={placeholder}
        value={value}
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
      />
      <button
        type="button"
        title={shown ? "Hide" : "Show"}
        onMouseDown={() => setShown(true)}
        onMouseUp={() => setShown(false)}
        onMouseLeave={() => setShown(false)}
        onClick={(e) => e.preventDefault()}
      >
        <Ico d={shown ? ICON.eye : ICON.eyeOff} size={16} />
      </button>
    </div>
  );
}

/// One open model, sized against this machine.
type LocalModel = {
  name: string;
  tier: string;
  blurb: string;
  download_gb: number;
  needs_ram_gb: number;
  installed: boolean;
  /// "good", "tight" or "too_big" here.
  fit: string;
  recommended: boolean;
  /// Whether the whole model sits on the graphics card. The speed answer.
  on_gpu: boolean;
  current: boolean;
};

type LocalModels = {
  ram_gb: number;
  free_disk_gb: number;
  cpu_name: string;
  vram_gb: number;
  gpu_name: string;
  models: LocalModel[];
};

type Drive = {
  root: string;
  label: string;
  free_gb: number;
  total_gb: number;
  suggested: string;
  current: boolean;
};

type ModelStore = {
  dir: string;
  size_gb: number;
  /// Configured one way, holding weights another.
  mismatched: boolean;
  actual_dir: string;
  drives: Drive[];
};

/// Where a download has got to.
type Pull = { status: string; pct: number; done: number; total: number };

/// What to call the stage a download is at.
///
/// Ollama's own wording is `pulling a3de86cd1c13` — the layer digest, which is
/// true and tells the person watching nothing at all. The stages that matter
/// are: fetching bytes, checking them, and finishing.
function pullLabel(pu: Pull | null): string {
  if (!pu) return "Starting...";
  const s = pu.status.toLowerCase();
  if (pu.total > 0 && s.startsWith("pulling")) {
    const gb = (b: number) => (b / 1e9).toFixed(1);
    return `${pu.pct}% · ${gb(pu.done)} of ${gb(pu.total)} GB`;
  }
  if (s.includes("verifying")) return "Verifying...";
  if (s.includes("manifest") || s.includes("writing")) return "Finishing...";
  if (s.includes("success")) return "Done";
  return pu.status ? pu.status[0].toUpperCase() + pu.status.slice(1) : "Working...";
}

/// What each provider is called by the people using it. The stored id is
/// `openai`; nobody calls it that, and a chip wearing an API's internal name
/// reads as a bug rather than a choice.
const PROVIDER_NAMES: Record<string, string> = {
  openai: "ChatGPT",
  anthropic: "Claude",
  gemini: "Gemini",
  openrouter: "OpenRouter",
};
const providerName = (id: string) => PROVIDER_NAMES[id] ?? id;

export type RowId = "" | "ai" | "lock" | "history" | "legal" | "sources";

/// One settings group, open or shut.
///
/// The rows inside already fold; the groups did not, so Settings was five
/// headings with everything under all of them at once — a column you scroll
/// through looking for the one row you came for. Folding a group you never
/// touch is the cheapest way to make the rest reachable.
///
/// Which groups are shut is remembered in `localStorage`: a per-screen
/// preference with no consequence if it is lost, which is not a thing to put
/// in the database. They all start open, because a first visit should show
/// what is there rather than make the app look emptier than it is.
/// Which group each row lives in.
///
/// Needed because a row can be reached from outside Settings — the mode line
/// at the top of the rail goes straight to `live` — and the group it sits in
/// may be folded. Opening the row inside a shut group puts it somewhere the
/// user cannot see, which looks exactly like the button doing nothing.
/// Set by the main window's Settings page: the one group it shows, laid out
/// as a page section rather than a fold. Null in the rail, where every group
/// shows as a fold, as before.
const SettingsPage = createContext<string | null>(null);

/// Which Settings section holds a row, for a screen that sends you to one.
export function settingsGroupOf(row: string): string | undefined {
  return GROUP_OF[row];
}

const GROUP_OF: Record<string, string> = {
  ai: "ai",
  lock: "security",
  legal: "security",
  history: "activity-logs",
  sources: "data",
};

function SettingGroup({
  id,
  icon,
  label,
  hint,
  forceOpen,
  children,
}: {
  id: string;
  icon: string;
  label: string;
  hint: string;
  /// A row inside this group is being opened from somewhere else.
  forceOpen?: boolean;
  children: React.ReactNode;
}) {
  const only = useContext(SettingsPage);
  const key = `settingsGroup:${id}`;
  const [open, setOpen] = useState(() => {
    try {
      return localStorage.getItem(key) !== "shut";
    } catch {
      // Private windows and cleared site data both throw here. Open is the
      // right answer when nothing is known.
      return true;
    }
  });

  // Unfolded to show what was asked for, and left unfolded afterwards: having
  // been sent here, finding the group shut again on the next visit would be
  // the app undoing something the user just watched happen.
  useEffect(() => {
    if (forceOpen) setOpen(true);
  }, [forceOpen]);

  const toggle = () =>
    setOpen((was) => {
      try {
        localStorage.setItem(key, was ? "shut" : "open");
      } catch {
        // The fold still applies for this session.
      }
      return !was;
    });

  // On the Settings page one group is the whole section: no fold, no head
  // (the page names it), the others not drawn at all.
  if (only !== null) return only === id ? <div className="sb-sec sb-pagesec">{children}</div> : null;

  return (
    <div className={open ? "sb-sec" : "sb-sec shut"}>
      {/* The head was a div and is a button now, because it does something.
          It looks the same: the caret is all that is added, and it shows which
          way pressing it will go rather than which state the group is in. */}
      <button className="sb-sechead" onClick={toggle} aria-expanded={open}>
        <span className="sb-secicon">{icon}</span>
        <b>{label}</b>
        <span className="dim">{hint}</span>
        <span className="sb-seccaret">{open ? "−" : "+"}</span>
      </button>
      {open && children}
    </div>
  );
}

/// One settings row, open or shut.
///
/// Defined here rather than inside the panel, and that is the whole point. A
/// component created inside another component's body gets a new identity on
/// every render, so React tears the subtree down and builds it again — which
/// meant every keystroke in a settings field destroyed the input it had just
/// been typed into. One letter, then nothing, until you clicked back in.
function SettingRow({
  id,
  label,
  state,
  open,
  onToggle,
  sentHere,
  children,
}: {
  id: RowId;
  label: string;
  state: string;
  open: RowId;
  onToggle: (next: RowId) => void;
  /// This row is why Settings was opened, rather than somewhere the user
  /// navigated to themselves.
  sentHere?: boolean;
  children: React.ReactNode;
}) {
  const row = useRef<HTMLButtonElement | null>(null);

  // Brought into view, and marked until it has been dealt with.
  //
  // Settings is five groups deep and the row somebody was sent to can be below
  // the fold, so arriving looked like nothing had happened — the press was
  // answered somewhere off screen.
  //
  // It keeps signalling rather than fading after a moment: somebody who came
  // here to change paper to live may look away, read the warning, or scroll,
  // and a mark that has already gone by then was no help. Pressing the row is
  // what stops it, because that is the point at which they have found it.
  const [fresh, setFresh] = useState(false);
  useEffect(() => {
    if (!sentHere) return;
    row.current?.scrollIntoView({ block: "center", behavior: "smooth" });
    setFresh(true);
  }, [sentHere]);

  return (
    <>
      <button
        ref={row}
        className={`sb-setrow sb-setbtn${fresh ? " senthere" : ""}`}
        onClick={() => {
          setFresh(false);
          onToggle(open === id ? "" : id);
        }}
      >
        <span>{label}</span>
        <b>{state}</b>
        <span className="dim">{open === id ? "✕" : "›"}</span>
      </button>
      {open === id && <div className="sb-setopen">{children}</div>}
    </>
  );
}

/// Record where the window ends up, once it has stopped moving.
///
/// Moving a window fires a great many events; writing to the database on each
/// one would put a row per pixel travelled. Only the resting place matters.
function useRememberPlacement(active: boolean) {
  useEffect(() => {
    if (!active) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stop = false;

    const save = async () => {
      try {
        const w = getCurrentWindow();
        const [pos, size] = await Promise.all([w.outerPosition(), w.outerSize()]);
        if (stop) return;
        await invoke("save_dock_geom", {
          x: pos.x,
          y: pos.y,
          w: size.width,
          h: size.height,
        });
      } catch {
        // A window that has gone away has no placement worth keeping.
      }
    };
    const settle = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(save, 400);
    };

    const w = getCurrentWindow();
    const moved = w.onMoved(settle);
    const resized = w.onResized(settle);
    return () => {
      stop = true;
      if (timer) clearTimeout(timer);
      moved.then((f) => f());
      resized.then((f) => f());
    };
  }, [active]);
}

/// Settings, in the rail, and actually editable.
///
/// The first version listed what was configured and told you to change it on
/// the Settings page. That is fine when the rail sits beside the app; it is
/// useless in the dock window, where there is no page to go to. A panel that
/// reports state and refuses to change it is a status bar wearing a tab.
///
/// One row expands at a time, and each reports what is true rather than what
/// was clicked — which chains verified, which AI actually answers, whether a
/// wallet exists.
/// The middle of a hash, which is what a person actually compares.
///
/// Sixty-four characters is not a thing anybody checks; eight at each end is.
/// Both ends rather than a prefix, because a forgery that had to match the
/// first eight characters is cheap and one that has to match both ends of a
/// hash is not — and because the end is where a truncated or mistyped value
/// gives itself away.
function shortHash(h: string) {
  if (!h) return "";
  const s = h.replace(/^0x/, "");
  return `${s.slice(0, 8)}…${s.slice(-8)}`;
}

/// The documents this build carries, each with the fingerprint (SHA-256) the
/// acceptance record holds, so anybody can check the text they agreed to.
function LegalPanel() {
  const [docs, setDocs] = useState<LegalDoc[] | null>(null);
  const [showing, setShowing] = useState<LegalDoc | null>(null);
  // Which document's hash is on screen. Shut by default: sixty-four
  // characters of hex under every document turned a short list into a wall.
  const [openHash, setOpenHash] = useState("");

  useEffect(() => {
    invoke<LegalDoc[]>("legal_documents").then(setDocs).catch(() => {});
  }, []);

  return (
    <>
      {showing && <LegalDocument doc={showing} onClose={() => setShowing(null)} />}
      <div className="sb-legal">
        {(docs ?? [])
          .filter((d) => d.kind)
          .map((d) => (
            <div className="sb-legaldoc" key={d.id}>
              <div className="sb-legaltop">
                <b>{d.title}</b>
                <span className="dim">v{d.version}</span>
              </div>

              {openHash === d.id && (
                <div className="sb-legalpair">
                  <span>
                    <small>SHA-256</small>
                    <code>{shortHash(d.sha256)}</code>
                  </span>
                </div>
              )}

              <div className="sb-legalacts">
                <button
                  className="sb-msgchart"
                  onClick={() => setOpenHash(openHash === d.id ? "" : d.id)}
                >
                  {openHash === d.id ? "Hide hash" : "View hash"}
                </button>
                <button className="sb-msgchart" onClick={() => setShowing(d)}>
                  Read the document
                </button>
              </div>
            </div>
          ))}

        <p className="sb-warn">
          Download BotBun only from the official repository. Check the installer's checksum
          when you download it.
        </p>
      </div>
    </>
  );
}

export function SettingsPanel({
  onRowOpen,
  startOn,
  onStarted,
  page,
}: {
  /// The main window's Settings page: show only this group, as a section.
  page?: string;
  onRowOpen?: () => void;
  /// A row to open on arrival, when Settings was reached by pressing something
  /// that meant a particular row rather than "settings" in general.
  startOn?: RowId;
  onStarted?: () => void;
}) {
  type Progress = {
    cloud_providers: string[];
    local_ready: boolean;
    local_model: string;
    model: string;
    active_ai: string;
    active_ai_label: string;
  };

  const [p, setP] = useState<Progress | null>(null);
  const [lock, setLock] = useState<LockState | null>(null);
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [pwOld, setPwOld] = useState("");
  const [models, setModels] = useState<[string, string][]>([]);
  // The open models this machine can run. Read from the catalogue that has
  // been in the codebase all along and was never shown.
  const [locals, setLocals] = useState<LocalModels | null>(null);
  // Where the download has got to, kept apart from `step` because this one
  // draws a bar and the other is a line of text.
  const [pull, setPull] = useState<Pull | null>(null);
  // The list is hidden once something is answering: one model in use, and a
  // way to change it. Opening the list does not disturb what is running.
  const [changing, setChanging] = useState(false);
  // The model about to replace the one in use, held until it is confirmed.
  const [swapTo, setSwapTo] = useState<LocalModel | null>(null);
  // Where the weights live, and the drives they could live on instead.
  const [store, setStore] = useState<ModelStore | null>(null);
  const [pickingDrive, setPickingDrive] = useState(false);
  // AI settings show one way at a time: a cloud key, or a model on this machine.
  const [aiTab, setAiTab] = useState<"" | "cloud" | "local">("");
  const [allModels, setAllModels] = useState(false);
  // What the app did and what was asked of it. Read when the row is opened
  // rather than on every refresh: it is three hundred ledger records and
  // nobody is watching it change.
  const [history, setHistory] = useState<Activity[] | null>(null);

  // Opened from another screen pointing at a row, e.g. Mission control's
  // "Connect an AI" opening the AI row.
  useEffect(() => {
    if (!startOn) return;
    setOpen(startOn);
    if (startOn === "history") {
      invoke<Activity[]>("trader_app_history", { limit: 80 })
        .then(setHistory)
        .catch(() => setHistory([]));
    }
    onStarted?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [startOn]);
  // Carrying what is already downloaded across, rather than re-fetching it.
  const [carry, setCarry] = useState(true);
  const [step, setStep] = useState("");
  const [open, setOpen] = useState<RowId>("");
  const [provider, setProvider] = useState("anthropic");
  const [apiKey, setApiKey] = useState("");
  const [busy, setBusy] = useState("");
  const [msg, setMsg] = useState("");
  const [err, setErr] = useState("");

  const refresh = () => {
    invoke<LockState>("trader_lock_state").then(setLock).catch(() => {});
    invoke<LocalModels>("trader_local_models").then(setLocals).catch(() => setLocals(null));
    invoke<ModelStore>("trader_model_store").then(setStore).catch(() => setStore(null));
    return invoke<Progress>("trader_setup_progress")
      .then((prog) => {
        setP(prog);
        // Which models this provider offers, so the choice is available here
        // rather than being made once by the app and never mentioned again.
        if (prog.active_ai) {
          invoke<[string, string][]>("trader_ai_models", { provider: prog.active_ai })
            .then(setModels)
            .catch(() => setModels([]));
        } else {
          setModels([]);
        }
      })
      .catch((e) => setErr(String(e)));
  };
  useEffect(() => {
    refresh();
    // A multi-gigabyte download with no sign of movement reads as a hang, so
    // both halves of the install report where they have got to.
    const a = listen<{ detail: string }>("setup-progress", (e) => setStep(e.payload.detail));
    const b = listen<{ status: string; total: number; completed: number }>("pull-progress", (e) => {
      const { status, total, completed } = e.payload;
      setPull({
        status,
        pct: total > 0 ? Math.round((completed / total) * 100) : 0,
        done: completed,
        total,
      });
      setStep(total > 0 ? `${Math.round((completed / total) * 100)}%` : status);
    });
    return () => {
      a.then((f) => f());
      b.then((f) => f());
    };
  }, []);

  async function run(label: string, fn: () => Promise<unknown>, opts?: { keepOpen?: boolean }) {
    setBusy(label);
    setMsg("");
    setErr("");
    try {
      const out = await fn();
      if (typeof out === "string") setMsg(out);
      // A long install collapses the row it was started from, hiding the very
      // result it produced. Those keep the row open.
      if (!opts?.keepOpen) setOpen("");
      await refresh();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy("");
      setStep("");
      setPull(null);
    }
  }

  const toggle = (next: RowId) => {
    setChanging(false);
    setSwapTo(null);
    setPickingDrive(false);
    if (next) onRowOpen?.();
    setOpen(next);
  };

  if (!p) return <section className="sb-panel sb-feature"><p className="sb-empty">Checking...</p></section>;


  return (
    <SettingsPage.Provider value={page ?? null}>
    <section className={`sb-panel sb-feature${page ? " sb-inpage" : ""}`}>
      {!page && <div className="sb-title">Settings</div>}

      <SettingGroup id="ai" forceOpen={GROUP_OF[startOn ?? ""] === "ai"} icon={"◈"} label="AI" hint="who answers, and on what">
      <SettingRow open={open} onToggle={toggle} id="ai" label="AI" state={p.active_ai_label}>
        {(() => {
          // Default tab: the kind that answers now; with nothing set up, a cloud key
          // (fast and works on any machine).
          const tab = aiTab || (p.active_ai === "" && p.local_ready ? "local" : "cloud");
          const anyReady = p.local_ready || p.cloud_providers.length > 0;
          return <>
        <p className={`sb-aistatus${anyReady ? " ok" : ""}`}>
          {anyReady
            ? <>Answering now: <b>{p.active_ai ? providerName(p.active_ai) : p.local_ready ? `Local — ${p.local_model}` : `${providerName(p.cloud_providers[0])} (the local model is not installed)`}</b></>
            : <><b>No AI connected.</b> AI-trader agents and the AI second opinion cannot work until you connect one below.</>}
        </p>
        {/* Which one answers is a single choice. Only shown once there is more than one. */}
        {(p.cloud_providers.length + (p.local_ready ? 1 : 0)) > 1 && <div className="sb-uselist">
          <button
            className={p.active_ai === "" ? "on" : ""}
            disabled={!!busy || !p.local_ready}
            onClick={() => run("use", () => invoke<string>("trader_set_active_ai", { provider: "" }))}
          >
            {p.local_ready ? `Local — ${p.local_model}` : "Local — not installed"}
          </button>
          {p.cloud_providers.map((c) => (
            <button
              key={c}
              className={p.active_ai === c ? "on" : ""}
              disabled={!!busy}
              onClick={() => run("use", () => invoke<string>("trader_set_active_ai", { provider: c }))}
            >
              {providerName(c)}
            </button>
          ))}
        </div>}

        {/* Which model, once a provider is answering. The model decides what a
            question costs and how well it reasons, and neither was choosable
            here — the app picked one and never said it could be changed. */}
        {p.active_ai && models.length > 0 && (
          <>
            <select
              className="sb-modelsel"
              value={p.model || ""}
              disabled={!!busy}
              onChange={(e) =>
                run("model", () =>
                  invoke<string>("trader_set_ai_model", {
                    provider: p.active_ai,
                    model: e.target.value,
                  }),
                )
              }
            >
              {models.map(([id]) => (
                <option key={id} value={id}>
                  {id}
                </option>
              ))}
            </select>
            <p className="sb-empty">
              {models.find(([id]) => id === p.model)?.[1] ?? "Choose which model answers."}
            </p>
          </>
        )}

        <div className="sb-aitabs" role="tablist">
          <button role="tab" aria-selected={tab === "cloud"} className={tab === "cloud" ? "on" : ""} onClick={() => setAiTab("cloud")}>
            <b>Cloud key</b><span>Fast, best answers · small cost per question</span>
          </button>
          <button role="tab" aria-selected={tab === "local"} className={tab === "local" ? "on" : ""} onClick={() => setAiTab("local")}>
            <b>Local model</b><span>Free and private · slower, runs on this PC</span>
          </button>
        </div>

        {/* The only option with no key in it at all — nothing to paste and
            nothing that can leak.

            It used to be one button installing one hardcoded name, which made
            the local model look like a single take-it-or-leave-it fallback. It
            is not: the machine decides how much model it can hold, and on a
            roomy one that is a materially better answer. So the whole list is
            here, each entry measured against the RAM actually present, and
            what will not fit says so rather than being offered and failing. */}
        {tab === "local" && locals && (() => {
          // While one is downloading, it is the only one on screen. Leaving
          // the others there with live Install buttons invites a second
          // several-gigabyte download on top of the first, and buries the
          // progress of the one actually running under five things you are
          // not doing.
          const installing = busy.startsWith("lm:") ? busy.slice(3) : "";
          const inUse = locals.models.find((m) => m.current && m.installed) ?? null;

          // Once something answers, the rest of the catalogue is not a menu —
          // it is six ways to break what is working. So it stays shut until
          // asked for, and opening it changes nothing on its own.
          // A question is being asked about one model, so that model is the
          // only one on screen — the same rule the download follows. Six rows
          // of alternatives underneath a yes/no question is not a list of
          // options, it is somewhere for the question to hide.
          const list = installing
            ? locals.models.filter((m) => m.name === installing)
            : swapTo
              ? locals.models.filter((m) => m.name === swapTo.name)
              : inUse && !changing
                ? [inUse]
                : allModels
                  ? locals.models
                  : (locals.models.some((m) => m.recommended)
                      ? locals.models.filter((m) => m.recommended).slice(0, 1)
                      : locals.models.slice(0, 1));

          const gpu = locals.vram_gb > 0;

          return (
            <>
              <p className="sb-chiphead">
                {installing
                  ? "Downloading"
                  : swapTo
                    ? "Replacing what answers"
                    : inUse && !changing
                      ? "Answering on this machine"
                      : "Runs on this machine — no key, nothing leaves it"}
                <span className="dim">
                  {" "}
                  · {gpu ? `${locals.gpu_name} ${locals.vram_gb} GB` : "no GPU — answers on the processor"}
                  {" "}· {locals.free_disk_gb} GB free
                </span>
              </p>

              <div className="sb-lm">
                {list.map((m) => {
                  const tooBig = m.fit === "too_big";
                  const noRoom = !m.installed && m.download_gb > locals.free_disk_gb;
                  const busyHere = busy === `lm:${m.name}`;
                  return (
                    <div key={m.name} className={`sb-lmrow${m.current ? " on" : ""}`}>
                      <div className="sb-lmtop">
                        <b>{m.name}</b>
                        <span className="dim">{m.tier}</span>
                        {m.recommended && !installing && !m.current && (
                          <span className="sb-lmbest">best here</span>
                        )}
                        {/* Where it runs, not merely whether it fits. A model
                            off the card answers in minutes, not seconds, and
                            that was left for the user to discover by waiting. */}
                        <span className={`sb-lmfit ${m.on_gpu ? "good" : tooBig ? "too_big" : "tight"}`}>
                          {m.on_gpu
                            ? "on your GPU"
                            : tooBig
                              ? `needs ${m.needs_ram_gb} GB`
                              : gpu
                                ? "too big for the card — slow"
                                : "on the processor — slow"}
                        </span>
                      </div>
                      <p className="sb-lmblurb">{m.blurb}</p>

                      {busyHere ? (
                        <>
                          {/* A bar, because a percentage alone does not show
                              whether anything is still moving. */}
                          <div className="sb-lmbar">
                            <span style={{ width: `${pull?.pct ?? 0}%` }} />
                          </div>
                          <div className="sb-lmprog">
                            {/* Before the first byte of the model there may be
                                Ollama itself to install, which reports through
                                `setup-progress` rather than `pull-progress`. */}
                            <span>{pull ? pullLabel(pull) : step || "Starting..."}</span>
                            {/* Never disabled by `busy` — it is the one thing
                                that must stay pressable while busy. */}
                            <button
                              className="sb-lmcancel"
                              onClick={() => {
                                invoke("trader_cancel_install").catch(() => {});
                              }}
                            >
                              Cancel
                            </button>
                          </div>
                        </>
                      ) : swapTo?.name === m.name && inUse ? (
                        /* In the row that was pressed, not at the foot of the
                           list. It used to render below every model, so
                           choosing the second of six put the question four
                           rows further down than the button that asked it —
                           off screen, and reading as if nothing had happened. */
                        <div className="sb-lmconfirm">
                          <b>
                            {m.installed
                              ? `Switch to ${m.name}?`
                              : `Install ${m.name}, then remove ${inUse.name}?`}
                          </b>
                          <p>
                            {m.installed ? (
                              <>
                                {inUse.name} stays installed, so you can switch back
                                without downloading it again.
                              </>
                            ) : (
                              <>
                                {inUse.name} keeps answering for the whole{" "}
                                {m.download_gb} GB download and is removed only once{" "}
                                {m.name} works. Stop it or lose the connection and
                                nothing is removed — you are never left without an AI.
                              </>
                            )}
                          </p>
                          <div className="sb-lmconfirmrow">
                            <button onClick={() => setSwapTo(null)}>Cancel</button>
                            <button
                              className="sb-primary"
                              onClick={() => {
                                setSwapTo(null);
                                setChanging(false);
                                run(
                                  `lm:${m.name}`,
                                  () =>
                                    invoke<string>("trader_install_local_ai", {
                                      model: m.name,
                                      // Only reclaim the space when we downloaded
                                      // a replacement. Switching between two
                                      // already installed models removes neither.
                                      removeOld: !m.installed,
                                    }),
                                  { keepOpen: true },
                                );
                              }}
                            >
                              {m.installed ? `Use ${m.name}` : "Install, then replace"}
                            </button>
                          </div>
                        </div>
                      ) : m.current && m.installed && !changing ? (
                        <button onClick={() => { setChanging(true); setAllModels(true); }} disabled={!!busy}>
                          Change
                        </button>
                      ) : (
                        <button
                          disabled={!!busy || tooBig || noRoom || (m.current && m.installed)}
                          onClick={() => {
                            // Nothing is replaced without being asked. If
                            // something is already answering, the swap is
                            // described first — what arrives, what goes, and
                            // in which order.
                            if (inUse && inUse.name !== m.name) setSwapTo(m);
                            else
                              run(
                                `lm:${m.name}`,
                                () => invoke<string>("trader_install_local_ai", { model: m.name }),
                                { keepOpen: true },
                              );
                          }}
                        >
                          {m.current && m.installed
                            ? "In use"
                            : m.installed
                              ? "Use"
                              : noRoom
                                ? `Needs ${m.download_gb} GB — no room`
                                : `Install ${m.download_gb} GB`}
                        </button>
                      )}
                    </div>
                  );
                })}
              </div>

              {/* Backing out must be as easy as opening it, and must plainly
                  not be an action. */}
              {!installing && !swapTo && (!inUse || changing) && (
                <button className="sb-lmkeep" onClick={() => setAllModels(!allModels)}>
                  {allModels ? "Show only the best one for this PC" : `Show all ${locals.models.length} models`}
                </button>
              )}
              {inUse && changing && !installing && !swapTo && (
                <button className="sb-lmkeep" onClick={() => setChanging(false)}>
                  Keep {inUse.name}
                </button>
              )}

              <p className="sb-empty">
                {installing
                  ? "Stopping keeps what has downloaded so far, so starting again picks up where it left off."
                  : "Downloads once, then answers offline. Your questions never leave this PC."}
              </p>

              {/* Where the gigabytes go. Not a detail on a machine whose system
                  drive is nearly full while two emptier ones sit beside it —
                  and not something to discover only when a download fails. */}
              {store && !installing && (allModels || pickingDrive || store.mismatched) && (
                <div className="sb-store">
                  <div className="sb-storeline">
                    <span className="dim">Stored in</span>
                    <code title={store.dir}>{store.dir}</code>
                    <b>{store.size_gb.toFixed(1)} GB</b>
                  </div>

                  {/* The exact fault found on this machine: the variable said
                      one drive, the weights were on another, because whatever
                      started Ollama predated the setting. */}
                  {store.mismatched && (
                    <p className="sb-storewarn">
                      Set to that folder, but the downloaded models are actually in{" "}
                      <code>{store.actual_dir}</code> — Ollama was started before the
                      setting existed. Choosing a drive below makes the two agree.
                    </p>
                  )}

                  {!pickingDrive ? (
                    <button className="sb-lmkeep" disabled={!!busy} onClick={() => setPickingDrive(true)}>
                      Change where models are stored
                    </button>
                  ) : (
                    <>
                      <label className="sb-storecarry">
                        <input
                          type="checkbox"
                          checked={carry}
                          onChange={(e) => setCarry(e.target.checked)}
                        />
                        <span>
                          Move the {store.size_gb.toFixed(1)} GB already downloaded. Without
                          this they stay where they are and are simply not found, which
                          means downloading them again.
                        </span>
                      </label>
                      <div className="sb-lm">
                        {store.drives.map((d) => (
                          <div key={d.root} className={`sb-lmrow${d.current ? " on" : ""}`}>
                            <div className="sb-lmtop">
                              <b>{d.root}</b>
                              <span className="dim">{d.label || "drive"}</span>
                              <span className={`sb-lmfit ${d.free_gb > 20 ? "good" : "tight"}`}>
                                {d.free_gb} of {d.total_gb} GB free
                              </span>
                            </div>
                            <p className="sb-lmblurb">{d.suggested}</p>
                            <button
                              disabled={!!busy || d.current}
                              onClick={() => {
                                setPickingDrive(false);
                                run(
                                  "store",
                                  () =>
                                    invoke<string>("trader_set_model_store", {
                                      dir: d.suggested,
                                      moveExisting: carry,
                                    }),
                                  { keepOpen: true },
                                );
                              }}
                            >
                              {d.current ? "Already here" : `Use ${d.root}`}
                            </button>
                          </div>
                        ))}
                      </div>
                      <button className="sb-lmkeep" onClick={() => setPickingDrive(false)}>
                        Leave it where it is
                      </button>
                    </>
                  )}
                  {busy === "store" && (
                    <p className="sb-empty">{step || "Moving. Ollama restarts when this finishes."}</p>
                  )}
                </div>
              )}
            </>
          );
        })()}

        {tab === "cloud" && <>
        <p className="sb-empty">Paste an API key from the provider's console:</p>
        <div className="sb-keyrow">
          <select value={provider} onChange={(e) => setProvider(e.target.value)}>
            <option value="anthropic">Claude</option>
            <option value="openai">ChatGPT</option>
            <option value="gemini">Gemini</option>
          </select>
          <input
            type="password"
            placeholder="API key"
            value={apiKey}
            spellCheck={false}
            onChange={(e) => setApiKey(e.target.value)}
          />
        </div>
        <button
          className="sb-primary sb-wide"
          disabled={!!busy || !apiKey.trim()}
          onClick={() =>
            run("ai", async () => {
              const out = await invoke<string>("trader_connect_ai", { provider, apiKey, model: "" });
              setApiKey("");
              return out;
            })
          }
        >
          {busy === "ai" ? "Checking the key..." : "Connect"}
        </button>
        <p className="sb-empty">
          No key? OpenRouter reaches Claude and GPT through one account, signed in from your browser.
          Its free models need no credit.
        </p>
        <button
          className="sb-wide"
          disabled={!!busy}
          onClick={() => run("oauth", () => invoke<string>("trader_connect_openrouter", { model: "" }))}
        >
          {busy === "oauth" ? "Waiting for your browser..." : "Sign in with OpenRouter"}
        </button>
        </>}
          </>;
        })()}
      </SettingRow>
      </SettingGroup>
      <SettingGroup id="security" forceOpen={GROUP_OF[startOn ?? ""] === "security"} icon={"⚿"} label="Security" hint="app password and the terms you accepted">
      {/* The app password locks BotBun's window (the user, 2026-12-01):
          shown in Settings and asked on first run after the Terms. */}
      {(
      <SettingRow open={open} onToggle={toggle}
        id="lock"
        label="Password"
        state={!lock ? "\u2026" : !lock.configured ? "not set" : lock.unlocked ? "unlocked" : "locked"}
      >
        {!lock?.configured ? (
          <>
            <p className="sb-warn">
              {"The app asks for it when it opens and locks itself when you're away. Your agents keep running while it's locked. There's no reset: if you forget it, the app's local data has to be cleared to get back in."}
            </p>
            <Secret
                placeholder="New password, at least 8 characters"
                value={pw}
                onChange={setPw}
              />
            <Secret
                placeholder="Again"
                value={pw2}
                onChange={setPw2}
              />
            <button
              className="sb-primary sb-wide"
              disabled={!!busy || pw.length < 8 || pw !== pw2}
              onClick={() =>
                run("pw", async () => {
                  const out = await invoke<string>("trader_set_password", {
                    current: null,
                    password: pw,
                  });
                  setPw("");
                  setPw2("");
                  return out;
                }, { keepOpen: true })
              }
            >
              {busy === "pw"
                ? "Setting..."
                : pw && pw !== pw2
                  ? "The two do not match"
                  : "Set password"}
            </button>
          </>
        ) : (
          <>
            <p className="sb-empty">
              {"BotBun asks for it when it opens and locks itself after the idle time below. Your agents keep running while it's locked. Lock it by hand whenever you want to."}
            </p>
            {lock.unlocked ? (
              <button
                className="sb-secondary sb-wide"
                onClick={() => run("lock", () => invoke("trader_lock"), { keepOpen: true })}
              >
                Lock now
              </button>
            ) : (
              <>
                <input
                  type="password"
                  className="sb-addr"
                  placeholder="Password"
                  value={pw}
                  onChange={(e) => setPw(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && pw)
                      run("unlock", async () => {
                        await invoke("trader_unlock", { password: pw });
                        setPw("");
                        return "Unlocked.";
                      }, { keepOpen: true });
                  }}
                />
                <button
                  className="sb-primary sb-wide"
                  disabled={!!busy || !pw}
                  onClick={() =>
                    run("unlock", async () => {
                      await invoke("trader_unlock", { password: pw });
                      setPw("");
                      return "Unlocked.";
                    }, { keepOpen: true })
                  }
                >
                  {busy === "unlock" ? "Unlocking..." : "Unlock"}
                </button>
              </>
            )}

            <AutoLockSetting />
            <p className="sb-empty">Change it — the old one is needed:</p>
            <Secret
                placeholder="Current password"
                value={pwOld}
                onChange={setPwOld}
              />
            <Secret
                placeholder="New password"
                value={pw2}
                onChange={setPw2}
              />
            <button
              className="sb-secondary sb-wide"
              disabled={!!busy || !pwOld || pw2.length < 8}
              onClick={() =>
                run("change", async () => {
                  const out = await invoke<string>("trader_set_password", {
                    current: pwOld,
                    password: pw2,
                  });
                  setPwOld("");
                  setPw2("");
                  return out;
                }, { keepOpen: true })
              }
            >
              {busy === "change" ? "Changing..." : "Change password"}
            </button>
          </>
        )}
      </SettingRow>
      )}
      {/* The documents this build carries, readable at any time. */}
      <SettingRow
        open={open}
        onToggle={toggle}
        id="legal"
        label="Terms and privacy"
        state="Terms and Privacy"
      >
        <LegalPanel />
      </SettingRow>

      </SettingGroup>

      {/* `trader_app_history` has existed, been registered, and been reachable
          from nothing at all. Every settings change, every refusal, every stop
          that fired was being written to a tamper-evident ledger that no screen
          ever read — so when a position sold itself there was no way to see
          what had been armed, by whom, or when.

          Deliberately separate from wallet activity, which is what the chain
          did. This is what the app did, and the two answer different
          questions. */}
      <SettingGroup id="activity-logs" forceOpen={GROUP_OF[startOn ?? ""] === "activity-logs"} icon={"✎"} label="Activity logs" hint="everything, kept">
        <SettingRow
          open={open}
          onToggle={(next) => {
            toggle(next);
            if (next === "history" && history === null) {
              invoke<Activity[]>("trader_app_history", { limit: 80 })
                .then(setHistory)
                .catch(() => setHistory([]));
            }
          }}
          id="history"
          label="Activity logs"
          state={history ? `${history.length} entries` : "app activity"}
        >
          <div className="sb-hist">
            {history === null && <p className="sb-empty">Reading...</p>}
            {history?.length === 0 && (
              <p className="sb-empty">Nothing yet. Changes and triggers appear here.</p>
            )}
            {history?.map((h, i) => (
              <div className="sb-histrow" key={`${h.ts}-${i}`}>
                <div className="sb-histmain">
                  <b>{h.what}</b>
                  {h.detail && <small>{h.detail}</small>}
                </div>
                <span className="dim">
                  {new Date(h.ts * 1000).toLocaleString(undefined, {
                    month: "short",
                    day: "numeric",
                    hour: "2-digit",
                    minute: "2-digit",
                  })}
                </span>
              </div>
            ))}
          </div>
          <button
            className="sb-lmkeep"
            onClick={() =>
              invoke<Activity[]>("trader_app_history", { limit: 80 })
                .then(setHistory)
                .catch(() => {})
            }
          >
            Refresh
          </button>
          <p className="sb-empty">
            Every entry here is also a line in a hash-chained file on disk, so a
            record cannot be edited without breaking the chain after it. On-chain
            trades are under Activity on the portfolio, which is a different
            question: this is what the app did, that is what the chain did.
          </p>
        </SettingRow>
      </SettingGroup>

      <SettingGroup id="data" forceOpen={GROUP_OF[startOn ?? ""] === "data"} icon={"⚙"} label="Data" hint="where prices come from">
        <SettingRow open={open} onToggle={toggle} id="sources" label="Data sources" state="Hyperliquid · CoinGecko">
          <HlSources embedded />
        </SettingRow>
      </SettingGroup>



      {msg && <p className="sb-empty">{msg}</p>}
      {err && <p className="sb-err">{err}</p>}
    </section>
    </SettingsPage.Provider>
  );
}
