/// Window settings saved under the names earlier builds used are moved to
/// BotBun's names once, before anything reads them, so an upgrade keeps the
/// theme and panel layout.
const RENAMED: [string, string][] = [
  ["keviro:theme", "botbun:theme"],
  ["keviro:board-side", "botbun:board-side"],
  ["parik:rail", "botbun:rail"],
  ["parik:settings-section", "botbun:settings-section"],
  ["parik:fx", "botbun:fx"],
];

try {
  for (const [from, to] of RENAMED) {
    const v = localStorage.getItem(from);
    if (v === null) continue;
    if (localStorage.getItem(to) === null) localStorage.setItem(to, v);
    localStorage.removeItem(from);
  }
} catch {
  // Storage refused: the defaults apply, which is all that is lost.
}

export {};
