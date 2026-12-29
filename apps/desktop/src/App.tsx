import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  ChevronDown,
  Code2,
  Cpu,
  Download,
  Fingerprint,
  Languages,
  LogIn,
  LogOut,
  MessageSquare,
  PanelLeft,
  Plus,
  ShieldCheck,
  Terminal as TerminalIcon,
  X
} from "lucide-react";
import { FingerprintSettings } from "./FingerprintSettings";
import { NetworkSettings } from "./NetworkSettings";
import { SystemSettings } from "./SystemSettings";
import { TranslationSettings } from "./TranslationSettings";
import type {
  NativeSessionSummary,
  ProfileView,
  TranslationMode
} from "./types";
import { useChatActions } from "./useChatActions";
import { useGuestEvents } from "./useGuestEvents";
import { useProfileActions } from "./useProfileActions";
import { useProfileFormSync } from "./useProfileFormSync";
import { useProfilePolling } from "./useProfilePolling";
import { useRegionActions } from "./useRegionActions";
import { useVmActions } from "./useVmActions";
import { useWorkspaceState } from "./useWorkspaceState";
import { VmCards } from "./VmCards";
import { VmSettings } from "./VmSettings";
import { WorkspaceCanvas } from "./WorkspaceCanvas";
import { WorkspaceDialogs } from "./WorkspaceDialogs";
import { openWorkspaceWindow } from "./components/workspaceWindow";
import { MODE_LABELS, displayVmName, type SettingsTab } from "./workspaceOptions";

import { useEffect as useLocalEffect, useState as useLocalState } from "react";
import {CodeMode} from "./CodeMode";

import { PrivacySettings } from "./PrivacySettings";

