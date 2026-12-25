import { ContextMeter, type ContextControls } from "./ContextMeter";
import {
  AlertTriangle,
  ArrowRight,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FolderOpen,
  FolderPlus,
  Languages,
  Monitor,
  Paperclip,
  Plug,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Slash,
  Square,
  X
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type {
  ChatDisplayItem,
  ChatTodoItem,
  ProfileRuntimeStatus,
  TranslationMode
} from "../types";
import {
  formatElapsed,
  MarkdownBlock,
  OfficialToolGroupRow,
  TodoChecklistCard
} from "./chatPresentation";

export interface StagedAttachment {
  name: string;
  guestPath: string;
}

interface ProjectMountOption {
  host_path: string;
  guest_path: string;
  guest_name: string;
}

interface VmEnvOption {
  id: string;
  name: string;
  running: boolean;
}

export interface AvailableClaudeModel {
  id: string;
  label: string;
  family?: string;
  primary?: boolean;
}

export interface AccountUsageWindow {
  utilization: number;
  resets_at: string | null;
}

export interface AccountUsageStatus {
  available: boolean;
  five_hour?: AccountUsageWindow | null;
  seven_day?: AccountUsageWindow | null;
  seven_day_opus?: AccountUsageWindow | null;
  seven_day_sonnet?: AccountUsageWindow | null;
  fetched_at_ms?: number;
  error?: string;
}

interface Props {
  context: ContextControls;
  items: ChatDisplayItem[];
  todos: ChatTodoItem[];
  streamingText: string;
  streamingThinking: string;
  streaming: boolean;
  streamingLabel: string;
  model: string;
  availableModels: AvailableClaudeModel[];
  refreshingModels: boolean;
  permissionMode: string;
  effort: string;
  translationMode: TranslationMode;
  upstreamLang: string;
  translationModel?: string;
  translatorReady: boolean;
  claudeVersion?: string | null;
  planBadge: string;
  vmLabel: string;
  activeProfileId: string;
  vmEnvs: VmEnvOption[];
  runtime: ProfileRuntimeStatus | null;
  accountUsage: AccountUsageStatus | null;
  refreshingUsage: boolean;
  projectMounts: ProjectMountOption[];
  selectedDir: string | null;
  selectedDirName?: string | null;
  sessionTitle: string;
  onChangeModel: (model: string) => void;
  onRefreshModels: () => Promise<void>;
  onChangePermissionMode: (mode: string) => void;
  onChangeEffort: (effort: string) => void;
  onChangeTranslationMode: (mode: TranslationMode) => Promise<void>;
  onSelectDir: (dir: string) => void;
  onSwitchProfile: (profileId: string) => Promise<void>;
  onFocusMainWindow: () => Promise<void>;
  onOpenPlugins: () => void;
  onRefreshStatus: () => Promise<void>;
  onRefreshAccountUsage: (force?: boolean) => Promise<void>;
  onSendPrompt: (prompt: string, displayText?: string) => Promise<boolean>;
  onAbortChat: () => Promise<void>;
  onNewSession: () => void;
  onNotify: (message: string, isError?: boolean) => void;
  onPickDir: () => Promise<void>;
  onPickAttachment: () => Promise<StagedAttachment | null>;
  onStagePastedFile: (file: File) => Promise<StagedAttachment | null>;
  isActive?: boolean;
  hasOpenModal?: boolean;
  droppedAttachments?: StagedAttachment[];
  onConsumeDroppedAttachments?: () => void;
}

interface SlashCommandItem {
  cmd: string;
  label: string;
  desc: string;
  kind: "local" | "prompt";
  prompt?: string;
}

const SLASH_COMMANDS: SlashCommandItem[] = [
  { cmd: "/clear", label: "/clear", desc: "清空对话并新建会话", kind: "local" },
  { cmd: "/context", label: "/context", desc: "刷新上下文用量明细", kind: "prompt", prompt: "/context" },
  { cmd: "/compact", label: "/compact", desc: "压缩当前会话上下文", kind: "prompt", prompt: "/compact" },
  { cmd: "/plan", label: "/plan", desc: "切换为「规划」只读模式", kind: "local" },
  { cmd: "/auto", label: "/auto", desc: "切换为「自动」权限模式", kind: "local" },
  { cmd: "/confirm", label: "/confirm", desc: "切换为「接受编辑」权限模式", kind: "local" },
  { cmd: "/opus", label: "/opus", desc: "切换模型为 Opus", kind: "local" },
  { cmd: "/sonnet", label: "/sonnet", desc: "切换模型为 Sonnet", kind: "local" },
  { cmd: "/haiku", label: "/haiku", desc: "切换模型为 Haiku", kind: "local" },
  {
    cmd: "/review",
    label: "/review",
    desc: "审查当前项目近期代码改动",
    kind: "prompt",
    prompt: "请检查当前项目最近的 git status 和 git diff，梳理关键改动并指出潜在风险或缺陷。",
  },
  {
    cmd: "/init",
    label: "/init",
    desc: "扫描项目结构并建立 CLAUDE.md",
    kind: "prompt",
    prompt: "请扫描当前项目目录结构、核心技术栈与构建命令，为项目建立或完善 CLAUDE.md。",
  },
];

const STARTER_PROMPTS = [
  {
    title: "浏览当前项目结构",
    prompt: "请先浏览当前工作目录的目录结构，帮我总结这个项目的核心模块、技术栈与启动方式。",
  },
  {
    title: "建立 CLAUDE.md",
    prompt: "请扫描当前项目目录结构、构建脚本与开发规范，为我建立或完善 CLAUDE.md。",
  },
  {
    title: "排查最近改动与隐患",
    prompt: "请检查当前项目最近的改动（如 git status / git diff），梳理变更点并排查潜在问题。",
  },
] as const;

type OpenMenu = "plus" | "env" | "folder" | "translation" | "model" | "permission" | "runtime" | "quota" | "context" | null;

function formatUpstreamLangLabel(lang: string): string {
  const key = lang.trim().toLowerCase();
  if (!key || key === "english" || key === "en" || key.startsWith("en-")) return "英文";
  if (key === "japanese" || key === "ja" || key === "jp" || key.startsWith("ja-")) return "日文";
  if (key === "korean" || key === "ko" || key === "kr" || key.startsWith("ko-")) return "韩文";
  if (key === "german" || key === "de" || key.startsWith("de-")) return "德文";
  if (key === "french" || key === "fr" || key.startsWith("fr-")) return "法文";
  if (key === "spanish" || key === "es" || key.startsWith("es-")) return "西班牙文";
  if (key === "portuguese" || key === "pt" || key.startsWith("pt-")) return "葡萄牙文";
  if (key === "italian" || key === "it" || key.startsWith("it-")) return "意大利文";
  if (key === "dutch" || key === "nl" || key.startsWith("nl-")) return "荷兰文";
  if (key === "russian" || key === "ru" || key.startsWith("ru-")) return "俄文";
  if (key.includes("chinese") || key === "zh" || key.startsWith("zh-")) return "中文";
  return lang.trim();
}

function formatCompactTokens(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 10_000) return `${(tokens / 1_000).toFixed(1)}k`;
  return tokens.toLocaleString("en-US");
}

function formatDurationSince(unixSec: number | null | undefined, emptyText: string, suffix = "前"): string {
  if (!unixSec || !Number.isFinite(unixSec) || unixSec <= 0) return emptyText;
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSec);
  if (diff < 10) return suffix ? "刚刚" : "不足 10 秒";
  if (diff < 60) return `${diff} 秒${suffix}`;
  const mins = Math.floor(diff / 60);
  if (mins < 60) return `${mins} 分钟${suffix}`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hours < 24) {
    return remMins > 0 ? `${hours} 小时 ${remMins} 分${suffix}` : `${hours} 小时${suffix}`;
  }
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? `${days} 天 ${remHours} 小时${suffix}` : `${days} 天${suffix}`;
}

function formatResetAt(iso: string | null | undefined, mode: "relative" | "weekly"): string {
  if (!iso) {
    return mode === "relative" ? "从您发送第一条消息时开始计算" : "等待统计";
  }
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const diffMs = date.getTime() - Date.now();
  if (mode === "relative" && diffMs > 0 && diffMs < 24 * 3600 * 1000) {
    const totalMin = Math.max(1, Math.round(diffMs / 60000));
    const h = Math.floor(totalMin / 60);
    const m = totalMin % 60;
    if (h > 0 && m > 0) return `${h} 小时 ${m} 分钟后重设`;
    if (h > 0) return `${h} 小时后重设`;
    return `${m} 分钟后重设`;
  }
  const weekdays = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
  const wd = weekdays[date.getDay()];
  const time = date.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: true });
  return `${wd} ${time} 重设`;
}

