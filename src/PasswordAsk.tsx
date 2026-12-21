import { useEffect, useRef, useState } from "react";
import { setPasswordAsker } from "./invoke";

/// The app password box for risky Hyperliquid actions (mainnet go-live,
/// raising mainnet limits or leverage, a new trading key, another account,
/// lifting the kill switch). `invoke` opens it when the backend asks and
/// sends the command again with what is typed. Mounted once per window.
export function PasswordAsk() {
  const [why, setWhy] = useState<string | null>(null);
  const [pw, setPw] = useState("");
  const done = useRef<((v: string | null) => void) | null>(null);

  useEffect(() => {
    setPasswordAsker(
      (reason) =>
        new Promise((resolve) => {
          done.current?.(null);
          done.current = resolve;
          setPw("");
          setWhy(reason);
        }),
    );
    return () => setPasswordAsker(null);
  }, []);

  if (why === null) return null;
  const finish = (v: string | null) => {
    const r = done.current;
    done.current = null;
    setWhy(null);
    setPw("");
    r?.(v);
  };
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="App password"
      style={{ position: "fixed", inset: 0, zIndex: 10000, display: "grid", placeItems: "center", background: "rgba(3,6,12,.72)" }}
      onKeyDown={(e) => e.key === "Escape" && finish(null)}
    >
      <form
        onSubmit={(e) => { e.preventDefault(); if (pw) finish(pw); }}
        style={{ width: "min(420px,92vw)", background: "#0d1626", border: "1px solid #1f3550", borderRadius: 14, padding: 22, color: "#e8f1ff", font: "14px/1.5 'Segoe UI',system-ui,sans-serif" }}
      >
        <b style={{ fontSize: 16 }}>Enter your app password</b>
        <p style={{ color: "#a9b8d0", margin: "8px 0 14px" }}>{why}</p>
        <input
          type="password"
          autoFocus
          value={pw}
          onChange={(e) => setPw(e.target.value)}
          aria-label="App password"
          placeholder="App password"
          style={{ width: "100%", boxSizing: "border-box", height: 40, borderRadius: 9, border: "1px solid #1f3550", background: "#0a1220", color: "#e8f1ff", padding: "0 12px", font: "inherit" }}
        />
        <div style={{ display: "flex", gap: 8, marginTop: 14, justifyContent: "flex-end" }}>
          <button type="button" className="mc-btn" onClick={() => finish(null)}>Cancel</button>
          <button type="submit" className="mc-btn go" disabled={!pw}>Confirm</button>
        </div>
      </form>
    </div>
  );
}
