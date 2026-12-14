import {
  ChevronDown,
  ChevronRight,
  Download,
  FolderOpen,
  LogIn,
  Monitor,
  Play,
  RefreshCw,
  ShieldCheck
} from "lucide-react";
import type {
  ChatDisplayItem,
  ChatTodoItem
} from "../types";
import { MarkdownBlock, PixelMascot, TodoChecklistCard, ToolActionRow, formatElapsed } from "./chatPresentation";

interface Props {
  profileName: string;
  workingDir: string | null;
  sharedDirs: string[];
  vmRunning: boolean;
  vmStarting: boolean;
  baseImageReady: boolean;
  bundledAvailable: boolean;
  installingAll: boolean;
  installProgressText: string | null;
  fingerprintTimezone: string;
  staticProxyEnabled: boolean;
  installingClaude: boolean;
  installClaudeLog: string | null;
  loginInProgress: boolean;
  loginStatusText: string | null;
  items: ChatDisplayItem[];
  todos: ChatTodoItem[];
  streamingText: string;
  streamingThinking: string;
  streaming: boolean;
  streamingLabel: string;
  onSendPrompt: (prompt: string, original?: string) => Promise<boolean>;
  onConfirmDirectNetwork: () => Promise<void>;
  onInstallClaude: (update?: boolean) => Promise<void>;
  onStartOAuthLogin: (method: "claudeai" | "console") => Promise<void>;
  onRefreshAgent: () => Promise<void>;
  onSelectDir: (dir: string) => void;
  onPickDir: () => Promise<void>;
  onOpenNetworkSettings: () => void;
  onOpenSettings: () => void;
  onOpenRawTerminal: () => void;
  startingVm: boolean;
  directStep: number;
  setDirectStep: React.Dispatch<React.SetStateAction<number>>;
  enablingDirect: boolean;
  setEnablingDirect: React.Dispatch<React.SetStateAction<boolean>>;
  showDirMenu: boolean;
  setShowDirMenu: React.Dispatch<React.SetStateAction<boolean>>;
  elapsedSec: number;
  scrollEndRef: React.RefObject<HTMLDivElement | null>;
  networkLocked: boolean;
  directModeActive: boolean;
  activeDirName: string | null;
  agentReady: boolean;
  claudeInstalled: boolean;
  loggedIn: boolean;
  hasConversation: boolean;
  handleCopyCode: (code: string) => void;
  handleStartClick: () => Promise<void>;
}

