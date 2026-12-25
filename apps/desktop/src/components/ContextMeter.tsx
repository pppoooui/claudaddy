import { ChevronDown, RefreshCw } from "lucide-react";

type Row = {
  id?: string;
  name: string;
  tokens: number;
  kind: "used" | "free" | "buffer" | "deferred";
};
type Entry = { name: string; tokens: number };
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
  refreshing?: boolean;
  onRefresh?: () => void;
  onOpen?: () => void;
};

export const VALID_COMPACT_WINDOWS = [0, 400000, 500000, 600000] as const;

export function normalizeCompactWindow(value: unknown): number {
  return typeof value === "number" && (value === 400000 || value === 500000 || value === 600000)
    ? value
    : 0;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : 0;
}

function entries(value: unknown): Entry[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap(item => typeof item?.name === "string"
    ? [{ name: item.name, tokens: count(item.tokens) }] : []);
}

export function contextReport(value: unknown): Usage | null {
  const report = value as Record<string, unknown> | null;
  if (!report || !count(report.raw_max_tokens) || !Array.isArray(report.categories)
    || report.total_tokens !== count(report.total_tokens)) return null;
  const rows = report.categories.filter(row => typeof row?.name === "string"
    && row.tokens === count(row.tokens) && ["used", "free", "buffer", "deferred"].includes(row.kind));
  return {
    total: count(report.total_tokens), limit: count(report.raw_max_tokens), rows,
    model: typeof report.model === "string" ? report.model : undefined,
    groups: [["MCP 工具", entries(report.mcp_tools)], ["Skills", entries(report.skills)]],
  };
}