export default function App() {
  const [code,setCode]=useLocalState(false);
  const [query,setQuery]=useLocalState("");
  const [menuAutoAction, setMenuAutoAction] = useLocalState<"check_for_updates" | null>(null);
  const state = useWorkspaceState();
  const polling = useProfilePolling(state);
  const live = { ...state, ...polling };
  useGuestEvents(live);
  const chat = useChatActions(live);
  useProfileFormSync({ ...live, handleSelectDirectory: chat.handleSelectDirectory });
  const profiles = useProfileActions({ ...live, handleSelectDirectory: chat.handleSelectDirectory });
  const region = useRegionActions({ ...live, ...profiles });
  const vm = useVmActions(live);
  const workspace = { ...live, ...profiles, ...region, ...vm, ...chat };
  const {
    boot, runtime, selectedDir, sidebarOpen, setSidebarOpen, viewMode, setViewMode,
    setLaunchNonce, agentStatus, sessions, activeSessionId,
    setOauthUrl, setOauthModalMode, showSettingsModal, setShowSettingsModal,
    settingsTab, setSettingsTab, showProfileMenu, setShowProfileMenu, setShowVmBrowser, profileMenuRef,
    subNodes, subSearch, notify, activeProfile,
    handleStartOAuthLogin, handleLogoutClaude, handleSelectSession,
  } = workspace;

  useLocalEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<string>("app-menu-action", (event) => {
      if (disposed) return;
      if (event.payload === "check_for_updates") {
        setSettingsTab("system");
        setShowSettingsModal(true);
        setMenuAutoAction(event.payload);
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [setSettingsTab, setShowSettingsModal]);
  if (!boot || !activeProfile) {
    return (
      <div className="h-full w-full flex items-center justify-center bg-[#F9F8F6] text-[#8E8A82] text-sm">
        {boot?.corrupted_profiles.length ? boot.corrupted_profiles.map(p => p.path + "：" + p.error).join("；") : "正在初始化 Claudaddy…"}
      </div>
    );
  }

  const vmRunning = runtime?.vm.state === "running";
  const activeDirLabel = selectedDir
    ? selectedDir.split("/").filter(Boolean).pop() ?? selectedDir
    : "新建工作会话";
  const headerTitle = activeDirLabel;
  const activeVmLabel = displayVmName(activeProfile.name);
  const activeVmIndex =
    Math.max(
      0,
      boot.profiles.findIndex((p) => p.id === activeProfile.id),
    ) + 1;
  const activeVmTaggedLabel = `#${activeVmIndex} ${activeVmLabel}`;

  const savedTranslationSources = boot.profiles
    .map((p, idx) => ({ profile: p, vmNum: idx + 1 }))
    .filter(({ profile }) => profile.has_translator_key);
  const otherTranslationSources = savedTranslationSources.filter(
    ({ profile }) => profile.id !== activeProfile.id,
  );
  const otherMissingTransCount = boot.profiles.filter(
    (p) => p.id !== activeProfile.id && !p.has_translator_key,
  ).length;
  const filteredSubNodes = subSearch.trim()
    ? subNodes.filter((n) => {
      const q = subSearch.trim().toLowerCase();
      return (
        n.name.toLowerCase().includes(q) ||
        n.protocol.toLowerCase().includes(q) ||
        n.server.toLowerCase().includes(q)
      );
    })
    : subNodes;

  // Official logged-in Claude account display (matching Image 5 bottom-left pill)
  const officialAccountHandle = agentStatus?.logged_in
    ? agentStatus.account_name?.trim() ||
    agentStatus.account_email?.split("@")[0] ||
    activeVmLabel
    : activeVmLabel;
  const officialPlanBadge = agentStatus?.logged_in
    ? agentStatus.subscription_type
      ? agentStatus.subscription_type
        .replace(/^claude_/i, "")
        .replace(/^./, (c) => c.toUpperCase())
      : "Pro"
    : MODE_LABELS[activeProfile.translation_mode];
  const profileInitial = (
    officialAccountHandle.trim()[0] ||
    activeProfile.id[0] ||
    "C"
  ).toUpperCase();

  // Group native Claude sessions by project name (matching Image 5 left sidebar tree)
  const groupedSessions = (() => {
    const map = new Map<string, NativeSessionSummary[]>();
    for (const s of sessions) {
      if (code && ![s.title,s.project_name].join(" ").toLowerCase().includes(query.trim().toLowerCase())) continue;
      const key = s.project_name || "工作区";
      const arr = map.get(key) ?? [];
      arr.push(s);
      map.set(key, arr);
    }
    return Array.from(map.entries());
  })();

  // Per-VM controls now live inside each VM card (translation / terminal / browser / directory).
  const handleVmTranslationMode = async (pid: string, mode: TranslationMode) => {
    try {
      await invoke("set_translation_mode", { profileId: pid, mode });
      workspace.setBoot((b) =>
        b
          ? {
            ...b,
            profiles: b.profiles.map((p) =>
              p.id === pid ? { ...p, translation_mode: mode } : p,
            ),
          }
          : b,
      );
      void workspace.refreshRuntime(pid, { force: true });
      const target = boot.profiles.find((p) => p.id === pid);
      notify(
        `${target ? `#${boot.profiles.indexOf(target) + 1} ${displayVmName(target.name)}` : "虚拟机"} 已切换为：${MODE_LABELS[mode]}`,
      );
    } catch (err) {
      notify(`切换翻译模式失败: ${String(err)}`, true);
    }
  };

  const handleVmOpenTerminal = async (pid: string) => {
    if (pid !== activeProfile.id) {
      await profiles.handleSelectProfile(pid);
    }
    setViewMode("terminal");
  };

  const handleVmOpenBrowser = async (pid: string) => {
    if (pid !== activeProfile.id) {
      await profiles.handleSelectProfile(pid);
    }
    setOauthModalMode(false);
    setOauthUrl(null);
    setShowVmBrowser(true);
  };

  const handleVmPickProjectDir = async (pid: string) => {
    const target = boot.profiles.find((p) => p.id === pid);
    if (!target) return;
    const targetProfileId = pid;
    const prevPaths = new Set(target.project_mounts.map((m) => m.host_path));
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: `选择授权给「${displayVmName(target.name)}」的本机项目目录`,
      });
      if (typeof picked === "string" && picked) {
        const updated = await invoke<ProfileView>("add_project_dir", {
          profileId: targetProfileId,
          dirPath: picked,
        });
        void workspace.refreshRuntime(targetProfileId, { force: true });
        workspace.updateProfileInState(updated);
        const canonicalDir =
          updated.project_mounts.find((m) => !prevPaths.has(m.host_path))?.host_path ??
          updated.project_mounts.find((m) => m.host_path === picked)?.host_path ??
          updated.project_mounts.at(-1)?.host_path ??
          picked;
        if (state.currentProfile.current === targetProfileId) {
          chat.handleSelectDirectory(canonicalDir);
        }
        notify(`已添加目录: ${canonicalDir.split("/").filter(Boolean).pop() ?? canonicalDir}`);
      }
    } catch (err) {
      notify(`添加目录失败: ${String(err)}`, true);
    }
  };

  const view = { ...workspace, boot, activeProfile, vmRunning, headerTitle, activeVmLabel, activeVmTaggedLabel, otherTranslationSources, otherMissingTransCount, filteredSubNodes, savedTranslationSources, handleVmTranslationMode, handleVmOpenTerminal, handleVmOpenBrowser, handleVmPickProjectDir };

  return (
    <div data-code={code && viewMode==="gui"} className="h-full w-full flex bg-[#F9F8F6] text-[#1F1E1D] select-none overflow-hidden">
      {/* Left Sidebar — Clean Claude Desktop Light Style (Image 5) */}
      {sidebarOpen && (
        <aside className="w-[286px] shrink-0 flex flex-col bg-[#F5F4F0] border-r border-[#E6E4DD]">
          {/* macOS Traffic-Light Safe Header (38px aligned with traffic lights, matching secondary window) */}
          <div
            data-tauri-drag-region
            className="h-[38px] pl-[78px] pr-2.5 flex items-center justify-between border-b border-[#E6E4DD]/80 titlebar-drag shrink-0"
          >
            <button
              type="button"
              onClick={() => setSidebarOpen(false)}
              title="收起侧栏"
              className="titlebar-no-drag p-1 rounded-md text-[#6B6862] hover:bg-[#EAE8E1] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <PanelLeft className="w-[15px] h-[15px]" />
            </button>

            {/* Graphical Code / Raw Terminal Segmented Pill */}
            <div className="titlebar-no-drag inline-flex items-center rounded-full bg-[#EAE8E1] p-[2px]">
              <button
                type="button"
                onClick={() => setViewMode("gui")}
                title="图形工作区（类似 Claude Desktop）"
                className={`inline-flex items-center gap-1 rounded-full px-2.5 py-[3px] text-[11.5px] leading-none font-medium transition cursor-pointer ${viewMode === "gui"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                  }`}
              >
                <Code2 className="w-3 h-3" />
                工作区
              </button>
              <button
                type="button"
                onClick={() => setViewMode("terminal")}
                title="原始命令行终端"
                className={`inline-flex items-center gap-1 rounded-full px-2.5 py-[3px] text-[11.5px] leading-none font-medium transition cursor-pointer ${viewMode === "terminal"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                  }`}
              >
                <TerminalIcon className="w-3 h-3" />
                终端
              </button>
            </div>
          </div>

          {code && <input type="search" aria-label="搜索会话" placeholder="搜索项目或会话" value={query}
            onChange={e=>setQuery(e.target.value)} className="mx-3 rounded-lg border border-neutral-200 bg-white px-3 py-1.5 text-sm" />}
          {/* Primary Actions (Clean Claude Desktop Sidebar List — Image 5) */}
          <div className="px-2.5 pt-1.5 space-y-0.5 shrink-0">
            <button
              type="button"
              onClick={() => {
                if (viewMode === "gui") {
                  void openWorkspaceWindow({
                    profileId: activeProfile.id,
                    profileName: activeVmLabel,
                    dir: selectedDir,
                    model: workspace.chatModel,
                    permission: workspace.chatPermMode,
                  }).catch((err) => notify(`打开 Claude Code 失败: ${String(err)}`, true));
                } else {
                  setLaunchNonce((n) => n + 1);
                }
              }}
              className="w-full flex items-center gap-2.5 rounded-xl bg-[#EAE8E1]/90 hover:bg-[#E2DFD6] px-3 py-2 text-[13px] font-medium text-[#1F1E1D] transition cursor-pointer"
            >
              <Plus className="w-4 h-4 text-[#57544F]" />
              {code ? "新对话" : "新增"}
            </button>
          </div>

          {/* Native Claude Sessions + Per-VM Cards (project dirs live in each VM's settings) */}
          <div className="flex-1 min-h-0 overflow-y-auto px-2.5 pt-4 pb-3 space-y-4">
            {false && groupedSessions.length > 0 && (
              <div className="space-y-3">
                {groupedSessions.map(([projName, projSessions]) => (
                  <div key={projName} className="space-y-0.5">
                    <div className="px-2.5 mb-1 flex items-center gap-1 text-[11px] font-medium text-[#8E8A82]">
                      <span className="truncate">{projName}</span>
                      <ChevronDown className="w-3 h-3 shrink-0" />
                    </div>
                    {projSessions.map((s) => {
                      const active = activeSessionId === s.session_id;
                      return (
                        <button
                          key={s.session_id}
                          type="button"
                          onClick={() => handleSelectSession(s)}
                          title={s.title}
                          className={`w-full flex items-center gap-2 rounded-xl px-2.5 py-1.5 text-left text-[13px] transition cursor-pointer ${active
                              ? "bg-[#EAE8E1] text-[#1F1E1D] font-medium"
                              : "text-[#4A4742] hover:bg-[#EAE8E1]/60"
                            }`}
                        >
                          <MessageSquare className="w-3.5 h-3.5 text-[#8E8A82] shrink-0" />
                          <span className="truncate">{s.title}</span>
                        </button>
                      );
                    })}
                  </div>
                ))}
              </div>
            )}

            {code ? <details className="px-2 text-xs"><summary className="cursor-pointer py-2">{activeVmTaggedLabel} · 管理虚拟机</summary><VmCards {...view}/></details> : <VmCards {...view}/>}
          </div>

          {/* Pinned Bottom Footer: Official Claude Account scoped clearly to active #N VM */}
          {agentStatus?.available && agentStatus?.claude_installed && (
            <div
              ref={profileMenuRef}
              className="hidden p-2.5 border-t border-[#E6E4DD] relative shrink-0"
            >
              {agentStatus!.logged_in ? (
                <>
                  <button
                    type="button"
                    onClick={() => setShowProfileMenu((v) => !v)}
                    className="w-full flex items-center justify-between rounded-xl border border-[#D8D5CD] bg-white hover:border-[#C2BEB5] px-2.5 py-2 shadow-[0_1px_2px_rgba(0,0,0,0.03)] transition cursor-pointer"
                  >
                    <div className="flex items-center gap-2.5 min-w-0">
                      <span className="w-7 h-7 rounded-full bg-[#2563EB] text-white text-xs font-semibold flex items-center justify-center shrink-0">
                        {profileInitial}
                      </span>
                      <div className="min-w-0 text-left">
                        <div className="flex items-center gap-1 text-[12.5px] leading-tight">
                          <span className="font-medium text-[#1F1E1D] truncate">
                            {officialAccountHandle}
                          </span>
                          <span className="text-[#8E8A82] shrink-0">
                            · {officialPlanBadge}
                          </span>
                        </div>
                        <div className="text-[10.5px] text-[#8E8A82] truncate mt-0.5">
                          当前虚拟机：{activeVmTaggedLabel}
                        </div>
                      </div>
                    </div>
                    <ChevronDown className="w-4 h-4 text-[#8E8A82] shrink-0" />
                  </button>

                  {showProfileMenu && (
                    <div className="absolute left-2.5 right-2.5 bottom-full mb-2 z-40 rounded-xl border border-[#E2E0D8] bg-white shadow-xl p-1.5 text-[13px]">
                      <div className="px-2 py-1.5 mb-1 border-b border-[#F0EFEA]">
                        <div className="text-[11px] text-[#8E8A82]">
                          当前官方账号（{activeVmTaggedLabel}）
                        </div>
                        <div className="text-[12px] font-medium text-[#1F1E1D] truncate">
                          {agentStatus?.account_email || officialAccountHandle}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={handleLogoutClaude}
                        className="w-full flex items-center gap-2 rounded-lg px-2 py-1.5 text-[12px] text-[#B42318] hover:bg-[#FDF2F2] cursor-pointer"
                      >
                        <LogOut className="w-3.5 h-3.5" />
                        退出 {activeVmTaggedLabel} 官方登录
                      </button>
                    </div>
                  )}
                </>
              ) : (
                <button
                  type="button"
                  onClick={() => handleStartOAuthLogin("claudeai")}
                  className="w-full flex flex-col items-center justify-center gap-0.5 rounded-xl border border-[#E5C9BE] bg-[#FDF3EF] hover:bg-[#F9E4DC] px-3 py-2 text-[#B85435] transition cursor-pointer"
                >
                  <span className="inline-flex items-center gap-1.5 text-[12.5px] font-medium">
                    <LogIn className="w-3.5 h-3.5 shrink-0" />
                    登录官方 Claude 账号
                  </span>
                  <span className="text-[10.5px] text-[#9A533C] truncate max-w-full">
                    目标虚拟机：{activeVmTaggedLabel}
                  </span>
                </button>
              )}
            </div>
          )}
        </aside>
      )}

      <CodeMode.Provider value={{active:code,profile:activeProfile.id,session:activeSessionId??"",
        translate:activeProfile.translation_mode!=="off",locked:!activeProfile.static_proxy_enabled||!activeProfile.kill_switch,
        toggle:()=>{setCode(!code);setQuery("");}}}>
        <WorkspaceCanvas {...view} />
      </CodeMode.Provider>

      {/* Unified Settings Modal (opened via the Settings row above bottom Profile pill) */}
      {showSettingsModal && (
        <div
          onClick={() => setShowSettingsModal(false)}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px] p-4"
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="w-[900px] max-w-[95vw] h-[640px] max-h-[88vh] rounded-2xl bg-white border border-[#E5E3DC] shadow-2xl flex overflow-hidden select-text"
          >
            {/* Modal Left Nav */}
            <div className="w-52 shrink-0 bg-[#F7F6F2] border-r border-[#EAE8E1] p-3 flex flex-col justify-between select-none">
              <div>
                <div className="px-2.5 pt-1 pb-3 text-[15px] font-semibold text-[#1F1E1D]">
                  设置
                </div>
                <nav className="space-y-1">
                  {[
                    {
                      id: "translate" as SettingsTab,
                      label: "双向流式翻译",
                      icon: Languages,
                    },
                    {
                      id: "proxy" as SettingsTab,
                      label: "网络与出口 IP",
                      icon: ShieldCheck,
                    },
                    {
                      id: "fingerprint" as SettingsTab,
                      label: "设备指纹与地区",
                      icon: Fingerprint,
                    },
                    {
                      id: "vm" as SettingsTab,
                      label: "虚拟机与工具",
                      icon: Cpu,
                    },
                    {
                      id: "privacy" as SettingsTab,
                      label: "隐私与安全",
                      icon: ShieldCheck,
                    },
                    {
                      id: "system" as SettingsTab,
                      label: "更新与诊断",
                      icon: Download,
                    },
                  ].map((item) => {
                    const Icon = item.icon;
                    const active = settingsTab === item.id;
                    return (
                      <button
                        key={item.id}
                        type="button"
                        onClick={() => setSettingsTab(item.id)}
                        className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] transition cursor-pointer ${active
                            ? "bg-[#EAE8E1] text-[#1F1E1D] font-medium"
                            : "text-[#57544F] hover:bg-[#EFECE6]"
                          }`}
                      >
                        <Icon className="w-4 h-4 shrink-0" />
                        {item.label}
                      </button>
                    );
                  })}
                </nav>
              </div>

              <div className="px-2.5 pt-3 border-t border-[#E6E4DD] space-y-1 text-[11px] text-[#8E8A82]">
                <div className="font-medium text-[#57544F]">
                  Claudaddy v{boot.app_version}
                </div>
                <div>
                  虚拟化：
                  {boot.vz_capabilities?.supported ? "已就绪" : "未检测"}
                </div>
                <div>
                  底座镜像：
                  {boot.base_image.ready
                    ? "已就绪"
                    : boot.base_image.bundled_available
                      ? "已内置（待释放）"
                      : "待下载"}
                </div>
              </div>
            </div>

            {/* Modal Right Content */}
            <div className="flex-1 min-w-0 flex flex-col bg-white">
              <div className="flex items-center justify-between px-6 py-4 border-b border-[#EFECE6] shrink-0">
                <div>
                  <h2 className="text-[15px] font-semibold text-[#1F1E1D]">
                    {settingsTab === "translate" && "双向流式翻译"}
                    {settingsTab === "proxy" && "网络与出口 IP（代理节点 / 静态住宅 IP / 本机直连）"}
                    {settingsTab === "fingerprint" && "设备指纹与地区参数"}
                    {settingsTab === "vm" && "隔离虚拟机与高级工具"}
                    {settingsTab === "privacy" && "隐私与安全"}
                    {settingsTab === "system" && "自动更新与本地诊断"}
                  </h2>
                  <p className="text-[12px] text-[#8E8A82] mt-0.5">
                    当前虚拟机：{activeVmLabel}（独立端口 :
                    {activeProfile.proxy_port}）
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => setShowSettingsModal(false)}
                  className="p-1.5 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] cursor-pointer"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>

              <div className="flex-1 overflow-y-auto p-6 space-y-5">
                <TranslationSettings {...view} />

                <NetworkSettings {...view} />

                <FingerprintSettings {...view} />

                <VmSettings {...view} />

                {settingsTab === "privacy" && <PrivacySettings key={activeProfile.id} {...view} />}

                <SystemSettings
                  active={settingsTab === "system"}
                  appVersion={boot.app_version}
                  autoAction={menuAutoAction}
                  onConsumeAutoAction={() => setMenuAutoAction(null)}
                  notify={notify}
                />
              </div>
            </div>
          </div>
        </div>
      )}

      <WorkspaceDialogs {...view} />
    </div>
  );
}