import {useContext} from "react";
import {CodeMode} from "../CodeMode";
export function ChatContent({ profileName, workingDir, sharedDirs, vmRunning, vmStarting, baseImageReady, bundledAvailable,
  installingAll, installProgressText, fingerprintTimezone, staticProxyEnabled, installingClaude,
  installClaudeLog, loginInProgress, loginStatusText, items, todos, streamingText, streamingThinking,
  streaming, streamingLabel, onSendPrompt, onConfirmDirectNetwork, onInstallClaude, onStartOAuthLogin,
  onRefreshAgent, onSelectDir, onPickDir, onOpenNetworkSettings, onOpenSettings, onOpenRawTerminal,
  startingVm, directStep, setDirectStep, enablingDirect, setEnablingDirect, showDirMenu, setShowDirMenu,
  elapsedSec, scrollEndRef, networkLocked, directModeActive, activeDirName, agentReady, claudeInstalled,
  loggedIn, hasConversation, handleCopyCode, handleStartClick, }: Props) {
  const code=useContext(CodeMode);
  if(code.active && code.locked) return <div className="flex-1 grid place-content-center gap-3 text-center text-sm">
    <strong>{profileName} · Code</strong>
    <p>为避免使用本机出口，请启用此 VM 的独立代理和断线阻断。</p>
    <button className="text-[#B85435] cursor-pointer" onClick={onOpenNetworkSettings}>配置网络</button>
  </div>;
  if(code.active && !hasConversation && loggedIn && vmRunning) return <div className="flex-1 grid place-content-center gap-3 text-center">
    <h1 className="text-2xl font-semibold">想构建什么？</h1>
    <button className="text-sm text-neutral-500" onClick={onPickDir}>{profileName} · {activeDirName}</button>
  </div>;
  return (<>
    {/* Main Content Area: either Active Conversation (Image 5) or Centered Landing/Setup (Image 1) */}
    {hasConversation ? (
      <div className="flex-1 min-h-0 overflow-y-auto px-6 py-6">
        <div className="max-w-[760px] mx-auto space-y-4">
          {items.map((item) => {
            if (item.role === "user") {
              return (
                <div key={item.id} className="flex justify-end">
                  <div className="max-w-[82%] rounded-2xl bg-[#F5F4F0] border border-[#ECEAE3] px-4 py-2.5 text-[14px] leading-relaxed text-[#1F1E1D] whitespace-pre-wrap break-words select-text">
                    {item.text}
                  </div>
                </div>
              );
            }
            if (item.kind === "tool") {
              // TodoWrite is rendered as the dedicated task-progress card below.
              if (item.tool_name === "TodoWrite") return null;
              return <ToolActionRow key={item.id} item={item} />;
            }
            if (item.kind === "thinking") {
              return (
                <details
                  key={item.id}
                  className="rounded-xl border border-[#EFECE6] bg-[#FAF9F6] px-3.5 py-2 text-[12px] text-[#78746D]"
                >
                  <summary className="cursor-pointer select-none font-medium">
                    思考过程
                  </summary>
                  <div className="mt-2 whitespace-pre-wrap leading-relaxed select-text">
                    {item.text}
                  </div>
                </details>
              );
            }
            if (item.kind === "error") {
              return (
                <div
                  key={item.id}
                  className="rounded-xl border border-[#F5C6C6] bg-[#FDF2F2] px-3.5 py-2.5 text-[13px] text-[#B42318] select-text"
                >
                  {item.text}
                </div>
              );
            }
            return (
              <MarkdownBlock
                key={item.id}
                content={item.text || ""}
                onCopy={handleCopyCode}
              />
            );
          })}

          {/* Live streaming thinking */}
          {streaming && streamingThinking && (
            <div className="rounded-xl border border-[#EFECE6] bg-[#FAF9F6] px-3.5 py-2 text-[12px] text-[#78746D] whitespace-pre-wrap">
              {streamingThinking}
            </div>
          )}

          {/* Live streaming assistant text */}
          {streaming && streamingText && (
            <MarkdownBlock content={streamingText} onCopy={handleCopyCode} />
          )}

          {/* Image-5 Live Task Checklist Card */}
          <TodoChecklistCard todos={todos} />

          {/* Image-5 Live Active Activity Row (`● 正在写入 xxx.ts 1分 20秒 >`) */}
          {streaming && (
            <div className="flex items-center gap-2 pt-1 text-[13px] text-[#6B6862]">
              <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] animate-pulse shrink-0" />
              <span className="truncate">
                {streamingLabel || "正在思考与处理…"}
              </span>
              <span className="text-[#8E8A82] font-mono text-[12px] shrink-0">
                {formatElapsed(elapsedSec)}
              </span>
              <ChevronRight className="w-3.5 h-3.5 text-[#B5B0A6] shrink-0" />
            </div>
          )}

          <div ref={scrollEndRef} className="h-4" />
        </div>
      </div>
    ) : (
      /* Centered Serene Landing / Guided Onboarding (Image 1) */
      <div className="flex-1 min-h-0 overflow-y-auto flex flex-col items-center justify-center px-6 py-8">
        <div className="w-full max-w-[460px]">
          <div className="flex justify-end pr-4 -mb-1.5 relative z-10">
            <PixelMascot />
          </div>

          {/* Clean Stacked Environment Card (Image 1) */}
          <div className="rounded-2xl border border-[#E6E4DD] bg-white shadow-[0_2px_8px_rgba(31,30,29,0.04)] divide-y divide-[#F0EFEA]">
            <div className="flex items-center justify-between px-4 py-3.5">
              <div className="flex items-center gap-2.5 min-w-0">
                <Monitor className="w-4 h-4 text-[#6B6862] shrink-0" />
                <span className="text-[14px] font-medium text-[#1F1E1D] truncate">
                  {profileName}
                </span>
              </div>
              <span className="inline-flex items-center gap-1 rounded-full bg-[#F5F4F0] px-2.5 py-0.5 text-[11px] text-[#6B6862] shrink-0">
                {staticProxyEnabled && (
                  <ShieldCheck className="w-3 h-3 text-[#1D7A4C]" />
                )}
                {fingerprintTimezone}
              </span>
            </div>

            <div className="relative">
              <button
                type="button"
                onClick={() => setShowDirMenu((v) => !v)}
                className="w-full flex items-center justify-between px-4 py-3 text-[13px] text-[#57544F] hover:bg-[#FAF9F6] transition cursor-pointer rounded-b-2xl"
              >
                <span className="inline-flex items-center gap-2 truncate">
                  <FolderOpen className="w-4 h-4 text-[#8E8A82] shrink-0" />
                  {activeDirName ?? "选择工作目录（可选）"}
                </span>
                <ChevronDown className="w-4 h-4 text-[#8E8A82] shrink-0" />
              </button>

              {showDirMenu && (
                <div className="absolute left-0 right-0 top-full mt-1.5 z-30 rounded-xl border border-[#E6E4DD] bg-white shadow-lg py-1.5 text-[13px]">
                  {sharedDirs.map((dir) => {
                    const label = dir.split("/").filter(Boolean).pop() ?? dir;
                    const isSel = dir === workingDir;
                    return (
                      <button
                        key={dir}
                        type="button"
                        onClick={() => {
                          onSelectDir(dir);
                          setShowDirMenu(false);
                        }}
                        className={`w-full flex items-center justify-between px-3.5 py-2 text-left hover:bg-[#F5F4F0] cursor-pointer ${isSel
                            ? "text-[#1F1E1D] font-medium"
                            : "text-[#57544F]"
                          }`}
                      >
                        <span className="truncate">{label}</span>
                        {isSel && (
                          <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] shrink-0" />
                        )}
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    onClick={async () => {
                      setShowDirMenu(false);
                      await onPickDir();
                    }}
                    className="w-full flex items-center gap-2 px-3.5 py-2 text-left text-[#D97757] hover:bg-[#FDF3EF] cursor-pointer border-t border-[#F0EFEA] mt-1 pt-2"
                  >
                    <FolderOpen className="w-3.5 h-3.5" />
                    添加新的本机项目文件夹…
                  </button>
                </div>
              )}
            </div>
          </div>

          {/* Step-aware Action Card */}
          {!vmRunning ? (
            <>
              <div className="relative mt-3">
                <div
                  className="pointer-events-none absolute -left-6 -top-2 z-20 origin-center -rotate-45"
                  aria-hidden="true"
                >
                  <PixelMascot />
                </div>
                <div className="rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3 shadow-[0_1px_4px_rgba(31,30,29,0.03)] flex items-center justify-between gap-3">
                  <div className="min-w-0">
                  <div className="text-[13px] font-medium text-[#1F1E1D]">
                    {startingVm || vmStarting
                      ? "正在自动启动隔离工作区…"
                      : baseImageReady
                        ? "启动隔离工作区"
                        : bundledAvailable
                          ? installingAll
                            ? "正在离线释放内置隔离环境"
                            : "一键释放内置环境并启动"
                          : "一键下载并安装隔离环境"}
                  </div>
                  <div className="text-[11px] text-[#8E8A82] mt-0.5 truncate">
                    {installProgressText
                      ? installProgressText
                      : startingVm || vmStarting
                        ? "正在拉起独立 Debian 虚拟机、内置 Chromium 浏览器与 MCP 服务…"
                        : baseImageReady
                          ? staticProxyEnabled
                            ? "独立代理 IP 隔离网络 · 浏览器与 MCP 已就绪"
                            : directModeActive
                              ? "已二次确认本机网络直连 · 浏览器与 MCP 已就绪"
                              : "请先选择联网方式：配置静态/服务器 IP 或二次确认本机直连"
                          : "安装包已内置 Debian + Node + Chromium + MCP，离线秒解"}
                  </div>
                </div>
                <button
                  type="button"
                  onClick={handleStartClick}
                  disabled={startingVm || vmStarting || installingAll}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium shadow-xs transition cursor-pointer disabled:opacity-50 shrink-0"
                >
                  {startingVm || vmStarting ? (
                    <RefreshCw className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <Play className="w-3.5 h-3.5 fill-current" />
                  )}
                  {installingAll
                    ? "释放中…"
                    : startingVm || vmStarting
                      ? "启动中…"
                      : "启动 Claude Code"}
                </button>
                </div>
              </div>

              {networkLocked && (
                <div className="mt-2.5 rounded-2xl border border-[#F2D59B] bg-[#FFFBF2] px-4 py-3 text-[12px] space-y-2">
                  <div className="text-[#8A5A00] leading-relaxed">
                    {directStep === 0
                      ? "防泄漏锁（Kill Switch）生效中：请配置静态住宅/服务器 IP，或两次确认使用本机网络直连："
                      : directStep === 1
                        ? "风险提示（1/2）：本机网络直连将复用宿主机网络（兼容直连、系统代理或 TUN/VPN），不再强制独立住宅 IP 隔离。"
                        : "最终确认（2/2）：确认后立即放通本机网络，即可启动工作区并登录官方 Claude。"}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      onClick={onOpenNetworkSettings}
                      className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-[12px] font-medium cursor-pointer"
                    >
                      配置静态 / 服务器 IP
                    </button>
                    <button
                      type="button"
                      disabled={enablingDirect}
                      onClick={async () => {
                        if (directStep < 2) {
                          setDirectStep((s) => s + 1);
                          return;
                        }
                        setEnablingDirect(true);
                        try {
                          await onConfirmDirectNetwork();
                          setDirectStep(0);
                        } finally {
                          setEnablingDirect(false);
                        }
                      }}
                      className="rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1.5 text-[12px] font-medium cursor-pointer disabled:opacity-50"
                    >
                      {enablingDirect
                        ? "正在启用…"
                        : directStep === 0
                          ? "使用本机网络直连（需两次确认）"
                          : directStep === 1
                            ? "确认使用本机网络（1/2）"
                            : "再次确认生效（2/2）"}
                    </button>
                    {directStep > 0 && (
                      <button
                        type="button"
                        onClick={() => setDirectStep(0)}
                        className="rounded-xl border border-[#DFDDD6] bg-white px-2.5 py-1.5 text-[12px] text-[#57544F] cursor-pointer"
                      >
                        取消
                      </button>
                    )}
                  </div>
                </div>
              )}
            </>
          ) : !agentReady ? (
            <div className="mt-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3.5 flex items-center justify-between gap-3">
              <div>
                <div className="text-[13px] font-medium text-[#1F1E1D]">
                  正在连接隔离虚拟机工作区…
                </div>
                <div className="text-[11px] text-[#8E8A82] mt-0.5">
                  等待 Debian 虚拟机与内置服务就绪（通常 2～4 秒）
                </div>
              </div>
              <button
                type="button"
                onClick={onRefreshAgent}
                className="p-2 rounded-xl border border-[#E6E4DD] text-[#6B6862] hover:bg-[#F5F4F0] cursor-pointer"
                title="刷新连接"
              >
                <RefreshCw className="w-3.5 h-3.5 animate-spin" />
              </button>
            </div>
          ) : !claudeInstalled ? (
            <div className="mt-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3.5 space-y-2.5">
              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-[13px] font-medium text-[#1F1E1D]">
                    {installingClaude
                      ? "正在下载共享官方原版 Claude Code…"
                      : "首次使用：安装共享官方原版 Claude Code"}
                  </div>
                  <div className="text-[11px] text-[#8E8A82] mt-0.5">
                    全虚拟机共用一份官方 CLI（始终保留在本地后台），仅需下载一次，多台虚拟机可同时独立使用
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => onInstallClaude(false)}
                  disabled={installingClaude}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-3.5 py-2 text-[12px] font-medium cursor-pointer disabled:opacity-50 shrink-0"
                >
                  <Download className="w-3.5 h-3.5" />
                  {installingClaude ? "安装中…" : "一键安装"}
                </button>
              </div>
              {installClaudeLog && (
                <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-2 text-[11px] font-mono text-[#6B6862] truncate">
                  {installClaudeLog}
                </div>
              )}
            </div>
          ) : !loggedIn ? (
            <div className="mt-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-4 space-y-3">
              <div>
                <div className="text-[13.5px] font-medium text-[#1F1E1D]">
                  登录「{profileName}」的原版 Claude 账号
                </div>
                <div className="text-[11.5px] text-[#8E8A82] mt-0.5 leading-relaxed">
                  点击后将在 <span className="font-medium text-[#4A4742]">{profileName}</span> 的内置浏览器中打开官方 <code className="font-mono">claude.ai</code> 登录授权页，全程走本虚拟机独立 IP、设备指纹与隔离账号态。
                </div>
              </div>

              {loginStatusText && (
                <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-2 text-[11.5px] text-[#57544F]">
                  {loginStatusText}
                </div>
              )}

              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  disabled={loginInProgress}
                  onClick={() => onStartOAuthLogin("claudeai")}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium cursor-pointer disabled:opacity-50"
                >
                  <LogIn className="w-3.5 h-3.5" />
                  {loginInProgress
                    ? "正在打开官方登录页…"
                    : "使用 Claude 账号登录（Pro / Max）"}
                </button>
                <button
                  type="button"
                  disabled={loginInProgress}
                  onClick={() => onStartOAuthLogin("console")}
                  className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-2 text-[12px] cursor-pointer disabled:opacity-50"
                >
                  Console API 登录
                </button>
                <button
                  type="button"
                  onClick={onRefreshAgent}
                  title="刷新登录状态"
                  className="p-2 rounded-xl border border-[#E6E4DD] text-[#6B6862] hover:bg-[#F5F4F0] cursor-pointer"
                >
                  <RefreshCw className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>
          ) : (
            /* Logged in & Ready — Clean quick starter suggestion card (Image 1) */
            <div className="mt-3 space-y-2">
              <button
                type="button"
                onClick={() =>
                  onSendPrompt(
                    "请先浏览当前工作目录的结构，帮我总结这个项目的核心模块和近期改动。",
                  )
                }
                className="w-full text-left rounded-2xl border border-[#E6E4DD] bg-white hover:bg-[#FAF9F6] px-4 py-3 text-[13px] text-[#3D3A36] shadow-[0_1px_3px_rgba(31,30,29,0.03)] transition cursor-pointer"
              >
                浏览当前项目结构并总结核心模块
              </button>
            </div>
          )}

          {/* Quiet bottom links */}
          <div className="mt-4 flex items-center justify-center gap-4 text-[12px] text-[#8E8A82]">
            <button
              type="button"
              onClick={onOpenSettings}
              className="hover:text-[#1F1E1D] transition cursor-pointer"
            >
              网络、翻译与指纹设置
            </button>
            <span className="text-[#DCDAD2]">·</span>
            <button
              type="button"
              onClick={onOpenRawTerminal}
              className="inline-flex items-center gap-1 hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <span className="font-mono text-[11px] leading-none">&gt;_</span>
              打开终端
            </button>
          </div>
        </div>
      </div>
    )}
  </>);
}
