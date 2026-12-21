import { invoke as tauriInvoke } from "@tauri-apps/api/core";

/// `invoke`, with the one retry that startup needs.
///
/// Tauri creates the windows declared in `tauri.conf.json` before `setup()`
/// runs, and `setup()` is where `app.manage(AppState { .. })` happens — it
/// cannot happen earlier, because building the state needs the app data
/// directory, which needs the app. So for the first moments of a launch the
/// webview is alive and the state it calls into is not, and any command that
/// wins that race comes back with:
///
///     state not managed for field `state` on command `trader_trending`.
///     You must call `.manage()` before using this command
///
/// On a fresh install this is worse than on a warm one: there is no cached
/// anything, every panel asks at once, and the first pass is the only pass
/// most of them make. The trending list showed that sentence where the market
/// should be and never asked again.
///
/// Retrying is the honest fix rather than a papering-over: the command was not
/// refused, it arrived early. Only this one error is retried, and only for
/// about a second and a half — long enough to cover the gap, short enough that
/// a genuine failure is still reported as one rather than hanging.
const NOT_READY = "state not managed";
const TRIES = 10;
const WAIT_MS = 150;

export async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  let asks = 0;
  for (let attempt = 0; ; attempt++) {
    try {
      return await tauriInvoke<T>(cmd, args);
    } catch (e) {
      // `String(e)` rather than a property: Tauri hands back a plain string
      // here, and an Error elsewhere, and this has to read both.
      const msg = String(e);
      // A risky Hyperliquid action wants the app password (lib.rs
      // NEED_PASSWORD): ask once here for every screen, then send it again.
      if (msg.includes(NEED_PASSWORD)) {
        const why = msg.slice(msg.indexOf(NEED_PASSWORD) + NEED_PASSWORD.length);
        if (!asker || asks >= 3) throw why;
        asks++;
        const pw = await asker(why);
        if (pw === null) throw "Cancelled: nothing was changed.";
        args = { ...(args ?? {}), appPassword: pw };
        continue;
      }
      if (attempt >= TRIES || !msg.includes(NOT_READY)) throw e;
      await new Promise((r) => setTimeout(r, WAIT_MS));
    }
  }
}

/// Matches `NEED_PASSWORD` in src-tauri/src/lib.rs.
const NEED_PASSWORD = "BOTBUN_PASSWORD:";
type Asker = (why: string) => Promise<string | null>;
let asker: Asker | null = null;
/// The password box (PasswordAsk.tsx) registers itself here; null = cancelled.
export function setPasswordAsker(f: Asker | null) {
  asker = f;
}