export function lastInput(value: unknown, model?: string): Usage | null {
  const data = value as Record<string, unknown> | null;
  if (!data) return null;
  const rows: Row[] = [
    { name: "未缓存输入", tokens: count(data.input_tokens), kind: "used" },
    { name: "缓存读取", tokens: count(data.cache_read_input_tokens), kind: "used" },
    { name: "缓存写入", tokens: count(data.cache_creation_input_tokens), kind: "used" },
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

  // Best-effort parse of `/context` text line, e.g. "45.2k/200k tokens (23%)" or "45,200 / 200,000 tokens"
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
  messages: "消息", system_tools: "系统工具", mcp_tools: "MCP 工具",
  system_prompt: "系统提示", mcp_instructions: "MCP 服务器指令",
  mcp_tools_deferred: "MCP 工具（延迟加载）", system_tools_deferred: "系统工具（延迟加载）",
  memory_files: "记忆文件", custom_agents: "自定义代理", skills: "Skills",
  autocompact_buffer: "自动压缩缓冲区", compact_buffer: "压缩缓冲区", free_space: "可用空间",
};

const ROW_COLOR_BY_ID: Record<string, string> = {
  messages: "#3483cf",
  system_tools: "#ee8c42",
  mcp_tools: "#16ae91",
  system_prompt: "#8c8d92",
  mcp_instructions: "#479da9",
  skills: "#7762cf",
  custom_agents: "#5f75d6",
  memory_files: "#9b7b56",
  autocompact_buffer: "#c5c5c2",
  compact_buffer: "#c5c5c2",
  free_space: "#eaeae8",
};

const format = (n: number) => n >= 10000 ? Math.round(n / 1000) / 10 + " 万" : n.toLocaleString("zh-CN");
const colors = ["#3483cf", "#ee8c42", "#16ae91", "#8c8d92", "#7762cf", "#479da9"];
function color(row: Row, index: number) {
  if (row.id && Object.hasOwn(ROW_COLOR_BY_ID, row.id)) return ROW_COLOR_BY_ID[row.id];
  if (row.kind === "free") return "#eaeae8";
  if (row.kind !== "used") return "#c5c5c2";
  return colors[index % colors.length];
}

export function ContextMeter({
  usage,
  threshold,
  setThreshold,
  sessionReady,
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
  const safeThreshold = normalizeCompactWindow(threshold);
  const limit = usage?.groups
    ? usage.limit
    : usage?.capacity
      ? (safeThreshold > 0 ? Math.min(safeThreshold, usage.capacity) : usage.capacity)
      : usage?.limit
        ? (safeThreshold > 0 ? Math.min(safeThreshold, usage.limit) : usage.limit)
        : (usage && safeThreshold > 0 ? safeThreshold : undefined);
  const ratio = limit && usage ? usage.total / limit : null;
  const free = usage?.rows.find(row => row.kind === "free")?.tokens;
  const hasReserve = usage?.rows.some(row => row.id === "autocompact_buffer");
  const pct = ratio === null ? null : Math.round(ratio * 100);
  const summary = pct === null ? "最近输入" : `已使用 ${pct}%`;
  const title = pct === null ? "上下文用量" : `上下文${summary}`;
  const pillWidthPct =
    pct === null ? 0 : usage && usage.total > 0 ? Math.min(100, Math.max(4, pct)) : 0;
  const barRows = limit && usage
    ? usage.rows.filter(row => row.kind !== "deferred" && row.tokens > 0)
    : [];
  const barSum = barRows.reduce((acc, row) => acc + row.tokens, 0);
  const barDenom = limit ? Math.max(limit, barSum) : 0;
  const canRefresh = sessionReady && !refreshing && !busy;
  return <div className="relative shrink-0">
    <button type="button" aria-label={title} title={title} aria-expanded={open} onClick={toggle}
      className={'flex h-7 w-9 items-center justify-center rounded-lg cursor-pointer hover:bg-[#efefed] ' + (open ? 'bg-[#efefed]' : '')}>
      <span className="block h-2 w-6 rounded-full bg-[#dddeda] overflow-hidden">
        <span className="block h-full rounded-full transition-all" style={{
          width: pillWidthPct + "%",
          background: pct !== null && pct >= 90 ? "#d97706" : "#3083d1",
        }} />
      </span>
    </button>
    {open && <section aria-label="上下文详情" className="absolute bottom-full right-0 z-[70] mb-2 w-[356px] max-w-[calc(100vw-40px)] max-h-[min(68vh,600px)] overflow-auto rounded-2xl border border-[#E5E4E0] bg-white p-4 text-left text-[13px] font-normal text-[#2B2B29] shadow-xl tabular-nums">
      <header className="mb-3 flex items-center justify-between">
        <strong className="font-medium text-[15px] text-[#1F1E1D]">上下文</strong>
        <button type="button" disabled={!canRefresh} title="静默刷新当前会话的上下文分类明细"
          onClick={() => { if (onRefresh) onRefresh(); else void send("/context"); }}
          className="flex items-center gap-1.5 text-[12.5px] text-[#4B4A46] hover:text-[#1F1E1D] disabled:opacity-40 cursor-pointer">
          <RefreshCw size={13} className={refreshing ? "animate-spin" : ""} />
          <span>{refreshing ? "刷新中…" : "刷新明细"}</span>
        </button>
      </header>
      <div className="flex items-baseline justify-between">
        <span className="text-[13.5px] font-medium text-[#1F1E1D]">{summary}</span>
        <span className="text-[13px] text-[#70706c]">{usage ? format(usage.total) : "—"}{limit ? " / " + format(limit) : ""} Token</span>
      </div>
      <div className="my-2.5 flex h-1.5 overflow-hidden rounded-full bg-[#efefed]">
        {barDenom > 0 && barRows.map((row, i) =>
          <span key={i} className="h-full" style={{
            width: (row.tokens / barDenom * 100) + "%",
            background: color(row, i),
            boxShadow: i > 0 ? "inset 1px 0 0 rgba(255,255,255,0.85)" : undefined,
          }} />)}
      </div>
      <div className="flex items-center justify-between py-1.5">
        <span className="text-[13px] text-[#2B2B29]">自动压缩门槛</span>
        <div className="relative">
          <select
            aria-label="自动压缩门槛"
            className="appearance-none cursor-pointer rounded-lg bg-[#f3f3f0] hover:bg-[#eaeae6] pl-3 pr-7 py-1 text-[13px] text-[#1F1E1D] focus:outline-none disabled:opacity-50"
            value={safeThreshold}
            disabled={busy}
            onChange={e => setThreshold(normalizeCompactWindow(Number(e.target.value)))}
          >
            <option value={0}>自动</option>
            {[400000, 500000, 600000].map(n => <option key={n} value={n}>{format(n)} Token</option>)}
          </select>
          <ChevronDown size={13} className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 text-[#60605e]" />
        </div>
      </div>
      <p className="mb-3 text-[12px] leading-[1.55] text-[#7c7b77]">下次请求生效。窗口越小，Claude 越早摘要旧消息。实际门槛受模型上限和压缩缓冲区影响。</p>
      {!sessionReady ? (
        <p className="py-2 text-[12px] text-[#8a8a86]">开始会话后将自动显示上下文分类用量。</p>
      ) : refreshing && !usage?.groups ? (
        <p className="py-2 text-[12px] text-[#7c7b77] flex items-center gap-1.5">
          <RefreshCw size={12} className="animate-spin text-[#3483cf]" />
          <span>正在同步当前会话的上下文明细…</span>
        </p>
      ) : null}
      <div className="space-y-0.5">
        {usage?.rows.map((row, i) => row.tokens > 0 && <div key={i} title={row.tokens.toLocaleString() + " Token"}
          className="grid grid-cols-[10px_1fr_auto_48px] items-center gap-2.5 py-1 text-[13px]">
          <span className="size-2.5 rounded-[2.5px]" style={{background: color(row, i)}} />
          <span className="text-[#5c5a55]">{row.id && Object.hasOwn(labels, row.id) ? labels[row.id] : row.name}</span>
          <span className="text-[#1F1E1D]">{format(row.tokens)}</span>
          <span className="text-right text-[#4B4A46]">{limit && row.kind !== "deferred" ? (row.tokens / limit * 100).toFixed(1) + "%" : "—"}</span>
        </div>)}
      </div>
      {usage?.groups?.map(([name, list]) => list.length > 0 && <details key={name} className="mt-2">
        <summary className="cursor-pointer rounded-lg px-1 py-1.5 text-[13px] font-medium text-[#2B2B29] hover:bg-[#f4f4f1]"><span className="float-right font-normal text-[#5c5a55]">{list.length}</span>{name}</summary>
        <div className="mt-1 space-y-0.5">
          {list.map((entry, i) => <div key={i} className="flex justify-between gap-3 px-2 py-1 text-xs text-[#5c5a55]"><span className="break-all">{entry.name}</span><span className="shrink-0 text-[#1F1E1D]">{format(entry.tokens)}</span></div>)}
        </div>
      </details>)}
      <footer className="mt-3.5 flex items-center justify-between gap-2 border-t border-[#ecebe8] pt-3 text-[12.5px]">
        <span className="text-[#686865]">{free != null ? (hasReserve ? "距自动压缩约剩 " : "可用 ") + format(free) + " Token" : "手动摘要较早的消息"}</span>
        <button type="button" disabled={!sessionReady || busy} className="rounded-xl bg-[#f0efec] px-3.5 py-2 font-medium text-[#1F1E1D] hover:bg-[#e5e4e0] disabled:opacity-40 cursor-pointer"
          onClick={() => { toggle(); void send("/compact"); }}>压缩会话</button>
      </footer>
    </section>}
  </div>;
}
