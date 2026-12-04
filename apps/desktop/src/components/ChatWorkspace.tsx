import {
  ArrowUp,
  FolderOpen,
  Monitor,
  Plus,
  Square
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { ChatContent } from "./ChatContent";
import type { ChatWorkspaceProps } from "./chatPresentation";


export function ChatWorkspace({
  profileName,
  workingDir,
  sharedDirs,
  vmRunning,
  vmStarting = false,
  baseImageReady,
  bundledAvailable,
  installingAll,
  installProgressText,
  fingerprintTimezone,
  staticProxyEnabled,
  killSwitch,
  agentStatus,
  installingClaude,
  installClaudeLog,
  loginInProgress,
  loginStatusText,
  items,
  todos,
  streamingText,
  streamingThinking,
  streaming,
  streamingLabel,
  model,
  permissionMode,
  onChangeModel,
  onChangePermissionMode,
  onSendPrompt,
  onAbortChat,
  onStartVm,
  onOneClickSetupAndStart,
  onConfirmDirectNetwork,
  onInstallClaude,
  onStartOAuthLogin,
  onRefreshAgent,
  onSelectDir,
  onPickDir,
  onOpenNetworkSettings,
  onOpenSettings,
  onOpenRawTerminal,
  onNotify,
}: ChatWorkspaceProps) {
  const [input, setInput] = useState("");
  const [startingVm, setStartingVm] = useState(false);
  const [directStep, setDirectStep] = useState(0);
  const [enablingDirect, setEnablingDirect] = useState(false);
  const [showDirMenu, setShowDirMenu] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const scrollEndRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  const networkLocked = !staticProxyEnabled && killSwitch;
  const directModeActive = !staticProxyEnabled && !killSwitch;
  const activeDirName = workingDir
    ? workingDir.split("/").filter(Boolean).pop() ?? workingDir
    : null;

  const agentReady = Boolean(vmRunning && agentStatus?.available);
  const claudeInstalled = Boolean(agentReady && agentStatus?.claude_installed);
  const loggedIn = Boolean(claudeInstalled && agentStatus?.logged_in);
  const hasConversation =
    items.length > 0 || Boolean(streamingText) || streaming;

  // Auto-scroll smoothly during streaming
  useEffect(() => {
    if (hasConversation) {
      scrollEndRef.current?.scrollIntoView({ behavior: "smooth" });
    }
  }, [items.length, streamingText, todos.length, streaming, hasConversation]);

  // Live elapsed timer while Claude is actively generating (like Image 5's `11分 49秒`)
  useEffect(() => {
    if (!streaming) {
      setElapsedSec(0);
      return;
    }
    const start = Date.now();
    const timer = setInterval(() => {
      setElapsedSec(Math.floor((Date.now() - start) / 1000));
    }, 1000);
    return () => clearInterval(timer);
  }, [streaming]);

  // Auto-resize textarea
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [input]);

  const handleSubmit = async () => {
    const text = input.trim();
    if (!text || streaming) return;
    if (!loggedIn) {
      onNotify("请先完成官方 Claude 账号登录", true);
      return;
    }
    setInput("");
    await onSendPrompt(text);
  };

  const handleCopyCode = (code: string) => {
    navigator.clipboard
      ?.writeText(code)
      .then(() => onNotify("已复制到剪贴板"))
      .catch(() => { });
  };

  const handleStartClick = async () => {
    if (startingVm) return;
    if (networkLocked) {
      setDirectStep((s) => (s === 0 ? 1 : s));
      onNotify(
        "请先配置独立/服务器 IP，或完成下方「本机网络直连」两次确认后再启动",
        true,
      );
      return;
    }
    setStartingVm(true);
    try {
      if (!baseImageReady) {
        await onOneClickSetupAndStart();
      } else {
        await onStartVm();
      }
    } finally {
      setStartingVm(false);
    }
  };

  return (
    <div className="flex-1 min-h-0 flex flex-col bg-white">
      <ChatContent {...{
        profileName, workingDir, sharedDirs, vmRunning, vmStarting, baseImageReady, bundledAvailable,
        installingAll, installProgressText, fingerprintTimezone, staticProxyEnabled, installingClaude,
        installClaudeLog, loginInProgress, loginStatusText, items, todos, streamingText, streamingThinking,
        streaming, streamingLabel, onSendPrompt, onConfirmDirectNetwork, onInstallClaude, onStartOAuthLogin,
        onRefreshAgent, onSelectDir, onPickDir, onOpenNetworkSettings, onOpenSettings, onOpenRawTerminal,
        startingVm, directStep, setDirectStep, enablingDirect, setEnablingDirect, showDirMenu, setShowDirMenu,
        elapsedSec, scrollEndRef, networkLocked, directModeActive, activeDirName, agentReady, claudeInstalled,
        loggedIn, hasConversation, handleCopyCode, handleStartClick,
      }} />

      {/* Pinned Bottom Rounded Prompt Composer (EXACT Image 5 Style) */}
      <div className="shrink-0 px-6 pb-3.5 pt-2 bg-white">
        <div className="max-w-[760px] mx-auto">
          <div className="rounded-[22px] border border-[#DEDCD4] focus-within:border-[#C2BEB4] bg-white shadow-[0_2px_10px_rgba(31,30,29,0.04)] px-3.5 py-2.5 flex items-end gap-2.5 transition">
            <button
              type="button"
              onClick={onPickDir}
              title="添加授权项目目录"
              className="p-1.5 rounded-full text-[#6B6862] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer shrink-0 mb-0.5"
            >
              <Plus className="w-4 h-4" />
            </button>

            <textarea
              ref={textareaRef}
              rows={1}
              value={input}
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  handleSubmit();
                }
              }}
              disabled={!loggedIn}
              placeholder={
                loggedIn
                  ? "描述任务或提出问题（Enter 发送，Shift+Enter 换行）"
                  : !vmRunning
                    ? "请先点击上方「启动」进入隔离工作区…"
                    : !claudeInstalled
                      ? "请先完成上方一键安装官方 Claude Code…"
                      : "请先点击上方「使用 Claude 账号登录」…"
              }
              className="flex-1 resize-none bg-transparent text-[14px] leading-6 text-[#1F1E1D] placeholder:text-[#9B968E] focus:outline-none max-h-[180px] disabled:opacity-60 py-0.5 select-text"
            />

            {streaming ? (
              <button
                type="button"
                onClick={onAbortChat}
                title="停止生成"
                className="w-8 h-8 rounded-full bg-[#1F1E1D] hover:bg-[#383633] text-white flex items-center justify-center transition cursor-pointer shrink-0"
              >
                <Square className="w-3 h-3 fill-current" />
              </button>
            ) : (
              <button
                type="button"
                onClick={handleSubmit}
                disabled={!loggedIn || !input.trim()}
                title="发送"
                className="w-8 h-8 rounded-full bg-[#D97757] hover:bg-[#C76545] text-white flex items-center justify-center transition cursor-pointer disabled:opacity-35 shrink-0"
              >
                <ArrowUp className="w-4 h-4 stroke-[2.5]" />
              </button>
            )}
          </div>

          {/* Subtle Image-5 Footer Controls Row */}
          <div className="mt-2 px-2 flex items-center justify-between text-[12px] text-[#6B6862]">
            <div className="flex items-center gap-3 min-w-0">
              <span className="inline-flex items-center gap-1.5 truncate">
                <Monitor className="w-3.5 h-3.5 text-[#8E8A82]" />
                {profileName}
              </span>
              <button
                type="button"
                onClick={onPickDir}
                className="inline-flex items-center gap-1 hover:text-[#1F1E1D] transition cursor-pointer truncate"
                title={workingDir ?? "点击添加项目目录"}
              >
                <FolderOpen className="w-3.5 h-3.5 text-[#8E8A82]" />
                <span className="truncate">
                  {activeDirName ?? "未选目录"}
                </span>
              </button>
            </div>

            <div className="flex items-center gap-3 shrink-0">
              <select
                value={model}
                onChange={(e) => onChangeModel(e.target.value)}
                title="选择 Claude 模型"
                className="bg-transparent text-[12px] text-[#57544F] hover:text-[#1F1E1D] focus:outline-none cursor-pointer"
              >
                <option value="auto">默认模型</option>
                <option value="opus">Opus</option>
                <option value="sonnet">Sonnet</option>
                <option value="haiku">Haiku</option>
              </select>

              <select
                value={permissionMode}
                onChange={(e) => onChangePermissionMode(e.target.value)}
                title="执行权限模式"
                className="bg-transparent text-[12px] text-[#57544F] hover:text-[#1F1E1D] focus:outline-none cursor-pointer"
              >
                <option value="auto">自动</option>
                <option value="acceptEdits">自动编辑</option>
                <option value="plan">仅规划</option>
              </select>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
