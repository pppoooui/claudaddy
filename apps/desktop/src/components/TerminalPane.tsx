export type { TerminalTarget } from "./terminalAppearance";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal } from "@xterm/xterm";
import { useEffect, useRef, useState } from "react";
import { TerminalReplay } from "./terminalReplay";
import { terminalResize } from "./terminalResize";
import { TerminalLanding } from "./TerminalLanding";
import { DARK_XTERM_THEME, LIGHT_XTERM_THEME, PixelMascot, type PtyExitEvent, type PtyOutputEvent, type TerminalPaneProps, type TerminalTarget, type VmConsoleOutputEvent } from "./terminalAppearance";

export function TerminalPane({
  profileId,
  profileName,
  workingDir,
  sharedDirs,
  vmRunning,
  mountsPendingRestart,
  baseImageReady,
  bundledAvailable,
  installingAll,
  installProgressText,
  target,
  lightTheme,
  fingerprintTimezone,
  staticProxyEnabled,
  killSwitch,
  launchNonce,
  onStartVm,
  onOneClickSetupAndStart,
  onConfirmDirectNetwork,
  onSelectDir,
  onPickDir,
  onOpenSettings,
  onOpenNetworkSettings,
  onSwitchTarget,
  onNotify,
}: TerminalPaneProps) {
  const listenersReady = useRef<Promise<unknown>>(Promise.resolve());
  const replay = useRef(new TerminalReplay());
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionIdRef = useRef<string>(`term-${profileId}`);
  const targetRef = useRef<TerminalTarget>(target);
  const workingDirRef = useRef<string | null>(workingDir);
  const bootingClaudeRef = useRef(false);
  const bootTranscriptRef = useRef("");
  const attachSeqRef = useRef(0);
  const autoLaunchedForAttachRef = useRef<number | null>(null);
  const veilTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastLaunchNonceRef = useRef(launchNonce);

  const [startingVm, setStartingVm] = useState(false);
  const [bootingVeil, setBootingVeil] = useState(false);
  const [showDirDropdown, setShowDirDropdown] = useState(false);
  const [directStep, setDirectStep] = useState(0);
  const [enablingDirect, setEnablingDirect] = useState(false);

  const networkLocked = !staticProxyEnabled && killSwitch;
  const directModeActive = !staticProxyEnabled && !killSwitch;

  targetRef.current = target;
  workingDirRef.current = workingDir;

  const clearVeilTimer = () => {
    if (veilTimerRef.current) {
      clearTimeout(veilTimerRef.current);
      veilTimerRef.current = null;
    }
  };

  const dismissBootVeil = (flushBuffer: boolean) => {
    clearVeilTimer();
    bootingClaudeRef.current = false;
    const buffered = bootTranscriptRef.current;
    bootTranscriptRef.current = "";
    if (flushBuffer && buffered && termRef.current && targetRef.current === "vm") {
      termRef.current.write(buffered);
    }
    setBootingVeil(false);
    termRef.current?.focus();
  };

  const triggerAutoLaunchClaude = (attachSeq: number, clearFirst: boolean) => {
    if (autoLaunchedForAttachRef.current === attachSeq) return;
    if (attachSeqRef.current !== attachSeq || targetRef.current !== "vm") return;
    autoLaunchedForAttachRef.current = attachSeq;
    bootingClaudeRef.current = false;
    bootTranscriptRef.current = "";
    if (clearFirst) {
      termRef.current?.clear();
    }
    void invoke("vm_console_write", {
      profileId,
      data: "clear && if command -v claudaddy-claude >/dev/null 2>&1; then claudaddy-claude; else claude; fi\n",
    }).catch((err) => onNotify(`虚拟机终端写入失败：${String(err)}`, true));
    clearVeilTimer();
    veilTimerRef.current = setTimeout(() => {
      veilTimerRef.current = null;
      if (attachSeqRef.current !== attachSeq || targetRef.current !== "vm") return;
      setBootingVeil(false);
      termRef.current?.focus();
    }, 550);
  };

  const spawnHostPty = async (autoLaunchClaude: boolean, reuse = true) => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;

    const seq = ++attachSeqRef.current;
    clearVeilTimer();
    bootingClaudeRef.current = false;
    bootTranscriptRef.current = "";
    setBootingVeil(false);

    fit.fit();
    const sid = `term-${profileId}`;
    sessionIdRef.current = sid;
    term.clear();

    try {
      await listenersReady.current;
      if (term !== termRef.current || targetRef.current !== "host" || attachSeqRef.current !== seq) return;
      const attachment = replay.current.begin();
      const history = await invoke<string>("pty_spawn", {
        attachment,
        profileId,
        sessionId: sid,
        cwd: workingDirRef.current,
        cols: term.cols || 100,
        rows: term.rows || 28,
        autoLaunchClaude,
        reuse,
      });
      if (term !== termRef.current || targetRef.current !== "host" || attachSeqRef.current !== seq) return;
      replay.current.finish(attachment, history, text => term.write(text));
      term.focus();
    } catch (err) {
      if (targetRef.current === "host" && attachSeqRef.current === seq) {
        onNotify(`终端启动失败: ${String(err)}`, true);
      }
    }
  };

  const attachVmConsole = async (expectAutoClaude: boolean) => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;

    const seq = ++attachSeqRef.current;
    autoLaunchedForAttachRef.current = null;
    clearVeilTimer();

    fit.fit();
    term.clear();
    if (!vmRunning) {
      return;
    }

    try {
      await listenersReady.current;
      if (term !== termRef.current || targetRef.current !== "vm" || attachSeqRef.current !== seq) return;
      const attachment = replay.current.begin();
      const snapshot = await invoke<string>("vm_console_attach", { profileId, attachment });
      if (term !== termRef.current || targetRef.current !== "vm" || attachSeqRef.current !== seq) return;
      let history = "";
      replay.current.finish(attachment, snapshot, text => { history = text; });
      if (expectAutoClaude) {
        bootTranscriptRef.current = history;
        const alreadyAtPrompt =
          history.includes("root@") ||
          history.includes(":~#") ||
          history.includes("/workspace#");
        if (alreadyAtPrompt) {
          triggerAutoLaunchClaude(seq, false);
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
      if (term !== termRef.current || targetRef.current !== "vm" || attachSeqRef.current !== seq) return;
      setBootingVeil(false);
      bootingClaudeRef.current = false;
      term.writeln(`\x1b[33m[Claudaddy VM]\x1b[0m ${String(err)}`);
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
        invoke("vm_console_write", { profileId, data }).catch((err) => onNotify(`虚拟机终端写入失败：${String(err)}`, true));
      } else {
        invoke("pty_write", {
          sessionId: sessionIdRef.current,
          data,
        }).catch(() => { });
      }
    });

    let disposed = false;
    let unlistenOut: (() => void) | null = null;
    let unlistenExit: (() => void) | null = null;
    let unlistenVm: (() => void) | null = null;

    const outputReady = listen<PtyOutputEvent>("pty-output", (ev) => {
      if (disposed) return;
      if (
        targetRef.current === "host" &&
        ev.payload.session_id === sessionIdRef.current
      ) {
        replay.current.receive(ev.payload.attachment, ev.payload.data, text => term.write(text));
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenOut = fn;
    });

    listen<PtyExitEvent>("pty-exit", (ev) => {
      if (disposed) return;
      if (
        targetRef.current === "host" &&
        ev.payload.session_id === sessionIdRef.current
      ) {
        term.writeln(
          "\r\n\x1b[90m[会话已结束，点击左侧「新增会话」重新启动]\x1b[0m",
        );
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenExit = fn;
    });

    const vmReady = listen<VmConsoleOutputEvent>("vm-console-output", (ev) => {
      if (disposed) return;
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
          triggerAutoLaunchClaude(attachSeqRef.current, true);
        }
        return;
      }
      replay.current.receive(ev.payload.attachment, ev.payload.data, text => term.write(text));
    }).then((fn) => {
      if (disposed) fn();
      else unlistenVm = fn;
    });

    listenersReady.current = Promise.all([outputReady, vmReady]);
    const resize = terminalResize(profileId, () => targetRef.current, () => term,
      message => onNotify(`终端尺寸同步失败：${message}`, true));
    const ro = new ResizeObserver(() => {
      if (!el.clientWidth || !el.clientHeight) return;
      fit.fit();
      resize.schedule();
    });
    ro.observe(el);

    return () => {
      disposed = true;
      attachSeqRef.current += 1;
      clearVeilTimer();
      ro.disconnect();
      resize.dispose();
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
          data: "clear && if command -v claudaddy-claude >/dev/null 2>&1; then claudaddy-claude; else claude; fi\n",
        }).catch((err) => onNotify(`发送命令失败: ${String(err)}`, true));
        termRef.current?.focus();
      }
    } else {
      spawnHostPty(true, false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [launchNonce]);

  const handleStartAndLaunch = async () => {
    if (startingVm) return;
    setStartingVm(true);
    setBootingVeil(true);
    bootingClaudeRef.current = true;
    bootTranscriptRef.current = "";
    try {
      const started = await onStartVm();
      if (!started) {
        setBootingVeil(false);
        bootingClaudeRef.current = false;
      }
    } finally {
      setStartingVm(false);
    }
  };

  // Safety timeout: never leave the veil stuck if guest prompt differs
  useEffect(() => {
    if (!bootingVeil) return;
    const t = setTimeout(() => {
      if (bootingClaudeRef.current) {
        dismissBootVeil(true);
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
      className={`relative flex-1 min-h-0 flex flex-col ${showEmptyLanding || lightTheme ? "bg-white" : "bg-[#181716]"
        }`}
    >
      {vmConsoleReady && mountsPendingRestart && <ConsoleMountNotice />}
      {/* Terminal surface (kept mounted so xterm instance stays warm) */}
      <div
        ref={containerRef}
        className={`flex-1 min-h-0 w-full overflow-hidden ${showEmptyLanding ? "hidden" : "block"
          }`}
      />

      <TerminalLanding {...{
        profileName, workingDir, sharedDirs, baseImageReady, bundledAvailable, installingAll, installProgressText,
        fingerprintTimezone, staticProxyEnabled, onOneClickSetupAndStart, onConfirmDirectNetwork,
        onSelectDir, onPickDir, onOpenSettings, onOpenNetworkSettings, onSwitchTarget, onNotify,
        bootingClaudeRef, bootTranscriptRef, startingVm, setBootingVeil, showDirDropdown, setShowDirDropdown,
        directStep, setDirectStep, enablingDirect, setEnablingDirect, networkLocked, directModeActive,
        handleStartAndLaunch, showEmptyLanding, activeDirName,
      }} />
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
              onClick={() => dismissBootVeil(true)}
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

export function ConsoleMountNotice() {
  return <div role="alert" className="bg-amber-50 px-3 py-2 text-xs text-amber-950">
    共享目录已变更，终端仍使用原挂载。请保存工作后在虚拟机设置中重启。
  </div>;
}
