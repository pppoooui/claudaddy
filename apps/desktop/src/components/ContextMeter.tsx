import { Check, ChevronDown, ChevronRight, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";

type Row = {
  id?: string;
  name: string;
  tokens: number;
  kind: "used" | "free" | "buffer" | "deferred";
};
type Entry = { name: string; tokens: number; sub?: string };
export type Usage = {
  total: number;
  limit?: number;
  /** Native model context window capacity from Claude CLI `modelUsage`, preserved across threshold switches. */
  capacity?: number;
  rows: Row[];
  model?: string;
  groups?: [string, Entry[]][];
};
export type ContextControls = {
  usage: Usage | null;
  threshold: number;
  setThreshold: (tokens: number) => void;
  sessionReady: boolean;
  lastCompactedAtMs?: number | null;
  refreshing?: boolean;
  onRefresh?: () => void;
  onOpen?: () => void;
};

export const VALID_COMPACT_WINDOWS = [0, 300000, 400000, 500000, 600000, 1000000] as const;

export function normalizeCompactWindow(value: unknown): number {
  return typeof value === "number" &&
    (value === 300000 ||
      value === 400000 ||
      value === 500000 ||
      value === 600000 ||
      value === 1000000)
    ? value
    : 0;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : 0;
}

function parseEntries(value: unknown, kind: "tool" | "memory" | "skill" | "agent"): Entry[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!item || typeof item !== "object") return [];
    const rec = item as Record<string, unknown>;
    if (kind === "memory") {
      const name = typeof rec.path === "string" ? rec.path : typeof rec.name === "string" ? rec.name : "";
      if (!name) return [];
      return [{ name, tokens: count(rec.tokens), sub: typeof rec.type === "string" ? rec.type : undefined }];
    }
    if (kind === "agent") {
      const name = typeof rec.agent_type === "string" ? rec.agent_type : typeof rec.name === "string" ? rec.name : "";
      if (!name) return [];
      return [{ name, tokens: count(rec.tokens), sub: typeof rec.source === "string" ? rec.source : undefined }];
    }
    const name = typeof rec.name === "string" ? rec.name : "";
    if (!name) return [];
    const sub =
      kind === "tool" && typeof rec.server_name === "string"
        ? rec.server_name
        : kind === "skill" && typeof rec.plugin_name === "string"
          ? rec.plugin_name
          : undefined;
    return [{ name, tokens: count(rec.tokens), sub }];
  });
}

function inferRowId(row: { id?: string; name: string; kind?: string }): string | undefined {
  if (typeof row.id === "string" && row.id) return row.id;
  const lower = row.name.trim().toLowerCase();
  if (lower === "messages" || lower === "消息" || lower === "訊息") return "messages";
  if (lower === "system tools" || lower === "系统工具" || lower === "系統工具") return "system_tools";
  if (lower === "mcp tools" || lower === "mcp 工具") return "mcp_tools";
  if (lower === "system prompt" || lower === "系统提示" || lower === "系統提示") return "system_prompt";
  if (lower === "skills") return "skills";
  if (lower.includes("mcp") && (lower.includes("instruction") || lower.includes("指令"))) return "mcp_instructions";
  if (lower.includes("memory") || lower.includes("记忆") || lower.includes("記憶")) return "memory_files";
  if (lower.includes("agent") || lower.includes("代理")) return "custom_agents";
  if (lower.includes("autocompact") || lower.includes("自动压缩缓冲") || lower.includes("自動壓縮緩衝")) {
    return "autocompact_buffer";
  }
  if (lower.includes("compact buffer") || lower.includes("压缩缓冲") || lower.includes("壓縮緩衝")) {
    return "compact_buffer";
  }
  if (lower.includes("free") || lower.includes("可用空间") || lower.includes("可用空間")) return "free_space";
  if (lower.includes("mcp") && (lower.includes("deferred") || lower.includes("延迟") || lower.includes("延遲"))) {
    return "mcp_tools_deferred";
  }
  if ((lower.includes("system") || lower.includes("系统") || lower.includes("系統")) && (lower.includes("deferred") || lower.includes("延迟") || lower.includes("延遲"))) {
    return "system_tools_deferred";
  }
  return undefined;
}

