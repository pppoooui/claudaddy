import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import {
  ArrowUpCircle,
  Cpu,
  ExternalLink,
  Play,
  RefreshCw,
  Terminal as TerminalIcon,
} from "lucide-react";

export type TerminalTarget = "host" | "vm";

interface TerminalPaneProps {
  profileId: string;
  proxyUrl: string;
  workingDir: string | null;
  vmRunning: boolean;
  dockCollapsed: boolean;
  onStartVm?: () => Promise<void>;
  onOpenSettings?: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
}

interface PtyOutputEvent {
  session_id: string;
  data: string;
}

interface PtyExitEvent {
  session_id: string;
}

interface VmConsoleOutputEvent {
  profile_id: string;
  data: string;
}

export function TerminalPane({
  profileId,
  proxyUrl,
  workingDir,
  vmRunning,
  dockCollapsed,
  onStartVm,
  onOpenSettings,
  onNotify,
}: TerminalPaneProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionIdRef = useRef<string>(`term-${profileId}`);
  const targetRef = useRef<TerminalTarget>("vm");
  const workingDirRef = useRef<string | null>(workingDir);

  const [target, setTarget] = useState<TerminalTarget>("vm");
  const [connected, setConnected] = useState(false);
  const [startingVm, setStartingVm] = useState(false);

  targetRef.current = target;
  workingDirRef.current = workingDir;

  const spawnHostPty = async (autoLaunchClaude: boolean) => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;

    fit.fit();
    const sid = `term-${profileId}`;
    sessionIdRef.current = sid;
    term.clear();

    try {
      await invoke<string>("pty_spawn", {
        profileId,
        sessionId: sid,
        cwd: workingDirRef.current,
        cols: term.cols || 100,
        rows: term.rows || 28,
        autoLaunchClaude,
      });
      setConnected(true);
      term.focus();
    } catch (err) {
      setConnected(false);
      onNotify(`终端启动失败: ${String(err)}`, true);
    }
  };

  const attachVmConsole = async () => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;

    fit.fit();
    term.clear();
    if (!vmRunning) {
      setConnected(false);
      term.writeln("请先启动隔离 VM。");
      return;
    }
    try {
      const history = await invoke<string>("vm_console_attach", { profileId });
      if (history) {
        term.write(history);
      } else {
        term.writeln(
          "\x1b[36m[ClauDaddy VM]\x1b[0m 已接入 Debian arm64 隔离虚拟机串口（按回车激活提示符）。",
        );
      }
      setConnected(true);
      term.focus();
    } catch (err) {
      setConnected(false);
      term.writeln(`\x1b[33m[ClauDaddy VM]\x1b[0m ${String(err)}`);
    }
  };

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const term = new Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily:
        '"JetBrains Mono", "SF Mono", Menlo, Monaco, "Courier New", monospace',
      fontSize: 13,
      lineHeight: 1.35,
      scrollback: 5000,
      theme: {
        background: "#090b10",
        foreground: "#e5e9f0",
        cursor: "#818cf8",
        selectionBackground: "rgba(99, 102, 241, 0.35)",
        black: "#1a1f2c",
        red: "#f87171",
        green: "#34d399",
        yellow: "#fbbf24",
        blue: "#60a5fa",
        magenta: "#c084fc",
        cyan: "#22d3ee",
        white: "#e5e9f0",
      },
    });

    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(new WebLinksAddon());
    term.open(el);
    fit.fit();

    termRef.current = term;
    fitRef.current = fit;

    const dataDispose = term.onData((data) => {
      if (targetRef.current === "vm") {
        invoke("vm_console_write", { profileId, data }).catch(() => {});
      } else {
        invoke("pty_write", {
          sessionId: sessionIdRef.current,
          data,
        }).catch(() => {});
      }
    });

    let unlistenOut: (() => void) | null = null;
    let unlistenExit: (() => void) | null = null;
    let unlistenVm: (() => void) | null = null;

    listen<PtyOutputEvent>("pty-output", (ev) => {
      if (
        targetRef.current === "host" &&
        ev.payload.session_id === sessionIdRef.current
      ) {
        term.write(ev.payload.data);
      }
    }).then((fn) => {
      unlistenOut = fn;
    });

    listen<PtyExitEvent>("pty-exit", (ev) => {
      if (
        targetRef.current === "host" &&
        ev.payload.session_id === sessionIdRef.current
      ) {
        setConnected(false);
        term.writeln(
          "\r\n\x1b[90m[会话已结束，点击右上角「启动原版 claude」或「重启终端」重新连接]\x1b[0m",
        );
      }
    }).then((fn) => {
      unlistenExit = fn;
    });

    listen<VmConsoleOutputEvent>("vm-console-output", (ev) => {
      if (targetRef.current === "vm" && ev.payload.profile_id === profileId) {
        term.write(ev.payload.data);
      }
    }).then((fn) => {
      unlistenVm = fn;
    });

    const ro = new ResizeObserver(() => {
      fit.fit();
      if (targetRef.current === "host" && term.cols > 0 && term.rows > 0) {
        invoke("pty_resize", {
          sessionId: sessionIdRef.current,
          cols: term.cols,
          rows: term.rows,
        }).catch(() => {});
      }
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      dataDispose.dispose();
      unlistenOut?.();
      unlistenExit?.();
      unlistenVm?.();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [profileId]);

  const vmConsoleReady = target === "vm" && vmRunning;
  useEffect(() => {
    const timer = setTimeout(() => {
      if (target === "vm") {
        attachVmConsole();
      } else {
        spawnHostPty(false);
      }
    }, 60);
    return () => clearTimeout(timer);
    // Intentionally omit workingDir so selecting a project dir never clears active VM/host terminal state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profileId, target, vmConsoleReady]);

  const sendCommand = async (cmd: string) => {
    try {
      if (target === "vm") {
        await invoke("vm_console_write", { profileId, data: `${cmd}\n` });
      } else {
        if (!connected) await spawnHostPty(false);
        await invoke("pty_write", {
          sessionId: sessionIdRef.current,
          data: `${cmd}\n`,
        });
      }
      termRef.current?.focus();
    } catch (err) {
      onNotify(`发送命令失败: ${String(err)}`, true);
    }
  };

  const openSystemTerminal = async () => {
    try {
      await invoke("open_in_system_terminal", {
        profileId,
        cwd: workingDirRef.current,
      });
      onNotify("已在 macOS 系统终端打开并注入 ANTHROPIC_BASE_URL");
    } catch (err) {
      onNotify(`打开系统终端失败: ${String(err)}`, true);
    }
  };

  const handleQuickStartVm = async () => {
    if (!onStartVm || startingVm) return;
    setStartingVm(true);
    try {
      await onStartVm();
    } finally {
      setStartingVm(false);
    }
  };

  return (
    <div className="flex flex-1 min-h-0 flex-col bg-[#090b10] border-t border-white/[0.07]">
      <div className="flex items-center justify-between px-3.5 py-2 bg-[#10131b] border-b border-white/[0.06]">
        <div hidden={dockCollapsed}><div className="flex items-center gap-2.5 min-w-0">
          <div className="inline-flex rounded-md bg-[#090b10] p-0.5 border border-white/[0.08] shrink-0">
            <button
              onClick={() => setTarget("host")}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition ${
                target === "host"
                  ? "bg-indigo-500 text-white"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              <TerminalIcon className="w-3 h-3" />
              本机终端
            </button>
            <button
              onClick={() => setTarget("vm")}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition ${
                target === "vm"
                  ? "bg-emerald-600 text-white"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              <Cpu className="w-3 h-3" />
              隔离 VM 终端
              {vmRunning && (
                <span className="h-1.5 w-1.5 rounded-full bg-emerald-300" />
              )}
            </button>
          </div>

          <span
            className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10px] font-mono ${
              connected
                ? "bg-emerald-500/15 text-emerald-300 border border-emerald-500/25"
                : "bg-zinc-800 text-zinc-400 border border-white/10"
            }`}
          >
            <span
              className={`h-1.5 w-1.5 rounded-full ${
                connected ? "bg-emerald-400" : "bg-zinc-500"
              }`}
            />
            {target === "vm" ? "Debian arm64 VM" : proxyUrl}
          </span>

          {workingDir && target === "host" && (
            <span
              className="truncate max-w-[220px] text-[11px] font-mono text-zinc-400"
              title={workingDir}
            >
              {workingDir}
            </span>
          )}
        </div>

        </div><div className="flex items-center gap-1.5 shrink-0">
          {dockCollapsed && target === "vm" && !vmRunning && (
            <div className="flex items-center gap-2">
              <span className="text-[11px] text-zinc-400">
                当前 Profile 隔离虚拟机尚未运行
              </span>
              {onStartVm && (
                <button
                  onClick={handleQuickStartVm}
                  disabled={startingVm}
                  className="inline-flex items-center gap-1 rounded-md bg-emerald-600 hover:bg-emerald-500 text-white px-2.5 py-1 text-xs font-medium transition cursor-pointer disabled:opacity-50"
                >
                  <Play className="w-3 h-3" />
                  {startingVm ? "启动中..." : "启动隔离 VM"}
                </button>
              )}
              {onOpenSettings && (
                <button
                  onClick={onOpenSettings}
                  className="rounded-md bg-white/[0.08] hover:bg-white/[0.14] text-zinc-200 px-2.5 py-1 text-xs transition cursor-pointer"
                >
                  配置代理与指纹
                </button>
              )}
            </div>
          )}
          {!dockCollapsed && <>
          <button disabled={target === "vm" && !vmRunning}
            onClick={() =>
              target === "vm" ? sendCommand("claude") : spawnHostPty(true)
            }
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-2.5 py-1 text-xs font-medium transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <Play className="w-3 h-3" />
            启动原版 claude
          </button>
          <button disabled={target === "vm" && !vmRunning}
            onClick={() => sendCommand("claude update")}
            title="执行官方原生 claude update"
            className="inline-flex items-center gap-1 rounded-md bg-white/[0.06] hover:bg-white/[0.11] text-zinc-200 px-2 py-1 text-xs transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <ArrowUpCircle className="w-3.5 h-3.5 text-sky-400" />
            更新 Claude
          </button>
          <button
            onClick={() =>
              target === "vm" ? attachVmConsole() : spawnHostPty(false)
            }
            title="重连/重启终端"
            className="inline-flex items-center gap-1 rounded-md bg-white/[0.06] hover:bg-white/[0.11] text-zinc-300 px-2 py-1 text-xs transition cursor-pointer"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>
          <button
            onClick={openSystemTerminal}
            title="在 macOS 原生 Terminal.app 打开"
            className="inline-flex items-center gap-1 rounded-md bg-white/[0.06] hover:bg-white/[0.11] text-zinc-300 px-2 py-1 text-xs transition cursor-pointer"
          >
            <ExternalLink className="w-3.5 h-3.5" />
            系统终端
          </button>

          </>}
        </div>
      </div>

      <div ref={containerRef} className="flex-1 min-h-0 w-full overflow-hidden" />
    </div>
  );
}