const MODEL_OPTIONS = [
  { value: "auto", label: "默认模型", shortLabel: "默认" },
  { value: "opus", label: "Opus", shortLabel: "Opus" },
  { value: "sonnet", label: "Sonnet", shortLabel: "Sonnet" },
  { value: "haiku", label: "Haiku", shortLabel: "Haiku" },
] as const;

const EFFORT_OPTIONS = [
  { value: "auto", label: "自动", badge: null, warn: false },
  { value: "low", label: "低", badge: null, warn: false },
  { value: "medium", label: "中", badge: "推荐", warn: false },
  { value: "high", label: "高", badge: null, warn: false },
  { value: "xhigh", label: "超高", badge: null, warn: false },
  { value: "max", label: "最高", badge: "3.5× 或更多使用量", warn: true },
] as const;

const PERMISSION_OPTIONS = [
  {
    value: "auto",
    label: "自动",
    desc: "执行判断为低风险的操作，自动允许常用开发与 MCP 工具",
  },
  {
    value: "acceptEdits",
    label: "接受编辑",
    desc: "直接编辑项目文件，执行终端高风险指令前确认",
  },
  {
    value: "plan",
    label: "规划",
    desc: "先探索并提出计划，再进行编辑",
  },
] as const;

const TRANSLATION_OPTIONS: Array<{ value: TranslationMode; label: string; desc: string }> = [
  { value: "zh_only", label: "纯中文", desc: "中译英发出，回复译为中文" },
  { value: "bilingual", label: "双语", desc: "中译英发出，回复保留英中对照" },
  { value: "off", label: "原文", desc: "直发直收，不经过翻译" },
];

type RenderEntry =
  | { type: "item"; item: ChatDisplayItem }
  | { type: "tool-group"; key: string; items: ChatDisplayItem[] };

function splitLiveLabel(label: string): { verb: string; target: string } {
  const clean = label.replace(/…$/, "").trim();
  const match = clean.match(/^(正在写入|正在编辑|正在读取|正在调用|正在执行：|正在执行)\s*(.+)$/);
  if (match) {
    return { verb: match[1], target: match[2] };
  }
  return { verb: label || "正在思考与处理…", target: "" };
}