export function contextReport(value: unknown): Usage | null {
  const report = value as Record<string, unknown> | null;
  if (!report || !count(report.raw_max_tokens) || !Array.isArray(report.categories)
    || report.total_tokens !== count(report.total_tokens)) return null;
  const rows: Row[] = report.categories
    .filter(
      (row): row is Row =>
        Boolean(row) &&
        typeof row.name === "string" &&
        row.tokens === count(row.tokens) &&
        ["used", "free", "buffer", "deferred"].includes(row.kind),
    )
    .map((row) => ({ ...row, id: inferRowId(row) }));
  const groups: [string, Entry[]][] = [
    ["MCP 工具", parseEntries(report.mcp_tools, "tool")],
    ["记忆文件", parseEntries(report.memory_files, "memory")],
    ["Skills", parseEntries(report.skills, "skill")],
    ["自定义代理", parseEntries(report.agents, "agent")],
    [
      "MCP 工具（延迟加载）",
      parseEntries(report.mcp_tools_deferred ?? report.deferred_mcp_tools, "tool"),
    ],
  ];
  return {
    total: count(report.total_tokens),
    limit: count(report.raw_max_tokens),
    rows,
    model: typeof report.model === "string" ? report.model : undefined,
    groups,
  };
}

export function lastInput(value: unknown, model?: string): Usage | null {
  const data = value as Record<string, unknown> | null;
  if (!data) return null;
  const rows: Row[] = [
    { id: "messages", name: "未缓存输入", tokens: count(data.input_tokens), kind: "used" },
    { id: "system_tools", name: "缓存读取", tokens: count(data.cache_read_input_tokens), kind: "used" },
    { id: "mcp_tools", name: "缓存写入", tokens: count(data.cache_creation_input_tokens), kind: "used" },
  ];
  const total = rows.reduce((sum, row) => sum + row.tokens, 0);
  const resolvedModel = model || (typeof data.model === "string" && data.model ? data.model : undefined);
  return total ? { total, rows, model: resolvedModel } : null;
}

function parseTokenAmount(raw: string): number | null {
  const cleaned = raw.trim().replace(/,/g, "").toLowerCase();
  const match = cleaned.match(/^(\d+(?:\.\d+)?)([km])?$/);
  if (!match) return null;
  const num = Number(match[1]);
  if (!Number.isFinite(num) || num < 0) return null;
  const mult = match[2] === "m" ? 1_000_000 : match[2] === "k" ? 1_000 : 1;
  return Math.round(num * mult);
}

/**
 * Extracts readable text and best-effort token usage from Claude CLI's
 * `<local-command-stdout>...</local-command-stdout>` stream payload (used by `/context` & `/compact`)
 * or raw markdown `/context` text output.
 */
export function parseLocalCommandStdout(raw: string): { display: string; usage?: Usage } | null {
  const stripAnsi = (s: string) => s.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "");
  const stdoutMatches = [...raw.matchAll(/<local-command-stdout>([\s\S]*?)<\/local-command-stdout>/gi)];
  const display =
    stdoutMatches.length > 0
      ? stdoutMatches.map(m => stripAnsi(m[1]).trim()).filter(Boolean).join("\n\n")
      : stripAnsi(raw).trim();
  if (!display) return null;

  const tokenMatch = display.match(/(\d[\d,.]*[kKmM]?)\s*\/\s*(\d[\d,.]*[kKmM]?)\s*tokens?/i);
  if (tokenMatch) {
    const total = parseTokenAmount(tokenMatch[1]);
    const limit = parseTokenAmount(tokenMatch[2]);
    if (total !== null && limit && limit > 0) {
      const free = Math.max(0, limit - total);
      const rows: Row[] = [{ id: "messages", name: "消息", tokens: total, kind: "used" }];
      if (free > 0) rows.push({ id: "free_space", name: "可用空间", tokens: free, kind: "free" });
      return { display, usage: { total, limit, rows } };
    }
  }
  return stdoutMatches.length > 0 ? { display } : null;
}

