import { ExternalLink, PanelLeft } from "lucide-react";
import { openWorkspaceWindow } from "./components/workspaceWindow";
import { ChatWorkspace } from "./components/ChatWorkspace";
import { DockableTerminal } from "./components/TerminalWindow";
import type {
  BootstrapState,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";

type Props = Pick<WorkspaceState,
  "runtime" | "selectedDir" | "sidebarOpen" | "setSidebarOpen"
  | "viewMode" | "setViewMode" | "terminalTarget" | "setTerminalTarget"
  | "lightTerminal" | "launchNonce" | "agentStatus"
  | "chatItems" | "chatTodos" | "streamingText" | "streamingThinking"
  | "chatStreaming" | "streamingLabel" | "chatModel" | "setChatModel"
  | "chatPermMode" | "setChatPermMode" | "installingClaude" | "installClaudeLog"
  | "activeSessionId" | "activeSessionTitle"
  | "loginInProgress" | "loginStatusText"
  | "setShowSettingsModal" | "setSettingsTab" | "startingVmIds"
  | "downloadProgress" | "downloadingImage" | "notify"
> & {
  handleSelectDirectory: (dir: string | null) => void;
  boot: BootstrapState;
  activeProfile: ProfileView;
  refreshAgentStatus: (pid: string) => Promise<void>;
  handleConfirmDirectNetwork: () => Promise<void>;
  handlePickProjectDir: () => Promise<void>;
  handleStartVm: () => Promise<boolean>;
  handleOneClickSetupAndStart: () => Promise<boolean>;
  handleInstallClaude: (update?: boolean) => Promise<void>;
  handleStartOAuthLogin: (method: "claudeai" | "console") => Promise<void>;
  handleSendPrompt: (prompt: string, original?: string) => Promise<boolean>;
  handleAbortChat: () => Promise<void>;
  vmRunning: boolean;
  headerTitle: string;
  activeVmLabel: string;
  activeVmTaggedLabel: string;
};

export function WorkspaceCanvas({ boot, runtime, selectedDir, handleSelectDirectory, sidebarOpen, setSidebarOpen, viewMode, setViewMode,
  terminalTarget, setTerminalTarget, lightTerminal, launchNonce, agentStatus,
  chatItems, chatTodos, streamingText, streamingThinking, chatStreaming, streamingLabel, chatModel,
  setChatModel, chatPermMode, setChatPermMode, installingClaude, installClaudeLog, loginInProgress,
  activeSessionId, activeSessionTitle,
  loginStatusText, setShowSettingsModal, setSettingsTab, startingVmIds, downloadProgress, downloadingImage,
  notify, activeProfile, refreshAgentStatus, handleConfirmDirectNetwork, handlePickProjectDir, handleStartVm,
  handleOneClickSetupAndStart, handleInstallClaude, handleStartOAuthLogin, handleSendPrompt, handleAbortChat,
  vmRunning, headerTitle, activeVmLabel, activeVmTaggedLabel, }: Props) {
  const openDetachedWorkspace = async () => {
    try {
      await openWorkspaceWindow({
        profileId: activeProfile.id,
        profileName: activeVmLabel,
        dir: selectedDir,
        sessionId: activeSessionId,
        sessionTitle: activeSessionTitle || headerTitle,
        model: chatModel,
        permission: chatPermMode,
      });
    } catch (err) {
      notify(`打开独立工作区失败: ${String(err)}`, true);
    }
  };

  return (<>
    {/* Right Main Canvas — 100% Calm White Workspace */}
    <main className="flex-1 min-w-0 flex flex-col bg-white">
      {/* Ultra-clean Top Header (38px aligned with sidebar top bar & macOS traffic lights) */}
      <header
        data-tauri-drag-region
        className="h-[38px] shrink-0 px-4 border-b border-[#EFECE6] flex items-center titlebar-drag bg-white"
      >
        <div
          data-tauri-drag-region
          className={`flex items-center gap-2 min-w-0 ${sidebarOpen ? "" : "pl-[68px]"
            }`}
        >
          {!sidebarOpen && (
            <button
              type="button"
              onClick={() => setSidebarOpen(true)}
              title="展开侧栏"
              className="titlebar-no-drag p-1.5 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <PanelLeft className="w-4 h-4" />
            </button>
          )}
          <span
            data-tauri-drag-region
            className="text-[13px] font-medium text-[#57544F] truncate"
          >
            {headerTitle}
          </span>
        </div>
        <div className="titlebar-no-drag ml-auto flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={() => void openDetachedWorkspace()}
            title="弹出独立工作区窗口（类似官方 Claude Code）"
            className="inline-flex items-center gap-1.5 rounded-lg border border-[#E2E0D8] bg-white hover:bg-[#F5F4F0] px-2.5 py-1 text-[11.5px] text-[#57544F] transition cursor-pointer"
          >
            <ExternalLink className="w-3.5 h-3.5" />
            独立窗口
          </button>
        </div>
      </header>

      {/* Full-Height Workspace: Plan A Image-5 Graphical Code GUI (default) or Raw Terminal */}
      {viewMode === "gui" ? (
        <ChatWorkspace
          profileId={activeProfile.id}
          profileName={activeVmTaggedLabel}
          activeSessionId={activeSessionId}
          showComposer={false}
          workingDir={selectedDir}
          sharedDirs={activeProfile.shared_dirs}
          vmRunning={vmRunning}
          vmStarting={Boolean(startingVmIds[activeProfile.id]) && !vmRunning}
          baseImageReady={boot.base_image.ready}
          bundledAvailable={boot.base_image.bundled_available}
          installingAll={downloadingImage}
          installProgressText={
            downloadProgress
              ? downloadProgress.stage === "extracting_bundle" &&
                downloadProgress.total_bytes > 0
                ? `正在离线释放内置环境：${downloadProgress.file_name} (${Math.min(100, Math.round((downloadProgress.downloaded_bytes / downloadProgress.total_bytes) * 100))}%)`
                : `${downloadProgress.stage}: ${downloadProgress.file_name} (${Math.round(downloadProgress.downloaded_bytes / 1024)} KB)`
              : null
          }
          fingerprintTimezone={activeProfile.fingerprint.timezone}
          staticProxyEnabled={activeProfile.static_proxy_enabled}
          killSwitch={activeProfile.kill_switch}
          translationMode={activeProfile.translation_mode}
          translationTargetLang={activeProfile.translation_target_lang}
          translatorReady={activeProfile.has_translator_key}
          agentStatus={agentStatus}
          installingClaude={
            installingClaude || Boolean(agentStatus?.installing_claude)
          }
          installClaudeLog={installClaudeLog}
          loginInProgress={loginInProgress}
          loginStatusText={loginStatusText}
          sessionTitle={headerTitle}
          items={chatItems}
          todos={chatTodos}
          streamingText={streamingText}
          streamingThinking={streamingThinking}
          streaming={chatStreaming}
          streamingLabel={streamingLabel}
          model={chatModel}
          permissionMode={chatPermMode}
          onChangeModel={setChatModel}
          onChangePermissionMode={setChatPermMode}
          onSendPrompt={handleSendPrompt}
          onAbortChat={handleAbortChat}
          onStartVm={handleStartVm}
          onOneClickSetupAndStart={handleOneClickSetupAndStart}
          onConfirmDirectNetwork={handleConfirmDirectNetwork}
          onInstallClaude={handleInstallClaude}
          onStartOAuthLogin={handleStartOAuthLogin}
          onRefreshAgent={() => refreshAgentStatus(activeProfile.id)}
          onSelectDir={handleSelectDirectory}
          onPickDir={handlePickProjectDir}
          onOpenNetworkSettings={() => {
            setSettingsTab("proxy");
            setShowSettingsModal(true);
          }}
          onOpenSettings={() => setShowSettingsModal(true)}
          onOpenRawTerminal={() => setViewMode("terminal")}
          onNotify={notify}
        />
      ) : (
        <DockableTerminal
          mountsPendingRestart={runtime?.profile_id === activeProfile.id && runtime.mounts_pending_restart}
          key={activeProfile.id}
          profileId={activeProfile.id}
          profileName={activeVmLabel}
          workingDir={selectedDir}
          sharedDirs={activeProfile.shared_dirs}
          vmRunning={vmRunning}
          baseImageReady={boot.base_image.ready}
          bundledAvailable={boot.base_image.bundled_available}
          installingAll={downloadingImage}
          installProgressText={
            downloadProgress
              ? downloadProgress.stage === "extracting_bundle" &&
                downloadProgress.total_bytes > 0
                ? `正在离线释放内置环境：${downloadProgress.file_name} (${Math.min(100, Math.round((downloadProgress.downloaded_bytes / downloadProgress.total_bytes) * 100))}%)`
                : `${downloadProgress.stage}: ${downloadProgress.file_name} (${Math.round(downloadProgress.downloaded_bytes / 1024)} KB)`
              : null
          }
          target={terminalTarget}
          lightTheme={lightTerminal}
          fingerprintTimezone={activeProfile.fingerprint.timezone}
          staticProxyEnabled={activeProfile.static_proxy_enabled}
          killSwitch={activeProfile.kill_switch}
          launchNonce={launchNonce}
          onStartVm={handleStartVm}
          onOneClickSetupAndStart={handleOneClickSetupAndStart}
          onConfirmDirectNetwork={handleConfirmDirectNetwork}
          onSelectDir={handleSelectDirectory}
          onPickDir={handlePickProjectDir}
          onOpenSettings={() => setShowSettingsModal(true)}
          onOpenNetworkSettings={() => {
            setSettingsTab("proxy");
            setShowSettingsModal(true);
          }}
          onSwitchTarget={setTerminalTarget}
          onNotify={notify}
        />
      )}
    </main>
  </>);
}
