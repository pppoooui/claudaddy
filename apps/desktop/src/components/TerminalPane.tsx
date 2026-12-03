import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import {
  ChevronDown,
  FolderOpen,
  Monitor,
  Play,
  ShieldCheck,
  Terminal as TerminalIcon,
} from "lucide-react";

export type TerminalTarget = "host" | "vm";

interface TerminalPaneProps {
  profileId: string;
  profileName: string;
  workingDir: string | null;
  sharedDirs: string[];
  vmRunning: boolean;
  baseImageReady: boolean;
  installingAll: boolean;
  installProgressText: string | null;
  target: TerminalTarget;
  lightTheme: boolean;
  fingerprintTimezone: string;
  staticProxyEnabled: boolean;
  launchNonce: number;
  commandSignal: { id: number; cmd: string } | null;
  onStartVm: () => Promise<void>;
  onOneClickSetupAndStart: () => Promise<void>;
  onSelectDir: (dir: string) => void;
  onPickDir: () => Promise<void>;
  onOpenSettings: () => void;
  onSwitchTarget: (target: TerminalTarget) => void;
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

const LIGHT_XTERM_THEME: ITheme = {
  background: "#ffffff",
  foreground: "#1f1e1d",
  cursor: "#d97757",
  cursorAccent: "#ffffff",
  selectionBackground: "rgba(217, 119, 87, 0.22)",
  black: "#1f1e1d",
  red: "#c93b2b",
  green: "#1d7a4c",
  yellow: "#9a6700",
  blue: "#2563eb",
  magenta: "#7c3aed",
  cyan: "#0e7490",
  white: "#e6e4dd",
  brightBlack: "#73706a",
  brightRed: "#dc2626",
  brightGreen: "#16a34a",
  brightYellow: "#ca8a04",
  brightBlue: "#3b82f6",
  brightMagenta: "#9333ea",
  brightCyan: "#0891b2",
  brightWhite: "#faf9f5",
};

const DARK_XTERM_THEME: ITheme = {
  background: "#181716",
  foreground: "#eceae4",
  cursor: "#d97757",
  cursorAccent: "#181716",
  selectionBackground: "rgba(217, 119, 87, 0.30)",
  black: "#262523",
  red: "#f87171",
  green: "#4ade80",
  yellow: "#fbbf24",
  blue: "#60a5fa",
  magenta: "#c084fc",
  cyan: "#22d3ee",
  white: "#eceae4",
  brightBlack: "#78716c",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde047",
  brightBlue: "#93c5fd",
  brightMagenta: "#d8b4fe",
  brightCyan: "#67e8f9",
  brightWhite: "#ffffff",
};

function PixelMascot() {
  return (
    <svg
      width="34"
      height="24"
      viewBox="0 0 34 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
    >
      <rect x="4" y="2" width="26" height="15" rx="1.5" fill="#D97757" />
      <rect x="0.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="29.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="6" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="11" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="19.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="24.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="8.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
      <rect x="22.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
    </svg>
  );
}

export function TerminalPane({
  profileId,
  profileName,
  workingDir,
  sharedDirs,
  vmRunning,
  baseImageReady,
  installingAll,
  installProgressText,
  target,
  lightTheme,
  fingerprintTimezone,
  staticProxyEnabled,
  launchNonce,
  commandSignal,
  onStartVm,
  onOneClickSetupAndStart,
  onSelectDir,
  onPickDir,
  onOpenSettings,
  onSwitchTarget,
  onNotify,
}: TerminalPaneProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionIdRef = useRef<string>(`term-${profileId}`);
  const targetRef = useRef<TerminalTarget>(target);
  const workingDirRef = useRef<string | null>(workingDir);
  const bootingClaudeRef = useRef(false);
  const bootTranscriptRef = useRef("");
  const lastLaunchNonceRef = useRef(launchNonce);
  const lastCmdIdRef = useRef<number>(0);

  const [startingVm, setStartingVm] = useState(false);
  const [bootingVeil, setBootingVeil] = useState(false);
  const [showDirDropdown, setShowDirDropdown] = useState(false);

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
      term.focus();
    } catch (err) {
      onNotify(`终端启动失败: ${String(err)}`, true);
    }
  };

  const attachVmConsole = async (expectAutoClaude: boolean) => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;

    fit.fit();
    term.clear();
    if (!vmRunning) {
      return;
    }

    try {
      const history = await invoke<string>("vm_console_attach", { profileId });
      if (expectAutoClaude) {
        bootTranscriptRef.current = history;
        const alreadyAtPrompt =
          history.includes("root@") ||
          history.includes(":~#") ||
          history.includes("/workspace#");
        if (alreadyAtPrompt) {
          bootingClaudeRef.current = false;
          await invoke("vm_console_write", {
            profileId,
            data: "clear && claude\n",
          });
          setTimeout(() => {
            setBootingVeil(false);
            term.focus();
          }, 550);
        } else {
          bootingClaudeRef.current = true;
          setBootingVeil(true);
        }
      } else {
        if (history) {
          term.write(history);
        }
        setBootingVeil(false);
        term.focus();
      }
    } catch (err) {
      setBootingVeil(false);
      bootingClaudeRef.current = false;
      term.writeln(`\x1b[33m[ClauDaddy VM]\x1b[0m ${String(err)}`);
    }
  };

  // Initialize xterm once per profile
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const term = new Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily:
        '"SF Mono", "JetBrains Mono", Menlo, Monaco, "Courier New", monospace',
      fontSize: 13.5,
      lineHeight: 1.45,
      scrollback: 5000,
      theme: lightTheme ? LIGHT_XTERM_THEME : DARK_XTERM_THEME,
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
        term.writeln(
          "\r\n\x1b[90m[会话已结束，点击左侧「新增会话」重新启动]\x1b[0m",
        );
      }
    }).then((fn) => {
      unlistenExit = fn;
    });

    listen<VmConsoleOutputEvent>("vm-console-output", (ev) => {
      if (targetRef.current !== "vm" || ev.payload.profile_id !== profileId) {
        return;
      }
      if (bootingClaudeRef.current) {
        bootTranscriptRef.current += ev.payload.data;
        if (
          bootTranscriptRef.current.includes("root@") ||
          bootTranscriptRef.current.includes(":~#") ||
          bootTranscriptRef.current.includes("/workspace#")
        ) {
          bootingClaudeRef.current = false;
          term.clear();
          invoke("vm_console_write", {
            profileId,
            data: "clear && claude\n",
          }).catch(() => {});
          setTimeout(() => {
            setBootingVeil(false);
            term.focus();
          }, 550);
        }
        return;
      }
      term.write(ev.payload.data);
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profileId]);

  // Live switch xterm light/dark theme without resetting session
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = lightTheme
        ? LIGHT_XTERM_THEME
        : DARK_XTERM_THEME;
    }
  }, [lightTheme]);

  // Attach VM console or spawn host PTY when mode / VM running state changes
  const vmConsoleReady = target === "vm" && vmRunning;
  useEffect(() => {
    const timer = setTimeout(() => {
      if (target === "vm") {
        if (vmRunning) {
          attachVmConsole(bootingVeil);
        }
      } else {
        setBootingVeil(false);
        spawnHostPty(true);
      }
    }, 60);
    return () => clearTimeout(timer);
    // Intentionally omit workingDir so selecting a folder never wipes an active terminal.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profileId, target, vmConsoleReady]);

  // Explicit launch request from sidebar "+ 新增会话"
  useEffect(() => {
    if (launchNonce === lastLaunchNonceRef.current) return;
    lastLaunchNonceRef.current = launchNonce;
    if (target === "vm") {
      if (!vmRunning) {
        handleStartAndLaunch();
      } else {
        invoke("vm_console_write", {
          profileId,
          data: "clear && claude\n",
        }).catch((err) => onNotify(`发送命令失败: ${String(err)}`, true));
        termRef.current?.focus();
      }
    } else {
      spawnHostPty(true);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [launchNonce]);

  // External command trigger (e.g. `claude update` or raw shell)
  useEffect(() => {
    if (!commandSignal || commandSignal.id === lastCmdIdRef.current) return;
    lastCmdIdRef.current = commandSignal.id;
    const cmd = commandSignal.cmd;
    if (target === "vm") {
      if (!vmRunning) {
        onNotify("请先启动隔离工作区", true);
        return;
      }
      setBootingVeil(false);
      bootingClaudeRef.current = false;
      invoke("vm_console_write", { profileId, data: cmd }).catch((err) =>
        onNotify(`发送命令失败: ${String(err)}`, true),
      );
      termRef.current?.focus();
    } else {
      invoke("pty_write", {
        sessionId: sessionIdRef.current,
        data: cmd,
      }).catch((err) => onNotify(`发送命令失败: ${String(err)}`, true));
      termRef.current?.focus();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [commandSignal]);

  const handleStartAndLaunch = async () => {
    if (startingVm) return;
    setStartingVm(true);
    setBootingVeil(true);
    bootingClaudeRef.current = true;
    bootTranscriptRef.current = "";
    try {
      await onStartVm();
    } catch {
      setBootingVeil(false);
      bootingClaudeRef.current = false;
    } finally {
      setStartingVm(false);
    }
  };

  // Safety timeout: never leave the veil stuck if guest prompt differs
  useEffect(() => {
    if (!bootingVeil) return;
    const t = setTimeout(() => {
      if (bootingClaudeRef.current) {
        bootingClaudeRef.current = false;
        setBootingVeil(false);
        termRef.current?.focus();
      }
    }, 15000);
    return () => clearTimeout(t);
  }, [bootingVeil]);

  const showEmptyLanding = target === "vm" && !vmRunning;
  const activeDirName = workingDir
    ? workingDir.split("/").filter(Boolean).pop() ?? workingDir
    : null;

  return (
    <div
      className={`relative flex-1 min-h-0 flex flex-col ${
        showEmptyLanding || lightTheme ? "bg-white" : "bg-[#181716]"
      }`}
    >
      {/* Terminal surface (kept mounted so xterm instance stays warm) */}
      <div
        ref={containerRef}
        className={`flex-1 min-h-0 w-full overflow-hidden ${
          showEmptyLanding ? "hidden" : "block"
        }`}
      />

      {/* Serene Claude Desktop-style centered empty state before VM starts */}
      {showEmptyLanding && (
        <div className="flex-1 flex flex-col items-center justify-center px-6 pb-12 bg-white">
          <div className="w-full max-w-[440px]">
            {/* Iconic pixel mascot perched cleanly on top-right of the card */}
            <div className="flex justify-end pr-4 -mb-1.5 relative z-10">
              <PixelMascot />
            </div>

            {/* Clean stacked card */}
            <div className="rounded-2xl border border-[#E6E4DD] bg-white shadow-[0_2px_8px_rgba(31,30,29,0.04)] divide-y divide-[#F0EFEA]">
              {/* Row 1: Profile & Isolation Environment */}
              <div className="flex items-center justify-between px-4 py-3.5">
                <div className="flex items-center gap-2.5 min-w-0">
                  <Monitor className="w-4 h-4 text-[#6B6862] shrink-0" />
                  <span className="text-[14px] font-medium text-[#1F1E1D] truncate">
                    {profileName}
                  </span>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <span className="inline-flex items-center gap-1 rounded-full bg-[#F5F4F0] px-2.5 py-0.5 text-[11px] text-[#6B6862]">
                    {staticProxyEnabled && (
                      <ShieldCheck className="w-3 h-3 text-[#1D7A4C]" />
                    )}
                    {fingerprintTimezone}
                  </span>
                </div>
              </div>

              {/* Row 2: Project Folder Picker */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setShowDirDropdown((v) => !v)}
                  className="w-full flex items-center justify-between px-4 py-3 text-[13px] text-[#57544F] hover:bg-[#FAF9F6] transition cursor-pointer rounded-b-2xl"
                >
                  <span className="inline-flex items-center gap-2 truncate">
                    <FolderOpen className="w-4 h-4 text-[#8E8A82] shrink-0" />
                    {activeDirName ?? "选择工作目录（可选）"}
                  </span>
                  <ChevronDown className="w-4 h-4 text-[#8E8A82] shrink-0" />
                </button>

                {showDirDropdown && (
                  <div className="absolute left-0 right-0 top-full mt-1.5 z-30 rounded-xl border border-[#E6E4DD] bg-white shadow-lg py-1.5 text-[13px]">
                    {sharedDirs.map((dir) => {
                      const label = dir.split("/").filter(Boolean).pop() ?? dir;
                      const isSel = dir === workingDir;
                      return (
                        <button
                          key={dir}
                          type="button"
                          onClick={() => {
                            onSelectDir(dir);
                            setShowDirDropdown(false);
                          }}
                          className={`w-full flex items-center justify-between px-3.5 py-2 text-left hover:bg-[#F5F4F0] cursor-pointer ${
                            isSel
                              ? "text-[#1F1E1D] font-medium"
                              : "text-[#57544F]"
                          }`}
                        >
                          <span className="truncate">{label}</span>
                          {isSel && (
                            <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] shrink-0" />
                          )}
                        </button>
                      );
                    })}
                    <button
                      type="button"
                      onClick={async () => {
                        setShowDirDropdown(false);
                        await onPickDir();
                      }}
                      className="w-full flex items-center gap-2 px-3.5 py-2 text-left text-[#D97757] hover:bg-[#FDF3EF] cursor-pointer border-t border-[#F0EFEA] mt-1 pt-2"
                    >
                      <FolderOpen className="w-3.5 h-3.5" />
                      添加新的本机项目文件夹…
                    </button>
                  </div>
                )}
              </div>
            </div>

            {/* Primary Start / One-Click Setup Action Card */}
            <div className="mt-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3 shadow-[0_1px_4px_rgba(31,30,29,0.03)] flex items-center justify-between gap-3">
              <div className="min-w-0">
                <div className="text-[13px] font-medium text-[#1F1E1D]">
                  {baseImageReady
                    ? "启动 100% 原版 Claude Code"
                    : "一键下载并安装全套隔离环境"}
                </div>
                <div className="text-[11px] text-[#8E8A82] mt-0.5 truncate">
                  {installProgressText
                    ? installProgressText
                    : baseImageReady
                      ? staticProxyEnabled
                        ? "静态住宅 IP 隔离网络 · 独立设备指纹"
                        : "隔离 Debian arm64 虚拟机 · 可在左下角设置代理"
                      : "自动拉取底座镜像并启动隔离虚拟机，无需手敲命令"}
                </div>
              </div>
              <button
                type="button"
                onClick={
                  baseImageReady
                    ? handleStartAndLaunch
                    : async () => {
                        setBootingVeil(true);
                        bootingClaudeRef.current = true;
                        bootTranscriptRef.current = "";
                        try {
                          await onOneClickSetupAndStart();
                        } catch {
                          setBootingVeil(false);
                          bootingClaudeRef.current = false;
                        }
                      }
                }
                disabled={startingVm || installingAll}
                className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium shadow-xs transition cursor-pointer disabled:opacity-50 shrink-0"
              >
                <Play className="w-3.5 h-3.5 fill-current" />
                {installingAll
                  ? "安装中…"
                  : startingVm
                    ? "启动中…"
                    : baseImageReady
                      ? "启动"
                      : "一键全安装"}
              </button>
            </div>

            {/* Subtle footer links */}
            <div className="mt-4 flex items-center justify-center gap-4 text-[12px] text-[#8E8A82]">
              <button
                type="button"
                onClick={onOpenSettings}
                className="hover:text-[#1F1E1D] transition cursor-pointer"
              >
                代理、翻译与指纹设置
              </button>
              <span className="text-[#DCDAD2]">·</span>
              <button
                type="button"
                onClick={() => onSwitchTarget("host")}
                className="inline-flex items-center gap-1 hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <TerminalIcon className="w-3 h-3" />
                切换本机终端
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Calm veil while VM boots & auto-launches official Claude Code (hides Linux systemd noise) */}
      {!showEmptyLanding && bootingVeil && (
        <div className="absolute inset-0 z-20 flex flex-col items-center justify-center bg-white/95 backdrop-blur-[2px]">
          <div className="flex flex-col items-center gap-3">
            <PixelMascot />
            <div className="text-[14px] font-medium text-[#1F1E1D]">
              正在启动隔离工作区，准备原版 Claude Code…
            </div>
            <div className="text-[12px] text-[#8E8A82]">
              {profileName} · {fingerprintTimezone}
            </div>
            <button
              type="button"
              onClick={() => {
                bootingClaudeRef.current = false;
                setBootingVeil(false);
                termRef.current?.focus();
              }}
              className="mt-2 text-[11px] text-[#8E8A82] hover:text-[#1F1E1D] underline cursor-pointer"
            >
              直接查看串口终端
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
