import { invoke } from "@tauri-apps/api/core";
import { GuestDesktop } from "./GuestDesktop";
import React from "react";
import ReactDOM from "react-dom/client";
import { DetachedTerminal } from "./components/TerminalWindow";
import { DetachedWorkspace } from "./components/DetachedWorkspace";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import App from "./App";
import "./index.css";

// Zero-telemetry local crash/error capture into app logs dir
window.addEventListener("error", (ev) => {
  void invoke("record_frontend_crash", {
    kind: "window.error",
    message: ev.message || String(ev.error || "Unknown error"),
    stack: ev.error?.stack ?? `${ev.filename || ""}:${ev.lineno || 0}:${ev.colno || 0}`,
  }).catch(() => {});
});
window.addEventListener("unhandledrejection", (ev) => {
  const reason = ev.reason;
  void invoke("record_frontend_crash", {
    kind: "unhandledrejection",
    message: reason instanceof Error ? reason.message : String(reason || "Unhandled rejection"),
    stack: reason instanceof Error ? reason.stack ?? null : null,
  }).catch(() => {});
});

const query = new URLSearchParams(location.search);
const windowLabel = getCurrentWebviewWindow().label;
const detached = query.get("view") === "terminal" && windowLabel === `terminal-${query.get("profile")}`;
const detachedWorkspace = query.get("view") === "workspace" && windowLabel === `workspace-${query.get("profile")}`;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {query.get("view")==="desktop" && windowLabel==="desktop-"+query.get("profile") ? <GuestDesktop query={query}/> : detachedWorkspace ? <DetachedWorkspace query={query} /> : detached ? <DetachedTerminal query={query} /> : <App />}
  </React.StrictMode>,
);
