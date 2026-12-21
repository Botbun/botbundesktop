import { useEffect, useRef, useState } from "react";

// The website's backdrop, behind the main window: a slow particle network that
// leans toward the pointer, a neon grid floor and faint scanlines.
//
// Purely visual. It sits under everything (z-index -1, no pointer events), so
// no click, scroll or keyboard focus can land on it, and it changes no state.
// It runs only in the dark theme, at about 30 frames a second, and stops while
// the window is hidden, when reduced motion is asked for, or when it is
// switched off in Settings > Appearance.

const KEY = "botbun:fx";
const EVENT = "botbun-fx";

/** Whether the animated background is on (it is unless switched off). */
export function fxOn(): boolean {
  try {
    return localStorage.getItem(KEY) !== "0";
  } catch {
    return true;
  }
}

/** Switch the animated background on or off, in this window and the others. */
export function setFx(on: boolean) {
  try {
    localStorage.setItem(KEY, on ? "1" : "0");
  } catch {
    // Not remembered; still applied to this window.
  }
  window.dispatchEvent(new CustomEvent(EVENT, { detail: on }));
}

function isDark(): boolean {
  const t = document.documentElement.getAttribute("data-theme");
  if (t === "dark") return true;
  if (t === "light") return false;
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

export function Backdrop() {
  const [on, setOn] = useState(fxOn);
  const [dark, setDark] = useState(isDark);
  const canvas = useRef<HTMLCanvasElement | null>(null);

  // Follow the switch (this window and others) and the theme.
  useEffect(() => {
    const flip = (e: Event) => setOn((e as CustomEvent<boolean>).detail);
    const storage = (e: StorageEvent) => e.key === KEY && setOn(e.newValue !== "0");
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const theme = () => setDark(isDark());
    const mo = new MutationObserver(theme);
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    mq.addEventListener("change", theme);
    window.addEventListener(EVENT, flip);
    window.addEventListener("storage", storage);
    return () => {
      mo.disconnect();
      mq.removeEventListener("change", theme);
      window.removeEventListener(EVENT, flip);
      window.removeEventListener("storage", storage);
    };
  }, []);

  const active = on && dark && !window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // The page's own backgrounds are opaque; while the backdrop shows they let it through.
  useEffect(() => {
    document.documentElement.classList.toggle("pa-fx", active);
    return () => document.documentElement.classList.remove("pa-fx");
  }, [active]);

  useEffect(() => {
    if (!active || !canvas.current) return;
    const cv = canvas.current;
    const ctx = cv.getContext("2d");
    if (!ctx) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    type P = { x: number; y: number; vx: number; vy: number; r: number };
    let pts: P[] = [];
    let w = 0;
    let h = 0;
    const mouse = { x: -9999, y: -9999 };
    const size = () => {
      w = cv.width = Math.round(window.innerWidth * dpr);
      h = cv.height = Math.round(window.innerHeight * dpr);
      const n = Math.min(70, Math.round((window.innerWidth * window.innerHeight) / 22000));
      pts = Array.from({ length: n }, () => ({
        x: Math.random() * w,
        y: Math.random() * h,
        vx: (Math.random() - 0.5) * 0.3 * dpr,
        vy: (Math.random() - 0.5) * 0.3 * dpr,
        r: (Math.random() * 1.4 + 0.6) * dpr,
      }));
    };
    const move = (e: PointerEvent) => {
      mouse.x = e.clientX * dpr;
      mouse.y = e.clientY * dpr;
    };
    let raf = 0;
    let last = 0;
    const link = 130 * dpr;
    const reach = 190 * dpr;
    const frame = (t: number) => {
      raf = requestAnimationFrame(frame);
      if (document.hidden || t - last < 33) return; // about 30 fps, nothing while hidden
      last = t;
      ctx.clearRect(0, 0, w, h);
      for (const p of pts) {
        p.x += p.vx;
        p.y += p.vy;
        if (p.x < 0 || p.x > w) p.vx *= -1;
        if (p.y < 0 || p.y > h) p.vy *= -1;
      }
      ctx.lineWidth = 0.7 * dpr;
      for (let i = 0; i < pts.length; i++) {
        const a = pts[i];
        for (let j = i + 1; j < pts.length; j++) {
          const b = pts[j];
          const d = Math.hypot(a.x - b.x, a.y - b.y);
          if (d < link) {
            ctx.strokeStyle = `rgba(60,240,255,${(1 - d / link) * 0.16})`;
            ctx.beginPath();
            ctx.moveTo(a.x, a.y);
            ctx.lineTo(b.x, b.y);
            ctx.stroke();
          }
        }
        const md = Math.hypot(a.x - mouse.x, a.y - mouse.y);
        if (md < reach) {
          ctx.strokeStyle = `rgba(77,255,180,${(1 - md / reach) * 0.32})`;
          ctx.beginPath();
          ctx.moveTo(a.x, a.y);
          ctx.lineTo(mouse.x, mouse.y);
          ctx.stroke();
        }
        ctx.fillStyle = i % 7 === 0 ? "rgba(165,123,255,0.75)" : "rgba(60,240,255,0.6)";
        ctx.beginPath();
        ctx.arc(a.x, a.y, a.r, 0, Math.PI * 2);
        ctx.fill();
      }
    };
    size();
    raf = requestAnimationFrame(frame);
    window.addEventListener("resize", size);
    window.addEventListener("pointermove", move, { passive: true });
    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener("resize", size);
      window.removeEventListener("pointermove", move);
    };
  }, [active]);

  if (!active) return null;
  return (
    <div className="pa-backdrop" aria-hidden="true">
      <canvas ref={canvas} />
      <div className="pa-floor" />
      <div className="pa-scan" />
    </div>
  );
}
