// First: saved settings keep their old names until this has run.
import "./prefs";
import React from "react";
import ReactDOM from "react-dom/client";
import Sidebar from "./Sidebar";
import Board from "./Board";
import { applyTheme, followTheme } from "./theme";
import { Backdrop } from "./Backdrop";
import { PasswordAsk } from "./PasswordAsk";
import "./App.css";
import "./Sidebar.css";

// One theme for every window, applied before the first paint so nothing
// flashes the wrong colours, and followed when another window changes it.
applyTheme();
followTheme();

// Someone is here: the app's idle auto-lock counts from the last of these.
// At most one report every 30 seconds.
{
  let sent = 0;
  const here = () => {
    const now = Date.now();
    if (now - sent < 30_000) return;
    sent = now;
    import("./invoke").then(({ invoke }) => invoke("trader_user_here").catch(() => {}));
  };
  for (const ev of ["mousemove", "mousedown", "keydown", "wheel", "touchstart"]) {
    window.addEventListener(ev, here, { passive: true });
  }
}

// The main window is BotBun; the dock window (#dock) is its compact rail.
const hash = window.location.hash;
const view =
  hash === "#dock" ? <Sidebar /> : (
        <>
          <Backdrop />
          <Board />
        </>
      );

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>{view}<PasswordAsk /></React.StrictMode>,
);