const labels: Record<string, string> = {
  messages: "消息",
  system_tools: "系统工具",
  mcp_tools: "MCP 工具",
  system_prompt: "系统提示",
  mcp_instructions: "MCP 服务器指令",
  mcp_tools_deferred: "MCP 工具（延迟加载）",
  system_tools_deferred: "系统工具（延迟加载）",
  memory_files: "记忆文件",
  custom_agents: "自定义代理",
  skills: "Skills",
  autocompact_buffer: "自动压缩缓冲区",
  compact_buffer: "压缩缓冲区",
  free_space: "可用空间",
};

const ROW_COLOR_BY_ID: Record<string, string> = {
  messages: "#2B7AE0",
  system_tools: "#E96E2A",
  mcp_tools: "#12A87E",
  system_prompt: "#E3A21A",
  skills: "#767676",
  mcp_instructions: "#767676",
  memory_files: "#767676",
  custom_agents: "#767676",
  autocompact_buffer: "#B5B5B2",
  compact_buffer: "#B5B5B2",
  free_space: "#E9E9E6",
  mcp_tools_deferred: "#B5B5B2",
  system_tools_deferred: "#B5B5B2",
};

const DOTTED_ROW_IDS = new Set(["skills", "memory_files"]);

const formatCompact = (n: number) =>
  n >= 10000 ? `${Math.round(n / 1000) / 10}万` : n.toLocaleString("zh-CN");

function formatRelativeCompacted(tsMs: number): string {
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 60) return "刚刚已压缩";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}分钟前已压缩`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}小时前已压缩`;
  const days = Math.floor(hours / 24);
  return `${days}天前已压缩`;
}

const fallbackColors = ["#2B7AE0", "#E96E2A", "#12A87E", "#E3A21A", "#767676"];
function color(row: Row, index: number) {
  if (row.id && Object.hasOwn(ROW_COLOR_BY_ID, row.id)) return ROW_COLOR_BY_ID[row.id];
  if (row.kind === "free") return "#E9E9E6";
  if (row.kind !== "used") return "#B5B5B2";
  return fallbackColors[index % fallbackColors.length];
}

const THRESHOLD_OPTIONS = [
  { value: 0, label: "自动", recommended: true },
  { value: 1000000, label: "100万", recommended: false },
  { value: 600000, label: "60万", recommended: false },
  { value: 500000, label: "50万", recommended: false },
  { value: 400000, label: "40万", recommended: false },
  { value: 300000, label: "30万", recommended: false },
] as const;

