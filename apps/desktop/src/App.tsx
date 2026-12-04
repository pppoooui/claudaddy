import { invoke } from "@tauri-apps/api/core";
import {
  ArrowUpCircle,
  ChevronDown,
  Code2,
  Cpu,
  Fingerprint,
  FolderOpen,
  Globe,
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
import { TranslationSettings } from "./TranslationSettings";
import type {
  NativeSessionSummary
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
import { MODE_LABELS, displayVmName, type SettingsTab } from "./workspaceOptions";

export default function App() {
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
    boot, runtime, selectedDir, handleSelectDirectory, sidebarOpen, setSidebarOpen, viewMode, setViewMode,
    setTerminalTarget, setLaunchNonce, agentStatus, sessions, activeSessionId, activeSessionTitle,
    installingClaude, setOauthUrl, setOauthModalMode, showSettingsModal, setShowSettingsModal,
    settingsTab, setSettingsTab, showProfileMenu, setShowProfileMenu, setShowVmBrowser, profileMenuRef,
    subNodes, subSearch, notify, activeProfile, handlePickProjectDir, handleRemoveDir, handleInstallClaude,
    handleStartOAuthLogin, handleLogoutClaude, handleNewSession, handleSelectSession,
  } = workspace;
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
  const headerTitle =
    viewMode === "gui" && activeSessionTitle
      ? activeSessionTitle
      : activeDirLabel;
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
      const key = s.project_name || "工作区";
      const arr = map.get(key) ?? [];
      arr.push(s);
      map.set(key, arr);
    }
    return Array.from(map.entries());
  })();

  const view = { ...workspace, boot, activeProfile, vmRunning, headerTitle, activeVmLabel, activeVmTaggedLabel, otherTranslationSources, otherMissingTransCount, filteredSubNodes, savedTranslationSources };

  return (
    <div className="h-full w-full flex bg-[#F9F8F6] text-[#1F1E1D] select-none overflow-hidden">
      {/* Left Sidebar — Clean Claude Desktop Light Style (Image 5) */}
      {sidebarOpen && (
        <aside className="w-[286px] shrink-0 flex flex-col bg-[#F5F4F0] border-r border-[#E6E4DD]">
          {/* macOS Traffic-Light Safe Header */}
          <div className="h-11 pl-[76px] pr-2.5 flex items-center justify-between titlebar-drag shrink-0">
            <button
              type="button"
              onClick={() => setSidebarOpen(false)}
              title="收起侧栏"
              className="titlebar-no-drag p-1.5 rounded-lg text-[#6B6862] hover:bg-[#EAE8E1] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <PanelLeft className="w-4 h-4" />
            </button>

            {/* Graphical Code / Raw Terminal Segmented Pill (matching Image 5 top-right pill) */}
            <div className="titlebar-no-drag inline-flex items-center rounded-lg bg-[#EAE8E1] p-0.5">
              <button
                type="button"
                onClick={() => setViewMode("gui")}
                title="图形工作区（类似 Claude Desktop）"
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition cursor-pointer ${viewMode === "gui"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                  }`}
              >
                <Code2 className="w-3.5 h-3.5" />
                工作区
              </button>
              <button
                type="button"
                onClick={() => setViewMode("terminal")}
                title="原始命令行终端"
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition cursor-pointer ${viewMode === "terminal"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                  }`}
              >
                <TerminalIcon className="w-3.5 h-3.5" />
                终端
              </button>
            </div>
          </div>

          {/* Primary Actions (Clean Claude Desktop Sidebar List — Image 5) */}
          <div className="px-2.5 pt-1.5 space-y-0.5 shrink-0">
            <button
              type="button"
              onClick={() => {
                if (viewMode === "gui") {
                  handleNewSession();
                } else {
                  setLaunchNonce((n) => n + 1);
                }
              }}
              className="w-full flex items-center gap-2.5 rounded-xl bg-[#EAE8E1]/90 hover:bg-[#E2DFD6] px-3 py-2 text-[13px] font-medium text-[#1F1E1D] transition cursor-pointer"
            >
              <Plus className="w-4 h-4 text-[#57544F]" />
              新增
            </button>

            <button
              type="button"
              onClick={() => {
                setOauthModalMode(false);
                setOauthUrl(null);
                setShowVmBrowser(true);
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <span className="inline-flex items-center gap-2.5">
                <Globe className="w-4 h-4 text-[#6B6862]" />
                隔离浏览器
              </span>
              {runtime?.chromium.available && (
                <span
                  className="h-2 w-2 rounded-full bg-[#1D7A4C]"
                  title="Chromium CDP 在线"
                />
              )}
            </button>

            <button
              type="button"
              onClick={handlePickProjectDir}
              className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <FolderOpen className="w-4 h-4 text-[#6B6862]" />
              添加项目目录
            </button>

            <button
              type="button"
              onClick={() => {
                if (agentStatus?.available) {
                  handleInstallClaude(Boolean(agentStatus.claude_installed));
                } else if (vmRunning) {
                  setViewMode("terminal");
                  setTerminalTarget("vm");
                  void invoke("vm_console_write", {
                    profileId: activeProfile.id,
                    data: "command -v claude >/dev/null 2>&1 && claude update || npm install -g @anthropic-ai/claude-code\n",
                  }).catch(err => notify(String(err), true));
                } else {
                  notify("请先启动隔离工作区", true);
                }
              }}
              className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <ArrowUpCircle className="w-4 h-4 text-[#6B6862]" />
              {installingClaude ? "正在更新 Claude…" : "安装 / 更新 Claude"}
            </button>
          </div>

          {/* Native Claude Sessions Grouped by Project + Authorized Folders (Image 5) */}
          <div className="flex-1 min-h-0 overflow-y-auto px-2.5 pt-4 pb-3 space-y-4">
            {groupedSessions.length > 0 && (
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

            <div>
              <div className="px-2.5 mb-1.5 flex items-center justify-between text-[11px] font-medium text-[#8E8A82]">
                <span>项目目录</span>
                {activeProfile.shared_dirs.length > 0 && (
                  <span>{activeProfile.shared_dirs.length}</span>
                )}
              </div>

              {runtime?.profile_id === activeProfile.id && runtime.mounts_pending_restart && (
                <p className="px-2.5 py-1 text-xs text-amber-800" role="status">
                  共享目录变更待重启虚拟机生效，当前仍使用启动时的授权目录。
                </p>
              )}
              {activeProfile.shared_dirs.length === 0 ? (
                <div className="px-2.5 py-1.5 text-[12px] text-[#9B968E] leading-relaxed">
                  可直接将 Finder 文件夹拖入窗口授权给隔离虚拟机
                </div>
              ) : (
                <div className="space-y-0.5">
                  {activeProfile.project_mounts.map(({ host_path: dir, guest_name: name }) => {
                    const isSel = selectedDir === dir;
                    return (
                      <div
                        key={dir}
                        onClick={() => handleSelectDirectory(dir)}
                        title={dir}
                        className={`group flex items-center justify-between rounded-xl px-2.5 py-1.5 text-[13px] cursor-pointer transition ${isSel
                            ? "bg-[#EAE8E1] text-[#1F1E1D] font-medium"
                            : "text-[#4A4742] hover:bg-[#EAE8E1]/60"
                          }`}
                      >
                        <span className="truncate">{name}</span>
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            handleRemoveDir(dir);
                          }}
                          title="移除目录授权"
                          className="opacity-0 group-hover:opacity-100 p-0.5 text-[#8E8A82] hover:text-[#C93B2B] transition cursor-pointer shrink-0"
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

            <VmCards {...view} />
          </div>

          {/* Pinned Bottom Footer: Official Claude Account scoped clearly to active #N VM */}
          {agentStatus?.available && agentStatus.claude_installed && (
            <div
              ref={profileMenuRef}
              className="p-2.5 border-t border-[#E6E4DD] relative shrink-0"
            >
              {agentStatus.logged_in ? (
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
                          {agentStatus.account_email || officialAccountHandle}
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

      <WorkspaceCanvas {...view} />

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
              </div>
            </div>
          </div>
        </div>
      )}

      <WorkspaceDialogs {...view} />
    </div>
  );
}

