import {GuestDesktop} from "./GuestDesktop";
import React from "react";
import ReactDOM from "react-dom/client";
import { DetachedTerminal } from "./components/TerminalWindow";
import { DetachedWorkspace } from "./components/DetachedWorkspace";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import App from "./App";
import "./index.css";

const query = new URLSearchParams(location.search);
const windowLabel = getCurrentWebviewWindow().label;
const detached = query.get("view") === "terminal" && windowLabel === `terminal-${query.get("profile")}`;
const detachedWorkspace = query.get("view") === "workspace" && windowLabel === `workspace-${query.get("profile")}`;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {query.get("view")==="desktop" && windowLabel==="desktop-"+query.get("profile") ? <GuestDesktop query={query}/> : detachedWorkspace ? <DetachedWorkspace query={query} /> : detached ? <DetachedTerminal query={query} /> : <App />}
  </React.StrictMode>,
);
