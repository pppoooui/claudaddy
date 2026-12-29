import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { ExternalLink } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { ConsoleMountNotice, TerminalPane } from "./TerminalPane";
import { DARK_XTERM_THEME, LIGHT_XTERM_THEME, type TerminalPaneProps,
  type PtyOutputEvent, type PtyExitEvent, type VmConsoleOutputEvent } from "./terminalAppearance";
import { TerminalReplay } from "./terminalReplay";
import { terminalResize } from "./terminalResize";

export function DockableTerminal(props: TerminalPaneProps) {
  const { profileId, profileName, target, vmRunning, onNotify } = props;
  const label = `terminal-${profileId}`;
  const [detached, setDetached] = useState<boolean | null>(null);
  const [pending, setPending] = useState(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    let active = true;
    let closed = false;
    const registration = listen<string>("terminal-window-closed", e => {
      if (active && e.payload === profileId) {
        closed = true;
        setDetached(false);
      }
    });
    registration.then(() => WebviewWindow.getByLabel(label)).then(win => {
      if (active && !closed) setDetached(Boolean(win));
    }).catch(err => {
      if (active) { setDetached(false); onNotify(String(err), true); }
    });
    return () => { active = false; mountedRef.current = false; void registration.then(fn => fn()); };
  }, [label, profileId, onNotify]);

  async function toggle() {
    if (pending) return;
    setPending(true);
    try {
      const existing = await WebviewWindow.getByLabel(label);
      if (existing) {
        if (detached) {
          await existing.close();
          if (mountedRef.current) setDetached(false);
        } else {
          await existing.setFocus();
          if (mountedRef.current) setDetached(true);
        }
        return;
      }
      if (detached) {
        if (mountedRef.current) setDetached(false);
        return;
      }
      const query = new URLSearchParams({ view: "terminal", profile: profileId, target,
        theme: props.lightTheme ? "light" : "dark", cwd: props.workingDir ?? "" });
      const win = new WebviewWindow(label, { url: `index.html?${query}`, title: profileName,
        width: 950, height: 650, minWidth: 360, minHeight: 220, resizable: true, maximizable: true });
      await new Promise<void>((resolve, reject) => {
        void win.once("tauri://created", () => resolve()).catch(reject);
        void win.once("tauri://error", e => reject(e.payload)).catch(reject);
      });
      const stillExists = Boolean(await WebviewWindow.getByLabel(label));
      if (mountedRef.current) setDetached(stillExists);
    } catch (err) {
      if (mountedRef.current) onNotify(`终端窗口操作失败：${String(err)}`, true);
    } finally {
      if (mountedRef.current) setPending(false);
    }
  }

  if (detached === null) return null;
  if (detached) return <div className="flex flex-1 flex-col items-center justify-center gap-3">
    <span>已在独立窗口打开</span>
    <button disabled={pending} onClick={toggle} className="rounded border px-3 py-1">收回窗口</button>
  </div>;
  return <>
    {(target === "host" || vmRunning) && <div className="flex justify-end border-b border-black/10 px-3 py-1">
      <button disabled={pending} onClick={toggle} className="flex items-center gap-1 text-xs">
        <ExternalLink size={14} />弹出为独立窗口
      </button>
    </div>}
    <TerminalPane {...props} />
  </>;
}

export function DetachedTerminal({ query }: { query: URLSearchParams }) {
  const container = useRef<HTMLDivElement>(null);
  const [error, setError] = useState("");
  const [pendingMount, setPendingMount] = useState(false);
  useEffect(() => {
    const profileId = query.get("profile");
    if (!profileId || query.get("target") === "host") return;
    let disposed = false;
    let seq = 0;
    const refresh = async () => {
      const current = ++seq;
      try {
        const status = await invoke<{ mounts_pending_restart: boolean }>("get_profile_runtime_status", { profileId });
        if (!disposed && current === seq) setPendingMount(status.mounts_pending_restart);
      } catch (err) {
        if (!disposed) setError(String(err));
      }
    };
    const listener = listen<string>("profile-updated", e => {
      if (e.payload === profileId) void refresh();
    });
    void refresh();
    return () => { disposed = true; void listener.then(remove => remove()); };
  }, [query]);
  useEffect(() => {
    const el = container.current;
    const profileId = query.get("profile");
    if (!el || !profileId) return;
    const host = query.get("target") === "host";
    const sessionId = `term-${profileId}`;
    const term = new Terminal({ cursorBlink: true, scrollback: 5000, fontSize: 13.5,
      lineHeight: 1.45, theme: query.get("theme") === "light" ? LIGHT_XTERM_THEME : DARK_XTERM_THEME });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(new WebLinksAddon());
    term.open(el);
    fit.fit();
    let active = true;
    let ready = false;
    const replay = new TerminalReplay();
    const attachment = replay.begin();
    const report = (err: unknown) => { if (active) setError(String(err)); };
    const resize = terminalResize(profileId, () => host ? "host" : "vm", () => term, report);
    const observer = new ResizeObserver(() => {
      if (!el.clientWidth || !el.clientHeight) return;
      fit.fit();
      if (ready) resize.schedule();
    });
    observer.observe(el);
    const input = term.onData(data => {
      if (!ready) return;
      const write = host ? invoke("pty_write", { sessionId, data }) : invoke("vm_console_write", { profileId, data });
      void write.catch(report);
    });
    const cleanup: (() => void)[] = [];
    async function register(listener: Promise<() => void>) {
      const remove = await listener;
      if (active) cleanup.push(remove); else remove();
    }
    async function attach() {
      if (host) {
        await register(listen<PtyOutputEvent>("pty-output", e => {
          if (active && e.payload.session_id === sessionId) replay.receive(e.payload.attachment, e.payload.data, text => term.write(text));
        }));
        await register(listen<PtyExitEvent>("pty-exit", e => {
          if (active && e.payload.session_id === sessionId) term.writeln("\r\n[会话已结束]");
        }));
      } else {
        await register(listen<VmConsoleOutputEvent>("vm-console-output", e => {
          if (active && e.payload.profile_id === profileId) replay.receive(e.payload.attachment, e.payload.data, text => term.write(text));
        }));
      }
      if (!active) return;
      const history = host
        ? await invoke<string>("pty_spawn", { profileId, sessionId, cwd: query.get("cwd"),
          cols: term.cols, rows: term.rows, autoLaunchClaude: true, reuse: true, attachment })
        : await invoke<string>("vm_console_attach", { profileId, attachment });
      if (!active) return;
      replay.finish(attachment, history, text => term.write(text));
      ready = true;
      resize.schedule();
      term.focus();
    }
    void attach().catch(report);
    return () => {
      active = false;
      observer.disconnect();
      resize.dispose();
      input.dispose();
      cleanup.forEach(remove => remove());
      term.dispose();
    };
  }, [query]);
  return <main className="flex h-full flex-col" style={{background: query.get("theme") === "light" ? "#fff" : "#181716"}}>
    {pendingMount && <ConsoleMountNotice />}
    {error && <div role="status" className="bg-amber-50 px-3 text-sm">{error}</div>}
    <div ref={container} className="min-h-0 flex-1" />
  </main>;
}
