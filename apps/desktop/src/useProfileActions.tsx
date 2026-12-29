import { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type {
  ApplyTranslationAllResult,
  ProfileView,
  ProxyProbeResult,
  SavedSubscriptionCatalog,
  SubscriptionNodeItem,
  TranslationMode
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { MODE_LABELS, displayVmName } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "currentProfile" | "boot" | "setBoot" | "setActiveId"
  | "selectedDir" | "setShowProfileMenu" | "setShowCreateModal"
  | "proxyEnabled" | "setProxyEnabled" | "proxySpecInput" | "setProxySpecInput"
  | "killSwitch" | "setKillSwitch" | "setDirectNetStep" | "setProbeResult"
  | "setProbing" | "setShowSubImporter" | "subInput" | "subFetchProxy" | "setSubFetchProxy"
  | "subHasSavedFetchProxy" | "setSubHasSavedFetchProxy" | "setSubFetchProxyPreview"
  | "setSubNodes"
  | "setSubHasSavedUrl" | "setSubUrlPreview" | "setSubUpdatedAtMs" | "setSubSearch"
  | "subLoading" | "setSubLoading" | "applyingNodeId" | "setApplyingNodeId"
  | "transProvider" | "setTransProvider" | "transBaseUrl" | "setTransBaseUrl"
  | "transModel" | "setTransModel" | "upstreamLang" | "setUpstreamLang"
  | "transLang" | "setTransLang" | "transKeyInput" | "setTransKeyInput" | "syncingTransKeys"
  | "setSyncingTransKeys" | "newProfileId" | "setNewProfileId" | "newProfileName"
  | "setNewProfileName" | "newProfileTimezone" | "setNewProfileTimezone" | "newProfileReuseTransFrom"
  | "setNewProfileReuseTransFrom" | "newProfileProxy" | "setNewProfileProxy"
  | "newProfileSubNodeId" | "setNewProfileSubNodeId" | "newProfileKey"
  | "setNewProfileKey" | "notify"
> & {
  handleSelectDirectory: (dir: string | null) => void;
  activeProfile: ProfileView | null;
  loadBootstrap: () => Promise<void>;
  refreshRuntime: (pid: string, options?: { force?: boolean }) => Promise<void>;
};

export function useProfileActions({ currentProfile, boot, setBoot, setActiveId, selectedDir, handleSelectDirectory, setShowProfileMenu, setShowCreateModal,
  proxyEnabled, setProxyEnabled, proxySpecInput, setProxySpecInput, killSwitch, setKillSwitch,
  setDirectNetStep, setProbeResult, setProbing, setShowSubImporter, subInput, subFetchProxy, setSubFetchProxy,
  subHasSavedFetchProxy, setSubHasSavedFetchProxy, setSubFetchProxyPreview, setSubNodes,
  setSubHasSavedUrl, setSubUrlPreview, setSubUpdatedAtMs, setSubSearch, subLoading,
  setSubLoading, applyingNodeId, setApplyingNodeId, transProvider, setTransProvider, transBaseUrl,
  setTransBaseUrl, transModel, setTransModel, upstreamLang, setUpstreamLang, transLang, setTransLang,
  transKeyInput, setTransKeyInput, syncingTransKeys, setSyncingTransKeys,
  newProfileId, setNewProfileId, newProfileName, setNewProfileName, newProfileTimezone, setNewProfileTimezone,
  newProfileReuseTransFrom, setNewProfileReuseTransFrom, newProfileProxy, setNewProfileProxy,
  newProfileSubNodeId, setNewProfileSubNodeId,
  newProfileKey, setNewProfileKey, notify, activeProfile, loadBootstrap, refreshRuntime, }: Props) {
  const probeSeqRef = useRef(0);

  // Load persisted shared subscription node catalog once at startup (shared across all VMs, host-only)
  useEffect(() => {
    try {
      localStorage.removeItem("claudaddy.sub_fetch_proxy");
    } catch {
      // Non-fatal
    }
    void invoke<SavedSubscriptionCatalog>("get_saved_subscription")
      .then((catalog) => {
        if (catalog.nodes.length > 0) {
          setSubNodes(catalog.nodes);
          setShowSubImporter(true);
        }
        setSubHasSavedUrl(catalog.has_saved_url);
        setSubUrlPreview(catalog.source_url_preview);
        setSubHasSavedFetchProxy(Boolean(catalog.has_saved_fetch_proxy));
        setSubFetchProxyPreview(catalog.fetch_proxy_preview ?? null);
        setSubUpdatedAtMs(catalog.updated_at_ms);
      })
      .catch(() => {
        // Non-fatal
      });
  }, []);
  const updateProfileInState = (updated: ProfileView) => {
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
  };

  const handleSelectProfile = async (pid: string) => {
    currentProfile.current = pid;
    setActiveId(pid);
    setShowProfileMenu(false);
    try {
      await invoke("set_active_profile", { profileId: pid });
      await loadBootstrap();
    } catch (err) {
      notify(`切换虚拟机失败: ${String(err)}`, true);
    }
  };

  const openCreateModal = () => {
    const firstWithKey = boot?.profiles.find((p) => p.has_translator_key);
    setNewProfileReuseTransFrom(firstWithKey ? firstWithKey.id : "__new__");
    setNewProfileTimezone("America/New_York");
    setNewProfileProxy("");
    setNewProfileSubNodeId("");
    setNewProfileKey("");
    setShowCreateModal(true);
  };

  const handleCreateProfile = async () => {
    const slug = newProfileId
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, "-");
    if (!slug) {
      notify("请输入有效的虚拟机标识（小写字母、数字、- 或 _）", true);
      return;
    }
    const useNewKey = newProfileReuseTransFrom === "__new__";
    const reuseFrom =
      !useNewKey &&
        newProfileReuseTransFrom !== "__none__" &&
        newProfileReuseTransFrom.trim()
        ? newProfileReuseTransFrom.trim()
        : null;
    const selectedSubNodeId = newProfileSubNodeId.trim();
    try {
      const created = await invoke<ProfileView>("create_profile", {
        input: {
          id: slug,
          name: newProfileName.trim() || slug,
          mode: "bilingual",
          deepseek_key: useNewKey ? newProfileKey.trim() || null : null,
          reuse_translation_from: reuseFrom,
          static_proxy_spec: selectedSubNodeId ? null : (newProfileProxy.trim() || null),
          timezone: newProfileTimezone.trim() || null,
          utc_plus_eight_confirmed: false,
        },
      });
      if (selectedSubNodeId) {
        try {
          await invoke<ProfileView>("save_static_proxy_settings", {
            input: {
              profile_id: created.id,
              enabled: true,
              raw_spec: null,
              subscription_node_id: selectedSubNodeId,
              kill_switch: true,
              direct_confirmed: false,
            },
          });
        } catch (proxyErr) {
          notify(`虚拟机已创建，但应用所选订阅节点失败: ${String(proxyErr)}`, true);
        }
      }
      setShowCreateModal(false);
      setNewProfileId("");
      setNewProfileName("");
      setNewProfileProxy("");
      setNewProfileSubNodeId("");
      setNewProfileKey("");
      setNewProfileTimezone("America/New_York");
      await loadBootstrap();
      setActiveId(created.id);
      notify(`已创建隔离虚拟机「${displayVmName(created.name)}」`);
    } catch (err) {
      notify(`创建失败: ${String(err)}`, true);
    }
  };

  const handleDeleteProfile = async (pid: string) => {
    if (!boot || boot.profiles.length <= 1) {
      notify("至少保留一个虚拟机", true);
      return;
    }
    try {
      await invoke("delete_profile", { profileId: pid });
      try {
        for (const key of [`claudaddy_bookmarks_${pid}`, `page-language-${pid}`, `claudaddy.workspace.meta.v1.${pid}`]) {
          localStorage.removeItem(key);
        }
        notify(`已删除虚拟机「${pid}」`);
      } catch { notify("虚拟机已删除，未能清理本地窗口数据", true); }
      setShowProfileMenu(false);
      await loadBootstrap();
    } catch (err) {
      notify(`删除失败: ${String(err)}`, true);
    }
  };

  const handleHotSwitchMode = async (mode: TranslationMode) => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    try {
      await invoke("set_translation_mode", {
        profileId: targetId,
        mode,
      });
      setBoot((b) =>
        b
          ? {
            ...b,
            profiles: b.profiles.map((p) =>
              p.id === targetId ? { ...p, translation_mode: mode } : p,
            ),
          }
          : b,
      );
      void refreshRuntime(targetId, { force: true });
      notify(`已实时切换为：${MODE_LABELS[mode]}`);
    } catch (err) {
      notify(`切换模式失败: ${String(err)}`, true);
    }
  };

  const handleSaveTranslation = async () => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    try {
      const updated = await invoke<ProfileView>("save_translation_settings", {
        input: {
          profile_id: targetId,
          mode: activeProfile.translation_mode,
          provider: transProvider,
          base_url: transBaseUrl,
          model: transModel,
          upstream_lang: upstreamLang,
          target_lang: transLang,
          api_key: transKeyInput.trim() ? transKeyInput.trim() : null,
          reuse_from_profile_id: null,
        },
      });
      updateProfileInState(updated);
      if (currentProfile.current === targetId) {
        setTransKeyInput("");
      }
      notify("翻译配置已保存并热生效");
    } catch (err) {
      notify(`保存失败: ${String(err)}`, true);
    }
  };

  const handleReuseTranslationFrom = async (
    srcProfileId: string,
    srcLabel: string,
  ) => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    try {
      const updated = await invoke<ProfileView>("save_translation_settings", {
        input: {
          profile_id: targetId,
          mode: activeProfile.translation_mode,
          provider: transProvider,
          base_url: transBaseUrl,
          model: transModel,
          upstream_lang: upstreamLang,
          target_lang: transLang,
          api_key: null,
          reuse_from_profile_id: srcProfileId,
        },
      });
      updateProfileInState(updated);
      if (currentProfile.current === targetId) {
        setTransProvider(updated.translation_provider);
        setTransBaseUrl(updated.translation_base_url);
        setTransModel(updated.translation_model);
        setUpstreamLang(updated.upstream_lang);
        setTransLang(updated.translation_target_lang);
        setTransKeyInput("");
      }
      notify(`已复用「${srcLabel}」的翻译配置并立即生效`);
    } catch (err) {
      notify(`复用失败: ${String(err)}`, true);
    }
  };

  const handleSyncTranslationToOthers = async (onlyMissing: boolean) => {
    if (!activeProfile || syncingTransKeys) return;
    const targetId = activeProfile.id;
    setSyncingTransKeys(true);
    try {
      const res = await invoke<ApplyTranslationAllResult>("apply_translation_to_all_profiles", {
        sourceProfileId: targetId,
        onlyMissing,
      });
      await loadBootstrap();
      if (res.saved_count === 0 && res.failed_profiles.length === 0) {
        notify("其他虚拟机均已配置翻译 Key，无需重复同步");
      } else {
        const parts: string[] = [`已保存 ${res.saved_count} 台`];
        if (res.hot_applied_count > 0) parts.push(`热生效 ${res.hot_applied_count} 台`);
        if (res.pending_start_count > 0) parts.push(`待启动生效 ${res.pending_start_count} 台`);
        if (res.failed_profiles.length > 0) {
          parts.push(`热重启失败 ${res.failed_profiles.length} 台（${res.failed_profiles.join("、")}）`);
        }
        notify(`翻译配置同步完成：${parts.join("，")}`, res.failed_profiles.length > 0);
      }
    } catch (err) {
      notify(`同步失败: ${String(err)}`, true);
    } finally {
      setSyncingTransKeys(false);
    }
  };

  const handleParseSubscription = async (useSavedUrl = false) => {
    if ((!useSavedUrl && !subInput.trim()) || subLoading) return;
    setSubLoading(true);
    try {
      const typedFetchProxy = subFetchProxy.trim();
      const catalog = await invoke<SavedSubscriptionCatalog>(
        "parse_proxy_subscription",
        {
          contentOrUrl: useSavedUrl ? null : subInput.trim(),
          useSavedUrl,
          fetchProxy: typedFetchProxy || null,
          useSavedFetchProxy: !typedFetchProxy && subHasSavedFetchProxy,
        },
      );
      setSubNodes(catalog.nodes);
      setSubHasSavedUrl(catalog.has_saved_url);
      setSubUrlPreview(catalog.source_url_preview);
      setSubHasSavedFetchProxy(Boolean(catalog.has_saved_fetch_proxy));
      setSubFetchProxyPreview(catalog.fetch_proxy_preview ?? null);
      setSubUpdatedAtMs(catalog.updated_at_ms);
      if (typedFetchProxy) {
        setSubFetchProxy("");
      }
      setSubSearch("");
      notify(
        `已${useSavedUrl ? "更新" : "解析并永久保存"} ${catalog.nodes.length} 个可用代理节点（全部虚拟机一键共享，各自独立隔离）`,
      );
    } catch (err) {
      notify(String(err), true);
    } finally {
      setSubLoading(false);
    }
  };

  const handleClearSubscriptionFetchProxy = async () => {
    try {
      await invoke("clear_subscription_fetch_proxy");
      setSubFetchProxy("");
      setSubHasSavedFetchProxy(false);
      setSubFetchProxyPreview(null);
      notify("已清除钥匙串中保存的拉取代理");
    } catch (err) {
      notify(`清除拉取代理失败: ${String(err)}`, true);
    }
  };

  const handleClearSubscription = async () => {
    try {
      await invoke("clear_saved_subscription");
      setSubNodes([]);
      setSubHasSavedUrl(false);
      setSubUrlPreview(null);
      setSubUpdatedAtMs(null);
      setSubSearch("");
      notify("已清空本地保存的订阅节点列表");
    } catch (err) {
      notify(`清空失败: ${String(err)}`, true);
    }
  };

  const handleApplySubscriptionNode = async (node: SubscriptionNodeItem) => {
    if (!activeProfile || applyingNodeId) return;
    const targetId = activeProfile.id;
    const targetName = activeProfile.name;
    setApplyingNodeId(node.node_id);
    try {
      const updated = await invoke<ProfileView>("save_static_proxy_settings", {
        input: {
          profile_id: targetId,
          enabled: true,
          raw_spec: null,
          subscription_node_id: node.node_id,
          kill_switch: true,
          direct_confirmed: false,
        },
      });
      updateProfileInState(updated);
      if (currentProfile.current === targetId) {
        setProxyEnabled(true);
        setKillSwitch(true);
        setProxySpecInput("");
        setDirectNetStep(0);
        setProbeResult(null);
      }
      notify(
        `已为「${displayVmName(targetName)}」启用节点：${node.name}（实时热生效）`,
      );
      // Silently probe exit IP, country, and ISP/server type in the background
      void invoke<ProxyProbeResult>("probe_profile_proxy", {
        profileId: targetId,
      })
        .then(async (res) => {
          if (currentProfile.current === targetId) {
            setProbeResult(res);
          }
          await loadBootstrap();
        })
        .catch(() => {
          // Non-fatal background probe
        });
    } catch (err) {
      notify(`节点启用失败: ${String(err)}`, true);
    } finally {
      setApplyingNodeId(null);
    }
  };

  const handleSaveProxy = async () => {
    if (!activeProfile) return;
    if (!proxyEnabled && !killSwitch) {
      setDirectNetStep(1);
      notify("切换到「本机网络直连」前请先完成下方两次确认", true);
      return;
    }
    const targetId = activeProfile.id;
    try {
      const updated = await invoke<ProfileView>("save_static_proxy_settings", {
        input: {
          profile_id: targetId,
          enabled: proxyEnabled,
          raw_spec: proxySpecInput.trim() ? proxySpecInput.trim() : null,
          kill_switch: killSwitch,
          direct_confirmed: false,
        },
      });
      updateProfileInState(updated);
      if (currentProfile.current === targetId) {
        setProxySpecInput("");
        setDirectNetStep(0);
        setProbeResult(null);
      }
      notify("独立代理 IP 配置已保存并实时热生效（无需重启虚拟机）");
      if (updated.static_proxy_enabled || !updated.kill_switch) {
        void invoke<ProxyProbeResult>("probe_profile_proxy", {
          profileId: targetId,
        })
          .then(async (res) => {
            if (currentProfile.current === targetId) {
              setProbeResult(res);
            }
            await loadBootstrap();
          })
          .catch(() => {
            // Non-fatal background probe
          });
      }
    } catch (err) {
      notify(`代理格式或保存失败: ${String(err)}`, true);
    }
  };

  const handleConfirmDirectNetwork = async () => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    try {
      const updated = await invoke<ProfileView>("save_static_proxy_settings", {
        input: {
          profile_id: targetId,
          enabled: false,
          raw_spec: null,
          kill_switch: false,
          direct_confirmed: true,
        },
      });
      updateProfileInState(updated);
      if (currentProfile.current === targetId) {
        setProxyEnabled(false);
        setKillSwitch(false);
        setDirectNetStep(0);
        setProbeResult(null);
      }
      notify("已二次确认并启用「本机网络直连」（实时热生效）");
      void invoke<ProxyProbeResult>("probe_profile_proxy", {
        profileId: targetId,
      })
        .then(async (res) => {
          if (currentProfile.current === targetId) {
            setProbeResult(res);
          }
          await loadBootstrap();
        })
        .catch(() => {
          // Non-fatal background probe
        });
    } catch (err) {
      notify(`切换本机网络直连失败: ${String(err)}`, true);
    }
  };

  const handleProbeProxy = async () => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    const seq = ++probeSeqRef.current;
    setProbing(true);
    try {
      const res = await invoke<ProxyProbeResult>("probe_profile_proxy", {
        profileId: targetId,
      });
      await loadBootstrap();
      if (currentProfile.current !== targetId || probeSeqRef.current !== seq) return;
      setProbeResult(res);
      if (res.ok) {
        notify(
          `测速通过：${res.exit_ip ?? "-"} (${res.country ?? "-"}) · ${res.latency_ms}ms`,
        );
      } else {
        notify(`自检未通过: ${res.error ?? "代理不可达"}`, true);
      }
    } catch (err) {
      if (currentProfile.current === targetId && probeSeqRef.current === seq) {
        notify(`测速失败: ${String(err)}`, true);
      }
    } finally {
      if (probeSeqRef.current === seq) {
        setProbing(false);
      }
    }
  };

  const handlePickProjectDir = async () => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    const prevPaths = new Set(activeProfile.project_mounts.map((m) => m.host_path));
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "选择授权给 Claude Code 的本机项目目录",
      });
      if (typeof picked === "string" && picked) {
        const updated = await invoke<ProfileView>("add_project_dir", {
          profileId: targetId,
          dirPath: picked,
        });
        void refreshRuntime(targetId, { force: true });
        updateProfileInState(updated);
        if (currentProfile.current !== targetId) return;
        const canonicalDir =
          updated.project_mounts.find((m) => !prevPaths.has(m.host_path))?.host_path ??
          updated.project_mounts.find((m) => m.host_path === picked)?.host_path ??
          updated.project_mounts.at(-1)?.host_path ??
          picked;
        handleSelectDirectory(canonicalDir);
        notify(`已添加目录: ${canonicalDir.split("/").filter(Boolean).pop() ?? canonicalDir}`);
      }
    } catch (err) {
      notify(`添加目录失败: ${String(err)}`, true);
    }
  };

  const handleRemoveDir = async (dirPath: string) => {
    if (!activeProfile) return;
    const targetId = activeProfile.id;
    try {
      const updated = await invoke<ProfileView>("remove_project_dir", {
        profileId: targetId,
        dirPath,
      });
      updateProfileInState(updated);
      void refreshRuntime(targetId, {force:true});
      if (currentProfile.current === targetId && selectedDir === dirPath) {
        handleSelectDirectory(updated.shared_dirs[0] ?? null);
      }
    } catch (err) {
      notify(String(err), true);
    }
  };

  return {
    updateProfileInState, handleSelectProfile, openCreateModal, handleCreateProfile, handleDeleteProfile,
    handleHotSwitchMode, handleSaveTranslation, handleReuseTranslationFrom, handleSyncTranslationToOthers,
    handleParseSubscription, handleClearSubscriptionFetchProxy, handleClearSubscription, handleApplySubscriptionNode, handleSaveProxy, handleConfirmDirectNetwork,
    handleProbeProxy, handlePickProjectDir, handleRemoveDir,
  };
}
