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
  VmAgentStatus,
} from "../types";

export interface ChatWorkspaceProps {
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
  agentStatus: VmAgentStatus | null;
  installingClaude: boolean;
  installClaudeLog: string | null;
  loginInProgress: boolean;
  loginStatusText: string | null;
  sessionTitle: string;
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
  onSendPrompt: (prompt: string) => Promise<void>;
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
}: {
  content: string;
  onCopy: (text: string) => void;
}) {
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
    <div className="space-y-2.5 text-[14.5px] leading-[1.7] text-[#1F1E1D] select-text">
      {segments.map((seg, idx) => {
        if (seg.type === "code") {
          return (
            <div
              key={idx}
              className="rounded-xl border border-[#E6E4DD] bg-[#FAF9F6] overflow-hidden my-2"
            >
              <div className="flex items-center justify-between px-3 py-1.5 border-b border-[#ECEAE3] bg-[#F5F4F0] text-[11px] text-[#78746D]">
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

export function ToolActionRow({ item }: { item: ChatDisplayItem }) {
  const [expanded, setExpanded] = useState(false);
  const hasDetails = Boolean(item.detail || item.result_preview);

  return (
    <div className="my-1">
      <button
        type="button"
        onClick={() => hasDetails && setExpanded((v) => !v)}
        className={`inline-flex items-center gap-1.5 text-[13px] text-[#78746D] hover:text-[#1F1E1D] transition ${hasDetails ? "cursor-pointer" : "cursor-default"
          }`}
      >
        <span>{item.label || item.tool_name}</span>
        {typeof item.added === "number" && item.added > 0 && (
          <span className="font-mono text-[12px] font-medium text-[#1D7A4C]">
            +{item.added}
          </span>
        )}
        {typeof item.removed === "number" && item.removed > 0 && (
          <span className="font-mono text-[12px] font-medium text-[#C93B2B]">
            -{item.removed}
          </span>
        )}
        {!item.done && (
          <span className="inline-block h-1.5 w-1.5 rounded-full bg-[#D97757] animate-pulse" />
        )}
        {item.is_error && (
          <span className="text-[11px] text-[#C93B2B]">(异常)</span>
        )}
        {hasDetails &&
          (expanded ? (
            <ChevronDown className="w-3.5 h-3.5 text-[#9B968E]" />
          ) : (
            <ChevronRight className="w-3.5 h-3.5 text-[#9B968E]" />
          ))}
      </button>

      {expanded && hasDetails && (
        <div className="mt-1.5 rounded-xl border border-[#EAE8E1] bg-[#FAF9F6] px-3 py-2 text-[11.5px] font-mono text-[#57544F] space-y-1.5 select-text">
          {item.detail && (
            <div className="text-[#3D3A36] break-all">{item.detail}</div>
          )}
          {item.result_preview && (
            <pre className="whitespace-pre-wrap break-words text-[11px] text-[#78746D] max-h-44 overflow-y-auto border-t border-[#ECEAE3] pt-1.5">
              {item.result_preview}
            </pre>
          )}
        </div>
      )}
    </div>
  );
}

export function TodoChecklistCard({ todos }: { todos: ChatTodoItem[] }) {
  if (todos.length === 0) return null;
  return (
    <div className="my-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3.5 shadow-[0_1px_4px_rgba(31,30,29,0.03)] space-y-2">
      {todos.map((t, idx) => {
        const done = t.status === "completed";
        const active = t.status === "in_progress";
        return (
          <div key={idx} className="flex items-start gap-2.5 text-[13.5px]">
            {done ? (
              <span className="mt-0.5 w-4 h-4 rounded-full bg-[#9B968E] text-white flex items-center justify-center shrink-0">
                <Check className="w-2.5 h-2.5 stroke-[3]" />
              </span>
            ) : active ? (
              <span className="mt-0.5 w-4 h-4 rounded-full border-[1.8px] border-[#1F1E1D] shrink-0" />
            ) : (
              <span className="mt-0.5 w-4 h-4 rounded-full border border-dashed border-[#B5B0A6] shrink-0" />
            )}
            <span
              className={
                done
                  ? "text-[#8E8A82]"
                  : active
                    ? "text-[#1F1E1D] font-medium"
                    : "text-[#6B6862]"
              }
            >
              {t.content}
            </span>
          </div>
        );
      })}
    </div>
  );
}

