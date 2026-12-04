import React from "react";
import ReactDOM from "react-dom/client";
import { DetachedTerminal } from "./components/TerminalWindow";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import App from "./App";
import "./index.css";

const query = new URLSearchParams(location.search);
const detached = query.get("view") === "terminal" && getCurrentWebviewWindow().label === `terminal-${query.get("profile")}`;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {detached ? <DetachedTerminal query={query} /> : <App />}
  </React.StrictMode>,
);
