import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy
} from "lucide-react";
import { useMemo, useState } from "react";
import type {
  ChatDisplayItem,
  ChatTodoItem,
  TranslationMode,
  VmAgentStatus,
} from "../types";

export interface ChatWorkspaceProps {
  profileId: string;
  profileName: string;
  workingDir: string | null;
  sharedDirs: string[];
  vmRunning: boolean;
  vmStarting?: boolean;
  baseImageReady: boolean;
  bundledAvailable: boolean;
  installingAll: boolean;
  installProgressText: string | null;
  fingerprintTimezone: string;
  staticProxyEnabled: boolean;
  killSwitch: boolean;
  translationMode: TranslationMode;
  translationTargetLang: string;
  translatorReady: boolean;
  agentStatus: VmAgentStatus | null;
  installingClaude: boolean;
  installClaudeLog: string | null;
  loginInProgress: boolean;
  loginStatusText: string | null;
  sessionTitle: string;
  activeSessionId?: string | null;
  showComposer?: boolean;
  items: ChatDisplayItem[];
  todos: ChatTodoItem[];
  streamingText: string;
  streamingThinking: string;
  streaming: boolean;
  streamingLabel: string;
  model: string;
  permissionMode: string;
  onChangeModel: (model: string) => void;
  onChangePermissionMode: (mode: string) => void;
  onSendPrompt: (prompt: string, original?: string) => Promise<void>;
  onAbortChat: () => Promise<void>;
  onStartVm: () => Promise<void>;
  onOneClickSetupAndStart: () => Promise<void>;
  onConfirmDirectNetwork: () => Promise<void>;
  onInstallClaude: (update?: boolean) => Promise<void>;
  onStartOAuthLogin: (method: "claudeai" | "console") => Promise<void>;
  onRefreshAgent: () => Promise<void>;
  onSelectDir: (dir: string) => void;
  onPickDir: () => Promise<void>;
  onOpenNetworkSettings: () => void;
  onOpenSettings: () => void;
  onOpenRawTerminal: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
}

export function PixelMascot() {
  return (
    <svg
      width="34"
      height="24"
      viewBox="0 0 34 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
    >
      <rect x="4" y="2" width="26" height="15" rx="1.5" fill="#D97757" />
      <rect x="0.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="29.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="6" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="11" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="19.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="24.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="8.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
      <rect x="22.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
    </svg>
  );
}

export function formatElapsed(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  if (m > 0) return `${m}分 ${s}秒`;
  return `${s}秒`;
}

