import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";
import type {
  ImageDownloadProgress,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { ALL_TIMEZONE_OPTIONS, isUtcPlusEightTimezone } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "currentProfile" | "setBoot" | "activeId" | "setSelectedDir" | "setProxyEnabled"
  | "setProxySpecInput" | "setKillSwitch" | "setDirectNetStep" | "setProbeResult"
  | "setTransProvider" | "setTransBaseUrl" | "setTransModel" | "setUpstreamLang"
  | "setTransLang" | "setTransKeyInput" | "setVmCpus" | "setUtcEightConfirmed"
  | "setPendingUtc8" | "setTzStep" | "setCustomTzMode" | "setVmMemoryMb"
  | "setAppleBridgeEnabled" | "setFpTimezone" | "setFpLocale" | "setFpAcceptLang"
  | "setFpHostname" | "setFpMac" | "setFpMachineId" | "setFpUserAgent"
  | "setFpWidth" | "setFpHeight" | "setFpDpr" | "setDownloadProgress"
  | "setBridgeTestOutput" | "notify"
> & {
  handleSelectDirectory: (dir: string | null) => void;
  activeProfile: ProfileView | null;
  loadBootstrap: () => Promise<void>;
  refreshRuntime: (pid: string, options?: { force?: boolean }) => Promise<void>;
};

export function useProfileFormSync({ currentProfile, setBoot, activeId, setSelectedDir, handleSelectDirectory, setProxyEnabled, setProxySpecInput, setKillSwitch, setDirectNetStep,
  setProbeResult, setTransProvider, setTransBaseUrl, setTransModel, setUpstreamLang, setTransLang,
  setTransKeyInput, setVmCpus, setUtcEightConfirmed, setPendingUtc8, setTzStep, setCustomTzMode,
  setVmMemoryMb, setAppleBridgeEnabled, setFpTimezone, setFpLocale, setFpAcceptLang, setFpHostname,
  setFpMac, setFpMachineId, setFpUserAgent, setFpWidth, setFpHeight, setFpDpr, setDownloadProgress,
  setBridgeTestOutput, notify, activeProfile, loadBootstrap, refreshRuntime, }: Props) {
  const lastSyncedProfileIdRef = useRef<string | null>(null);

  useEffect(() => {
    loadBootstrap();
  }, [loadBootstrap]);

  // Sync form states & reset temporary UI state ONLY when switching to a different VM profile.
  // Same-profile refreshes (e.g., background probe or cross-window updates) preserve unsaved
  // form drafts, probeResult, and 2-step confirmation state.
  useEffect(() => {
    if (!activeProfile) return;

    setSelectedDir((prev) => {
      if (prev && activeProfile.shared_dirs.includes(prev)) return prev;
      return activeProfile.shared_dirs[0] ?? null;
    });

    if (lastSyncedProfileIdRef.current === activeProfile.id) {
      return;
    }
    lastSyncedProfileIdRef.current = activeProfile.id;

    setProxyEnabled(activeProfile.static_proxy_enabled);
    setProxySpecInput("");
    setKillSwitch(activeProfile.kill_switch);
    setDirectNetStep(0);
    setProbeResult(null);

    setTransProvider(activeProfile.translation_provider);
    setTransBaseUrl(activeProfile.translation_base_url);
    setTransModel(activeProfile.translation_model);
    setUpstreamLang(activeProfile.upstream_lang);
    setTransLang(activeProfile.translation_target_lang);
    setTransKeyInput("");

    setVmCpus(activeProfile.vm_cpus);
    setUtcEightConfirmed(
      activeProfile.utc_plus_eight ||
      isUtcPlusEightTimezone(activeProfile.fingerprint.timezone),
    );
    setPendingUtc8(null);
    setTzStep(0);
    setCustomTzMode(
      !ALL_TIMEZONE_OPTIONS.some(
        (o) => o.timezone === activeProfile.fingerprint.timezone,
      ),
    );
    setVmMemoryMb(activeProfile.vm_memory_mb);
    setAppleBridgeEnabled(activeProfile.apple_bridge_enabled);
    setFpTimezone(activeProfile.fingerprint.timezone);
    setFpLocale(activeProfile.fingerprint.locale);
    setFpAcceptLang(activeProfile.fingerprint.accept_language);
    setFpHostname(activeProfile.fingerprint.hostname);
    setFpMac(activeProfile.fingerprint.mac_address);
    setFpMachineId(activeProfile.fingerprint.machine_id);
    setFpUserAgent(activeProfile.fingerprint.user_agent);
    setFpWidth(activeProfile.fingerprint.viewport_width);
    setFpHeight(activeProfile.fingerprint.viewport_height);
    setFpDpr(activeProfile.fingerprint.device_scale_factor);
    setBridgeTestOutput(null);

    void refreshRuntime(activeProfile.id, { force: true });
  }, [activeProfile, refreshRuntime]);

  // Listen to native macOS folder drag-and-drop & base image download progress
  useEffect(() => {
    let disposed = false;
    let unlistenDrop: (() => void) | null = null;
    let unlistenImg: (() => void) | null = null;

    listen<{ paths?: string[] }>("tauri://drag-drop", async (ev) => {
      if (disposed) return;
      const paths = ev.payload?.paths ?? [];
      const targetProfileId = activeId;
      if (!targetProfileId || paths.length === 0) return;
      for (const dirPath of paths) {
        try {
          const updated = await invoke<ProfileView>("add_project_dir", {
            profileId: targetProfileId,
            dirPath,
          });
          void refreshRuntime(targetProfileId, { force: true });
          setBoot((b) =>
            b
              ? {
                ...b,
                profiles: b.profiles.map((p) =>
                  p.id === updated.id ? updated : p,
                ),
              }
              : b,
          );
          if (disposed || currentProfile.current !== targetProfileId) return;
          const canonicalDir = updated.shared_dirs.includes(dirPath)
            ? dirPath
            : updated.project_mounts.at(-1)?.host_path ?? updated.shared_dirs.at(-1) ?? null;
          handleSelectDirectory(canonicalDir);
          notify(`已授权项目目录: ${canonicalDir ?? dirPath}`);
        } catch (err) {
          if (!disposed) notify(String(err), true);
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenDrop = fn;
    });

    listen<ImageDownloadProgress>("image-download-progress", (ev) => {
      if (disposed) return;
      setDownloadProgress(ev.payload);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenImg = fn;
    });

    return () => {
      disposed = true;
      unlistenDrop?.();
      unlistenImg?.();
    };
  }, [activeId, notify, refreshRuntime]);


}
