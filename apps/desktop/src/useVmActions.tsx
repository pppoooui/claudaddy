import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect } from "react";
import type {
  BaseImageStatus,
  ProfileView,
  VmAgentStatus
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";

type Props = Pick<WorkspaceState,
  "currentProfile" | "boot" | "setBoot" | "activeId"
  | "agentStatus" | "setAgentStatus" | "setActiveSessionId" | "setActiveSessionTitle"
  | "setChatItems" | "setChatTodos" | "installingClaude" | "setInstallingClaude"
  | "setInstallClaudeLog" | "setLoginInProgress" | "setLoginStatusText" | "autoClaudeInstallTriedRef"
  | "setShowProfileMenu" | "autoUnpackTriggeredRef" | "autoStartedVmIdsRef" | "userStoppedVmIdsRef"
  | "setStartingVmIds" | "manifestUrl" | "setDownloadProgress" | "downloadingImage"
  | "setDownloadingImage" | "notify"
> & {
  activeProfile: ProfileView | null;
  refreshRuntime: (pid: string) => Promise<void>;
  profileIdsKey: string;
  refreshAgentStatus: (pid: string) => Promise<void>;
  isVmRunning: boolean;
};

export function useVmActions({ currentProfile, boot, setBoot, activeId, agentStatus, setAgentStatus, setActiveSessionId, setActiveSessionTitle,
  setChatItems, setChatTodos, installingClaude, setInstallingClaude, setInstallClaudeLog, setLoginInProgress,
  setLoginStatusText, autoClaudeInstallTriedRef, setShowProfileMenu, autoUnpackTriggeredRef,
  autoStartedVmIdsRef, userStoppedVmIdsRef, setStartingVmIds, manifestUrl, setDownloadProgress,
  downloadingImage, setDownloadingImage, notify, activeProfile, refreshRuntime, profileIdsKey,
  refreshAgentStatus, isVmRunning, }: Props) {
  const handleStartVmFor = useCallback(
    async (pid: string, silent = false) => {
      const profile = boot?.profiles.find((p) => p.id === pid);
      if (profile && !profile.static_proxy_enabled && profile.kill_switch) {
        if (!silent) {
          notify(
            "请先为当前虚拟机选择联网方式：配置静态/服务器 IP，或完成本机网络直连两次确认",
            true,
          );
        }
        return;
      }
      userStoppedVmIdsRef.current.delete(pid);
      setStartingVmIds((prev) => ({ ...prev, [pid]: true }));
      try {
        await invoke("start_profile_vm", { profileId: pid });
        await refreshRuntime(pid);
        // Re-poll quickly after boot so Chromium CDP (浏 ✓) lights up right away
        setTimeout(() => {
          refreshRuntime(pid);
        }, 2500);
      } catch (err) {
        if (!silent) {
          notify(`启动虚拟机失败: ${String(err)}`, true);
        }
        throw err;
      } finally {
        setStartingVmIds((prev) => {
          if (!prev[pid]) return prev;
          const next = { ...prev };
          delete next[pid];
          return next;
        });
      }
    },
    [boot, notify, refreshRuntime],
  );

  const handleStopVmFor = async (pid: string) => {
    userStoppedVmIdsRef.current.add(pid);
    try {
      await invoke("stop_profile_vm", { profileId: pid });
      refreshRuntime(pid);
      notify("隔离虚拟机已关闭");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleStartVm = async () => {
    if (!activeProfile) return;
    await handleStartVmFor(activeProfile.id);
  };

  const handleStopVm = async () => {
    if (!activeProfile) return;
    await handleStopVmFor(activeProfile.id);
  };

  const handleInstallBundledImage = useCallback(
    async (force = false) => {
      setDownloadingImage(true);
      setDownloadProgress(null);
      try {
        const status = await invoke<BaseImageStatus>(
          "install_bundled_base_image",
          { force },
        );
        if (!status.ready) throw new Error("镜像缺少启动文件：" + status.missing_files.join("、"));
        setBoot((b) => (b ? { ...b, base_image: status } : b));
        notify("内置全套隔离环境（Debian + Node + Chromium + MCP）已就绪");
        return status;
      } catch (err) {
        notify(`释放内置镜像失败: ${String(err)}`, true);
        throw err;
      } finally {
        setDownloadingImage(false);
      }
    },
    [notify],
  );

  // Automatically unpack the bundled offline VM image on first launch when present
  useEffect(() => {
    if (
      boot &&
      !boot.base_image.ready &&
      boot.base_image.bundled_available &&
      !autoUnpackTriggeredRef.current
    ) {
      autoUnpackTriggeredRef.current = true;
      handleInstallBundledImage(false).catch(() => { });
    }
  }, [boot, handleInstallBundledImage]);

  // Auto-start isolated VMs by default once the base image is ready (active VM first, up to 4 VMs)
  const baseImageReady = Boolean(boot?.base_image.ready);
  useEffect(() => {
    if (!baseImageReady || !profileIdsKey || downloadingImage) return;
    const allIds = (boot?.profiles ?? []).filter(p => p.static_proxy_enabled && p.kill_switch).map(p => p.id);
    const ordered = [
      ...allIds.filter((id) => id === activeId),
      ...allIds.filter((id) => id !== activeId),
    ].slice(0, 4);

    const pendingIds = ordered.filter(
      (pid) =>
        !autoStartedVmIdsRef.current.has(pid) &&
        !userStoppedVmIdsRef.current.has(pid),
    );
    if (pendingIds.length === 0) return;

    (async () => {
      for (let i = 0; i < pendingIds.length; i += 1) {
        const pid = pendingIds[i];
        if (
          autoStartedVmIdsRef.current.has(pid) ||
          userStoppedVmIdsRef.current.has(pid)
        ) {
          continue;
        }
        autoStartedVmIdsRef.current.add(pid);
        try {
          await handleStartVmFor(pid, true);
        } catch {
          // Allow user to retry manually via 启动
        }
        if (i + 1 < pendingIds.length) {
          await new Promise((r) => setTimeout(r, 500));
        }
      }
    })();
  }, [baseImageReady, profileIdsKey, activeId, downloadingImage, handleStartVmFor]);

  const handleDownloadBaseImage = async () => {
    setDownloadingImage(true);
    setDownloadProgress(null);
    try {
      const status = await invoke<BaseImageStatus>("download_base_image", {
        manifestUrl: manifestUrl.trim() || null,
      });
      if (!status.ready) throw new Error("镜像缺少启动文件：" + status.missing_files.join("、"));
      setBoot((b) => (b ? { ...b, base_image: status } : b));
      notify("Debian arm64 基础镜像已就绪");
      return status;
    } catch (err) {
      notify(`镜像拉取失败: ${String(err)}`, true);
      throw err;
    } finally {
      setDownloadingImage(false);
    }
  };

  const handleOneClickSetupAndStart = async () => {
    if (!boot?.base_image.ready) {
      if (boot?.base_image.bundled_available) {
        await handleInstallBundledImage(false);
      } else {
        await handleDownloadBaseImage();
      }
    }
    await handleStartVm();
  };

  const handleInstallClaude = useCallback(
    async (update = false) => {
      if (!activeProfile) return;
      setInstallingClaude(true);
      setInstallClaudeLog(
        update
          ? "正在更新最新官方原版 Claude Code…"
          : "正在安装最新官方原版 Claude Code…",
      );
      try {
        await invoke("vm_agent_install_claude", {
          profileId: activeProfile.id,
          update,
        });
      } catch (err) {
        if (currentProfile.current !== activeProfile.id) return;
        setInstallingClaude(false);
        const msg = String(err);
        setInstallClaudeLog(msg);
        notify(`安装失败: ${msg}`, true);
      }
    },
    [activeProfile, notify],
  );

  // Auto-install shared official Claude Code once (never downloads twice across VMs!)
  useEffect(() => {
    if (
      activeProfile &&
      isVmRunning &&
      agentStatus?.available &&
      agentStatus.claude_installed === false &&
      !agentStatus.installing_claude &&
      !installingClaude &&
      !(!activeProfile.static_proxy_enabled && activeProfile.kill_switch) &&
      autoClaudeInstallTriedRef.current !== activeProfile.id
    ) {
      autoClaudeInstallTriedRef.current = activeProfile.id;
      handleInstallClaude(false);
    }
  }, [activeProfile, isVmRunning, agentStatus, installingClaude, handleInstallClaude]);

  const handleStartOAuthLogin = async (method: "claudeai" | "console") => {
    if (!activeProfile) return;
    setLoginInProgress(true);
    setLoginStatusText("正在初始化官方 OAuth 登录链接…");
    try {
      await invoke("vm_agent_auth_login", {
        profileId: activeProfile.id,
        method,
      });
    } catch (err) {
      if (currentProfile.current !== activeProfile.id) return;
      setLoginInProgress(false);
      const msg = String(err);
      setLoginStatusText(msg);
      notify(`发起登录失败: ${msg}`, true);
    }
  };

  const handleSubmitAuthCode = async (code: string) => {
    if (!activeProfile) return;
    try {
      await invoke("vm_agent_auth_submit_code", {
        profileId: activeProfile.id,
        code,
      });
      notify("已提交授权码，正在完成官方登录验证…");
    } catch (err) {
      notify(`提交授权码失败: ${String(err)}`, true);
    }
  };

  const handleLogoutClaude = async () => {
    if (!activeProfile) return;
    setShowProfileMenu(false);
    try {
      const res = await invoke<{ ok: boolean; error?: string; status?: VmAgentStatus }>(
        "vm_agent_auth_logout",
        { profileId: activeProfile.id },
      );
      if (currentProfile.current !== activeProfile.id) return;
      if (!res.ok || res.status?.logged_in !== false) throw new Error(res.error || "无法确认退出状态");
      if (res.status) {
        setAgentStatus({ ...res.status, available: true });
      } else {
        await refreshAgentStatus(activeProfile.id);
      }
      setActiveSessionId(null);
      setActiveSessionTitle("");
      setChatItems([]);
      setChatTodos([]);
      notify("已退出官方 Claude 账号");
    } catch (err) {
      notify(`退出登录失败: ${String(err)}`, true);
    }
  };

  return {
    handleStartVmFor, handleStopVmFor, handleStartVm, handleStopVm, handleInstallBundledImage,
    handleDownloadBaseImage, handleOneClickSetupAndStart, handleInstallClaude, handleStartOAuthLogin,
    handleSubmitAuthCode, handleLogoutClaude,
  };
}