export function renderInlineMarkdown(text: string): React.ReactNode[] {
  // Split inline code (`...`) and bold (**...**) cleanly without unsafe HTML injection
  const tokens = text.split(/(`[^`]+`|\*\*[^*]+\*\*)/g);
  return tokens.map((tok, i) => {
    if (tok.startsWith("`") && tok.endsWith("`") && tok.length >= 2) {
      return (
        <code
          key={i}
          className="rounded-md bg-[#F3F2EC] px-1.5 py-0.5 font-mono text-[12.5px] text-[#1F1E1D]"
        >
          {tok.slice(1, -1)}
        </code>
      );
    }
    if (tok.startsWith("**") && tok.endsWith("**") && tok.length >= 4) {
      return (
        <strong key={i} className="font-semibold text-[#1F1E1D]">
          {tok.slice(2, -2)}
        </strong>
      );
    }
    return <span key={i}>{tok}</span>;
  });
}

export function MarkdownBlock({
  content,
  onCopy,
  variant = "warm",
}: {
  content: string;
  onCopy: (text: string) => void;
  variant?: "warm" | "official";
}) {
  const official = variant === "official";
  const segments = useMemo(() => {
    const out: Array<{ type: "text" | "code"; lang?: string; body: string }> =
      [];
    const re = /```([a-zA-Z0-9_+-]*)\n?([\s\S]*?)```/g;
    let last = 0;
    let m: RegExpExecArray | null;
    while ((m = re.exec(content)) !== null) {
      if (m.index > last) {
        out.push({ type: "text", body: content.slice(last, m.index) });
      }
      out.push({ type: "code", lang: m[1] || "", body: m[2] });
      last = m.index + m[0].length;
    }
    if (last < content.length) {
      out.push({ type: "text", body: content.slice(last) });
    }
    return out;
  }, [content]);

  return (
    <div className={`space-y-2.5 leading-[1.7] text-[#1F1E1D] select-text ${official ? "text-[15.5px]" : "text-[14.5px]"}`}>
      {segments.map((seg, idx) => {
        if (seg.type === "code") {
          return (
            <div
              key={idx}
              className={`rounded-xl border overflow-hidden my-2 ${official ? "border-[#E8E8E6] bg-[#F7F7F5]" : "border-[#E6E4DD] bg-[#FAF9F6]"}`}
            >
              <div className={`flex items-center justify-between px-3 py-1.5 border-b text-[11px] text-[#78746D] ${official ? "border-[#E8E8E6] bg-[#F0EFEC]" : "border-[#ECEAE3] bg-[#F5F4F0]"}`}>
                <span className="font-mono">{seg.lang || "code"}</span>
                <button
                  type="button"
                  onClick={() => onCopy(seg.body)}
                  className="inline-flex items-center gap-1 hover:text-[#1F1E1D] cursor-pointer"
                >
                  <Copy className="w-3 h-3" />
                  复制
                </button>
              </div>
              <pre className="p-3.5 overflow-x-auto font-mono text-[12.5px] leading-relaxed text-[#1F1E1D]">
                <code>{seg.body.replace(/\n$/, "")}</code>
              </pre>
            </div>
          );
        }

        const lines = seg.body.split("\n");
        return (
          <div key={idx} className="space-y-1.5">
            {lines.map((line, lIdx) => {
              const trimmed = line.trim();
              if (!trimmed) return null;
              if (trimmed.startsWith("### ")) {
                return (
                  <h4
                    key={lIdx}
                    className="text-[14.5px] font-semibold text-[#1F1E1D] pt-1"
                  >
                    {renderInlineMarkdown(trimmed.slice(4))}
                  </h4>
                );
              }
              if (trimmed.startsWith("## ")) {
                return (
                  <h3
                    key={lIdx}
                    className="text-[15.5px] font-semibold text-[#1F1E1D] pt-1.5"
                  >
                    {renderInlineMarkdown(trimmed.slice(3))}
                  </h3>
                );
              }
              if (trimmed.startsWith("# ")) {
                return (
                  <h2
                    key={lIdx}
                    className="text-[16.5px] font-semibold text-[#1F1E1D] pt-2"
                  >
                    {renderInlineMarkdown(trimmed.slice(2))}
                  </h2>
                );
              }
              if (/^[-*•]\s+/.test(trimmed)) {
                return (
                  <div key={lIdx} className="flex items-start gap-2 pl-1">
                    <span className="text-[#8E8A82] mt-0.5 select-none">•</span>
                    <div className="flex-1 min-w-0">
                      {renderInlineMarkdown(trimmed.replace(/^[-*•]\s+/, ""))}
                    </div>
                  </div>
                );
              }
              return (
                <p key={lIdx} className="whitespace-pre-wrap break-words">
                  {renderInlineMarkdown(line)}
                </p>
              );
            })}
          </div>
        );
      })}
    </div>
  );
}

function countShellCommands(command: string): number {
  const parts = command
    .split(/\n|&&|\|\||;/)
    .map((part) => part.trim())
    .filter(Boolean);
  return Math.max(1, parts.length);
}

function toolSummaryLabel(item: ChatDisplayItem): string {
  if (item.tool_name === "Bash") {
    return `已执行 ${countShellCommands(item.detail ?? "")} 个指令`;
  }
  return item.label || item.tool_name || "工具调用";
}

export function ToolActionRow({ item, variant = "warm" }: { item: ChatDisplayItem; variant?: "warm" | "official" }) {
  const [expanded, setExpanded] = useState(false);
  const hasDetails = Boolean(item.detail || item.result_preview);
  const official = variant === "official";

  return (
    <div className={official ? "my-0.5" : "my-1"}>
      <button
        type="button"
        onClick={() => hasDetails && setExpanded((v) => !v)}
        aria-expanded={hasDetails ? expanded : undefined}
        className={official
          ? `flex w-full items-center gap-2 rounded-md px-0 py-1 text-left text-[14.5px] text-[#57544F] transition ${item.is_error ? "text-[#B42318]" : ""
            } ${hasDetails ? "cursor-pointer hover:text-[#1F1E1D]" : "cursor-default"}`
          : `flex w-full items-center gap-2 rounded-lg border px-3 py-1.5 text-left text-[12.5px] transition ${item.is_error
            ? "border-[#F5D0D0] bg-[#FDF6F6] text-[#B42318]"
            : "border-[#ECEAE3] bg-[#F7F6F2] text-[#6B6862]"
          } ${hasDetails ? "cursor-pointer hover:bg-[#F2F0EA]" : "cursor-default"}`}
      >
        <span className="truncate">{toolSummaryLabel(item)}</span>
        {typeof item.added === "number" && item.added > 0 && (
          <span className={`font-mono font-medium shrink-0 ${official ? "text-[12.5px]" : "text-[11.5px]"} text-[#1D7A4C]`}>
            +{item.added}
          </span>
        )}
        {typeof item.removed === "number" && item.removed > 0 && (
          <span className={`font-mono font-medium shrink-0 ${official ? "text-[12.5px]" : "text-[11.5px]"} text-[#C93B2B]`}>
            -{item.removed}
          </span>
        )}
        {!item.done && (
          <span className="inline-block h-1.5 w-1.5 rounded-full bg-[#D97757] animate-pulse shrink-0" />
        )}
        {item.is_error && (
          <span className="text-[11px] text-[#C93B2B] shrink-0">(异常)</span>
        )}
        {hasDetails &&
          (expanded ? (
            <ChevronDown className={`ml-auto shrink-0 ${official ? "w-4 h-4" : "w-3.5 h-3.5"} text-[#9B968E]`} />
          ) : (
            <ChevronRight className={`ml-auto shrink-0 ${official ? "w-4 h-4" : "w-3.5 h-3.5"} text-[#9B968E]`} />
          ))}
      </button>

      {expanded && hasDetails && (
        <div className={official
          ? "mt-1.5 rounded-lg border border-[#E8E8E6] bg-[#FAFAF9] px-3 py-2.5 text-[12px] text-[#57544F] select-text"
          : "mt-1.5 rounded-lg border border-[#EAE8E1] bg-[#FAF9F6] px-3 py-2.5 text-[11.5px] text-[#57544F] select-text"}>
          {item.detail && (
            <pre className="whitespace-pre-wrap break-words font-mono leading-relaxed max-h-80 overflow-y-auto">
              {item.detail}
            </pre>
          )}
          {item.result_preview && (
            <pre className="mt-2 border-t border-[#ECEAE3] pt-2 whitespace-pre-wrap break-words font-mono text-[11px] text-[#78746D] max-h-60 overflow-y-auto">
              {item.result_preview}
            </pre>
          )}
        </div>
      )}
    </div>
  );
}

export function TodoChecklistCard({ todos, variant = "warm" }: { todos: ChatTodoItem[]; variant?: "warm" | "official" }) {
  if (todos.length === 0) return null;
  const completedCount = todos.filter((t) => t.status === "completed").length;
  const official = variant === "official";
  return (
    <div className={official
      ? "my-3 rounded-xl border border-[#E8E8E6] bg-white px-4 py-4 space-y-2.5"
      : "my-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3.5 shadow-[0_1px_4px_rgba(31,30,29,0.03)] space-y-2"}>
      {!official && (
        <div className="flex items-center justify-between pb-1.5 border-b border-[#F2F0EA]">
          <span className="text-[12px] font-medium text-[#57544F]">任务进度</span>
          <span className="text-[11px] font-mono text-[#9B968E]">
            {completedCount}/{todos.length}
          </span>
        </div>
      )}
      {todos.map((t, idx) => {
        const done = t.status === "completed";
        const active = t.status === "in_progress";
        return (
          <div key={idx} className={`flex items-start gap-2.5 ${official ? "text-[15px]" : "text-[13.5px]"}`}>
            {done ? (
              <span className={`mt-0.5 w-4 h-4 rounded-full text-white flex items-center justify-center shrink-0 ${official ? "bg-[#8A8A86]" : "bg-[#1D7A4C]"}`}>
                <Check className="w-2.5 h-2.5 stroke-[3]" />
              </span>
            ) : active ? (
              official
                ? <span className="mt-0.5 w-4 h-4 rounded-full border-[1.6px] border-[#6B6862] shrink-0" />
                : <span className="mt-0.5 w-4 h-4 rounded-full bg-[#D97757] shrink-0" />
            ) : (
              <span className="mt-0.5 w-4 h-4 rounded-full border border-dashed border-[#B5B0A6] shrink-0" />
            )}
            <div className="min-w-0 flex-1">
              <div
                className={`whitespace-pre-wrap break-words ${official ? "text-[15px] leading-[1.55]" : ""} ${done
                    ? "text-[#8E8A82]"
                    : active
                      ? "text-[#1F1E1D] font-semibold"
                      : "text-[#6B6862]"
                  }`}
              >
                {t.content}
              </div>
              {t.translated && (
                <div className="mt-0.5 whitespace-pre-wrap break-words text-[12px] leading-relaxed text-[#8E8A82]">
                  {t.translated}
                </div>
              )}
            </div>
          </div>
        );
      })}
    </div>
  );
}

