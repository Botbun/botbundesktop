import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "../invoke";
import { fmtPx, fmtUsd, pct, type Market } from "./model";
import "./hl.css";

/// Common names, so "ether", "bitcoin" or "hyperliquid" find their ticker.
const NAMES: Record<string, string> = {
  BTC: "bitcoin", ETH: "ether ethereum", SOL: "solana", HYPE: "hyperliquid", XRP: "ripple xrp", DOGE: "dogecoin doge", BNB: "binance coin bnb",
  ADA: "cardano", AVAX: "avalanche", LINK: "chainlink", DOT: "polkadot", LTC: "litecoin", BCH: "bitcoin cash", TRX: "tron", TON: "toncoin",
  SUI: "sui", APT: "aptos", ARB: "arbitrum", OP: "optimism", NEAR: "near protocol", ATOM: "cosmos", UNI: "uniswap", AAVE: "aave",
  ZEC: "zcash", XMR: "monero", ENA: "ethena", kPEPE: "pepe", kSHIB: "shiba inu", kBONK: "bonk", WIF: "dogwifhat", PUMP: "pump fun",
  TIA: "celestia", SEI: "sei", INJ: "injective", FIL: "filecoin", ICP: "internet computer", ETC: "ethereum classic", HBAR: "hedera",
  XLM: "stellar", MKR: "maker", LDO: "lido", CRV: "curve", JUP: "jupiter", PYTH: "pyth", WLD: "worldcoin", TAO: "bittensor",
  RENDER: "render", FET: "fetch ai", ONDO: "ondo", PAXG: "pax gold", SKY: "sky maker", TRUMP: "official trump", VIRTUAL: "virtuals",
  FARTCOIN: "fartcoin", BERA: "berachain", MOVE: "movement", S: "sonic", KAITO: "kaito", IP: "story protocol",
};

/// The search box in the top bar: every Hyperliquid perp, by ticker or name.
export default function HlSearch({ onOpen }: { onOpen: (coin: string) => void }) {
  const [q, setQ] = useState("");
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<Market[]>([]);
  const [hi, setHi] = useState(0);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open || rows.length) return;
    invoke<Market[]>("hl_markets").then(setRows).catch(() => {});
  }, [open, rows.length]);
  useEffect(() => {
    const out = (e: MouseEvent) => { if (box.current && !box.current.contains(e.target as Node)) setOpen(false); };
    window.addEventListener("mousedown", out);
    return () => window.removeEventListener("mousedown", out);
  }, []);

  const hits = useMemo(() => {
    const s = q.trim().toLowerCase();
    const score = (m: Market) => {
      const t = m.coin.toLowerCase(), n = (NAMES[m.coin] ?? "").toLowerCase();
      if (!s) return 1;
      if (t === s) return 100;
      if (t.startsWith(s) || t.replace(/^k/, "") === s) return 60;
      if (n.split(" ").some((w) => w.startsWith(s))) return 50;
      if (t.includes(s) || n.includes(s)) return 20;
      return 0;
    };
    return rows.map((m) => [m, score(m)] as const).filter(([, sc]) => sc > 0)
      .sort((a, b) => b[1] - a[1] || b[0].volume_24h - a[0].volume_24h).slice(0, 12).map(([m]) => m);
  }, [q, rows]);
  useEffect(() => setHi(0), [q]);

  const pick = (coin: string) => { setOpen(false); setQ(""); onOpen(coin); };

  return (
    <div className="hl-search-top" ref={box}>
      <input
        className="kb-search"
        placeholder="Search Hyperliquid: BTC, ether, hype…"
        aria-label="Search Hyperliquid markets"
        value={q}
        onFocus={() => setOpen(true)}
        onChange={(e) => { setQ(e.target.value); setOpen(true); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") { e.preventDefault(); setHi((h) => Math.min(h + 1, hits.length - 1)); }
          else if (e.key === "ArrowUp") { e.preventDefault(); setHi((h) => Math.max(h - 1, 0)); }
          else if (e.key === "Enter" && hits[hi]) pick(hits[hi].coin);
          else if (e.key === "Escape") setOpen(false);
        }}
      />
      {open && (
        <div className="hl-search-drop" role="listbox">
          {!rows.length && <div className="hl-search-empty">Loading Hyperliquid markets…</div>}
          {rows.length > 0 && hits.length === 0 && <div className="hl-search-empty">No Hyperliquid market matches “{q}”.</div>}
          {hits.map((m, k) => (
            <button key={m.coin} role="option" aria-selected={k === hi} className={k === hi ? "on" : ""} onMouseEnter={() => setHi(k)} onMouseDown={(e) => { e.preventDefault(); pick(m.coin); }}>
              <b>{m.coin}</b><span className="nm">{NAMES[m.coin] ? NAMES[m.coin].split(" ")[0] : ""}</span>
              <span className="px mc-mono">{fmtPx(m.mark)}</span>
              <span className={`ch mc-mono ${m.change_24h_pct >= 0 ? "up" : "down"}`}>{pct(m.change_24h_pct)}</span>
              <span className="vl mc-mono">{fmtUsd(m.volume_24h)}</span>
              {m.tradable ? <i className="tr">tradable</i> : <i>chart</i>}
            </button>
          ))}
          {hits.length > 0 && <div className="hl-search-foot">↑↓ to move · Enter to open · {rows.length} Hyperliquid perps</div>}
        </div>
      )}
    </div>
  );
}