export function OfficialChatView({
  context,
  items,
  todos,
  streamingText,
  streamingThinking,
  streaming,
  streamingLabel,
  model,
  availableModels,
  refreshingModels,
  permissionMode,
  effort,
  translationMode,
  upstreamLang,
  translationModel,
  translatorReady,
  claudeVersion,
  planBadge,
  vmLabel,
  activeProfileId,
  vmEnvs,
  runtime,
  accountUsage,
  refreshingUsage,
  projectMounts,
  selectedDir,
  selectedDirName,
  sessionTitle,
  onChangeModel,
  onRefreshModels,
  onChangePermissionMode,
  onChangeEffort,
  onChangeTranslationMode,
  onSelectDir,
  onSwitchProfile,
  onFocusMainWindow,
  onOpenPlugins,
  onRefreshStatus,
  onRefreshAccountUsage,
  onSendPrompt,
  onAbortChat,
  onNewSession,
  onNotify,
  onPickDir,
  onPickAttachment,
  onStagePastedFile,
  isActive = true,
  hasOpenModal = false,
  droppedAttachments,
  onConsumeDroppedAttachments,
}: Props) {
  const [input, setInput] = useState("");
  const [attachments, setAttachments] = useState<StagedAttachment[]>([]);
  const [queued, setQueued] = useState<Array<{ id: string; payload: string; display: string }>>([]);
  const [openMenu, setOpenMenu] = useState<OpenMenu>(null);
  const [modelSubmenu, setModelSubmenu] = useState<"effort" | "more" | null>(null);
  const [envSearch, setEnvSearch] = useState("");
  const [slashIndex, setSlashIndex] = useState(0);
  const [dispatching, setDispatching] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const [showLiveThinking, setShowLiveThinking] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const scrollEndRef = useRef<HTMLDivElement | null>(null);
  const composerRootRef = useRef<HTMLDivElement | null>(null);
  const sendingRef = useRef(false);

  useEffect(() => {
    if (!droppedAttachments || droppedAttachments.length === 0) return;
    setAttachments((prev) => [...prev, ...droppedAttachments]);
    onConsumeDroppedAttachments?.();
  }, [droppedAttachments, onConsumeDroppedAttachments]);

  const slashQuery = useMemo(() => {
    if (!input.startsWith("/") || input.includes("\n") || input.includes(" ")) return null;
    return input.toLowerCase();
  }, [input]);

  const filteredSlashCommands = useMemo(() => {
    if (slashQuery === null) return [];
    return SLASH_COMMANDS.filter((c) => c.cmd.startsWith(slashQuery));
  }, [slashQuery]);

  useEffect(() => {
    setSlashIndex(0);
  }, [slashQuery]);

  useEffect(() => {
    if (openMenu !== "model") setModelSubmenu(null);
    if (openMenu !== "env") setEnvSearch("");
  }, [openMenu]);

  const primaryModels = useMemo(() => {
    const list = availableModels.filter((m) => m.primary);
    if (list.length > 0) return list;
    return [
      { id: "opus", label: "Opus 5.6", family: "opus", primary: true },
      { id: "sonnet", label: "Sonnet 5.6", family: "sonnet", primary: true },
      { id: "fable", label: "Fable 5.2", family: "fable", primary: true },
      { id: "haiku", label: "Haiku 5.5", family: "haiku", primary: true },
    ];
  }, [availableModels]);

  const extraModels = useMemo(() => {
    const primaryIds = new Set(primaryModels.map((m) => m.id));
    return availableModels.filter((m) => !primaryIds.has(m.id));
  }, [availableModels, primaryModels]);

  // Global ⌘U / Ctrl+U shortcut to attach file (matching 115310.png) and menu number shortcuts
  useEffect(() => {
    if (!isActive || hasOpenModal) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if ((event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === "u") {
        event.preventDefault();
        void onPickAttachment().then((picked) => {
          if (picked) setAttachments((prev) => [...prev, picked]);
        });
        return;
      }
      const target = event.target as HTMLElement | null;
      const isEditable = Boolean(
        target &&
          (target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA" ||
            target.tagName === "SELECT" ||
            target.isContentEditable),
      );
      if (isEditable || event.metaKey || event.ctrlKey || event.altKey) return;
      if (openMenu === "permission" && ["1", "2", "3"].includes(event.key)) {
        const opt = PERMISSION_OPTIONS[Number(event.key) - 1];
        if (opt) {
          event.preventDefault();
          onChangePermissionMode(opt.value);
          setOpenMenu(null);
        }
      }
      if (openMenu === "model" && !modelSubmenu && ["1", "2", "3", "4"].includes(event.key)) {
        const opt = primaryModels[Number(event.key) - 1];
        if (opt) {
          event.preventDefault();
          onChangeModel(opt.id);
          setOpenMenu(null);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isActive, hasOpenModal, openMenu, modelSubmenu, primaryModels, onPickAttachment, onChangePermissionMode, onChangeModel]);

  const runSlashCommand = async (item: SlashCommandItem) => {
    if (item.kind === "local") {
      setInput("");
      if (item.cmd === "/clear") {
        onNewSession();
        onNotify("已新建空白会话");
      } else if (item.cmd === "/plan") {
        onChangePermissionMode("plan");
        onNotify("已切换权限模式：规划");
      } else if (item.cmd === "/auto") {
        onChangePermissionMode("auto");
        onNotify("已切换权限模式：自动");
      } else if (item.cmd === "/confirm") {
        onChangePermissionMode("acceptEdits");
        onNotify("已切换权限模式：接受编辑");
      } else if (item.cmd === "/opus") {
        onChangeModel("opus");
        onNotify("已切换模型：Opus");
      } else if (item.cmd === "/sonnet") {
        onChangeModel("sonnet");
        onNotify("已切换模型：Sonnet");
      } else if (item.cmd === "/haiku") {
        onChangeModel("haiku");
        onNotify("已切换模型：Haiku");
      }
      return;
    }
    const prompt = item.prompt ?? item.cmd;
    if (streaming) {
      setInput("");
      setQueued((prev) => [
        ...prev,
        {
          id: `q-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          payload: prompt,
          display: item.cmd,
        },
      ]);
      onNotify(`已将 ${item.cmd} 加入队列`);
      return;
    }
    if (sendingRef.current) return;
    sendingRef.current = true;
    try {
      const sent = await onSendPrompt(
        prompt,
        item.cmd === "/compact" ? "/compact" : `${item.cmd} · ${item.desc}`,
      );
      if (sent) {
        setInput("");
      }
    } finally {
      sendingRef.current = false;
    }
  };

  const copyText = (text: string) => {
    navigator.clipboard
      ?.writeText(text)
      .then(() => onNotify("已复制到剪贴板"))
      .catch(() => { });
  };

  const handleFilesAdded = async (files: FileList | File[]) => {
    const list = Array.from(files);
    if (list.length === 0) return;
    const staged: StagedAttachment[] = [];
    for (const file of list) {
      const att = await onStagePastedFile(file);
      if (att) staged.push(att);
    }
    if (staged.length > 0) {
      setAttachments((prev) => [...prev, ...staged]);
      onNotify(`已添加 ${staged.length} 个附件`);
    }
  };

  useEffect(() => {
    scrollEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [items.length, streamingText, todos.length, streaming]);

  useEffect(() => {
    if (!streaming) {
      setElapsedSec(0);
      setShowLiveThinking(false);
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
    if (!openMenu) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!composerRootRef.current?.contains(event.target as Node)) {
        setOpenMenu(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpenMenu(null);
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [openMenu]);

  useEffect(() => {
    if (streaming || dispatching || queued.length === 0) return;
    const [next, ...rest] = queued;
    setQueued(rest);
    setDispatching(true);
    void onSendPrompt(next.payload, next.display).finally(() => setDispatching(false));
  }, [streaming, dispatching, queued, onSendPrompt]);

  const renderEntries = useMemo<RenderEntry[]>(() => {
    const entries: RenderEntry[] = [];
    let pendingTools: ChatDisplayItem[] = [];
    const flushTools = () => {
      if (pendingTools.length === 0) return;
      entries.push({
        type: "tool-group",
        key: `tg-${pendingTools[0].id}`,
        items: pendingTools,
      });
      pendingTools = [];
    };
    for (const item of items) {
      if (item.role === "assistant" && item.kind === "tool") {
        if (item.tool_name === "TodoWrite") continue;
        pendingTools.push(item);
      } else {
        flushTools();
        entries.push({ type: "item", item });
      }
    }
    flushTools();
    return entries;
  }, [items]);

  const compose = () => {
    const text = input.trim();
    if (!text && attachments.length === 0) return null;
    const payload =
      attachments.length > 0
        ? `${attachments.map((att) => `附件：${att.guestPath}`).join("\n")}\n\n${text || "请查看这些附件。"}`
        : text;
    const display =
      attachments.length > 0
        ? `${attachments.map((att) => `📎 ${att.name}`).join("  ")}${text ? `\n${text}` : ""}`
        : text;
    return { payload, display };
  };

  const queueInput = () => {
    const composed = compose();
    if (!composed) return;
    setQueued((prev) => [
      ...prev,
      { id: `q-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`, ...composed },
    ]);
    setInput("");
    setAttachments([]);
    onNotify(`已加入队列（当前 ${queued.length + 1} 条）`);
  };

  const submit = async () => {
    const composed = compose();
    if (!composed) return;
    if (sendingRef.current) return;
    if (streaming) {
      queueInput();
      return;
    }
    sendingRef.current = true;
    try {
      const sent = await onSendPrompt(composed.payload, composed.display);
      if (sent) {
        setInput("");
        setAttachments([]);
      }
    } finally {
      sendingRef.current = false;
    }
  };

  const handleStop = async () => {
    setQueued([]);
    await onAbortChat();
  };

  const activeModelObj =
    availableModels.find((m) => m.id === model) ??
    primaryModels.find((m) => m.id === model);
  const activeModelLabel =
    model === "auto"
      ? "默认模型"
      : activeModelObj?.label ?? MODEL_OPTIONS.find((m) => m.value === model)?.label ?? model;
  const activeEffortLabel = EFFORT_OPTIONS.find((e) => e.value === effort)?.label ?? effort;
  const activePermLabel = PERMISSION_OPTIONS.find((p) => p.value === permissionMode)?.label ?? permissionMode;
  const activeTranslationLabel =
    TRANSLATION_OPTIONS.find((t) => t.value === translationMode)?.label ?? "原文";
  const upstreamLangLabel = formatUpstreamLangLabel(upstreamLang);
  const liveParts = splitLiveLabel(streamingLabel);
  const canSend = Boolean(input.trim() || attachments.length > 0);

  // Real VM & Proxy metrics for the Workspace Runtime ring
  const memUsed = runtime?.vm.memory_used_mb ?? 0;
  const memLimit = runtime?.vm.memory_limit_mb ?? 0;
  const memPct = memLimit > 0 ? Math.min(100, Math.round((memUsed / memLimit) * 100)) : 0;
  const cpuPct = Math.min(100, Math.max(0, Math.round(runtime?.vm.cpu_percent ?? 0)));
  const vcpuCount = runtime?.vm.vcpu_count ?? 0;
  const cacheHits = runtime?.metrics.cache_hits ?? 0;
  const cacheMisses = runtime?.metrics.cache_misses ?? 0;
  const cacheTotal = cacheHits + cacheMisses;
  const cachePct = cacheTotal > 0 ? Math.round((cacheHits / cacheTotal) * 100) : 0;
  const translatorCalls = runtime?.metrics.translator_calls ?? 0;
  const translatorFallbacks = runtime?.metrics.translator_fallbacks ?? 0;
  const roundtripRestores = runtime?.metrics.roundtrip_restores ?? 0;
  const runPromptTok = runtime?.metrics.translator_prompt_tokens ?? 0;
  const runCompletionTok = runtime?.metrics.translator_completion_tokens ?? 0;
  const runTotalTok = runtime?.metrics.translator_total_tokens ?? (runPromptTok + runCompletionTok);
  const runAvgLatencyMs =
    translatorCalls > 0
      ? Math.round((runtime?.metrics.translator_total_latency_ms ?? 0) / translatorCalls)
      : 0;
  const runSavedTok = runtime?.metrics.cache_saved_tokens ?? 0;
  const cacheEntries = runtime?.cache.translation_entries ?? 0;
  const cacheTotalHits = runtime?.cache.total_hits ?? 0;
  const lifetimeTotalTok = runtime?.cache.lifetime_total_tokens ?? 0;
  const lifetimeSavedTok = runtime?.cache.lifetime_saved_tokens ?? 0;
  const effectiveLastHitAt = Math.max(
    runtime?.metrics.last_cache_hit_at ?? 0,
    runtime?.cache.last_hit_at ?? 0,
  );
  const oldestCacheAt = runtime?.cache.oldest_created_at ?? null;
  const ringPct = Math.max(12, memPct || cpuPct || 25);
  const ringCircumference = 2 * Math.PI * 6;
  const ringDashOffset = ringCircumference * (1 - ringPct / 100);

  // Real Account Plan Usage (5-hour & 7-day limits) for the second ring
  const fiveHourPct = accountUsage?.five_hour?.utilization ?? 0;
  const sevenDayPct = accountUsage?.seven_day?.utilization ?? 0;
  const quotaRingPct = accountUsage?.available
    ? Math.max(fiveHourPct, sevenDayPct)
    : 0;
  const quotaRingDashOffset =
    ringCircumference * (1 - Math.max(0, Math.min(100, quotaRingPct)) / 100);

  const filteredEnvs = useMemo(() => {
    const kw = envSearch.trim().toLowerCase();
    if (!kw) return vmEnvs;
    return vmEnvs.filter((e) => e.name.toLowerCase().includes(kw) || e.id.toLowerCase().includes(kw));
  }, [vmEnvs, envSearch]);

  return (
    <div className="flex-1 min-h-0 flex flex-col bg-white">
      <div className="flex-1 min-h-0 overflow-y-auto bg-white">
        <div className="max-w-[820px] mx-auto w-full px-8 py-6 space-y-4">
          {items.length === 0 && !streaming && (
            <div className="pt-[14vh] text-center space-y-5">
              <div>
                <div className="text-[24px] font-semibold tracking-tight text-[#1F1E1D]">
                  今天想做什么？
                </div>
                <div className="mt-1.5 text-[13.5px] text-[#8A8A86]">
                  {selectedDirName ? `${selectedDirName} · ` : ""}
                  {sessionTitle || "新建工作会话"}
                </div>
              </div>
              <div className="mx-auto max-w-[440px] space-y-2 text-left">
                {STARTER_PROMPTS.map((starter) => (
                  <button
                    key={starter.title}
                    type="button"
                    onClick={() => void onSendPrompt(starter.prompt, starter.title)}
                    className="w-full rounded-2xl border border-[#E8E8E6] bg-white hover:border-[#D1D1D0] hover:bg-[#FBFBFA] px-4 py-3 text-[13.5px] text-[#3D3B37] transition cursor-pointer flex items-center justify-between gap-2"
                  >
                    <span className="truncate">{starter.title}</span>
                    <ArrowRight className="w-3.5 h-3.5 text-[#9A9893] shrink-0" />
                  </button>
                ))}
              </div>
            </div>
          )}

          {renderEntries.map((entry) => {
            if (entry.type === "tool-group") {
              return <OfficialToolGroupRow key={entry.key} items={entry.items} onCopy={copyText} />;
            }
            const { item } = entry;
            if (item.role === "user") {
              return (
                <div key={item.id} className="flex justify-end pt-1">
                  <div className="max-w-[84%] rounded-2xl border border-[#E8E8E6] bg-[#F5F5F4] px-4 py-2.5 text-[14.5px] leading-[1.6] text-[#1F1E1D] whitespace-pre-wrap break-words select-text">
                    <div>{item.text}</div>
                    {item.translating && (
                      <div className="mt-2 pt-2 border-t border-[#E6E6E3] flex items-center gap-1.5 text-[12px] text-[#0EA5E9]">
                        <span className="h-1.5 w-1.5 rounded-full bg-[#0EA5E9] animate-pulse" />
                        <span>正在翻译为{upstreamLangLabel}并发送给 Claude…</span>
                      </div>
                    )}
                    {!item.translating && item.translated_text && (
                      <div className="mt-2.5 pt-2 border-t border-[#E6E6E3] space-y-1">
                        <div className="flex items-center justify-between gap-3 text-[11.5px] text-[#8A8A86]">
                          <span className="inline-flex items-center gap-1">
                            <Languages className="w-3 h-3 text-[#0EA5E9]" />
                            已译为{upstreamLangLabel}发送
                          </span>
                          <button
                            type="button"
                            onClick={() => copyText(item.translated_text || "")}
                            className="inline-flex items-center gap-1 hover:text-[#1F1E1D] cursor-pointer"
                          >
                            <Copy className="w-3 h-3" />
                            复制{upstreamLangLabel}
                          </button>
                        </div>
                        <div className="text-[13.5px] leading-[1.6] text-[#4A4844] whitespace-pre-wrap break-words">
                          {item.translated_text}
                        </div>
                      </div>
                    )}
                  </div>
                </div>
              );
            }
            if (item.kind === "thinking") {
              return (
                <details
                  key={item.id}
                  className="rounded-xl border border-[#E8E8E6] bg-[#FBFBFA] px-3.5 py-2 text-[13px] text-[#787570]"
                >
                  <summary className="cursor-pointer select-none font-medium hover:text-[#1F1E1D]">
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
                  className="rounded-xl border border-[#F5D0D0] bg-[#FDF6F6] px-4 py-2.5 text-[13.5px] text-[#B42318] whitespace-pre-wrap select-text"
                >
                  {item.text}
                </div>
              );
            }
            return (
              <div key={item.id} className="group/msg space-y-1">
                <MarkdownBlock
                  content={item.text || ""}
                  variant="official"
                  onCopy={copyText}
                />
                {item.text && (
                  <div className="opacity-0 group-hover/msg:opacity-100 transition flex items-center gap-1 pt-0.5">
                    <button
                      type="button"
                      onClick={() => copyText(item.text || "")}
                      title="复制回复"
                      className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] text-[#8A8A86] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
                    >
                      <Copy className="w-3 h-3" />
                      复制
                    </button>
                  </div>
                )}
              </div>
            );
          })}

          {streaming && streamingText && (
            <MarkdownBlock
              content={streamingText}
              variant="official"
              onCopy={copyText}
            />
          )}

          <div id="official-todo">
            <TodoChecklistCard todos={todos} variant="official" />
          </div>

          {streaming && (
            <div className="pt-1 space-y-2">
              <button
                type="button"
                onClick={() => {
                  if (streamingThinking) setShowLiveThinking((v) => !v);
                }}
                className={`inline-flex max-w-full items-center gap-2 text-[14px] ${
                  streamingThinking ? "cursor-pointer hover:text-[#1F1E1D]" : "cursor-default"
                }`}
              >
                <span className="inline-flex items-center gap-[3px] shrink-0" aria-hidden="true">
                  <span className="h-[4px] w-[4px] rounded-full bg-[#0EA5E9] animate-bounce [animation-delay:-0.24s]" />
                  <span className="h-[4px] w-[4px] rounded-full bg-[#0EA5E9]/75 animate-bounce [animation-delay:-0.12s]" />
                  <span className="h-[4px] w-[4px] rounded-full bg-[#0EA5E9]/45 animate-bounce" />
                </span>
                <span className="truncate text-[#787570]">
                  {liveParts.verb}
                  {liveParts.target && (
                    <span className="ml-1 text-[#1F1E1D] font-normal">{liveParts.target}</span>
                  )}
                </span>
                <span className="text-[13.5px] text-[#8A8A86] tabular-nums shrink-0">
                  {formatElapsed(elapsedSec)}
                </span>
                {streamingThinking &&
                  (showLiveThinking ? (
                    <ChevronDown className="w-3.5 h-3.5 text-[#9A9893] shrink-0" />
                  ) : (
                    <ChevronRight className="w-3.5 h-3.5 text-[#9A9893] shrink-0" />
                  ))}
              </button>
              {showLiveThinking && streamingThinking && (
                <div className="rounded-xl border border-[#E8E8E6] bg-[#FBFBFA] px-3.5 py-2.5 text-[12.5px] leading-relaxed text-[#6E6B65] whitespace-pre-wrap select-text max-h-56 overflow-y-auto">
                  {streamingThinking}
                </div>
              )}
            </div>
          )}

          <div ref={scrollEndRef} className="h-4" />
        </div>
      </div>

      {/* Composer & Official Bottom Bar (matching 115212-115310) */}
      <div
        ref={composerRootRef}
        onDragOver={(event) => {
          if (event.dataTransfer?.types?.includes("Files")) {
            event.preventDefault();
          }
        }}
        onDrop={(event) => {
          if (event.dataTransfer?.files && event.dataTransfer.files.length > 0) {
            event.preventDefault();
            void handleFilesAdded(event.dataTransfer.files);
          }
        }}
        className="shrink-0 bg-white px-8 pb-3 pt-1.5"
      >
        <div className="max-w-[820px] mx-auto w-full">
          {queued.length > 0 && (
            <div className="mb-2 rounded-xl border border-[#E8E8E6] bg-[#FBFBFA] px-3 py-2 space-y-1.5">
              <div className="flex items-center justify-between text-[11.5px] text-[#8A8A86]">
                <span className="font-medium text-[#0EA5E9]">
                  待发送队列（{queued.length}）
                </span>
                <button
                  type="button"
                  onClick={() => setQueued([])}
                  className="hover:text-[#1F1E1D] cursor-pointer"
                >
                  清空
                </button>
              </div>
              {queued.map((item, idx) => (
                <div
                  key={item.id}
                  className="flex items-center gap-2 rounded-lg bg-white border border-[#E8E8E6]/80 px-2.5 py-1 text-[12.5px] text-[#3D3B37]"
                >
                  <span className="text-[11px] font-mono text-[#8A8A86] shrink-0">#{idx + 1}</span>
                  <span className="truncate flex-1">{item.display.replace(/\n+/g, " ")}</span>
                  <button
                    type="button"
                    onClick={() => setQueued((prev) => prev.filter((q) => q.id !== item.id))}
                    title="移出队列"
                    className="p-0.5 text-[#8A8A86] hover:text-[#1F1E1D] cursor-pointer shrink-0"
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>
              ))}
            </div>
          )}

          {/* Composer Card (115310.png) */}
          <div className="relative rounded-[20px] border border-[#DFDFDD] bg-white px-3 py-2 shadow-[0_1px_2px_rgba(0,0,0,0.03)] focus-within:border-[#0EA5E9] focus-within:ring-2 focus-within:ring-[#0EA5E9]/15 transition">
            {filteredSlashCommands.length > 0 && (
              <div className="absolute bottom-full left-0 right-0 mb-2 z-30 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl max-h-64 overflow-y-auto">
                <div className="px-2.5 py-1 text-[11px] font-medium text-[#8A8A86]">
                  斜线指令（↑↓ 选择，Enter 执行）
                </div>
                {filteredSlashCommands.map((cmd, idx) => (
                  <button
                    key={cmd.cmd}
                    type="button"
                    onMouseDown={(event) => {
                      event.preventDefault();
                      void runSlashCommand(cmd);
                    }}
                    className={`w-full flex items-center justify-between gap-3 rounded-xl px-2.5 py-1.5 text-left transition cursor-pointer ${
                      idx === slashIndex ? "bg-[#F0F9FF] text-[#0369A1]" : "hover:bg-[#F0EFEC] text-[#1F1E1D]"
                    }`}
                  >
                    <span className="font-mono text-[12.5px] font-medium">{cmd.label}</span>
                    <span className="text-[12px] text-[#8A8A86] truncate">{cmd.desc}</span>
                  </button>
                ))}
              </div>
            )}

            {attachments.length > 0 && (
              <div className="mb-2 flex flex-wrap gap-1.5 px-1">
                {attachments.map((att, idx) => (
                  <div
                    key={`${att.guestPath}-${idx}`}
                    title={att.guestPath}
                    className="inline-flex max-w-full items-center gap-1.5 rounded-lg border border-[#E8E8E6] bg-[#FBFBFA] px-2 py-1 text-[12px] text-[#4A4844]"
                  >
                    <Paperclip className="w-3.5 h-3.5 text-[#0EA5E9] shrink-0" />
                    <span className="truncate max-w-[240px]">{att.name}</span>
                    <button
                      type="button"
                      onClick={() =>
                        setAttachments((prev) => prev.filter((_, i) => i !== idx))
                      }
                      title="移除附件"
                      className="p-0.5 rounded text-[#8A8A86] hover:text-[#1F1E1D] cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </div>
                ))}
              </div>
            )}

            <div className="flex items-end gap-2">
              {/* + Button matching 115310.png */}
              <div className="relative shrink-0 mb-0.5">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "plus" ? null : "plus"))}
                  title="新增文件、文件夹、斜线指令或外挂程式"
                  className={`w-8 h-8 rounded-lg flex items-center justify-center transition cursor-pointer ${
                    openMenu === "plus"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#5C5A55] hover:bg-[#F0EFEC] hover:text-[#1F1E1D]"
                  }`}
                >
                  <Plus className="w-[18px] h-[18px]" />
                </button>
                {openMenu === "plus" && (
                  <div className="absolute bottom-full left-0 mb-2.5 z-30 w-64 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13.5px]">
                    <button
                      type="button"
                      onClick={async () => {
                        setOpenMenu(null);
                        const picked = await onPickAttachment();
                        if (picked) setAttachments((prev) => [...prev, picked]);
                      }}
                      className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <Paperclip className="w-4 h-4 text-[#5C5A55] shrink-0" />
                      <span className="flex-1">新增文件或图片</span>
                      <span className="text-[12px] text-[#8A8A86]">⌘U</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setOpenMenu(null);
                        void onPickDir();
                      }}
                      className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <FolderOpen className="w-4 h-4 text-[#5C5A55] shrink-0" />
                      <span className="flex-1">新增文件夹</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setOpenMenu(null);
                        setInput("/");
                        textareaRef.current?.focus();
                      }}
                      className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <Slash className="w-4 h-4 text-[#5C5A55] shrink-0" />
                      <span className="flex-1">斜线指令</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setOpenMenu(null);
                        onOpenPlugins();
                      }}
                      className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <Plug className="w-4 h-4 text-[#5C5A55] shrink-0" />
                      <span className="flex-1">外挂程式</span>
                      <ChevronRight className="w-3.5 h-3.5 text-[#8A8A86]" />
                    </button>
                  </div>
                )}
              </div>

              <textarea
                ref={textareaRef}
                rows={1}
                value={input}
                onChange={(event) => setInput(event.target.value)}
                onPaste={(event) => {
                  const files = event.clipboardData?.files;
                  if (files && files.length > 0) {
                    event.preventDefault();
                    void handleFilesAdded(files);
                  }
                }}
                onKeyDown={(event) => {
                  if (filteredSlashCommands.length > 0) {
                    if (event.key === "ArrowDown") {
                      event.preventDefault();
                      setSlashIndex((i) => (i + 1) % filteredSlashCommands.length);
                      return;
                    }
                    if (event.key === "ArrowUp") {
                      event.preventDefault();
                      setSlashIndex((i) =>
                        (i - 1 + filteredSlashCommands.length) % filteredSlashCommands.length,
                      );
                      return;
                    }
                    if (event.key === "Escape") {
                      event.preventDefault();
                      setInput("");
                      return;
                    }
                    if ((event.key === "Enter" || event.key === "Tab") && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      void runSlashCommand(filteredSlashCommands[slashIndex] ?? filteredSlashCommands[0]);
                      return;
                    }
                  }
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
                    : "描述任务或提出问题"
                }
                className="flex-1 resize-none bg-transparent text-[14.5px] leading-6 text-[#1F1E1D] placeholder:text-[#9A9893] focus:outline-none max-h-[160px] py-1 select-text"
              />

              <div className="flex items-center gap-1.5 shrink-0 mb-0.5">
                {streaming ? (
                  <>
                    {canSend && (
                      <button
                        type="button"
                        onClick={queueInput}
                        title="加入发送队列（Ctrl+Enter）"
                        className="h-7 rounded-lg border border-[#E8E8E6] bg-[#FBFBFA] hover:bg-[#F0EFEC] px-2.5 text-[12px] font-medium text-[#0EA5E9] transition cursor-pointer"
                      >
                        排队
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => void handleStop()}
                      title="停止生成"
                      className="w-7 h-7 rounded-[8px] bg-[#1F1E1D] hover:bg-[#383633] text-white flex items-center justify-center transition cursor-pointer"
                    >
                      <Square className="w-2.5 h-2.5 fill-current" />
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    onClick={() => void submit()}
                    disabled={!canSend}
                    title="发送（Enter）"
                    className="w-7 h-7 rounded-[8px] bg-[#0EA5E9] hover:bg-[#0284C7] text-white flex items-center justify-center transition cursor-pointer disabled:opacity-30 disabled:cursor-default"
                  >
                    <ArrowUp className="w-4 h-4 stroke-[2.5]" />
                  </button>
                )}
              </div>
            </div>
          </div>

          {/* Official Bottom Controls Row (matching 115212, 115219, 115231, 115237, 115246) */}
          <div className="mt-2 px-0.5 flex items-center justify-between gap-2 text-[13px]">
            {/* Left: Environment + Folder + Translation */}
            <div className="flex items-center gap-1 min-w-0">
              {/* Environment Selector (115212.png) */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "env" ? null : "env"))}
                  className={`inline-flex items-center gap-1.5 rounded-lg px-2 py-1 transition cursor-pointer ${
                    openMenu === "env"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#3D3B37] hover:bg-[#F0EFEC]"
                  }`}
                >
                  <Monitor className="w-3.5 h-3.5 text-[#5C5A55] shrink-0" />
                  <span className="truncate max-w-[110px]">{vmLabel}</span>
                  <ChevronDown className="w-3 h-3 text-[#8A8A86] shrink-0" />
                </button>
                {openMenu === "env" && (
                  <div className="absolute bottom-full left-0 mb-2 z-30 w-64 rounded-2xl border border-[#E8E8E6] bg-white shadow-xl overflow-hidden text-[13px]">
                    <div className="px-3 py-2 border-b border-[#F0EFEC] flex items-center gap-2">
                      <Search className="w-3.5 h-3.5 text-[#8A8A86] shrink-0" />
                      <input
                        value={envSearch}
                        onChange={(e) => setEnvSearch(e.target.value)}
                        placeholder="搜寻环境"
                        className="w-full bg-transparent text-[13px] text-[#1F1E1D] placeholder:text-[#9A9893] focus:outline-none select-text"
                      />
                    </div>
                    <div className="p-1.5 max-h-56 overflow-y-auto">
                      <div className="px-2.5 py-1 text-[11.5px] text-[#8A8A86]">隔离虚拟机</div>
                      {filteredEnvs.map((env) => {
                        const active = env.id === activeProfileId;
                        return (
                          <button
                            key={env.id}
                            type="button"
                            onClick={() => {
                              setOpenMenu(null);
                              if (!active) void onSwitchProfile(env.id);
                            }}
                            className="w-full flex items-center justify-between gap-2 rounded-xl px-2.5 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                          >
                            <span className="truncate">{env.name}</span>
                            {active && <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />}
                          </button>
                        );
                      })}
                    </div>
                    <div className="border-t border-[#F0EFEC] p-1.5">
                      <button
                        type="button"
                        onClick={() => {
                          setOpenMenu(null);
                          void onFocusMainWindow();
                        }}
                        className="w-full flex items-center gap-2 rounded-xl px-2.5 py-2 text-left text-[#3D3B37] hover:bg-[#F0EFEC] cursor-pointer"
                      >
                        <Plus className="w-3.5 h-3.5 text-[#6E6B65]" />
                        在主窗口管理环境
                      </button>
                    </div>
                  </div>
                )}
              </div>

              {/* Project Folder Selector (115219.png) */}
              <div className="relative min-w-0">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "folder" ? null : "folder"))}
                  title={selectedDir ?? "选择工作目录"}
                  className={`inline-flex items-center gap-1.5 rounded-lg px-2 py-1 transition cursor-pointer max-w-[200px] ${
                    openMenu === "folder"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#3D3B37] hover:bg-[#F0EFEC]"
                  }`}
                >
                  <FolderOpen className="w-3.5 h-3.5 text-[#5C5A55] shrink-0" />
                  <span className="truncate">{selectedDirName || "选择文件夹"}</span>
                  <ChevronDown className="w-3 h-3 text-[#8A8A86] shrink-0" />
                </button>
                {openMenu === "folder" && (
                  <div className="absolute bottom-full left-0 mb-2 z-30 w-64 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13.5px]">
                    <div className="px-3 py-1.5 text-[11.5px] text-[#8A8A86]">最近使用</div>
                    <div className="max-h-56 overflow-y-auto space-y-0.5">
                      {projectMounts.map((mount) => {
                        const label =
                          mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name;
                        const active = selectedDir === mount.host_path;
                        return (
                          <button
                            key={mount.host_path}
                            type="button"
                            onClick={() => {
                              setOpenMenu(null);
                              onSelectDir(mount.host_path);
                            }}
                            title={mount.host_path}
                            className="w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                          >
                            <span className="truncate">{label}</span>
                            {active && <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />}
                          </button>
                        );
                      })}
                      {projectMounts.length === 0 && (
                        <div className="px-3 py-2 text-[12px] text-[#8A8A86]">尚未授权项目文件夹</div>
                      )}
                    </div>
                    <div className="my-1.5 border-t border-[#F0EFEC]" />
                    <button
                      type="button"
                      onClick={() => {
                        setOpenMenu(null);
                        void onPickDir();
                      }}
                      className="w-full flex items-center gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <FolderPlus className="w-4 h-4 text-[#5C5A55]" />
                      开启文件夹
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setOpenMenu(null);
                        onNewSession();
                      }}
                      className="w-full flex items-center gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                    >
                      <RotateCcw className="w-4 h-4 text-[#5C5A55]" />
                      从头开始
                    </button>
                  </div>
                )}
              </div>

              {/* Subtle Translation Switcher */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "translation" ? null : "translation"))}
                  title={
                    translatorReady
                      ? `翻译模式：${activeTranslationLabel}`
                      : "未配置翻译 API Key，当前将直发原文"
                  }
                  className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[12.5px] transition cursor-pointer ${
                    openMenu === "translation"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#6E6B65] hover:bg-[#F0EFEC] hover:text-[#1F1E1D]"
                  }`}
                >
                  <Languages className="w-3.5 h-3.5 text-[#8A8A86]" />
                  <span>{activeTranslationLabel}</span>
                  {translationMode !== "off" && (
                    <span
                      className={`h-1.5 w-1.5 rounded-full ${
                        translatorReady ? "bg-[#0EA5E9]" : "bg-[#D97706]"
                      }`}
                    />
                  )}
                </button>
                {openMenu === "translation" && (
                  <div className="absolute bottom-full left-0 mb-2 z-30 w-60 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl">
                    <div className="px-2.5 py-1 text-[11.5px] text-[#8A8A86]">
                      翻译模式{!translatorReady ? "（未配 API Key）" : ""}
                    </div>
                    {TRANSLATION_OPTIONS.map((opt) => {
                      const dynamicDesc =
                        opt.value === "zh_only"
                          ? `译为${upstreamLangLabel}发出，回复译为中文`
                          : opt.value === "bilingual"
                            ? `译为${upstreamLangLabel}发出，回复保留原文与中文对照`
                            : opt.desc;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          onClick={() => {
                            setOpenMenu(null);
                            void onChangeTranslationMode(opt.value);
                          }}
                          className="w-full flex items-start gap-2 rounded-xl px-2.5 py-1.5 text-left hover:bg-[#F0EFEC] cursor-pointer"
                        >
                          <div className="flex-1 min-w-0">
                            <div className="text-[13px] font-medium text-[#1F1E1D]">{opt.label}</div>
                            <div className="text-[11px] text-[#8A8A86]">{dynamicDesc}</div>
                          </div>
                          {translationMode === opt.value && (
                            <Check className="w-4 h-4 text-[#0EA5E9] mt-0.5 shrink-0" />
                          )}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>

            {/* Right: Combined Model + Effort (115231.png), Permission (115237.png), Usage Ring (115246.png) */}
            <div className="flex items-center gap-1 shrink-0">
              {/* Combined Model + Effort Trigger (115231.png) */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "model" ? null : "model"))}
                  title="切换模型与投入程度（--model / --effort）"
                  className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[13px] transition cursor-pointer ${
                    openMenu === "model"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
                  }`}
                >
                  <span className="font-normal">{activeModelLabel}</span>
                  <span className="text-[#8A8A86]">{activeEffortLabel}</span>
                </button>

                {openMenu === "model" && (
                  <div className="absolute bottom-full right-0 mb-2 z-30 flex items-end gap-2">
                    {/* Left Flyout Submenu: Effort (115231.png) */}
                    {modelSubmenu === "effort" && (
                      <div className="w-[300px] rounded-2xl border border-[#E8E8E6] bg-white p-2 shadow-xl text-[13.5px]">
                        <div className="px-2.5 py-1.5 text-[12px] leading-relaxed text-[#6E6B65]">
                          较高的投入程度代表回应更详尽，但需要更长时间，且会更快消耗您的使用量限制。
                        </div>
                        <div className="mt-1 space-y-0.5">
                          {EFFORT_OPTIONS.map((opt) => (
                            <button
                              key={opt.value}
                              type="button"
                              onClick={() => {
                                onChangeEffort(opt.value);
                                setOpenMenu(null);
                              }}
                              className="w-full flex items-center justify-between gap-2 rounded-xl px-2.5 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                            >
                              <div className="flex items-center gap-2">
                                <span>{opt.label}</span>
                                {opt.badge && (
                                  <span
                                    className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] ${
                                      opt.warn
                                        ? "bg-[#FEF7E6] text-[#9A6700]"
                                        : "bg-[#F3F3F1] text-[#6E6B65]"
                                    }`}
                                  >
                                    {opt.warn && <AlertTriangle className="w-3 h-3" />}
                                    {opt.badge}
                                  </span>
                                )}
                              </div>
                              {effort === opt.value && (
                                <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />
                              )}
                            </button>
                          ))}
                        </div>
                      </div>
                    )}

                    {/* Left Flyout Submenu: More Models + Refresh */}
                    {modelSubmenu === "more" && (
                      <div className="w-[270px] rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13px]">
                        <div className="px-3 py-1.5 flex items-center justify-between text-[11.5px] text-[#8A8A86]">
                          <span>全部可用模型</span>
                          <button
                            type="button"
                            disabled={refreshingModels}
                            onClick={() => void onRefreshModels()}
                            className="inline-flex items-center gap-1 text-[#0EA5E9] hover:text-[#0284C7] cursor-pointer disabled:opacity-50"
                          >
                            <RefreshCw className={`w-3 h-3 ${refreshingModels ? "animate-spin" : ""}`} />
                            刷新
                          </button>
                        </div>
                        <div className="max-h-64 overflow-y-auto space-y-0.5">
                          <button
                            type="button"
                            onClick={() => {
                              onChangeModel("auto");
                              setOpenMenu(null);
                            }}
                            className="w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                          >
                            <span>默认模型（跟随账号）</span>
                            {model === "auto" && <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />}
                          </button>
                          {extraModels.map((opt) => (
                            <button
                              key={opt.id}
                              type="button"
                              onClick={() => {
                                onChangeModel(opt.id);
                                setOpenMenu(null);
                              }}
                              title={opt.id}
                              className="w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                            >
                              <div className="min-w-0">
                                <div className="truncate">{opt.label}</div>
                                <div className="text-[10.5px] font-mono text-[#9A9893] truncate">
                                  {opt.id}
                                </div>
                              </div>
                              {model === opt.id && (
                                <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />
                              )}
                            </button>
                          ))}
                        </div>
                      </div>
                    )}

                    {/* Main Model Card (115231.png) */}
                    <div className="w-[248px] rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13.5px]">
                      <div className="px-3 py-1.5 flex items-center justify-between text-[11.5px] text-[#8A8A86]">
                        <span>模型 · 此工作阶段</span>
                        <button
                          type="button"
                          disabled={refreshingModels}
                          onClick={() => void onRefreshModels()}
                          title="从虚拟机实时刷新最新模型列表"
                          className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-[#6E6B65] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer disabled:opacity-50"
                        >
                          <RefreshCw className={`w-3 h-3 ${refreshingModels ? "animate-spin" : ""}`} />
                          刷新
                        </button>
                      </div>
                      <div className="space-y-0.5">
                        {primaryModels.map((opt, idx) => {
                          const active = model === opt.id;
                          return (
                            <button
                              key={opt.id}
                              type="button"
                              onMouseEnter={() => setModelSubmenu(null)}
                              onClick={() => {
                                onChangeModel(opt.id);
                                setOpenMenu(null);
                              }}
                              title={opt.id}
                              className="w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                            >
                              <span className="truncate">{opt.label}</span>
                              {active ? (
                                <Check className="w-4 h-4 text-[#0EA5E9] shrink-0" />
                              ) : (
                                <span className="text-[12px] text-[#8A8A86] tabular-nums">
                                  {idx + 1}
                                </span>
                              )}
                            </button>
                          );
                        })}
                      </div>
                      <div className="my-1.5 border-t border-[#F0EFEC]" />
                      <button
                        type="button"
                        onMouseEnter={() => setModelSubmenu("effort")}
                        onClick={() =>
                          setModelSubmenu((cur) => (cur === "effort" ? null : "effort"))
                        }
                        className={`w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left transition cursor-pointer ${
                          modelSubmenu === "effort"
                            ? "bg-[#EAEAE7] text-[#1F1E1D]"
                            : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
                        }`}
                      >
                        <span>投入程度</span>
                        <span className="inline-flex items-center gap-1 text-[12.5px] text-[#6E6B65]">
                          {activeEffortLabel}
                          <ChevronRight className="w-3.5 h-3.5" />
                        </span>
                      </button>
                      <button
                        type="button"
                        onMouseEnter={() => setModelSubmenu("more")}
                        onClick={() =>
                          setModelSubmenu((cur) => (cur === "more" ? null : "more"))
                        }
                        className={`w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left transition cursor-pointer ${
                          modelSubmenu === "more"
                            ? "bg-[#EAEAE7] text-[#1F1E1D]"
                            : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
                        }`}
                      >
                        <span>更多模型</span>
                        <ChevronRight className="w-3.5 h-3.5 text-[#6E6B65]" />
                      </button>
                    </div>
                  </div>
                )}
              </div>

              {/* Permission Mode Selector (115237.png) */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setOpenMenu((m) => (m === "permission" ? null : "permission"))}
                  title="切换权限模式"
                  className={`inline-flex items-center rounded-lg px-2.5 py-1 text-[13px] transition cursor-pointer ${
                    openMenu === "permission"
                      ? "bg-[#E7E7E5] text-[#1F1E1D]"
                      : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
                  }`}
                >
                  {activePermLabel}
                </button>
                {openMenu === "permission" && (
                  <div className="absolute bottom-full right-0 mb-2 z-30 w-[336px] rounded-2xl border border-[#E8E8E6] bg-white p-2 shadow-xl">
                    <div className="px-3 py-1.5 text-[12px] text-[#8A8A86]">权限 · 此工作阶段</div>
                    <div className="space-y-1">
                      {PERMISSION_OPTIONS.map((opt, idx) => {
                        const active = permissionMode === opt.value;
                        return (
                          <button
                            key={opt.value}
                            type="button"
                            onClick={() => {
                              onChangePermissionMode(opt.value);
                              setOpenMenu(null);
                            }}
                            className={`w-full flex items-start gap-2.5 rounded-xl px-3 py-2.5 text-left transition cursor-pointer ${
                              active ? "bg-[#EAEAE7]" : "hover:bg-[#F5F5F3]"
                            }`}
                          >
                            <div className="flex-1 min-w-0">
                              <div className="text-[14px] font-medium text-[#1F1E1D]">
                                {opt.label}
                              </div>
                              <div className="mt-0.5 text-[12px] text-[#6E6B65] leading-snug">
                                {opt.desc}
                              </div>
                            </div>
                            {active ? (
                              <Check className="w-4 h-4 text-[#0EA5E9] mt-0.5 shrink-0" />
                            ) : (
                              <span className="text-[12.5px] text-[#8A8A86] tabular-nums mt-0.5 shrink-0">
                                {idx + 1}
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>

              {/* Ring 1: Workspace VM & Proxy Status Ring */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => {
                    const next = openMenu === "runtime" ? null : "runtime";
                    setOpenMenu(next);
                    if (next === "runtime") void onRefreshStatus();
                  }}
                  title="查看工作区运行状态（VM 内存 / CPU / 缓存）"
                  className={`w-7 h-7 rounded-lg flex items-center justify-center transition cursor-pointer ${
                    openMenu === "runtime" ? "bg-[#E7E7E5]" : "hover:bg-[#F0EFEC]"
                  }`}
                >
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 16 16"
                    className={streaming ? "animate-spin" : "-rotate-90"}
                    aria-hidden="true"
                  >
                    <circle
                      cx="8"
                      cy="8"
                      r="6"
                      fill="none"
                      stroke="#DCDCD9"
                      strokeWidth="1.8"
                    />
                    <circle
                      cx="8"
                      cy="8"
                      r="6"
                      fill="none"
                      stroke="#0EA5E9"
                      strokeWidth="1.8"
                      strokeLinecap="round"
                      strokeDasharray={ringCircumference}
                      strokeDashoffset={streaming ? ringCircumference * 0.65 : ringDashOffset}
                    />
                  </svg>
                </button>

                {openMenu === "runtime" && (
                  <div className="absolute bottom-full right-0 mb-2 z-30 w-[376px] rounded-2xl border border-[#E8E8E6] bg-white p-4 shadow-xl space-y-3 text-[13px]">
                    <div className="flex items-center justify-between">
                      <span className="text-[12.5px] text-[#6E6B65]">
                        工作区运行状态 · {planBadge}
                      </span>
                      <button
                        type="button"
                        onClick={() => void onRefreshStatus()}
                        className="inline-flex items-center gap-1 text-[12.5px] font-medium text-[#1F1E1D] hover:text-[#0EA5E9] cursor-pointer"
                      >
                        刷新状态
                        <ArrowRight className="w-3.5 h-3.5" />
                      </button>
                    </div>

                    <div className="space-y-1.5">
                      <div className="flex items-center justify-between text-[13px]">
                        <span className="font-medium text-[#1F1E1D]">虚拟机内存</span>
                        <span className="text-[12px] text-[#6E6B65] tabular-nums">
                          {memLimit > 0 ? `${Math.round(memUsed)}MB / ${Math.round(memLimit)}MB · ${memPct}%` : "统计中"}
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                        <div
                          className="h-full rounded-full bg-[#0EA5E9] transition-all"
                          style={{ width: `${memPct}%` }}
                        />
                      </div>
                    </div>

                    <div className="space-y-1.5">
                      <div className="flex items-center justify-between text-[13px]">
                        <span className="font-medium text-[#1F1E1D]">虚拟机 CPU</span>
                        <span className="text-[12px] text-[#6E6B65] tabular-nums">
                          CPU {cpuPct}%{vcpuCount > 0 ? ` · ${vcpuCount} vCPU` : ""}
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                        <div
                          className="h-full rounded-full bg-[#0EA5E9] transition-all"
                          style={{ width: `${cpuPct}%` }}
                        />
                      </div>
                    </div>

                    {/* Row 3: Translation Token Details */}
                    <div className="pt-2.5 border-t border-[#F0EFEC] space-y-1">
                      <div className="flex items-center justify-between text-[13px]">
                        <span className="font-medium text-[#1F1E1D]">翻译 Token 消耗</span>
                        <span className="text-[12px] text-[#1F1E1D] font-medium tabular-nums">
                          本次 {formatCompactTokens(runTotalTok)} tok
                          {lifetimeTotalTok > runTotalTok
                            ? ` · 累计 ${formatCompactTokens(lifetimeTotalTok)}`
                            : ""}
                        </span>
                      </div>
                      <div className="flex items-center justify-between text-[11.5px] text-[#6E6B65] tabular-nums">
                        <span>
                          输入 {formatCompactTokens(runPromptTok)} / 输出 {formatCompactTokens(runCompletionTok)}
                        </span>
                        <span>
                          调用 {translatorCalls} 次
                          {runAvgLatencyMs > 0 ? ` · 均耗时 ${runAvgLatencyMs}ms` : ""}
                          {translatorFallbacks > 0 ? ` · 回退 ${translatorFallbacks}` : ""}
                        </span>
                      </div>
                      <div className="flex items-center justify-between text-[11px] text-[#8A8A86]">
                        <span className="truncate font-mono">
                          {translationModel ? translationModel : "未指定翻译模型"}
                        </span>
                        <span className="shrink-0">
                          {translationMode === "off"
                            ? "翻译已关闭"
                            : `${activeTranslationLabel} · 中⇄${upstreamLangLabel}`}
                        </span>
                      </div>
                    </div>

                    {/* Row 4: Translation Cache & Hit Duration Details */}
                    <div className="pt-2.5 border-t border-[#F0EFEC] space-y-1.5">
                      <div className="flex items-center justify-between text-[13px]">
                        <span className="font-medium text-[#1F1E1D]">翻译缓存与命中</span>
                        <span className="text-[12px] text-[#6E6B65] tabular-nums">
                          命中率 {cachePct}%
                          {Math.max(runSavedTok, lifetimeSavedTok) > 0
                            ? ` · 省约 ${formatCompactTokens(Math.max(runSavedTok, lifetimeSavedTok))} tok`
                            : ""}
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                        <div
                          className="h-full rounded-full bg-[#0EA5E9] transition-all"
                          style={{ width: `${cachePct}%` }}
                        />
                      </div>
                      <div className="flex items-center justify-between text-[11.5px] text-[#6E6B65] tabular-nums">
                        <span>
                          本次 {cacheHits} 命中 / {cacheMisses} 未命中
                        </span>
                        <span>
                          缓存 {cacheEntries} 条 · 累计命中 {cacheTotalHits} 次
                        </span>
                      </div>
                      <div className="flex items-center justify-between text-[11px] text-[#8A8A86] tabular-nums">
                        <span>
                          最近命中：{formatDurationSince(effectiveLastHitAt, "暂无命中")}
                        </span>
                        <span>
                          {oldestCacheAt
                            ? `已持久缓存 ${formatDurationSince(oldestCacheAt, "0 秒", "")}`
                            : "本地持久缓存（不自动过期）"}
                          {roundtripRestores > 0 ? ` · 还原 ${roundtripRestores}` : ""}
                        </span>
                      </div>
                    </div>

                    <div className="pt-2 border-t border-[#F0EFEC] flex items-center justify-between text-[11.5px] text-[#8A8A86]">
                      <span className="truncate font-mono">{claudeVersion || "Claude Code"}</span>
                      <span className="shrink-0">
                        {runtime?.vm.exit_ip ? `IP ${runtime.vm.exit_ip}` : "隔离代理就绪"}
                      </span>
                    </div>
                  </div>
                )}
              </div>

              {/* Ring 2: Official Account Plan Usage Ring (5h & Weekly Limits - 115246.png) */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => {
                    const next = openMenu === "quota" ? null : "quota";
                    setOpenMenu(next);
                    if (next === "quota") void onRefreshAccountUsage(true);
                  }}
                  title={
                    accountUsage?.available
                      ? `方案使用量 · 5小时 ${fiveHourPct}% · 每周 ${sevenDayPct}%`
                      : "查看账号 5 小时与每周使用量限制"
                  }
                  className={`w-7 h-7 rounded-lg flex items-center justify-center transition cursor-pointer ${
                    openMenu === "quota" ? "bg-[#E7E7E5]" : "hover:bg-[#F0EFEC]"
                  }`}
                >
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 16 16"
                    className={refreshingUsage ? "animate-spin" : "-rotate-90"}
                    aria-hidden="true"
                  >
                    <circle
                      cx="8"
                      cy="8"
                      r="6"
                      fill="none"
                      stroke="#DCDCD9"
                      strokeWidth="1.8"
                    />
                    <circle
                      cx="8"
                      cy="8"
                      r="6"
                      fill="none"
                      stroke="#0EA5E9"
                      strokeWidth="1.8"
                      strokeLinecap="round"
                      strokeDasharray={ringCircumference}
                      strokeDashoffset={
                        refreshingUsage
                          ? ringCircumference * 0.65
                          : accountUsage?.available
                            ? quotaRingDashOffset
                            : ringCircumference * 0.88
                      }
                    />
                  </svg>
                </button>

                {openMenu === "quota" && (
                  <div className="absolute bottom-full right-0 mb-2 z-30 w-[372px] rounded-2xl border border-[#E8E8E6] bg-white p-4 shadow-xl space-y-3.5 text-[13px]">
                    <div className="flex items-center justify-between">
                      <span className="text-[12.5px] text-[#6E6B65]">
                        方案使用量限制 · {planBadge}
                      </span>
                      <button
                        type="button"
                        disabled={refreshingUsage}
                        onClick={() => void onRefreshAccountUsage(true)}
                        className="inline-flex items-center gap-1 text-[12.5px] font-medium text-[#1F1E1D] hover:text-[#0EA5E9] cursor-pointer disabled:opacity-50"
                      >
                        {refreshingUsage ? "刷新中…" : "刷新额度"}
                        <ArrowRight className="w-3.5 h-3.5" />
                      </button>
                    </div>

                    {accountUsage?.available ? (
                      <>
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2 text-[13px]">
                            <span className="font-medium text-[#1F1E1D] shrink-0">5 小时限制</span>
                            <span className="text-[12px] text-[#6E6B65] truncate tabular-nums">
                              {formatResetAt(accountUsage.five_hour?.resets_at, "relative")}{" "}
                              <strong className="font-medium text-[#1F1E1D] ml-1">
                                {fiveHourPct}%
                              </strong>
                            </span>
                          </div>
                          <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                            <div
                              className="h-full rounded-full bg-[#0EA5E9] transition-all"
                              style={{ width: `${fiveHourPct}%` }}
                            />
                          </div>
                        </div>

                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2 text-[13px]">
                            <span className="font-medium text-[#1F1E1D] shrink-0">每周 · 所有模型</span>
                            <span className="text-[12px] text-[#6E6B65] truncate tabular-nums">
                              {formatResetAt(accountUsage.seven_day?.resets_at, "weekly")}{" "}
                              <strong className="font-medium text-[#1F1E1D] ml-1">
                                {sevenDayPct}%
                              </strong>
                            </span>
                          </div>
                          <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                            <div
                              className="h-full rounded-full bg-[#0EA5E9] transition-all"
                              style={{ width: `${sevenDayPct}%` }}
                            />
                          </div>
                        </div>

                        {accountUsage.seven_day_sonnet && (
                          <div className="space-y-1.5">
                            <div className="flex items-center justify-between gap-2 text-[13px]">
                              <span className="font-medium text-[#1F1E1D] shrink-0">每周 · Sonnet</span>
                              <span className="text-[12px] text-[#6E6B65] truncate tabular-nums">
                                {formatResetAt(accountUsage.seven_day_sonnet.resets_at, "weekly")}{" "}
                                <strong className="font-medium text-[#1F1E1D] ml-1">
                                  {accountUsage.seven_day_sonnet.utilization}%
                                </strong>
                              </span>
                            </div>
                            <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                              <div
                                className="h-full rounded-full bg-[#0EA5E9] transition-all"
                                style={{ width: `${accountUsage.seven_day_sonnet.utilization}%` }}
                              />
                            </div>
                          </div>
                        )}

                        {accountUsage.seven_day_opus && (
                          <div className="space-y-1.5">
                            <div className="flex items-center justify-between gap-2 text-[13px]">
                              <span className="font-medium text-[#1F1E1D] shrink-0">每周 · Opus</span>
                              <span className="text-[12px] text-[#6E6B65] truncate tabular-nums">
                                {formatResetAt(accountUsage.seven_day_opus.resets_at, "weekly")}{" "}
                                <strong className="font-medium text-[#1F1E1D] ml-1">
                                  {accountUsage.seven_day_opus.utilization}%
                                </strong>
                              </span>
                            </div>
                            <div className="h-1.5 w-full rounded-full bg-[#ECECE9] overflow-hidden">
                              <div
                                className="h-full rounded-full bg-[#0EA5E9] transition-all"
                                style={{ width: `${accountUsage.seven_day_opus.utilization}%` }}
                              />
                            </div>
                          </div>
                        )}
                      </>
                    ) : (
                      <div className="rounded-xl bg-[#FBFBFA] border border-[#E8E8E6] px-3 py-2.5 text-[12px] text-[#6E6B65] leading-relaxed">
                        {refreshingUsage
                          ? "正在从当前 Claude 账号获取 5 小时与每周额度…"
                          : accountUsage?.error || "点击右上角「刷新额度」获取当前账号的 5 小时与每周使用量。"}
                      </div>
                    )}
                  </div>
                )}
              </div>
              <ContextMeter {...context} open={openMenu === "context"}
                toggle={() => {
                  const next = openMenu === "context" ? null : "context";
                  setOpenMenu(next);
                  if (next === "context") context.onOpen?.();
                }}
                busy={streaming || dispatching || queued.length > 0} send={onSendPrompt} />
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
