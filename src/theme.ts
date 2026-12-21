/// Light, dark, or whatever the system says — one choice for every window.
///
/// Kept in `localStorage` because every BotBun window is the same origin, so
/// the dock, the widget and the Live Market all read the same key, and the
/// `storage` event tells the others the moment one of them changes it. The
/// CSS already switches on `data-theme` (see App.css); this only decides
/// whether the attribute is there.
export type ThemePref = "light" | "dark" | "system";

const KEY = "botbun:theme";

export function readTheme(): ThemePref {
  try {
    const v = localStorage.getItem(KEY);
    if (v === "light" || v === "dark" || v === "system") return v;
  } catch {
    // Storage refused. Dark is the answer: BotBun is built dark.
  }
  // BotBun is a dark control room by default; light stays one click
  // away in Settings.
  return "dark";
}

export function applyTheme(pref: ThemePref = readTheme()) {
  const root = document.documentElement;
  if (pref === "system") delete root.dataset.theme;
  else root.dataset.theme = pref;
}

export function setTheme(pref: ThemePref) {
  try {
    localStorage.setItem(KEY, pref);
  } catch {
    // Still applied to this window; it just will not be remembered.
  }
  applyTheme(pref);
}

/// Whether what is on screen right now is dark, whichever way it got there.
export function isDark(): boolean {
  const t = document.documentElement.dataset.theme;
  if (t) return t === "dark";
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

/// Follow a change made in another window.
export function followTheme(onChange?: () => void) {
  const handler = (e: StorageEvent) => {
    if (e.key !== KEY) return;
    applyTheme();
    onChange?.();
  };
  window.addEventListener("storage", handler);
  return () => window.removeEventListener("storage", handler);
}
