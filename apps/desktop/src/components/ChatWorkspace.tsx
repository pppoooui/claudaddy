import {invoke} from "@tauri-apps/api/core";
import {
  ArrowUp,
  FolderOpen,
  Monitor,
  Plus,
  Square
} from "lucide-react";
import {useEffect, useMemo, useRef, useState} from "react";
import type {ChatTodoItem} from "../types";
import { ChatContent } from "./ChatContent";
import type { ChatWorkspaceProps } from "./chatPresentation";
import { openWorkspaceWindow } from "./workspaceWindow";

const todoCacheKey = (profileId: string, targetLang: string, text: string) =>
  `${profileId}\u0000${targetLang}\u0000${text.trim()}`;

export function ChatWorkspace({
  profileId,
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
  translationMode,
  translationTargetLang,
  translatorReady,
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
  sessionTitle,
  activeSessionId,
  showComposer = true,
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
  const [queued, setQueued] = useState<string[]>([]);
  const [dispatching, setDispatching] = useState(false);
  const [startingVm, setStartingVm] = useState(false);
  const [directStep, setDirectStep] = useState(0);
  const [enablingDirect, setEnablingDirect] = useState(false);
  const [showDirMenu, setShowDirMenu] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const [todoTranslations, setTodoTranslations] = useState<Record<string, string>>({});
  const todoCache = useRef<Map<string, string>>(new Map());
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

  // Switching VM resets this VM-scoped draft, queue and display-translation cache.
  useEffect(() => {
    setInput("");
    setQueued([]);
    todoCache.current.clear();
    setTodoTranslations({});
  }, [profileId]);

  // Display-only translation for TodoWrite labels. The underlying TodoWrite JSON
  // and conversation context stay untouched; only the rendered copy is localized.
  useEffect(() => {
    if (!translatorReady || translationMode === "off" || todos.length === 0) return;
    const pending: string[] = [];
    const seen = new Set<string>();
    for (const todo of todos) {
      const text = todo.content.trim();
      if (!text) continue;
      const key = todoCacheKey(profileId, translationTargetLang, text);
      if (!todoCache.current.has(key) && !seen.has(text)) {
        seen.add(text);
        pending.push(text);
      }
    }
    if (pending.length === 0) return;

    let cancelled = false;
    void invoke<string[]>("translate_ui_texts", { profileId, texts: pending })
      .then((results) => {
        if (cancelled || !Array.isArray(results)) return;
        const additions: Record<string, string> = {};
        pending.forEach((text, index) => {
          const raw = results[index];
          const translated = typeof raw === "string" && raw.trim() ? raw : text;
          const key = todoCacheKey(profileId, translationTargetLang, text);
          todoCache.current.set(key, translated);
          additions[key] = translated;
        });
        if (todoCache.current.size > 400) {
          let remove = todoCache.current.size - 400;
          for (const key of todoCache.current.keys()) {
            if (remove-- <= 0) break;
            todoCache.current.delete(key);
          }
        }
        setTodoTranslations((prev) => ({ ...prev, ...additions }));
      })
      .catch(() => {
        // Keep the original labels visible; a later list update retries.
      });
    return () => {
      cancelled = true;
    };
  }, [todos, translationMode, translatorReady, profileId, translationTargetLang]);

  const displayTodos = useMemo<ChatTodoItem[]>(() => {
    if (translationMode === "off" || todos.length === 0) return todos;
    return todos.map((todo) => {
      const text = todo.content.trim();
      if (!text) return todo;
      const translated =
        todoTranslations[todoCacheKey(profileId, translationTargetLang, text)];
      if (!translated || translated.trim() === text) return todo;
      return translationMode === "zh_only"
        ? { ...todo, content: translated }
        : { ...todo, translated };
    });
  }, [todos, todoTranslations, translationMode, profileId, translationTargetLang]);

  // Drain the outbox once the current answer finishes.
  useEffect(() => {
    if (!loggedIn) {
      setQueued((prev) => (prev.length > 0 ? [] : prev));
      return;
    }
    if (streaming || dispatching || queued.length === 0) return;
    const [next, ...rest] = queued;
    setQueued(rest);
    setDispatching(true);
    void onSendPrompt(next)
      .catch((err) => onNotify(String(err), true))
      .finally(() => setDispatching(false));
  }, [loggedIn, streaming, dispatching, queued, onSendPrompt, onNotify]);

  const queueCurrentInput = () => {
    const text = input.trim();
    if (!text) return;
    if (!loggedIn) {
      onNotify("请先完成官方 Claude 账号登录", true);
      return;
    }
    setQueued((prev) => [...prev, text]);
    setInput("");
    onNotify(`已加入发送队列（当前共 ${queued.length + 1} 条）`);
  };

  const handleSubmit = async () => {
    const text = input.trim();
    if (!text) return;
    if (!loggedIn) {
      onNotify("请先完成官方 Claude 账号登录", true);
      return;
    }
    if (streaming) {
      queueCurrentInput();
      return;
    }
    const sent = await onSendPrompt(text);
    if (sent) {
      setInput("");
    }
  };

  const handleStop = async () => {
    setQueued([]);
    await onAbortChat();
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
      const started = !baseImageReady
        ? await onOneClickSetupAndStart()
        : await onStartVm();
      if (!started) return;
      // 启动后直接弹出独立的官方风格 Claude Code 工作区。
      void openWorkspaceWindow({
        profileId,
        profileName,
        dir: workingDir,
        sessionId: activeSessionId ?? null,
        sessionTitle: sessionTitle || null,
        model,
        permission: permissionMode,
      }).catch((err) => onNotify(`打开独立工作区失败: ${String(err)}`, true));
    } finally {
      setStartingVm(false);
    }
  };

  return (
    <div className="flex-1 min-h-0 flex flex-col bg-white">
      <ChatContent {...{
        profileName, workingDir, sharedDirs, vmRunning, vmStarting, baseImageReady, bundledAvailable,
        installingAll, installProgressText, fingerprintTimezone, staticProxyEnabled, installingClaude,
        installClaudeLog, loginInProgress, loginStatusText, items, todos: displayTodos, streamingText, streamingThinking,
        streaming, streamingLabel, onSendPrompt, onConfirmDirectNetwork, onInstallClaude, onStartOAuthLogin,
        onRefreshAgent, onSelectDir, onPickDir, onOpenNetworkSettings, onOpenSettings, onOpenRawTerminal,
        startingVm, directStep, setDirectStep, enablingDirect, setEnablingDirect, showDirMenu, setShowDirMenu,
        elapsedSec, scrollEndRef, networkLocked, directModeActive, activeDirName, agentReady, claudeInstalled,
        loggedIn, hasConversation, handleCopyCode, handleStartClick,
      }} />

      {/* Only a running, installed and logged-in VM gets the composer (Image 5). */}
      {loggedIn && showComposer && (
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
                  if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                  if (e.metaKey || e.ctrlKey) {
                    e.preventDefault();
                    void handleSubmit();
                    return;
                  }
                  if (!e.shiftKey) {
                    e.preventDefault();
                    void handleSubmit();
                  }
                }}
                placeholder={
                  streaming
                    ? "生成中：输入后按 Enter 或 ⌘/Ctrl+Enter 排入队列…"
                    : "描述任务或提出问题（Enter / ⌘·Ctrl+Enter 发送，Shift+Enter 换行）"
                }
                className="flex-1 resize-none bg-transparent text-[14px] leading-6 text-[#1F1E1D] placeholder:text-[#9B968E] focus:outline-none max-h-[180px] py-0.5 select-text"
              />

              {streaming ? (
                <div className="flex items-center gap-1.5 shrink-0 mb-0.5">
                  <button
                    type="button"
                    onClick={queueCurrentInput}
                    disabled={!input.trim()}
                    title="生成中：将当前输入加入发送队列"
                    className="h-8 rounded-full border border-[#DEDCD4] bg-white px-2.5 text-[11.5px] font-medium text-[#57544F] hover:bg-[#F5F4F0] transition cursor-pointer disabled:opacity-40"
                  >
                    排队
                  </button>
                  <button
                    type="button"
                    onClick={handleStop}
                    title="停止生成并清空队列"
                    className="w-8 h-8 rounded-full bg-[#1F1E1D] hover:bg-[#383633] text-white flex items-center justify-center transition cursor-pointer"
                  >
                    <Square className="w-3 h-3 fill-current" />
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => void handleSubmit()}
                  disabled={!input.trim()}
                  title="发送（⌘/Ctrl+Enter）"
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
                {queued.length > 0 && (
                  <span className="text-[11.5px] text-[#D97757] shrink-0">
                    {queued.length} 条排队中
                  </span>
                )}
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

                <div className="inline-flex items-center rounded-lg bg-[#F5F4F0] p-0.5">
                  {[
                    {
                      value: "acceptEdits",
                      label: "确认",
                      title: "文件修改自动通过，终端指令按 Claude Code 规则确认",
                    },
                    {
                      value: "auto",
                      label: "自动",
                      title: "自动通过工具调用，不再逐项确认",
                    },
                  ].map((mode) => (
                    <button
                      key={mode.value}
                      type="button"
                      onClick={() => onChangePermissionMode(mode.value)}
                      title={mode.title}
                      className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition cursor-pointer ${permissionMode === mode.value
                          ? "bg-white text-[#1F1E1D] shadow-2xs"
                          : "text-[#78746D] hover:text-[#1F1E1D]"
                        }`}
                    >
                      {mode.label}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
