import {
  FolderOpen,
  Globe,
  Moon,
  PanelLeft,
  Sun,
  Terminal as TerminalIcon
} from "lucide-react";
import { ChatWorkspace } from "./components/ChatWorkspace";
import { DockableTerminal } from "./components/TerminalWindow";
import type {
  BootstrapState,
  ProfileView,
  TranslationMode
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { MODE_LABELS } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "selectedDir" | "sidebarOpen" | "setSidebarOpen"
  | "viewMode" | "setViewMode" | "terminalTarget" | "setTerminalTarget"
  | "lightTerminal" | "setLightTerminal" | "launchNonce" | "agentStatus"
  | "chatItems" | "chatTodos" | "streamingText" | "streamingThinking"
  | "chatStreaming" | "streamingLabel" | "chatModel" | "setChatModel"
  | "chatPermMode" | "setChatPermMode" | "installingClaude" | "installClaudeLog"
  | "loginInProgress" | "loginStatusText" | "setOauthUrl" | "setOauthModalMode"
  | "setShowSettingsModal" | "setSettingsTab" | "setShowVmBrowser" | "startingVmIds"
  | "downloadProgress" | "downloadingImage" | "notify"
> & {
  handleSelectDirectory: (dir: string | null) => void;
  boot: BootstrapState;
  activeProfile: ProfileView;
  refreshAgentStatus: (pid: string) => Promise<void>;
  handleHotSwitchMode: (mode: TranslationMode) => Promise<void>;
  handleConfirmDirectNetwork: () => Promise<void>;
  handlePickProjectDir: () => Promise<void>;
  handleStartVm: () => Promise<void>;
  handleOneClickSetupAndStart: () => Promise<void>;
  handleInstallClaude: (update?: boolean) => Promise<void>;
  handleStartOAuthLogin: (method: "claudeai" | "console") => Promise<void>;
  handleSendPrompt: (prompt: string) => Promise<void>;
  handleAbortChat: () => Promise<void>;
  vmRunning: boolean;
  headerTitle: string;
  activeVmLabel: string;
  activeVmTaggedLabel: string;
};

export function WorkspaceCanvas({ boot, selectedDir, handleSelectDirectory, sidebarOpen, setSidebarOpen, viewMode, setViewMode, terminalTarget,
  setTerminalTarget, lightTerminal, setLightTerminal, launchNonce, agentStatus,
  chatItems, chatTodos, streamingText, streamingThinking, chatStreaming, streamingLabel, chatModel,
  setChatModel, chatPermMode, setChatPermMode, installingClaude, installClaudeLog, loginInProgress,
  loginStatusText, setOauthUrl, setOauthModalMode, setShowSettingsModal, setSettingsTab, setShowVmBrowser,
  startingVmIds, downloadProgress, downloadingImage, notify, activeProfile, refreshAgentStatus,
  handleHotSwitchMode, handleConfirmDirectNetwork, handlePickProjectDir, handleStartVm, handleOneClickSetupAndStart,
  handleInstallClaude, handleStartOAuthLogin, handleSendPrompt, handleAbortChat, vmRunning,
  headerTitle, activeVmLabel, activeVmTaggedLabel, }: Props) {
  return (<>
    {/* Right Main Canvas — 100% Calm White Workspace */}
    <main className="flex-1 min-w-0 flex flex-col bg-white">
      {/* Ultra-clean Top Header (matching Image 1) */}
      <header className="h-11 shrink-0 px-4 border-b border-[#EFECE6] flex items-center justify-between titlebar-drag bg-white">
        <div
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
          <span className="text-[13px] font-medium text-[#57544F] truncate">
            {headerTitle}
          </span>
        </div>

        {/* Subtle Top-Right Actions (matching Image 5's >_ 🌐 📁) */}
        <div className="titlebar-no-drag flex items-center gap-1.5 shrink-0">
          {/* Minimal 3-way Translation Switcher */}
          <div className="inline-flex items-center rounded-lg bg-[#F5F4F0] p-0.5 mr-1">
            {(["zh_only", "bilingual", "off"] as TranslationMode[]).map(
              (mode) => (
                <button
                  key={mode}
                  type="button"
                  onClick={() => handleHotSwitchMode(mode)}
                  className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition cursor-pointer ${activeProfile.translation_mode === mode
                      ? "bg-white text-[#1F1E1D] shadow-2xs"
                      : "text-[#78746D] hover:text-[#1F1E1D]"
                    }`}
                >
                  {MODE_LABELS[mode]}
                </button>
              ),
            )}
          </div>

          <button
            type="button"
            onClick={() =>
              setViewMode((m) => (m === "gui" ? "terminal" : "gui"))
            }
            title={viewMode === "gui" ? "切换到原始终端" : "返回图形工作区"}
            className={`p-1.5 rounded-lg transition cursor-pointer ${viewMode === "terminal"
                ? "bg-[#EAE8E1] text-[#1F1E1D]"
                : "text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D]"
              }`}
          >
            <TerminalIcon className="w-4 h-4" />
          </button>
          <button
            type="button"
            onClick={() => {
              setOauthModalMode(false);
              setOauthUrl(null);
              setShowVmBrowser(true);
            }}
            title="打开隔离 VM 浏览器"
            className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
          >
            <Globe className="w-4 h-4" />
          </button>
          <button
            type="button"
            onClick={handlePickProjectDir}
            title="添加项目目录"
            className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
          >
            <FolderOpen className="w-4 h-4" />
          </button>
          {viewMode === "terminal" && (
            <button
              type="button"
              onClick={() => setLightTerminal((v) => !v)}
              title={lightTerminal ? "切换深色终端背景" : "切换浅色终端背景"}
              className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              {lightTerminal ? (
                <Moon className="w-4 h-4" />
              ) : (
                <Sun className="w-4 h-4" />
              )}
            </button>
          )}
        </div>
      </header>

      {/* Full-Height Workspace: Plan A Image-5 Graphical Code GUI (default) or Raw Terminal */}
      {viewMode === "gui" ? (
        <ChatWorkspace
          profileName={activeVmTaggedLabel}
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
