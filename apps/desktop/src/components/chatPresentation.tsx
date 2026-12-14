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
  onSendPrompt: (prompt: string, original?: string) => Promise<boolean>;
  onAbortChat: () => Promise<void>;
  onStartVm: () => Promise<boolean>;
  onOneClickSetupAndStart: () => Promise<boolean>;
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
    <div className={`space-y-2.5 leading-[1.68] text-[#1F1E1D] select-text ${official ? "text-[15px]" : "text-[14.5px]"}`}>
      {segments.map((seg, idx) => {
        if (seg.type === "code") {
          return (
            <div
              key={idx}
              className={`rounded-xl border overflow-hidden my-2 ${official ? "border-[#E8E8E6] bg-[#FBFBFA]" : "border-[#E6E4DD] bg-[#FAF9F6]"}`}
            >
              <div className={`flex items-center justify-between px-3.5 py-1.5 border-b text-[11.5px] text-[#78746D] ${official ? "border-[#E8E8E6] bg-[#F3F3F1]" : "border-[#ECEAE3] bg-[#F5F4F0]"}`}>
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
              const orderedMatch = official ? trimmed.match(/^(\d+\.)\s+(.*)$/) : null;
              if (orderedMatch) {
                return (
                  <div key={lIdx} className="flex items-start gap-2 pl-1">
                    <span className="text-[#8A8A86] tabular-nums select-none shrink-0">{orderedMatch[1]}</span>
                    <div className="flex-1 min-w-0">
                      {renderInlineMarkdown(orderedMatch[2])}
                    </div>
                  </div>
                );
              }
              if (official && trimmed.startsWith("> ")) {
                return (
                  <blockquote
                    key={lIdx}
                    className="border-l-2 border-[#E8E8E6] pl-3 text-[#5C5A55]"
                  >
                    {renderInlineMarkdown(trimmed.slice(2))}
                  </blockquote>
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

function splitToolActionParts(label: string): { verb: string; target: string } {
  const match = label.match(/^(已建立|已编辑|已读取|已检索|已调用工具|已调用|已写入)\s+(.+)$/);
  if (match) {
    return { verb: match[1], target: match[2] };
  }
  return { verb: label, target: "" };
}

function renderToolDetailBlock(detail: string) {
  const isDiff =
    detail.includes("--- 原内容 ---") ||
    detail.includes("+++ 新内容 +++") ||
    detail.includes("· 原内容 ---");
  if (!isDiff) {
    return (
      <pre className="whitespace-pre-wrap break-words font-mono text-[11.5px] leading-relaxed text-[#3D3B37] bg-[#FBFBFA] rounded-lg border border-[#E8E8E6] px-2.5 py-2 max-h-72 overflow-y-auto">
        {detail}
      </pre>
    );
  }
  const lines = detail.split("\n");
  let mode: "neutral" | "removed" | "added" = "neutral";
  return (
    <div className="font-mono text-[11.5px] leading-relaxed bg-[#FBFBFA] rounded-lg border border-[#E8E8E6] py-1.5 max-h-72 overflow-y-auto">
      {lines.map((line, i) => {
        if (line.startsWith("--- ") && line.endsWith(" ---")) {
          mode = "removed";
          return (
            <div key={i} className="px-2.5 py-0.5 text-[10.5px] text-[#9A9893] bg-[#F3F3F1] mt-1 first:mt-0">
              {line}
            </div>
          );
        }
        if (line.startsWith("+++ ") && line.endsWith(" +++")) {
          mode = "added";
          return (
            <div key={i} className="px-2.5 py-0.5 text-[10.5px] text-[#9A9893] bg-[#F3F3F1] mt-1">
              {line}
            </div>
          );
        }
        if (line.startsWith("路径：")) {
          mode = "neutral";
          return (
            <div key={i} className="px-2.5 py-0.5 text-[#6E6B65]">
              {line}
            </div>
          );
        }
        const rowClass =
          mode === "removed"
            ? "bg-[#FEF2F2] text-[#991B1B]"
            : mode === "added"
              ? "bg-[#F0FDF4] text-[#166534]"
              : "text-[#3D3B37]";
        const prefix = mode === "removed" ? "- " : mode === "added" ? "+ " : "  ";
        return (
          <div key={i} className={`px-2.5 whitespace-pre-wrap break-words ${rowClass}`}>
            <span className="select-none opacity-60">{prefix}</span>
            {line}
          </div>
        );
      })}
    </div>
  );
}

export function OfficialToolGroupRow({
  items,
  onCopy,
}: {
  items: ChatDisplayItem[];
  onCopy?: (text: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const hasDetails = items.some((item) => Boolean(item.detail || item.result_preview));
  const totalAdded = items.reduce((sum, item) => sum + (typeof item.added === "number" ? item.added : 0), 0);
  const totalRemoved = items.reduce((sum, item) => sum + (typeof item.removed === "number" ? item.removed : 0), 0);
  const anyRunning = items.some((item) => !item.done);
  const anyError = items.some((item) => Boolean(item.is_error));

  const summarySegments = useMemo(() => {
    const segments: Array<{ verb: string; target: string }> = [];
    let bashCount = 0;
    const flushBash = () => {
      if (bashCount > 0) {
        segments.push({ verb: `已执行 ${bashCount} 个指令`, target: "" });
        bashCount = 0;
      }
    };
    for (const item of items) {
      if (item.tool_name === "Bash") {
        bashCount += countShellCommands(item.detail ?? "");
      } else {
        flushBash();
        segments.push(splitToolActionParts(toolSummaryLabel(item)));
      }
    }
    flushBash();
    return segments;
  }, [items]);

  return (
    <div className="my-0.5">
      <button
        type="button"
        onClick={() => hasDetails && setExpanded((v) => !v)}
        aria-expanded={hasDetails ? expanded : undefined}
        className={`inline-flex max-w-full flex-wrap items-center gap-x-1.5 gap-y-0.5 py-0.5 text-left text-[14px] leading-[1.5] transition ${
          anyError ? "text-[#B42318]" : "text-[#787570]"
        } ${hasDetails ? "cursor-pointer hover:text-[#1F1E1D]" : "cursor-default"}`}
      >
        <span className="inline-flex flex-wrap items-baseline gap-x-1">
          {summarySegments.map((seg, index) => (
            <span key={index} className="inline-flex items-baseline gap-1">
              {index > 0 && <span className="text-[#8A8A86] -ml-1 mr-0.5">,</span>}
              <span className={anyError ? "text-[#B42318]" : "text-[#787570]"}>{seg.verb}</span>
              {seg.target && (
                <span className={anyError ? "text-[#B42318] font-medium" : "text-[#2D2B28]"}>
                  {seg.target}
                </span>
              )}
            </span>
          ))}
        </span>
        {totalAdded > 0 && (
          <span className="font-mono text-[13px] font-medium text-[#16803C] shrink-0">
            +{totalAdded}
          </span>
        )}
        {totalRemoved > 0 && (
          <span className="font-mono text-[13px] font-medium text-[#DC2626] shrink-0">
            -{totalRemoved}
          </span>
        )}
        {anyRunning && (
          <span className="inline-block h-1.5 w-1.5 rounded-full bg-[#0EA5E9] animate-pulse shrink-0" />
        )}
        {anyError && (
          <span className="text-[11.5px] text-[#DC2626] shrink-0">(异常)</span>
        )}
        {hasDetails &&
          (expanded ? (
            <ChevronDown className="w-3.5 h-3.5 text-[#9A9893] shrink-0" />
          ) : (
            <ChevronRight className="w-3.5 h-3.5 text-[#9A9893] shrink-0" />
          ))}
      </button>

      {expanded && hasDetails && (
        <div className="mt-1.5 rounded-xl border border-[#E8E8E6] bg-white divide-y divide-[#F0F0EE] overflow-hidden select-text">
          {items.map((item) => {
            const parts = splitToolActionParts(toolSummaryLabel(item));
            const copyPayload = [item.detail, item.result_preview].filter(Boolean).join("\n\n");
            return (
              <div key={item.id} className="px-3.5 py-2.5 text-[12px] text-[#57544F]">
                <div className="flex items-center gap-2 mb-1.5">
                  <span className="text-[#787570]">{parts.verb}</span>
                  {parts.target && (
                    <span className="font-medium text-[#1F1E1D] truncate">{parts.target}</span>
                  )}
                  {typeof item.added === "number" && item.added > 0 && (
                    <span className="font-mono text-[11.5px] text-[#16803C]">+{item.added}</span>
                  )}
                  {typeof item.removed === "number" && item.removed > 0 && (
                    <span className="font-mono text-[11.5px] text-[#DC2626]">-{item.removed}</span>
                  )}
                  {item.is_error && (
                    <span className="text-[11px] text-[#DC2626]">(异常)</span>
                  )}
                  {onCopy && copyPayload && (
                    <button
                      type="button"
                      onClick={() => onCopy(copyPayload)}
                      className="ml-auto inline-flex items-center gap-1 text-[11px] text-[#8A8A86] hover:text-[#1F1E1D] cursor-pointer shrink-0"
                    >
                      <Copy className="w-3 h-3" />
                      复制
                    </button>
                  )}
                </div>
                {item.detail && renderToolDetailBlock(item.detail)}
                {item.result_preview && (
                  <pre className="mt-1.5 whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-[#6E6B65] bg-[#FCFCFB] rounded-lg border border-[#E8E8E6]/80 px-2.5 py-2 max-h-56 overflow-y-auto">
                    {item.result_preview}
                  </pre>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function ToolActionRow({ item, variant = "warm" }: { item: ChatDisplayItem; variant?: "warm" | "official" }) {
  const [expanded, setExpanded] = useState(false);
  const hasDetails = Boolean(item.detail || item.result_preview);
  const official = variant === "official";

  if (official) {
    return <OfficialToolGroupRow items={[item]} />;
  }

  return (
    <div className="my-1">
      <button
        type="button"
        onClick={() => hasDetails && setExpanded((v) => !v)}
        aria-expanded={hasDetails ? expanded : undefined}
        className={`flex w-full items-center gap-2 rounded-lg border px-3 py-1.5 text-left text-[12.5px] transition ${item.is_error
          ? "border-[#F5D0D0] bg-[#FDF6F6] text-[#B42318]"
          : "border-[#ECEAE3] bg-[#F7F6F2] text-[#6B6862]"
        } ${hasDetails ? "cursor-pointer hover:bg-[#F2F0EA]" : "cursor-default"}`}
      >
        <span className="truncate">{toolSummaryLabel(item)}</span>
        {typeof item.added === "number" && item.added > 0 && (
          <span className="font-mono font-medium shrink-0 text-[11.5px] text-[#1D7A4C]">
            +{item.added}
          </span>
        )}
        {typeof item.removed === "number" && item.removed > 0 && (
          <span className="font-mono font-medium shrink-0 text-[11.5px] text-[#C93B2B]">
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
            <ChevronDown className="ml-auto shrink-0 w-3.5 h-3.5 text-[#9B968E]" />
          ) : (
            <ChevronRight className="ml-auto shrink-0 w-3.5 h-3.5 text-[#9B968E]" />
          ))}
      </button>

      {expanded && hasDetails && (
        <div className="mt-1.5 rounded-lg border border-[#EAE8E1] bg-[#FAF9F6] px-3 py-2.5 text-[11.5px] text-[#57544F] select-text">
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
      ? "my-3.5 rounded-[14px] border border-[#E8E8E6] bg-white px-5 py-4 space-y-2.5"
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
          <div key={idx} className={`flex items-start gap-2.5 ${official ? "text-[14.5px]" : "text-[13.5px]"}`}>
            {done ? (
              <span className={`${official ? "mt-[3px] bg-[#8E8C87]" : "mt-0.5 bg-[#1D7A4C]"} w-4 h-4 rounded-full text-white flex items-center justify-center shrink-0`}>
                <Check className="w-2.5 h-2.5 stroke-[3]" />
              </span>
            ) : active ? (
              official
                ? <span className="mt-[3px] w-4 h-4 rounded-full border-[1.75px] border-[#4A4844] shrink-0" />
                : <span className="mt-0.5 w-4 h-4 rounded-full bg-[#D97757] shrink-0" />
            ) : (
              <span className={`${official ? "mt-[3px] border-[1.5px] border-[#B5B2AC]" : "mt-0.5 border border-[#B5B0A6]"} w-4 h-4 rounded-full border-dashed shrink-0`} />
            )}
            <div className="min-w-0 flex-1">
              <div
                className={`whitespace-pre-wrap break-words ${official ? "text-[14.5px] leading-[1.5]" : ""} ${done
                    ? (official ? "text-[#8E8C87]" : "text-[#8E8A82]")
                    : active
                      ? "text-[#1F1E1D] font-semibold"
                      : (official ? "text-[#6E6B65]" : "text-[#6B6862]")
                  }`}
              >
                {t.content}
              </div>
              {t.translated && (
                <div className={`mt-0.5 whitespace-pre-wrap break-words leading-relaxed ${official ? "text-[12.5px] text-[#8A8A86]" : "text-[12px] text-[#8E8A82]"}`}>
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

