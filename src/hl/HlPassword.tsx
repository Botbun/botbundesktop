// First run, step 2 (after the Terms are accepted): the app password
// (the user, 2026-12-01). It locks BotBun's window; agents keep running
// while it is locked. It can be skipped here and set later in
// Settings > Security > Password.
import { useState } from "react";
import { invoke } from "../invoke";
import "./hl.css";

const MIN = 8;

export default function HlPassword({ onDone }: { onDone: () => void }) {
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const ok = pw.length >= MIN && pw === pw2;

  const save = async () => {
    if (!ok || busy) return;
    setBusy(true);
    setErr("");
    try {
      await invoke("trader_set_password", { current: null, password: pw });
      // Setting it leaves the app locked; whoever just typed it is let in.
      await invoke("trader_unlock", { password: pw });
      await invoke("trader_onboarding_step", { step: "app_password" }).catch(() => {});
      setPw("");
      setPw2("");
      onDone();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const later = async () => {
    await invoke("trader_onboarding_step", { step: "app_password" }).catch(() => {});
    onDone();
  };

  return (
    <div className="hl-welcome hl-pwstep">
      <div className="hl-welcome-next">
        <span>Step 2 of 2</span>
      </div>
      <h1>Set an app password</h1>
      <ul className="hl-welcome-points">
        <li>BotBun asks for it when it opens, and locks itself when you're away.</li>
        <li>Your agents keep running while the app is locked.</li>
      </ul>

      <input
        type="password"
        autoFocus
        className="hl-pw-in"
        placeholder={`Password, at least ${MIN} characters`}
        value={pw}
        onChange={(e) => setPw(e.target.value)}
      />
      <input
        type="password"
        className="hl-pw-in"
        placeholder="Type it again"
        value={pw2}
        onChange={(e) => setPw2(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && save()}
      />
      {pw2 && pw !== pw2 && <p className="hl-pw-err">The two passwords don't match.</p>}
      {err && <p className="hl-pw-err">{err}</p>}

      <button className="mc-btn primary hl-welcome-go" disabled={!ok || busy} onClick={save}>
        {busy ? "Setting…" : "Set password"}
      </button>
      <button className="hl-pw-later" disabled={busy} onClick={later}>
        Skip, set it later in Settings
      </button>
      <p className="hl-welcome-fine">
        There's no reset. If you forget it, the app's local data has to be cleared to get back in. Your money on
        Hyperliquid stays in your own wallet either way.
      </p>
    </div>
  );
}
