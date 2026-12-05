import {
  ArrowUp,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  Mic,
  Paperclip,
  Plus,
  Square,
  X
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ChatDisplayItem, ChatTodoItem } from "../types";
import { formatElapsed, MarkdownBlock, TodoChecklistCard, ToolActionRow } from "./chatPresentation";

interface Props {
  items: ChatDisplayItem[];
  todos: ChatTodoItem[];
  streamingText: string;
  streamingThinking: string;
  streaming: boolean;
  streamingLabel: string;
  model: string;
  permissionMode: string;
  effort: string;
  sessionTitle: string;
  onChangeModel: (model: string) => void;
  onChangePermissionMode: (mode: string) => void;
  onChangeEffort: (effort: string) => void;
  onSendPrompt: (prompt: string, displayText?: string) => Promise<void>;
  onAbortChat: () => Promise<void>;
  onNotify: (message: string, isError?: boolean) => void;
  onPickDir: () => Promise<void>;
  onPickAttachment: () => Promise<{ name: string; guestPath: string } | null>;
}

export function OfficialChatView({
  items,
  todos,
  streamingText,
  streamingThinking,
  streaming,
  streamingLabel,
  model,
  permissionMode,
  effort,
  sessionTitle,
  onChangeModel,
  onChangePermissionMode,
  onChangeEffort,
  onSendPrompt,
  onAbortChat,
  onNotify,
  onPickDir,
  onPickAttachment,
}: Props) {
  const [input, setInput] = useState("");
  const [attachment, setAttachment] = useState<{ name: string; guestPath: string } | null>(null);
  const [queued, setQueued] = useState<Array<{ payload: string; display: string }>>([]);
  const [plusOpen, setPlusOpen] = useState(false);
  const [dispatching, setDispatching] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const scrollEndRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    scrollEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [items.length, streamingText, todos.length, streaming]);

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

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 160)}px`;
  }, [input]);

  useEffect(() => {
    if (streaming || dispatching || queued.length === 0) return;
    const [next, ...rest] = queued;
    setQueued(rest);
    setDispatching(true);
    void onSendPrompt(next.payload, next.display).finally(() => setDispatching(false));
  }, [streaming, dispatching, queued, onSendPrompt]);

  const compose = () => {
    const text = input.trim();
    if (!text && !attachment) return null;
    const payload = attachment
      ? `附件：${attachment.guestPath}\n\n${text || "请查看这个附件。"}`
      : text;
    const display = attachment
      ? `📎 ${attachment.name}${text ? `\n${text}` : ""}`
      : text;
    return { payload, display };
  };

  const queueInput = () => {
    const composed = compose();
    if (!composed) return;
    setQueued((prev) => [...prev, composed]);
    setInput("");
    setAttachment(null);
    onNotify(`已加入队列（${queued.length + 1} 条）`);
  };

  const submit = async () => {
    const composed = compose();
    if (!composed) return;
    if (streaming) {
      queueInput();
      return;
    }
    setInput("");
    setAttachment(null);
    await onSendPrompt(composed.payload, composed.display);
  };

  const handleStop = async () => {
    setQueued([]);
    await onAbortChat();
  };

  return (
    <div className="flex-1 min-h-0 flex flex-col bg-[#FCFCFB]">
      <div className="flex-1 min-h-0 overflow-y-auto">
        <div className="w-full px-14 py-7 space-y-5">
          {items.length === 0 && !streaming && (
            <div className="pt-[12vh] text-center">
              <div className="text-[24px] font-semibold tracking-tight text-[#1F1E1D]">
                今天想做什么？
              </div>
              <div className="mt-2 text-[13px] text-[#8A8A86]">
                {sessionTitle || "新建工作会话"} · 从左侧选择项目，或直接描述任务
              </div>
            </div>
          )}

          {items.map((item) => {
            if (item.role === "user") {
              return (
                <div key={item.id} className="flex justify-end">
                  <div className="max-w-[82%] rounded-2xl border border-[#E8E8E6] bg-[#F4F4F3] px-4 py-2.5 text-[15px] leading-relaxed text-[#1F1E1D] whitespace-pre-wrap break-words select-text">
                    {item.text}
                  </div>
                </div>
              );
            }
            if (item.kind === "tool") {
              if (item.tool_name === "TodoWrite") return null;
              return <ToolActionRow key={item.id} item={item} variant="official" />;
            }
            if (item.kind === "thinking") {
              return (
                <details
                  key={item.id}
                  className="rounded-xl border border-[#E8E8E6] bg-[#FAFAF9] px-3.5 py-2 text-[13px] text-[#78746D]"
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
                  className="rounded-xl border border-[#F5D0D0] bg-[#FDF6F6] px-3.5 py-2.5 text-[13.5px] text-[#B42318] whitespace-pre-wrap"
                >
                  {item.text}
                </div>
              );
            }
            return (
              <MarkdownBlock
                key={item.id}
                content={item.text || ""}
                variant="official"
                onCopy={(text) => {
                  navigator.clipboard?.writeText(text).then(() => onNotify("已复制到剪贴板")).catch(() => { });
                }}
              />
            );
          })}

          {streaming && streamingThinking && (
            <div className="rounded-xl border border-[#E8E8E6] bg-[#FAFAF9] px-3.5 py-2 text-[13px] text-[#78746D] whitespace-pre-wrap">
              {streamingThinking}
            </div>
          )}

          {streaming && streamingText && (
            <MarkdownBlock
              content={streamingText}
              variant="official"
              onCopy={(text) => {
                navigator.clipboard?.writeText(text).then(() => onNotify("已复制到剪贴板")).catch(() => { });
              }}
            />
          )}

          <div id="official-todo">
            <TodoChecklistCard todos={todos} variant="official" />
          </div>

          {streaming && (
            <div className="flex items-center gap-2 pt-1 text-[14px] text-[#6B6862]">
              <span className="inline-flex items-center gap-0.5 text-[#D97757]">
                <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] animate-bounce [animation-delay:-0.2s]" />
                <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] animate-bounce [animation-delay:-0.1s]" />
                <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] animate-bounce" />
              </span>
              <span className="truncate">{streamingLabel || "正在思考与处理…"}</span>
              <span className="font-mono text-[12px] text-[#8A8A86] shrink-0">
                {formatElapsed(elapsedSec)}
              </span>
              <ChevronRight className="w-3.5 h-3.5 text-[#B5B0A6] shrink-0" />
            </div>
          )}

          {queued.length > 0 && (
            <div className="text-[11.5px] text-[#8A8A86]">
              {queued.length} 条排队中
            </div>
          )}

          <div ref={scrollEndRef} className="h-6" />
        </div>
      </div>

      <div className="shrink-0 bg-[#FCFCFB] px-14 pb-2.5 pt-1.5">
        <div className="w-full">
          <div className="rounded-[16px] border border-[#D1D1D0] bg-white px-3.5 py-2.5 shadow-[0_1px_3px_rgba(0,0,0,0.03)] focus-within:border-[#0EA5E9] transition">
            {attachment && (
              <div className="mb-2 inline-flex max-w-full items-center gap-1.5 rounded-lg bg-[#F0EFEC] px-2 py-1 text-[11.5px] text-[#57544F]">
                <Paperclip className="w-3.5 h-3.5 text-[#6B6862] shrink-0" />
                <span className="truncate max-w-[320px]">{attachment.name}</span>
                <button
                  type="button"
                  onClick={() => setAttachment(null)}
                  title="移除附件"
                  className="p-0.5 rounded text-[#8A8A86] hover:text-[#1F1E1D] cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
            <div className="flex items-end gap-2.5">
            <div className="relative shrink-0 mb-0.5">
              <button
                type="button"
                onClick={() => setPlusOpen((value) => !value)}
                title="添加附件或选择目录"
                className="p-1.5 rounded-full text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <Plus className="w-4 h-4" />
              </button>
              {plusOpen && (
                <div className="absolute bottom-full left-0 mb-2 z-30 w-56 rounded-xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl">
                  <button
                    type="button"
                    onClick={async () => {
                      setPlusOpen(false);
                      const picked = await onPickAttachment();
                      if (picked) setAttachment(picked);
                    }}
                    className="w-full flex items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] text-[#3D3A36] hover:bg-[#F0EFEC] cursor-pointer"
                  >
                    <Paperclip className="w-4 h-4 text-[#6B6862]" />
                    添加图片 / 文件
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setPlusOpen(false);
                      void onPickDir();
                    }}
                    className="w-full flex items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] text-[#3D3A36] hover:bg-[#F0EFEC] cursor-pointer"
                  >
                    <FolderOpen className="w-4 h-4 text-[#6B6862]" />
                    选择工作目录
                  </button>
                </div>
              )}
            </div>
            <textarea
              ref={textareaRef}
              rows={1}
              value={input}
              onChange={(event) => setInput(event.target.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
                if (event.metaKey || event.ctrlKey) {
                  event.preventDefault();
                  void submit();
                  return;
                }
                if (!event.shiftKey) {
                  event.preventDefault();
                  void submit();
                }
              }}
              placeholder={
                streaming
                  ? "按 Ctrl+Enter 排入队列"
                  : "描述任务或提出问题（Enter 发送，Shift+Enter 换行）"
              }
              className="flex-1 resize-none bg-transparent text-[15px] leading-6 text-[#1F1E1D] placeholder:text-[#9B968E] focus:outline-none max-h-[160px] py-0.5 select-text"
            />
            <div className="flex items-center gap-1.5 shrink-0 mb-0.5">
              {streaming ? (
                <>
                  <span className="text-[11px] text-[#8A8A86]">Ctrl+Enter 排队</span>
                  <button
                    type="button"
                    onClick={() => void handleStop()}
                    title="停止生成"
                    className="w-8 h-8 rounded-full bg-[#1F1E1D] hover:bg-[#383633] text-white flex items-center justify-center transition cursor-pointer"
                  >
                    <Square className="w-3 h-3 fill-current" />
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  onClick={() => void submit()}
                  disabled={!input.trim() && !attachment}
                  title="发送"
                  className="w-8 h-8 rounded-full bg-[#0EA5E9] hover:bg-[#0284C7] text-white flex items-center justify-center transition cursor-pointer disabled:opacity-35"
                >
                  <ArrowUp className="w-4 h-4 stroke-[2.5]" />
                </button>
              )}
              <button
                type="button"
                title="语音输入暂未启用"
                disabled
                className="w-8 h-8 rounded-full text-[#9B968E] flex items-center justify-center cursor-default"
              >
                <Mic className="w-4 h-4" />
              </button>
            </div>
            </div>
          </div>

          <div className="mt-1.5 px-1 flex items-center justify-end text-[12.5px] text-[#8A8A86]">
            <div className="flex items-center gap-4 shrink-0">
              {queued.length > 0 && (
                <span className="text-[#0EA5E9] shrink-0">{queued.length} 条排队中</span>
              )}
              <label className="inline-flex items-center gap-0.5 cursor-pointer hover:text-[#1F1E1D]">
                <select
                  value={model}
                  onChange={(event) => onChangeModel(event.target.value)}
                  className="appearance-none bg-transparent text-[12.5px] text-[#57544F] focus:outline-none cursor-pointer"
                >
                  <option value="auto">默认模型</option>
                  <option value="opus">Opus</option>
                  <option value="sonnet">Sonnet</option>
                  <option value="haiku">Haiku</option>
                </select>
                <ChevronDown className="w-3 h-3 text-[#8A8A86]" />
              </label>
              <label className="inline-flex items-center gap-0.5 cursor-pointer hover:text-[#1F1E1D]">
                <select
                  value={effort}
                  onChange={(event) => onChangeEffort(event.target.value)}
                  className="appearance-none bg-transparent text-[12.5px] text-[#57544F] focus:outline-none cursor-pointer"
                >
                  <option value="auto">自动</option>
                  <option value="low">低</option>
                  <option value="medium">中</option>
                  <option value="high">高</option>
                  <option value="xhigh">超高</option>
                  <option value="max">最大</option>
                </select>
                <ChevronDown className="w-3 h-3 text-[#8A8A86]" />
              </label>
              <label className="inline-flex items-center gap-0.5 cursor-pointer hover:text-[#1F1E1D]">
                <select
                  value={permissionMode}
                  onChange={(event) => onChangePermissionMode(event.target.value)}
                  className="appearance-none bg-transparent text-[12.5px] text-[#57544F] focus:outline-none cursor-pointer"
                >
                  <option value="acceptEdits">确认</option>
                  <option value="auto">自动</option>
                  <option value="plan">仅规划</option>
                </select>
                <ChevronDown className="w-3 h-3 text-[#8A8A86]" />
              </label>
              <span className={`w-3 h-3 rounded-full border ${streaming ? "border-[#D97757] border-t-transparent animate-spin" : "border-[#D1D1D0]"}`} />
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
