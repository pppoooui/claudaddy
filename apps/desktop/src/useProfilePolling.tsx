import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useMemo, useRef } from "react";
import type {
  BootstrapState,
  NativeSessionSummary,
  ProfileRuntimeStatus,
  ProfileView,
  VmAgentStatus
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";

type Props = Pick<WorkspaceState,
  "setInstallClaudeLog" | "setInstallingClaude" | "chatRequest" | "currentProfile"
  | "boot" | "setBoot" | "activeId" | "setActiveId"
  | "setRuntimeMap" | "runtime" | "setAgentStatus" | "setSessions"
  | "setActiveSessionId" | "setActiveSessionTitle" | "setChatItems" | "setChatTodos"
  | "setStreamingText" | "setStreamingThinking" | "setChatStreaming" | "setStreamingLabel"
  | "streamingTextRef"
  | "setLoginInProgress" | "setLoginStatusText" | "setOauthUrl" | "setOauthModalMode"
  | "autoClaudeInstallTriedRef" | "showProfileMenu" | "setShowProfileMenu" | "profileMenuRef"
  | "agentStatusInFlightRef" | "setManifestUrl" | "toast" | "setToast"
  | "notify"
>;

export function useProfilePolling({ setInstallClaudeLog, setInstallingClaude, chatRequest, currentProfile, boot, setBoot, activeId, setActiveId, setRuntimeMap, runtime, setAgentStatus, setSessions,
  setActiveSessionId, setActiveSessionTitle, setChatItems, setChatTodos, setStreamingText,
  setStreamingThinking, setChatStreaming, setStreamingLabel, streamingTextRef, setLoginInProgress, setLoginStatusText,
  setOauthUrl, setOauthModalMode, autoClaudeInstallTriedRef, showProfileMenu, setShowProfileMenu,
  profileMenuRef, agentStatusInFlightRef, setManifestUrl, toast, setToast, notify, }: Props) {
  const sessionSequence = useRef(0);
  const runtimeSequence = useRef(new Map<string, number>());
  const runtimeInFlight = useRef(new Set<string>());
  const bootstrapSequence = useRef(0);
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 3800);
    return () => clearTimeout(t);
  }, [toast]);

  // Close profile menu on outside click
  useEffect(() => {
    if (!showProfileMenu) return;
    const onDocClick = (e: MouseEvent) => {
      if (
        profileMenuRef.current &&
        !profileMenuRef.current.contains(e.target as Node)
      ) {
        setShowProfileMenu(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [showProfileMenu]);

  const activeProfile: ProfileView | null = useMemo(() => {
    if (!boot) return null;
    return (
      boot.profiles.find((p) => p.id === activeId) ?? boot.profiles[0] ?? null
    );
  }, [boot, activeId]);

  const loadBootstrap = useCallback(async () => {
    const sequence = ++bootstrapSequence.current;
    try {
      const state = await invoke<BootstrapState>("get_bootstrap_state");
      if (sequence !== bootstrapSequence.current) return;
      if (state.corrupted_profiles.length) {
        notify(state.corrupted_profiles.map(p => `配置读取失败：${p.path}（${p.error}）`).join("\n"), true);
      }
      setBoot(state);
      setManifestUrl((prev) => prev || state.base_image.default_manifest_url);
      setActiveId((prev) => {
        if (prev && state.profiles.some((p) => p.id === prev)) return prev;
        return state.active_profile_id ?? state.profiles[0]?.id ?? "";
      });
    } catch (err) {
      notify(`加载配置失败: ${String(err)}`, true);
    }
  }, [notify]);

  const refreshRuntime = useCallback(async (pid: string, options?: { force?: boolean }) => {
    if (!pid) return;
    if (!options?.force && runtimeInFlight.current.has(pid)) return;
    runtimeInFlight.current.add(pid);
    const sequence = (runtimeSequence.current.get(pid) ?? 0) + 1;
    runtimeSequence.current.set(pid, sequence);
    try {
      const st = await invoke<ProfileRuntimeStatus>(
        "get_profile_runtime_status",
        { profileId: pid },
      );
      if (runtimeSequence.current.get(pid) !== sequence) return;
      setRuntimeMap((prev) => ({ ...prev, [pid]: st }));
    } catch {
      // Ignore transient refresh errors
    } finally {
      if (runtimeSequence.current.get(pid) === sequence) {
        runtimeInFlight.current.delete(pid);
      }
    }
  }, []);

  // Keep main window profile metadata synced when another window probes or updates a profile
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<string>("profile-updated", () => {
      if (disposed) return;
      void loadBootstrap();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadBootstrap]);

  // Keep live runtime status (VM running + Chromium CDP online) updated for ALL VMs in sidebar
  const profileIdsKey = boot?.profiles.map((p) => p.id).join(",") ?? "";
  useEffect(() => {
    if (!profileIdsKey) return;
    const ids = profileIdsKey.split(",").filter(Boolean);
    const pollAll = () => {
      for (const pid of ids) {
        refreshRuntime(pid);
      }
    };
    pollAll();
    const timer = setInterval(pollAll, 3500);
    return () => clearInterval(timer);
  }, [profileIdsKey, refreshRuntime]);

  const refreshSessions = useCallback(async (pid: string) => {
    if (!pid || pid !== currentProfile.current) return;
    const sequence = ++sessionSequence.current;
    try {
      const res = await invoke<{ sessions?: NativeSessionSummary[] }>(
        "vm_agent_list_sessions",
        { profileId: pid },
      );
      if (sequence === sessionSequence.current && currentProfile.current === pid && Array.isArray(res?.sessions)) {
        setSessions(res.sessions);
      }
    } catch {
      // Agent may still be booting
    }
  }, []);

  const refreshAgentStatus = useCallback(
    async (pid: string) => {
      if (!pid || agentStatusInFlightRef.current[pid]) return;
      agentStatusInFlightRef.current[pid] = true;
      try {
        const st = await invoke<VmAgentStatus>("vm_agent_status", {
          profileId: pid,
        });
        if (currentProfile.current !== pid) return;
        setAgentStatus(st);
        setInstallingClaude(Boolean(st.installing_claude));
        if (st.available && st.claude_installed) {
          refreshSessions(pid);
        }
      } catch {
        if (currentProfile.current === pid) setAgentStatus({ available: false });
      } finally {
        agentStatusInFlightRef.current[pid] = false;
      }
    },
    [refreshSessions],
  );

  // Poll guest agent daemon status while VM is running
  const isVmRunning = runtime?.vm.state === "running";
  useEffect(() => {
    if (!activeId || !isVmRunning) {
      setAgentStatus(null);
      chatRequest.current = null;
      streamingTextRef.current = "";
      setStreamingText("");
      setStreamingThinking("");
      setStreamingLabel("");
      setChatStreaming(false);
      return;
    }
    refreshAgentStatus(activeId);
    const interval = setInterval(() => refreshAgentStatus(activeId), 3500);
    return () => clearInterval(interval);
  }, [activeId, isVmRunning, refreshAgentStatus]);

  // Reset per-VM graphical chat view when switching active VM
  useEffect(() => {
    chatRequest.current = null;
    streamingTextRef.current = "";
    setAgentStatus(null);
    setInstallingClaude(false);
    setInstallClaudeLog(null);
    setActiveSessionId(null);
    setActiveSessionTitle("");
    setChatItems([]);
    setChatTodos([]);
    setStreamingText("");
    setStreamingThinking("");
    setChatStreaming(false);
    setStreamingLabel("");
    setSessions([]);
    setLoginInProgress(false);
    setLoginStatusText(null);
    setOauthUrl(null);
    setOauthModalMode(false);
    autoClaudeInstallTriedRef.current = null;
  }, [activeId]);

  return {
    activeProfile, loadBootstrap, refreshRuntime, profileIdsKey, refreshSessions, refreshAgentStatus,
    isVmRunning,
  };
}
