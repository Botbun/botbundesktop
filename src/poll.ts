import { getCurrentWindow } from "@tauri-apps/api/window";

/// Polling that stops when nobody is looking.
///
/// BotBun has two windows - the main window and the rail - and a hidden Tauri window keeps running its JavaScript. So every
/// `setInterval` in a hidden window went on asking the backend for balances,
/// lists and prices that nobody could see: with the Live Market open, the
/// hidden rail kept asking too. `every` skips its ticks while this window is hidden or minimised,
/// and catches up at once when it comes back.
///
/// Nothing that trades depends on this. Stops, targets and strategies run in
/// the backend on their own schedule, whatever the windows are doing.

/// Whether this window is on screen: shown, not minimised, page not hidden.
export async function onScreen(): Promise<boolean> {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return false;
  try {
    const w = getCurrentWindow();
    if (!(await w.isVisible())) return false;
    if (await w.isMinimized()) return false;
  } catch {
    // Outside Tauri, or the window is going away. Assume visible: skipping a
    // refresh the user is looking at is worse than one extra call.
  }
  return true;
}

/// Run `fn` every `ms`, but only while this window is on screen. `ms` may be a
/// function, read afresh for each wait, so an interval the user changes in
/// Settings takes effect on the next tick without remounting anything. When
/// the window comes back after a skipped tick, `fn` runs straight away.
/// Returns the cleanup.
///
/// It does not run `fn` immediately; callers already do their first load.
export function every(fn: () => void, ms: number | (() => number)): () => void {
  const period = () => (typeof ms === "function" ? ms() : ms);
  let alive = true;
  let last = Date.now();
  let missed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const run = () => {
    last = Date.now();
    missed = false;
    fn();
  };
  const schedule = () => {
    if (!alive) return;
    timer = setTimeout(async () => {
      if (!alive) return;
      if (await onScreen()) run();
      else missed = true;
      schedule();
    }, period());
  };
  const back = async () => {
    if (!alive) return;
    if ((missed || Date.now() - last >= period()) && (await onScreen())) run();
  };
  // A changed interval should not wait out the old one.

  schedule();
  document.addEventListener("visibilitychange", back);
  window.addEventListener("focus", back);
  let unFocus: (() => void) | undefined;
  getCurrentWindow()
    .onFocusChanged(({ payload }) => {
      if (payload) back();
    })
    .then((f) => {
      if (alive) unFocus = f;
      else f();
    })
    .catch(() => {});

  return () => {
    alive = false;
    if (timer) clearTimeout(timer);
    document.removeEventListener("visibilitychange", back);
    window.removeEventListener("focus", back);
    unFocus?.();
  };
}