export function ContextMeter({
  usage,
  threshold,
  setThreshold,
  sessionReady,
  lastCompactedAtMs,
  refreshing = false,
  onRefresh,
  open,
  toggle,
  busy,
  send,
}: ContextControls & {
  open: boolean;
  toggle: () => void;
  busy: boolean;
  send: (prompt: string) => Promise<boolean>;
}) {
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [expandedGroups, setExpandedGroups] = useState<Record<string, boolean>>({});

  useEffect(() => {
    if (!open) setDropdownOpen(false);
  }, [open]);

  const safeThreshold = normalizeCompactWindow(threshold);
  const limit = usage?.groups
    ? usage.limit
    : usage?.capacity
      ? (safeThreshold > 0 ? Math.min(safeThreshold, usage.capacity) : usage.capacity)
      : usage?.limit
        ? (safeThreshold > 0 ? Math.min(safeThreshold, usage.limit) : usage.limit)
        : (usage && safeThreshold > 0 ? safeThreshold : undefined);
  const autoDisplayWindow =
    safeThreshold === 0 && limit ? formatCompact(limit) : "40万";
  const currentThresholdLabel =
    safeThreshold === 0 ? `自动 (${autoDisplayWindow})` : formatCompact(safeThreshold);

  const ratio = limit && usage ? usage.total / limit : null;
  const free = usage?.rows.find(row => row.kind === "free")?.tokens;
  const hasReserve = usage?.rows.some(row => row.id === "autocompact_buffer");
  const pct = ratio === null ? null : Math.round(ratio * 100);
  const summary = pct === null ? "最近输入" : `已使用 ${pct}%`;
  const title = pct === null ? "上下文用量" : `上下文${summary}`;
  const pillWidthPct =
    pct === null ? 0 : usage && usage.total > 0 ? Math.min(100, Math.max(4, pct)) : 0;

  const visibleRows = (usage?.rows ?? []).filter(row => row.tokens > 0);
  const usedRows = visibleRows.filter(row => row.kind === "used");
  const bufferFreeRows = visibleRows.filter(row => row.kind === "buffer" || row.kind === "free");
  const deferredRows = visibleRows.filter(row => row.kind === "deferred");

  const barRows = limit && usage
    ? visibleRows.filter(row => row.kind !== "deferred")
    : [];
  const barSum = barRows.reduce((acc, row) => acc + row.tokens, 0);
  const barDenom = limit ? Math.max(limit, barSum) : 0;
  const canRefresh = sessionReady && !refreshing && !busy;

  const renderRow = (row: Row, idx: number) => {
    const labelText =
      row.id && Object.hasOwn(labels, row.id) && usage?.groups
        ? labels[row.id]
        : row.name;
    const dotted = Boolean(usage?.groups && row.id && DOTTED_ROW_IDS.has(row.id));
    return (
      <div
        key={`${row.id ?? row.name}-${idx}`}
        title={`${row.tokens.toLocaleString()} Token`}
        className="grid grid-cols-[10px_1fr_auto_46px] items-center gap-2.5 py-[3.5px] text-[13px]"
      >
        <span className="size-2.5 rounded-[2.5px]" style={{ background: color(row, idx) }} />
        <span className="text-[#4B4A46] truncate">
          <span className={dotted ? "border-b border-dotted border-[#9B9A96] pb-[1px]" : undefined}>
            {labelText}
          </span>
        </span>
        <span className="text-[#4B4A46]">{formatCompact(row.tokens)}</span>
        <span className="text-right text-[#1F1E1D]">
          {limit && row.kind !== "deferred" ? `${((row.tokens / limit) * 100).toFixed(1)}%` : "—"}
        </span>
      </div>
    );
  };

  return (
    <div className="relative shrink-0">
      <button
        type="button"
        aria-label={title}
        title={title}
        aria-expanded={open}
        onClick={toggle}
        className={"flex h-7 w-9 items-center justify-center rounded-lg cursor-pointer hover:bg-[#efefed] " + (open ? "bg-[#efefed]" : "")}
      >
        <span className="block h-2 w-6 rounded-full bg-[#dddeda] overflow-hidden">
          <span
            className="block h-full rounded-full transition-all"
            style={{
              width: pillWidthPct + "%",
              background: pct !== null && pct >= 90 ? "#d97706" : "#2B7AE0",
            }}
          />
        </span>
      </button>

      {open && (
        <section
          aria-label="上下文详情"
          className="absolute bottom-full right-0 z-[70] mb-2 w-[360px] max-w-[calc(100vw-40px)] max-h-[min(74vh,640px)] overflow-y-auto rounded-2xl border border-[#E5E4E0] bg-white p-4 text-left text-[13px] font-normal text-[#1F1E1D] shadow-xl tabular-nums"
          onMouseDown={() => {
            if (dropdownOpen) setDropdownOpen(false);
          }}
        >
          <header className="mb-3 flex items-center justify-between">
            <strong className="font-semibold text-[15px] text-[#1F1E1D]">上下文</strong>
            <button
              type="button"
              disabled={!canRefresh}
              title="刷新上下文分类明细"
              onClick={() => {
                if (onRefresh) onRefresh();
                else void send("/context");
              }}
              className="flex items-center gap-1 text-[12px] text-[#6E6B65] hover:text-[#1F1E1D] disabled:opacity-40 cursor-pointer"
            >
              <RefreshCw size={12.5} className={refreshing ? "animate-spin" : ""} />
              <span>{refreshing ? "刷新中…" : "刷新"}</span>
            </button>
          </header>

          <div className="flex items-baseline justify-between">
            <span className="text-[14px] font-medium text-[#1F1E1D]">{summary}</span>
            <span className="text-[13px] text-[#5C5A55]">
              {usage ? formatCompact(usage.total) : "—"}
              {limit ? ` / ${formatCompact(limit)}` : ""}
            </span>
          </div>

          <div className="my-2 flex h-1.5 overflow-hidden rounded-full bg-[#EFEFED]">
            {barDenom > 0 &&
              barRows.map((row, i) => (
                <span
                  key={i}
                  className="h-full"
                  style={{
                    width: `${(row.tokens / barDenom) * 100}%`,
                    background: color(row, i),
                    boxShadow: i > 0 ? "inset 1.5px 0 0 #ffffff" : undefined,
                  }}
                />
              ))}
          </div>

          {/* Threshold row with official-style custom dropdown */}
          <div className="relative mt-2.5 flex items-center justify-between">
            <span className="text-[13.5px] font-medium text-[#1F1E1D]">自动压缩门槛</span>
            <div className="relative" onMouseDown={(e) => e.stopPropagation()}>
              <button
                type="button"
                disabled={busy}
                aria-haspopup="listbox"
                aria-expanded={dropdownOpen}
                onClick={() => setDropdownOpen((v) => !v)}
                className={`inline-flex items-center gap-1.5 rounded-xl px-3 py-1.5 text-[13px] text-[#1F1E1D] transition cursor-pointer disabled:opacity-45 ${
                  dropdownOpen
                    ? "bg-[#F3F3F0] ring-1.5 ring-[#2B7AE0]"
                    : "bg-[#EFEFED] hover:bg-[#E7E7E4]"
                }`}
              >
                <span>{currentThresholdLabel}</span>
                <ChevronDown size={14} className="text-[#5C5A55]" />
              </button>

              {dropdownOpen && (
                <div
                  role="listbox"
                  aria-label="选择自动压缩门槛"
                  className="absolute right-0 top-full z-[80] mt-1.5 w-[212px] rounded-2xl border border-[#E5E4E0] bg-white p-1.5 shadow-2xl"
                >
                  {THRESHOLD_OPTIONS.map((opt) => {
                    const selected = safeThreshold === opt.value;
                    const optLabel =
                      opt.value === 0 ? `自动 (${autoDisplayWindow})` : opt.label;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        role="option"
                        aria-selected={selected}
                        onClick={() => {
                          setDropdownOpen(false);
                          setThreshold(opt.value);
                        }}
                        className={`w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-[13.5px] transition cursor-pointer ${
                          selected
                            ? "bg-[#ECECE9] text-[#1F1E1D] font-medium"
                            : "text-[#2B2B29] hover:bg-[#F5F5F2]"
                        }`}
                      >
                        <span className="inline-flex items-center gap-2">
                          <span>{optLabel}</span>
                          {opt.recommended && (
                            <span className="rounded-full bg-[#DFDFDC] px-2 py-0.5 text-[11px] font-normal text-[#5C5A55]">
                              建议
                            </span>
                          )}
                        </span>
                        {selected && <Check size={15} className="text-[#2B7AE0] shrink-0" />}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          </div>

          <p className="mt-1.5 mb-3 text-[12px] leading-[1.5] text-[#7A7975]">
            数值越低，耗用的使用量限制越少。Claude 会更早摘要较旧的消息。
          </p>

          {!sessionReady ? (
            <p className="py-2 text-[12px] text-[#8A8A86]">开始会话后将自动显示上下文分类用量。</p>
          ) : refreshing && !usage?.groups ? (
            <p className="py-2 text-[12px] text-[#7A7975] flex items-center gap-1.5">
              <RefreshCw size={12} className="animate-spin text-[#2B7AE0]" />
              <span>正在同步上下文明细…</span>
            </p>
          ) : null}

          {usedRows.length > 0 && (
            <div className="space-y-0.5">{usedRows.map((row, i) => renderRow(row, i))}</div>
          )}

          {bufferFreeRows.length > 0 && (
            <div className="mt-3 space-y-0.5">
              {bufferFreeRows.map((row, i) => renderRow(row, i))}
            </div>
          )}

          {deferredRows.length > 0 && (
            <div className="mt-2.5 space-y-0.5">
              {deferredRows.map((row, i) => renderRow(row, i))}
            </div>
          )}

          {usage?.groups && usage.groups.some(([, list]) => list.length > 0) && (
            <div className="mt-2.5 space-y-0.5">
              {usage.groups.map(([name, list]) => {
                if (list.length === 0) return null;
                const isExpanded = Boolean(expandedGroups[name]);
                return (
                  <div key={name}>
                    <button
                      type="button"
                      onClick={() =>
                        setExpandedGroups((prev) => ({ ...prev, [name]: !prev[name] }))
                      }
                      className="w-full flex items-center justify-between rounded-lg px-1 py-1.5 text-[13px] text-[#2B2B29] hover:bg-[#F5F5F2] cursor-pointer"
                    >
                      <span className="inline-flex items-center gap-2 min-w-0">
                        <ChevronRight
                          size={14}
                          className={`text-[#6E6B65] transition-transform shrink-0 ${
                            isExpanded ? "rotate-90" : ""
                          }`}
                        />
                        <span className="truncate">{name}</span>
                      </span>
                      <span className="text-[#5C5A55] shrink-0">{list.length}</span>
                    </button>
                    {isExpanded && (
                      <div className="ml-5 mt-0.5 mb-1 space-y-0.5 border-l border-[#ECEBE8] pl-2.5">
                        {list.map((entry, idx) => (
                          <div
                            key={`${entry.name}-${idx}`}
                            className="flex items-baseline justify-between gap-3 py-0.5 text-[12px] text-[#5C5A55]"
                          >
                            <span className="break-all">
                              {entry.name}
                              {entry.sub ? (
                                <span className="ml-1 text-[11px] text-[#9A9893]">({entry.sub})</span>
                              ) : null}
                            </span>
                            <span className="shrink-0 text-[#1F1E1D]">
                              {formatCompact(entry.tokens)}
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          <footer className="mt-3 pt-2.5 border-t border-[#ECEBE8] space-y-2">
            <div className="flex items-center justify-between gap-2 text-[12.5px]">
              <span className="text-[#686865]">
                {free != null
                  ? `${hasReserve ? "距自动压缩剩 " : "可用 "}${formatCompact(free)} Token`
                  : "手动摘要较早的消息"}
              </span>
              <button
                type="button"
                disabled={!sessionReady || busy}
                className="rounded-xl bg-[#EFEFED] px-3 py-1.5 text-[12.5px] font-medium text-[#1F1E1D] hover:bg-[#E5E4E0] disabled:opacity-40 cursor-pointer"
                onClick={() => {
                  toggle();
                  void send("/compact");
                }}
              >
                压缩会话
              </button>
            </div>
            {lastCompactedAtMs ? (
              <div className="text-[12px] text-[#8A8A86]">
                {formatRelativeCompacted(lastCompactedAtMs)}
              </div>
            ) : null}
          </footer>
        </section>
      )}
    </div>
  );
}
