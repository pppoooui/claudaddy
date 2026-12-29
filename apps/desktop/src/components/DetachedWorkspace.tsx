import { MountWarning } from "../PrivacySettings";
import {
  contextReport,
  lastInput,
  normalizeCompactWindow,
  parseLocalCommandStdout,
  type Usage,
} from "./ContextMeter";
import { ProjectLicenseDialog } from "./ProjectLicenseDialog";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebviewWindow, WebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Archive,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  CornerDownLeft,
  FolderOpen,
  FolderPlus,
  Gauge,
  Globe,
  List,
  ListFilter,
  LogOut,
  Mail,
  MessageSquare,
  Monitor,
  MoreHorizontal,
  PanelLeft,
  Pencil,
  Pin,
  Plug,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Share,
  Terminal,
  Trash2,
  X
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  BootstrapState,
  ChatDisplayItem,
  ChatTodoItem,
  NativeSessionSummary,
  NativeSessionTranscript,
  ProfileRuntimeStatus,
  ProfileView,
  TranslationMode,
  VmAgentStatus
} from "../types";
import { displayVmName, MODE_LABELS, summarizeLiveTool } from "../workspaceOptions";
import {
  OfficialChatView,
  type AccountUsageStatus,
  type AvailableClaudeModel,
  type StagedAttachment
} from "./OfficialChatView";
import { OfficialPluginsView } from "./OfficialPluginsView";
import { openWorkspaceWindow } from "./workspaceWindow";

interface AgentStreamMsg {
  profile_id: string;
  request_id?: string;
  event: Record<string, unknown>;
}

interface SessionListResponse {
  sessions?: NativeSessionSummary[];
}

interface ProjectSessionGroup {
  key: string;
  name: string;
  hostPath: string | null;
  sessions: NativeSessionSummary[];
}

interface SessionPrefs {
  compactWindow?: number;
  model?: string;
  effort?: string;
  permissionMode?: string;
}

interface SessionMetaState {
  pinned: Record<string, boolean>;
  unread: Record<string, boolean>;
  archived: Record<string, boolean>;
  titles: Record<string, string>;
  sessionPrefs: Record<string, SessionPrefs>;
  defaultPrefs: SessionPrefs;
}

const EMPTY_META: SessionMetaState = {
  pinned: {},
  unread: {},
  archived: {},
  titles: {},
  sessionPrefs: {},
  defaultPrefs: {},
};

const metaStorageKey = (profileId: string) => `claudaddy.workspace.meta.v1.${profileId}`;

function loadSessionMeta(profileId: string): SessionMetaState {
  try {
    const raw = localStorage.getItem(metaStorageKey(profileId));
    if (!raw) return EMPTY_META;
    const parsed = JSON.parse(raw) as Partial<SessionMetaState>;
    return {
      pinned: parsed.pinned && typeof parsed.pinned === "object" ? parsed.pinned : {},
      unread: parsed.unread && typeof parsed.unread === "object" ? parsed.unread : {},
      archived: parsed.archived && typeof parsed.archived === "object" ? parsed.archived : {},
      titles: parsed.titles && typeof parsed.titles === "object" ? parsed.titles : {},
      sessionPrefs:
        parsed.sessionPrefs && typeof parsed.sessionPrefs === "object" ? parsed.sessionPrefs : {},
      defaultPrefs:
        parsed.defaultPrefs && typeof parsed.defaultPrefs === "object" ? parsed.defaultPrefs : {},
    };
  } catch {
    return EMPTY_META;
  }
}

const shortTitle = (text: string) =>
  text.length > 36 ? `${text.slice(0, 36)}…` : text;

const todoCacheKey = (profileId: string, targetLang: string, text: string) =>
  `${profileId}\u0000${targetLang}\u0000${text.trim()}`;

const formatSessionTime = (ms: number) => {
  if (!ms || !Number.isFinite(ms)) return "";
  const date = new Date(ms);
  const now = new Date();
  if (date.toDateString() === now.toDateString()) {
    return date.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" });
  }
  return date.toLocaleDateString("zh-CN", { month: "numeric", day: "numeric" });
};

const TZ_COUNTRY_PREFIX_MAP: Array<[string, string]> = [
  ["America/New_York", "US"],
  ["America/Detroit", "US"],
  ["America/Chicago", "US"],
  ["America/Denver", "US"],
  ["America/Phoenix", "US"],
  ["America/Los_Angeles", "US"],
  ["America/Anchorage", "US"],
  ["Pacific/Honolulu", "US"],
  ["America/Toronto", "CA"],
  ["America/Vancouver", "CA"],
  ["America/Edmonton", "CA"],
  ["America/Montreal", "CA"],
  ["Asia/Tokyo", "JP"],
  ["Asia/Seoul", "KR"],
  ["Asia/Singapore", "SG"],
  ["Asia/Taipei", "TW"],
  ["Asia/Hong_Kong", "HK"],
  ["Asia/Shanghai", "CN"],
  ["Asia/Chongqing", "CN"],
  ["Europe/London", "GB"],
  ["Europe/Berlin", "DE"],
  ["Europe/Paris", "FR"],
  ["Europe/Amsterdam", "NL"],
  ["Europe/Madrid", "ES"],
  ["Europe/Rome", "IT"],
  ["Europe/Zurich", "CH"],
  ["Europe/Stockholm", "SE"],
  ["Europe/Warsaw", "PL"],
  ["Europe/Dublin", "IE"],
  ["Australia/Sydney", "AU"],
  ["Australia/Melbourne", "AU"],
  ["Pacific/Auckland", "NZ"],
];

function inferConfiguredCountryCode(fingerprint: ProfileView["fingerprint"]): string {
  const tz = (fingerprint?.timezone || "").trim();
  for (const [prefix, code] of TZ_COUNTRY_PREFIX_MAP) {
    if (tz.toLowerCase() === prefix.toLowerCase()) return code;
  }
  const locale = (fingerprint?.locale || "").trim();
  const localeMatch = locale.match(/[_-]([A-Za-z]{2})(?:\.|$)/);
  if (localeMatch) return localeMatch[1].toUpperCase();
  const accept = (fingerprint?.accept_language || "").split(",")[0]?.trim() || "";
  const acceptMatch = accept.match(/[-_]([A-Za-z]{2})(?:;|$)/);
  if (acceptMatch) return acceptMatch[1].toUpperCase();
  return "";
}

function RunningSessionDots() {
  return (
    <span className="cd-running-dots" aria-label="运行中" title="正在运行中">
      <span />
      <span />
      <span />
      <span />
    </span>
  );
}

type SearchModalTab = "all" | "sessions" | "projects" | "plugins";
type GroupMode = "folder" | "flat";
type SortMode = "updated" | "name";
type FilterShowMode = "active" | "pinned" | "archived";

const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;

export function DetachedWorkspace({ query }: { query: URLSearchParams }) {
  const profileId = query.get("profile") ?? "";
  const initialDir = query.get("dir") || null;
  const initialSessionId = query.get("session") || null;
  const initialSessionTitle = query.get("title") || "";

  const [boot, setBoot] = useState<BootstrapState | null>(null);
  const [runtime, setRuntime] = useState<ProfileRuntimeStatus | null>(null);
  const [agentStatus, setAgentStatus] = useState<VmAgentStatus | null>(null);
  const [sessions, setSessions] = useState<NativeSessionSummary[]>([]);
  const [sessionMeta, setSessionMeta] = useState<SessionMetaState>(() => loadSessionMeta(profileId));
  const initialStoredPrefs =
    (initialSessionId ? sessionMeta.sessionPrefs[initialSessionId] : undefined) ??
    sessionMeta.defaultPrefs;
  const queryModel = query.get("model");
  const queryPerm = query.get("permission");
  const queryEffort = query.get("effort");
  const [selectedDir, setSelectedDir] = useState<string | null>(initialDir);
  const [activeSessionId, setActiveSessionId] = useState<string | null>(initialSessionId);
  const [licenseDir, setLicenseDir] = useState<string | null>(null);
  const [contextUsage, setContextUsage] = useState<Usage | null>(null);
  const [lastCompactedAtMs, setLastCompactedAtMs] = useState<number | null>(null);
  const [refreshingContext, setRefreshingContext] = useState(false);
  const [compactWindow, setCompactWindow] = useState(
    initialSessionId ? normalizeCompactWindow(sessionMeta.sessionPrefs[initialSessionId]?.compactWindow) : 0,
  );
  const [archivedToast, setArchivedToast] = useState<{
    sessionId: string;
    title: string;
    wasActive: boolean;
    remainingSec: number;
  } | null>(null);
  const [activeSessionTitle, setActiveSessionTitle] = useState(initialSessionTitle);
  const [activeTab, setActiveTab] = useState<"chat" | "plugins">("chat");
  const [conversationKey, setConversationKey] = useState(0);
  const [items, setItems] = useState<ChatDisplayItem[]>([]);
  const [todos, setTodos] = useState<ChatTodoItem[]>([]);
  const [todoTranslations, setTodoTranslations] = useState<Record<string, string>>({});
  const [streamingText, setStreamingText] = useState("");
  const [streamingThinking, setStreamingThinking] = useState("");
  const [streaming, setStreaming] = useState(false);
  const [streamingLabel, setStreamingLabel] = useState("");
  const [model, setModel] = useState(
    initialStoredPrefs?.model || (queryModel && queryModel !== "auto" ? queryModel : "auto"),
  );
  const [availableModels, setAvailableModels] = useState<AvailableClaudeModel[]>([
    { id: "opus", label: "Opus 5.6", family: "opus", primary: true },
    { id: "sonnet", label: "Sonnet 5.6", family: "sonnet", primary: true },
    { id: "fable", label: "Fable 5.2", family: "fable", primary: true },
    { id: "haiku", label: "Haiku 5.5", family: "haiku", primary: true },
    { id: "claude-opus-5-6", label: "Opus 5.6 (ID)", family: "opus", primary: false },
    { id: "claude-sonnet-5-6", label: "Sonnet 5.6 (ID)", family: "sonnet", primary: false },
    { id: "claude-opus-5-5", label: "Opus 5.5 (ID)", family: "opus", primary: false },
    { id: "claude-sonnet-5-5", label: "Sonnet 5.5 (ID)", family: "sonnet", primary: false },
    { id: "claude-fable-5-2", label: "Fable 5.2 (ID)", family: "fable", primary: false },
    { id: "claude-haiku-5-5", label: "Haiku 5.5 (ID)", family: "haiku", primary: false },
    { id: "claude-haiku-4-5", label: "Haiku 4.5", family: "haiku", primary: false },
  ]);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [accountUsage, setAccountUsage] = useState<AccountUsageStatus | null>(null);
  const [refreshingUsage, setRefreshingUsage] = useState(false);
  const [permissionMode, setPermissionMode] = useState(
    initialStoredPrefs?.permissionMode ||
      (queryPerm && queryPerm !== "auto" ? queryPerm : "auto"),
  );
  const [effort, setEffort] = useState(
    initialStoredPrefs?.effort || (queryEffort && queryEffort !== "auto" ? queryEffort : "auto"),
  );
  const [translationModeOverride, setTranslationModeOverride] = useState<TranslationMode | null>(null);

  const [sidebarHidden, setSidebarHidden] = useState(false);
  const [collapsedProjects, setCollapsedProjects] = useState<Record<string, boolean>>({});
  const [groupMode, setGroupMode] = useState<GroupMode>("folder");
  const [sortMode, setSortMode] = useState<SortMode>("updated");
  const [showMode, setShowMode] = useState<FilterShowMode>("active");

  const [sessionMenu, setSessionMenu] = useState<{ session: NativeSessionSummary; x: number; y: number } | null>(null);
  const [projectMenu, setProjectMenu] = useState<{ group: ProjectSessionGroup; x: number; y: number } | null>(null);
  const [headerMenuOpen, setHeaderMenuOpen] = useState(false);
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const [accountLangOpen, setAccountLangOpen] = useState(false);

  const [searchModalOpen, setSearchModalOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchTab, setSearchTab] = useState<SearchModalTab>("all");
  const [searchSelectedIdx, setSearchSelectedIdx] = useState(0);

  const [pendingDeleteSession, setPendingDeleteSession] = useState<NativeSessionSummary | null>(null);
  const [pendingRemoveProject, setPendingRemoveProject] = useState<{ name: string; hostPath: string } | null>(null);
  const [pendingRenameSession, setPendingRenameSession] = useState<NativeSessionSummary | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [confirmLogout, setConfirmLogout] = useState(false);
  const [busyModal, setBusyModal] = useState(false);

  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const [startingVm, setStartingVm] = useState(false);
  const [droppedAttachments, setDroppedAttachments] = useState<StagedAttachment[]>([]);

  const requestIdRef = useRef<string | null>(null);
  const resumeDirRef = useRef<{ sessionId: string; cwd: string } | null>(null);
  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  activeSessionIdRef.current = activeSessionId;
  const contextCacheRef = useRef<Map<string, Usage>>(new Map());
  const contextReqSeqRef = useRef(0);
  const streamingTextRef = useRef("");
  const sessionLoadSeqRef = useRef(0);
  const activePrefsRef = useRef<SessionPrefs>({ model, effort, permissionMode });
  activePrefsRef.current = { model, effort, permissionMode, compactWindow };
  const chatReportedErrorRef = useRef(false);
  const initialSessionLoadedRef = useRef(false);
  const todoCacheRef = useRef<Map<string, string>>(new Map());
  const noticeTimerRef = useRef<number | null>(null);
  const ipProbeInFlightRef = useRef(false);
  const lastIpProbeAtRef = useRef(0);
  const searchModalInputRef = useRef<HTMLInputElement | null>(null);
  const headerMenuRef = useRef<HTMLDivElement | null>(null);
  const accountMenuRef = useRef<HTMLDivElement | null>(null);

  const updateSessionMeta = useCallback(
    (updater: (prev: SessionMetaState) => SessionMetaState) => {
      setSessionMeta((prev) => {
        const next = updater(prev);
        try {
          localStorage.setItem(metaStorageKey(profileId), JSON.stringify(next));
        } catch {
          // Ignore storage quota errors
        }
        return next;
      });
    },
    [profileId],
  );

  const persistSessionPrefs = useCallback(
    (patch: Partial<SessionPrefs>, targetSessionId?: string | null) => {
      const sid = targetSessionId !== undefined ? targetSessionId : activeSessionId;
      updateSessionMeta((prev) => {
        const nextDefault = { ...prev.defaultPrefs, ...patch };
        delete nextDefault.compactWindow;
        if (!sid) {
          return { ...prev, defaultPrefs: nextDefault };
        }
        return {
          ...prev,
          defaultPrefs: nextDefault,
          sessionPrefs: {
            ...prev.sessionPrefs,
            [sid]: {
              ...(prev.sessionPrefs[sid] ?? {}),
              ...patch,
            },
          },
        };
      });
    },
    [activeSessionId, updateSessionMeta],
  );

  const handleChangeModel = useCallback(
    (nextModel: string) => {
      setContextUsage((prev) =>
        prev
          ? { ...prev, limit: undefined, capacity: undefined, groups: undefined }
          : null,
      );
      setModel(nextModel);
      persistSessionPrefs({ model: nextModel });
    },
    [persistSessionPrefs],
  );

  const handleChangeEffort = useCallback(
    (nextEffort: string) => {
      setEffort(nextEffort);
      persistSessionPrefs({ effort: nextEffort });
    },
    [persistSessionPrefs],
  );

  const handleChangePermissionMode = useCallback(
    (nextPermission: string) => {
      setPermissionMode(nextPermission);
      persistSessionPrefs({ permissionMode: nextPermission });
    },
    [persistSessionPrefs],
  );

  const notify = useCallback((text: string, isError = false) => {
    if (noticeTimerRef.current !== null) {
      window.clearTimeout(noticeTimerRef.current);
    }
    setNotice({ text, error: isError });
    noticeTimerRef.current = window.setTimeout(() => {
      setNotice(null);
      noticeTimerRef.current = null;
    }, 3800);
  }, []);

  const profile: ProfileView | null = useMemo(
    () => boot?.profiles.find((p) => p.id === profileId) ?? null,
    [boot, profileId],
  );
  const profileDeleted = Boolean(boot && !profile);

  const translationMode: TranslationMode =
    translationModeOverride ?? runtime?.mode ?? profile?.translation_mode ?? "off";
  const translationTargetLang = profile?.translation_target_lang || "zh-CN";
  const translatorReady = Boolean(profile?.has_translator_key);

  const displaySessionTitle = useCallback(
    (session: NativeSessionSummary) =>
      sessionMeta.titles[session.session_id] || session.title || "未命名会话",
    [sessionMeta.titles],
  );

  useEffect(() => {
    if (!selectedDir && !activeSessionId && profile && profile.project_mounts.length > 0) {
      setSelectedDir(profile.project_mounts[0].host_path);
    }
  }, [selectedDir, activeSessionId, profile]);

  useEffect(() => {
    if (!headerMenuOpen && !accountMenuOpen && !sessionMenu && !projectMenu) return;
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (headerMenuOpen && !headerMenuRef.current?.contains(target)) {
        setHeaderMenuOpen(false);
      }
      if (accountMenuOpen && !accountMenuRef.current?.contains(target)) {
        setAccountMenuOpen(false);
        setAccountLangOpen(false);
      }
      if (sessionMenu) {
        const el = (event.target as HTMLElement | null)?.closest("[data-session-menu]");
        if (!el) setSessionMenu(null);
      }
      if (projectMenu) {
        const el = (event.target as HTMLElement | null)?.closest("[data-project-menu]");
        if (!el) setProjectMenu(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setHeaderMenuOpen(false);
        setAccountMenuOpen(false);
        setAccountLangOpen(false);
        setSessionMenu(null);
        setProjectMenu(null);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [headerMenuOpen, accountMenuOpen, sessionMenu, projectMenu]);

  const statusSequence = useRef(0);
  const refreshAgentStatus = useCallback(async () => {
    if (!profileId) return;
    const sequence = ++statusSequence.current;
    await Promise.all([
      invoke<ProfileRuntimeStatus>("get_profile_runtime_status", { profileId }).then((next) => {
        if (sequence !== statusSequence.current) return;
        setRuntime(next);
        setTranslationModeOverride(null);
      }).catch(() => { /* retry on the next poll */ }),
      invoke<VmAgentStatus>("vm_agent_status", { profileId }).then((next) => {
        if (sequence === statusSequence.current) setAgentStatus(next);
      }).catch(() => { /* VM may still be starting */ }),
    ]);
  }, [profileId]);

  const refreshSessions = useCallback(async () => {
    if (!profileId) return;
    try {
      const data = await invoke<SessionListResponse>("vm_agent_list_sessions", { profileId });
      setSessions(Array.isArray(data.sessions) ? data.sessions : []);
    } catch {
      // VM/logged-out states have no session endpoint
    }
  }, [profileId]);

  const refreshModels = useCallback(
    async (silent = false) => {
      if (!profileId) return;
      setRefreshingModels(true);
      try {
        const data = await invoke<{ models?: AvailableClaudeModel[]; source?: string }>(
          "vm_agent_list_models",
          { profileId },
        );
        if (Array.isArray(data.models) && data.models.length > 0) {
          setAvailableModels(data.models);
          if (!silent) {
            notify(
              data.source === "api"
                ? `已从账号实时刷新 ${data.models.length} 个模型`
                : `已刷新 ${data.models.length} 个可用模型`,
            );
          }
        }
      } catch (err) {
        if (!silent) notify(`刷新模型失败（如刚更新，请先重启虚拟机）: ${String(err)}`, true);
      } finally {
        setRefreshingModels(false);
      }
    },
    [profileId, notify],
  );

  const refreshBoot = useCallback(async () => {
    try {
      const nextBoot = await invoke<BootstrapState>("get_bootstrap_state");
      setBoot(nextBoot);
    } catch {
      // Ignore transient refresh errors
    }
  }, []);

  const probeExitIpSilently = useCallback(
    async (force = false) => {
      if (!profileId || ipProbeInFlightRef.current) return;
      const now = Date.now();
      if (!force && now - lastIpProbeAtRef.current < 12000) return;
      ipProbeInFlightRef.current = true;
      lastIpProbeAtRef.current = now;
      try {
        await invoke("probe_profile_proxy", { profileId });
        await refreshBoot();
        await refreshAgentStatus();
      } catch {
        // Non-fatal background IP probe
      } finally {
        ipProbeInFlightRef.current = false;
      }
    },
    [profileId, refreshBoot, refreshAgentStatus],
  );

  useEffect(() => {
    invoke<BootstrapState>("get_bootstrap_state")
      .then(setBoot)
      .catch((err) => notify(`加载工作区配置失败: ${String(err)}`, true));
  }, [notify]);

  // Keep profile metadata (exit IP, country code, proxy mode, fingerprint) synced with main window
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<string>("profile-updated", (event) => {
      if (disposed) return;
      if (!event.payload || event.payload === profileId) {
        void refreshBoot();
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [profileId, refreshBoot]);

  // Auto-probe live exit IP & country when missing or in direct mode (where host VPN/Clash may switch nodes)
  useEffect(() => {
    if (!profile) return;
    const networkUnlocked = profile.static_proxy_enabled || !profile.kill_switch;
    if (!networkUnlocked) return;
    const isDirect = !profile.static_proxy_enabled && !profile.kill_switch;
    const missingTelemetry = !profile.last_exit_ip || !profile.last_country_code;
    if (missingTelemetry || isDirect) {
      void probeExitIpSilently(false);
    }
    const onFocus = () => {
      void refreshBoot();
      if (isDirect || !profile.last_country_code || !profile.last_exit_ip) {
        void probeExitIpSilently(false);
      }
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [
    profile?.id,
    profile?.static_proxy_enabled,
    profile?.kill_switch,
    profile?.last_exit_ip,
    profile?.last_country_code,
    probeExitIpSilently,
    refreshBoot,
  ]);

  useEffect(() => {
    if (profileDeleted) return;
    void refreshAgentStatus();
    const timer = window.setInterval(() => {
      void refreshAgentStatus();
    }, 4000);
    return () => window.clearInterval(timer);
  }, [refreshAgentStatus, profileDeleted]);

  const refreshAccountUsage = useCallback(
    async (force = false, silent = true) => {
      if (!profileId) return;
      setRefreshingUsage(true);
      try {
        const data = await invoke<AccountUsageStatus>("vm_agent_account_usage", {
          profileId,
          force,
        });
        setAccountUsage(data);
        if (!silent) {
          if (data.available) {
            notify(
              `账号额度 · 5小时 ${data.five_hour?.utilization ?? 0}% · 每周 ${data.seven_day?.utilization ?? 0}%`,
            );
          } else if (data.error) {
            notify(data.error, true);
          }
        }
      } catch (err) {
        const msg = String(err);
        setAccountUsage({ available: false, error: msg });
        if (!silent) notify(msg, true);
      } finally {
        setRefreshingUsage(false);
      }
    },
    [profileId, notify],
  );

  const refreshContextUsage = useCallback(
    async (opts?: {
      sessionId?: string | null;
      threshold?: number;
      modelOverride?: string;
      silent?: boolean;
    }) => {
      const sid = opts?.sessionId !== undefined ? opts.sessionId : activeSessionIdRef.current;
      if (!profileId || !sid) return;
      const seq = ++contextReqSeqRef.current;
      setRefreshingContext(true);
      try {
        const effectiveThreshold = normalizeCompactWindow(
          opts?.threshold !== undefined ? opts.threshold : activePrefsRef.current.compactWindow,
        );
        const effectiveModel = opts?.modelOverride ?? activePrefsRef.current.model ?? "auto";
        const data = await invoke<{
          ok?: boolean;
          context_usage?: unknown;
          raw_text?: string | null;
        }>("vm_agent_context_usage", {
          profileId,
          sessionId: sid,
          cwd: resumeDirRef.current?.sessionId === sid ? resumeDirRef.current.cwd : undefined,
          model: effectiveModel,
          autoCompactWindow: effectiveThreshold || undefined,
        });
        if (seq !== contextReqSeqRef.current || activeSessionIdRef.current !== sid) return;
        const report = contextReport(data.context_usage);
        if (report) {
          setContextUsage((prev) => {
            const merged = { ...report, capacity: prev?.capacity };
            contextCacheRef.current.set(sid, merged);
            return merged;
          });
          return;
        }
        if (typeof data.raw_text === "string" && data.raw_text.trim()) {
          const parsed = parseLocalCommandStdout(data.raw_text);
          if (parsed?.usage) {
            setContextUsage((prev) => {
              const merged = { ...parsed.usage!, capacity: prev?.capacity };
              contextCacheRef.current.set(sid, merged);
              return merged;
            });
            return;
          }
        }
        if (!opts?.silent) {
          notify("当前 Claude Code CLI 未返回结构化上下文明细", true);
        }
      } catch (err) {
        if (seq !== contextReqSeqRef.current) return;
        if (!opts?.silent) {
          notify(`刷新上下文明细失败: ${String(err)}`, true);
        }
      } finally {
        if (seq === contextReqSeqRef.current) {
          setRefreshingContext(false);
        }
      }
    },
    [profileId, notify],
  );

  useEffect(() => {
    if (!archivedToast) return;
    if (archivedToast.remainingSec <= 0) {
      setArchivedToast(null);
      return;
    }
    const timer = window.setTimeout(() => {
      setArchivedToast((prev) =>
        prev
          ? prev.remainingSec <= 1
            ? null
            : { ...prev, remainingSec: prev.remainingSec - 1 }
          : null,
      );
    }, 1000);
    return () => window.clearTimeout(timer);
  }, [archivedToast]);

  useEffect(() => {
    if (profileDeleted) return;
    void refreshSessions();
    if (agentStatus?.logged_in) {
      void refreshModels(true);
      void refreshAccountUsage(false, true);
    }
  }, [refreshSessions, refreshModels, refreshAccountUsage, agentStatus?.logged_in, profileDeleted]);

  // Display-only translation for TodoWrite labels
  useEffect(() => {
    if (!profileId || !translatorReady || translationMode === "off" || todos.length === 0) return;
    const pending: string[] = [];
    const seen = new Set<string>();
    for (const todo of todos) {
      const text = todo.content.trim();
      if (!text) continue;
      const key = todoCacheKey(profileId, translationTargetLang, text);
      if (!todoCacheRef.current.has(key) && !seen.has(text)) {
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
          todoCacheRef.current.set(key, translated);
          additions[key] = translated;
        });
        if (todoCacheRef.current.size > 400) {
          let remove = todoCacheRef.current.size - 400;
          for (const key of todoCacheRef.current.keys()) {
            if (remove-- <= 0) break;
            todoCacheRef.current.delete(key);
          }
        }
        setTodoTranslations((prev) => ({ ...prev, ...additions }));
      })
      .catch(() => {
        // Keep original labels on transient failure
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
      const translated = todoTranslations[todoCacheKey(profileId, translationTargetLang, text)];
      if (!translated || translated.trim() === text) return todo;
      return translationMode === "zh_only"
        ? { ...todo, content: translated }
        : { ...todo, translated };
    });
  }, [todos, todoTranslations, translationMode, profileId, translationTargetLang]);

  const stopActiveRunIfAny = useCallback(async () => {
    if (!requestIdRef.current) return;
    requestIdRef.current = null;
    streamingTextRef.current = "";
    setItems((prev) =>
      prev.some((it) => it.translating)
        ? prev.map((it) => (it.translating ? { ...it, translating: false } : it))
        : prev,
    );
    try {
      await invoke("vm_agent_chat_abort", { profileId });
    } catch {
      // Ignore abort errors
    }
  }, [profileId]);

  const resetConversation = useCallback(() => {
    sessionLoadSeqRef.current += 1;
    contextReqSeqRef.current += 1;
    requestIdRef.current = null;
    resumeDirRef.current = null;
    activeSessionIdRef.current = null;
    streamingTextRef.current = "";
    setActiveSessionId(null);
    setContextUsage(null);
    setLastCompactedAtMs(null);
    setRefreshingContext(false);
    setCompactWindow(0);
    setActiveSessionTitle("");
    setActiveTab("chat");
    setItems([]);
    setTodos([]);
    setStreamingText("");
    setStreamingThinking("");
    setStreaming(false);
    setStreamingLabel("");
    setDroppedAttachments([]);
    setConversationKey((k) => k + 1);
  }, []);

  const newSession = useCallback(() => {
    void stopActiveRunIfAny();
    resetConversation();
  }, [stopActiveRunIfAny, resetConversation]);

  const focusMainWindow = useCallback(async () => {
    const main = await WebviewWindow.getByLabel("main");
    await main?.setFocus();
  }, []);

  const openSearchModal = useCallback(() => {
    setSearchQuery("");
    setSearchTab("all");
    setSearchSelectedIdx(0);
    setSearchModalOpen(true);
    window.setTimeout(() => searchModalInputRef.current?.focus(), 20);
  }, []);

  const hasAnyModalOpen = Boolean(
    licenseDir ||
    searchModalOpen ||
      pendingRenameSession ||
      pendingDeleteSession ||
      pendingRemoveProject ||
      confirmLogout,
  );

  useEffect(() => {
    const title = activeTab === "plugins" ? "外挂程式" : activeSessionTitle || "新建工作会话";
    document.title = `${title} · Claude Code`;
  }, [activeSessionTitle, activeTab]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (event.key === "Escape" && hasAnyModalOpen) {
        if (searchModalOpen) {
          event.preventDefault();
          setSearchModalOpen(false);
          return;
        }
        if (pendingRenameSession) {
          event.preventDefault();
          setPendingRenameSession(null);
          return;
        }
        if (!busyModal) {
          if (pendingDeleteSession) {
            event.preventDefault();
            setPendingDeleteSession(null);
            return;
          }
          if (pendingRemoveProject) {
            event.preventDefault();
            setPendingRemoveProject(null);
            return;
          }
          if (confirmLogout) {
            event.preventDefault();
            setConfirmLogout(false);
            return;
          }
        }
        return;
      }
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === "k") {
        if (pendingRenameSession || pendingDeleteSession || pendingRemoveProject || confirmLogout) {
          return;
        }
        event.preventDefault();
        openSearchModal();
        return;
      }
      if (hasAnyModalOpen) return;
      if (key === "n") {
        event.preventDefault();
        newSession();
      } else if (key === "b") {
        event.preventDefault();
        setSidebarHidden((hidden) => !hidden);
      } else if (key === ",") {
        event.preventDefault();
        void focusMainWindow();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    hasAnyModalOpen,
    searchModalOpen,
    pendingRenameSession,
    pendingDeleteSession,
    pendingRemoveProject,
    confirmLogout,
    busyModal,
    openSearchModal,
    newSession,
    focusMainWindow,
  ]);

  const loadSession = useCallback(
    async (sessionId: string, title?: string) => {
      if (!profile) return;
      const seq = ++sessionLoadSeqRef.current;
      try {
        const data = await invoke<NativeSessionTranscript>("vm_agent_get_session", {
          profileId,
          sessionId,
        });
        if (seq !== sessionLoadSeqRef.current) return;
        const mount = profile.project_mounts.find(
          (m) => data.cwd === m.guest_path || data.cwd.startsWith(`${m.guest_path}/`),
        );
        if (data.cwd !== "/workspace" && !mount) {
          notify("该历史会话的项目目录已取消授权，无法打开", true);
          return;
        }
        await stopActiveRunIfAny();
        if (seq !== sessionLoadSeqRef.current) return;
        const resolvedSessionId = data.session_id || sessionId;
        resumeDirRef.current = { sessionId: resolvedSessionId, cwd: data.cwd };
        activeSessionIdRef.current = resolvedSessionId;
        setActiveSessionId(resolvedSessionId);
        setActiveSessionTitle(sessionMeta.titles[resolvedSessionId] || title || "");
        const savedPrefs = sessionMeta.sessionPrefs[resolvedSessionId];
        const cachedCtx = contextCacheRef.current.get(resolvedSessionId);
        const restoredThreshold = normalizeCompactWindow(savedPrefs?.compactWindow);
        setContextUsage(cachedCtx ?? lastInput(data.last_usage));
        setLastCompactedAtMs(
          typeof data.last_compacted_at_ms === "number" && data.last_compacted_at_ms > 0
            ? data.last_compacted_at_ms
            : null,
        );
        setCompactWindow(restoredThreshold);
        const restoredModel = savedPrefs?.model || sessionMeta.defaultPrefs.model || "auto";
        if (savedPrefs) {
          if (savedPrefs.model) setModel(savedPrefs.model);
          if (savedPrefs.effort) setEffort(savedPrefs.effort);
          if (savedPrefs.permissionMode) setPermissionMode(savedPrefs.permissionMode);
        } else {
          setModel(sessionMeta.defaultPrefs.model || "auto");
          setEffort(sessionMeta.defaultPrefs.effort || "auto");
          setPermissionMode(sessionMeta.defaultPrefs.permissionMode || "auto");
        }
        setActiveTab("chat");
        setSelectedDir(mount?.host_path ?? null);
        setItems(data.items ?? []);
        setTodos(data.todos ?? []);
        streamingTextRef.current = "";
        setStreamingText("");
        setStreamingThinking("");
        setStreaming(false);
        setStreamingLabel("");
        setDroppedAttachments([]);
        setConversationKey((k) => k + 1);
        void refreshContextUsage({
          sessionId: resolvedSessionId,
          threshold: restoredThreshold,
          modelOverride: restoredModel,
          silent: true,
        });
        if (sessionMeta.unread[resolvedSessionId]) {
          updateSessionMeta((prev) => {
            const unread = { ...prev.unread };
            delete unread[resolvedSessionId];
            return { ...prev, unread };
          });
        }
      } catch (err) {
        if (seq !== sessionLoadSeqRef.current) return;
        notify(`加载历史会话失败: ${String(err)}`, true);
      }
    },
    [
      profile,
      profileId,
      notify,
      stopActiveRunIfAny,
      sessionMeta.titles,
      sessionMeta.unread,
      sessionMeta.sessionPrefs,
      sessionMeta.defaultPrefs,
      updateSessionMeta,
      refreshContextUsage,
    ],
  );

  useEffect(() => {
    if (initialSessionLoadedRef.current || !profile) return;
    initialSessionLoadedRef.current = true;
    if (initialSessionId) {
      void loadSession(initialSessionId, initialSessionTitle);
    }
  }, [profile, initialSessionId, initialSessionTitle, loadSession]);

  const appendItem = useCallback((item: ChatDisplayItem) => {
    setItems((prev) => [...prev, item]);
  }, []);

  const handleChatEvent = useCallback(
    (event: Record<string, unknown>) => {
      const type = String(event.type ?? "");

      if (type === "system" && event.subtype === "compact_boundary") {
        setContextUsage(null);
        setLastCompactedAtMs(Date.now());
      }
      if (type === "system" && typeof event.session_id === "string") {
        activeSessionIdRef.current = event.session_id;
        setActiveSessionId(event.session_id);
        persistSessionPrefs(activePrefsRef.current, event.session_id);
        return;
      }

      if (type === "stream_event") {
        const inner = event.event as Record<string, unknown> | undefined;
        if (!inner) return;
        if (inner.type === "content_block_delta") {
          const delta = inner.delta as Record<string, unknown> | undefined;
          if (delta?.type === "text_delta" && typeof delta.text === "string") {
            const nextText = streamingTextRef.current + delta.text;
            streamingTextRef.current = nextText;
            setStreamingText(nextText);
          } else if (delta?.type === "thinking_delta" && typeof delta.thinking === "string") {
            setStreamingThinking((prev) => prev + delta.thinking);
          }
        } else if (inner.type === "content_block_start") {
          const block = inner.content_block as Record<string, unknown> | undefined;
          if (block?.type === "tool_use" && typeof block.name === "string") {
            setStreamingLabel(`正在调用 ${block.name}…`);
          }
        }
        return;
      }

      if (type === "assistant" && !event.parent_tool_use_id) {
        const report = contextReport(event.context_usage);
        if (report) {
          setContextUsage((prev) => ({
            ...report,
            capacity: prev?.capacity,
          }));
          streamingTextRef.current = "";
          setStreamingText("");
          appendItem({
            id: `context-${Date.now()}`,
            role: "assistant",
            kind: "text",
            text: `上下文已更新，已用 ${report.total.toLocaleString()} Token。点击右下角用量条查看明细。`,
          });
          return;
        }
        const message = event.message as { usage?: unknown; model?: string } | undefined;
        const input = lastInput(message?.usage, message?.model);
        if (input) {
          setContextUsage((prev) => {
            const sameModel =
              prev && (!prev.model || !input.model || prev.model === input.model);
            return {
              ...input,
              capacity: sameModel ? prev.capacity : undefined,
              limit: sameModel ? prev.limit : undefined,
            };
          });
        }
      }

      if (type === "assistant") {
        const message = event.message as { content?: Array<Record<string, unknown>> } | undefined;
        const blocks = Array.isArray(message?.content) ? message.content : [];
        if (blocks.length === 0) return;
        streamingTextRef.current = "";
        setStreamingText("");
        setStreamingThinking("");
        const nextItems: ChatDisplayItem[] = [];
        for (const block of blocks) {
          if (block.type === "thinking" && typeof block.thinking === "string" && block.thinking.trim()) {
            nextItems.push({
              id: `th-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
              role: "assistant",
              kind: "thinking",
              text: block.thinking,
            });
          } else if (block.type === "text" && typeof block.text === "string" && block.text.trim()) {
            nextItems.push({
              id: `tx-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
              role: "assistant",
              kind: "text",
              text: block.text,
            });
          } else if (block.type === "tool_use") {
            const toolName = String(block.name ?? "Tool");
            const toolInput = (block.input ?? {}) as Record<string, unknown>;
            if (toolName === "TodoWrite" && Array.isArray(toolInput.todos)) {
              setTodos(
                (toolInput.todos as Array<Record<string, unknown>>).map((todo) => ({
                  content: String(todo.content ?? todo.activeForm ?? ""),
                  status: String(todo.status ?? "pending"),
                })),
              );
            }
            const summary = summarizeLiveTool(toolName, toolInput);
            setStreamingLabel(summary.activeText);
            nextItems.push({
              id: String(block.id ?? `tool-${Date.now()}-${Math.random()}`),
              role: "assistant",
              kind: "tool",
              tool_name: toolName,
              label: summary.label,
              detail: summary.detail,
              added: summary.added,
              removed: summary.removed,
              done: false,
              is_error: false,
            });
          }
        }
        if (nextItems.length > 0) {
          setItems((prev) => [...prev, ...nextItems]);
        }
        return;
      }

      if (type === "user") {
        const message = event.message as { content?: string | Array<Record<string, unknown>> } | undefined;
        if (typeof message?.content === "string") {
          const localCmd = parseLocalCommandStdout(message.content);
          if (localCmd) {
            if (localCmd.usage) {
              setContextUsage((prev) =>
                prev?.groups ? prev : { ...localCmd.usage!, capacity: prev?.capacity },
              );
            }
            appendItem({
              id: `local-cmd-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
              role: "assistant",
              kind: "text",
              text: localCmd.display,
            });
          }
          return;
        }
        const blocks = Array.isArray(message?.content) ? message.content : [];
        for (const block of blocks) {
          if (block.type !== "tool_result" || typeof block.tool_use_id !== "string") continue;
          const toolId = block.tool_use_id;
          const output =
            typeof block.content === "string"
              ? block.content
              : Array.isArray(block.content)
                ? (block.content as Array<Record<string, unknown>>)
                    .map((part) => (typeof part.text === "string" ? part.text : ""))
                    .join("\n")
                : "";
          const isError = Boolean(block.is_error);
          setItems((prev) =>
            prev.map((item) =>
              item.id === toolId
                ? {
                    ...item,
                    done: true,
                    is_error: isError,
                    result_preview: output.slice(0, 4000),
                  }
                : item,
            ),
          );
        }
        return;
      }

      if (type === "result") {
        const models = event.modelUsage as Record<string, { contextWindow?: number }> | undefined;
        if (models) {
          setContextUsage(previous => {
            if (!previous || previous.groups) return previous;
            const entries = Object.values(models);
            const matched =
              (previous.model ? models[previous.model]?.contextWindow : undefined) ??
              (entries.length === 1 ? entries[0]?.contextWindow : undefined);
            if (!matched || !Number.isSafeInteger(matched) || matched < 1) return previous;
            const requested = normalizeCompactWindow(activePrefsRef.current.compactWindow) || matched;
            return { ...previous, capacity: matched, limit: Math.min(requested, matched) };
          });
        }
        if (typeof event.session_id === "string") {
          activeSessionIdRef.current = event.session_id;
          setActiveSessionId(event.session_id);
          persistSessionPrefs(activePrefsRef.current, event.session_id);
        }
        if (event.is_error && typeof event.result === "string" && event.result.trim()) {
          appendItem({
            id: `err-${Date.now()}`,
            role: "assistant",
            kind: "error",
            text: event.result,
          });
        }
        return;
      }

      if (type === "error" && typeof event.message === "string") {
        chatReportedErrorRef.current = true;
        appendItem({
          id: `err-${Date.now()}`,
          role: "assistant",
          kind: "error",
          text: event.message,
        });
        return;
      }

      if (type === "stream_end") {
        requestIdRef.current = null;
        if (
          !chatReportedErrorRef.current &&
          !event.cancelled &&
          typeof event.exit_code === "number" &&
          event.exit_code !== 0
        ) {
          appendItem({
            id: `err-${Date.now()}`,
            role: "assistant",
            kind: "error",
            text: String(event.stderr || `Claude 退出码 ${event.exit_code}`),
          });
        }
        chatReportedErrorRef.current = false;
        const leftover = streamingTextRef.current.trim();
        streamingTextRef.current = "";
        if (leftover) {
          appendItem({
            id: `tx-end-${Date.now()}`,
            role: "assistant",
            kind: "text",
            text: leftover,
          });
        }
        setStreamingText("");
        setStreamingThinking("");
        setStreamingLabel("");
        setStreaming(false);
        void refreshSessions();
        void refreshAccountUsage(true, true);
        if (activeSessionIdRef.current) {
          void refreshContextUsage({
            sessionId: activeSessionIdRef.current,
            silent: true,
          });
        }
      }
    },
    [appendItem, refreshSessions, refreshAccountUsage, refreshContextUsage, persistSessionPrefs],
  );

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    listen<AgentStreamMsg>("vm-agent-chat-event", (event) => {
      if (disposed || event.payload.profile_id !== profileId) return;
      if (!requestIdRef.current || event.payload.request_id !== requestIdRef.current) return;
      handleChatEvent(event.payload.event);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [profileId, handleChatEvent]);

  const handleSelectDir = useCallback(
    (dir: string) => {
      setSelectedDir(dir);
      newSession();
    },
    [newSession],
  );

  const handleSwitchProfile = useCallback(
    async (targetProfileId: string) => {
      const target = boot?.profiles.find((p) => p.id === targetProfileId);
      if (!target) return;
      try {
        await openWorkspaceWindow({
          profileId: target.id,
          profileName: displayVmName(target.name),
          dir: target.project_mounts[0]?.host_path ?? null,
          model,
          permission: permissionMode,
        });
      } catch (err) {
        notify(`切换虚拟机工作区失败: ${String(err)}`, true);
      }
    },
    [boot?.profiles, model, permissionMode, notify],
  );

  const handlePickDir = useCallback(async () => {
    const prevPaths = new Set((profile?.project_mounts ?? []).map((m) => m.host_path));
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "选择授权给 Claude Code 的本机项目目录",
      });
      if (typeof picked !== "string" || !picked) return;
      const updated = await invoke<ProfileView>("add_project_dir", {
        profileId,
        dirPath: picked,
      });
      void refreshAgentStatus();
      setBoot((previous) =>
        previous
          ? {
              ...previous,
              profiles: previous.profiles.map((p) => (p.id === updated.id ? updated : p)),
            }
          : previous,
      );
      const canonicalDir =
        updated.project_mounts.find((m) => !prevPaths.has(m.host_path))?.host_path ??
        updated.project_mounts.find((m) => m.host_path === picked)?.host_path ??
        updated.project_mounts.at(-1)?.host_path ??
        picked;
      setSelectedDir(canonicalDir);
      newSession();
      const addedName = canonicalDir.split(/[/\\]/).filter(Boolean).pop() ?? canonicalDir;
      notify(
        runtime?.vm.state === "running"
          ? `已授权目录「${addedName}」，请重启当前虚拟机后即可在该目录中对话`
          : `已授权项目目录「${addedName}」`,
      );
    } catch (err) {
      notify(`添加目录失败: ${String(err)}`, true);
    }
  }, [profile?.project_mounts, profileId, runtime?.vm.state, newSession, notify, refreshAgentStatus]);

  const confirmRemoveProject = useCallback(async () => {
    if (!pendingRemoveProject) return;
    setBusyModal(true);
    try {
      if (selectedDir === pendingRemoveProject.hostPath) {
        await stopActiveRunIfAny();
      }
      const updated = await invoke<ProfileView>("remove_project_dir", {
        profileId,
        dirPath: pendingRemoveProject.hostPath,
      });
      setBoot((previous) =>
        previous
          ? {
              ...previous,
              profiles: previous.profiles.map((p) => (p.id === updated.id ? updated : p)),
            }
          : previous,
      );
      if (selectedDir === pendingRemoveProject.hostPath) {
        setSelectedDir(updated.project_mounts[0]?.host_path ?? null);
        resetConversation();
      }
      void refreshAgentStatus();
      notify(`已从左侧移除项目「${pendingRemoveProject.name}」（本机文件保留未删）`);
      setPendingRemoveProject(null);
    } catch (err) {
      notify(`移除项目目录失败: ${String(err)}`, true);
    } finally {
      setBusyModal(false);
    }
  }, [pendingRemoveProject, profileId, selectedDir, stopActiveRunIfAny, resetConversation, notify, refreshAgentStatus]);

  const confirmDeleteSession = useCallback(async () => {
    if (!pendingDeleteSession) return;
    setBusyModal(true);
    try {
      await invoke("vm_agent_delete_session", {
        profileId,
        sessionId: pendingDeleteSession.session_id,
      });
      setSessions((prev) =>
        prev.filter((s) => s.session_id !== pendingDeleteSession.session_id),
      );
      updateSessionMeta((prev) => {
        if (!prev.sessionPrefs[pendingDeleteSession.session_id]) return prev;
        const sessionPrefs = { ...prev.sessionPrefs };
        delete sessionPrefs[pendingDeleteSession.session_id];
        return { ...prev, sessionPrefs };
      });
      if (activeSessionId === pendingDeleteSession.session_id) {
        await stopActiveRunIfAny();
        resetConversation();
      }
      notify("已删除该历史会话");
      setPendingDeleteSession(null);
    } catch (err) {
      notify(`删除会话失败: ${String(err)}`, true);
    } finally {
      setBusyModal(false);
    }
  }, [pendingDeleteSession, profileId, activeSessionId, stopActiveRunIfAny, resetConversation, notify, updateSessionMeta]);

  const handleLogout = useCallback(async () => {
    setBusyModal(true);
    try {
      const res = await invoke<{ ok: boolean; error?: string; status?: VmAgentStatus }>(
        "vm_agent_auth_logout",
        { profileId },
      );
      if (!res.ok || res.status?.logged_in !== false) {
        throw new Error(res.error || "无法确认退出状态");
      }
      await stopActiveRunIfAny();
      setConfirmLogout(false);
      contextCacheRef.current.clear();
      setArchivedToast(null);
      resetConversation();
      setSessions([]);
      setAccountUsage(null);
      if (res.status) {
        setAgentStatus({ ...res.status, available: true });
      } else {
        await refreshAgentStatus();
      }
      notify("已退出当前虚拟机 Claude 账号");
    } catch (err) {
      notify(`退出登录失败: ${String(err)}`, true);
    } finally {
      setBusyModal(false);
    }
  }, [profileId, stopActiveRunIfAny, resetConversation, refreshAgentStatus, notify]);

  const resolveAttachmentMount = useCallback(() => {
    if (!profile) return null;
    const mount =
      profile.project_mounts.find((m) => m.host_path === selectedDir) ??
      profile.project_mounts[0] ??
      null;
    if (!mount) {
      notify("请先添加一个本机项目目录，附件会安全暂存到该项目中", true);
      return null;
    }
    if (!selectedDir) {
      setSelectedDir(mount.host_path);
    }
    return mount;
  }, [profile, selectedDir, notify]);

  const handlePickAttachment = useCallback(async (): Promise<StagedAttachment | null> => {
    const mount = resolveAttachmentMount();
    if (!mount) return null;
    try {
      const picked = await openDialog({
        multiple: false,
        directory: false,
        title: "选择要发送给 Claude 的附件",
      });
      if (typeof picked !== "string" || !picked) return null;
      const destination = await invoke<string>("stage_attachment", {
        profileId,
        hostDir: mount.host_path,
        sourcePath: picked,
      });
      const stagedFilename = destination.split(/[/\\]/).filter(Boolean).pop() ?? "attachment";
      const displayName = picked.split(/[/\\]/).filter(Boolean).pop() ?? stagedFilename;
      return {
        name: displayName,
        guestPath: `${mount.guest_path}/.claudaddy-attachments/${stagedFilename}`,
      };
    } catch (err) {
      notify(`添加附件失败: ${String(err)}`, true);
      return null;
    }
  }, [profileId, resolveAttachmentMount, notify]);

  const handleStagePastedFile = useCallback(
    async (file: File): Promise<StagedAttachment | null> => {
      if (file.size > MAX_ATTACHMENT_BYTES) {
        notify(`附件过大（最大 25 MB）：${file.name || "文件"}`, true);
        return null;
      }
      const mount = resolveAttachmentMount();
      if (!mount) return null;
      try {
        const buffer = await file.arrayBuffer();
        const bytes = Array.from(new Uint8Array(buffer));
        const ext = file.type?.split("/")[1] || "png";
        const rawName = file.name && file.name !== "image.png" ? file.name : `screenshot.${ext}`;
        const destination = await invoke<string>("stage_attachment_bytes", {
          profileId,
          hostDir: mount.host_path,
          fileName: rawName,
          bytes,
        });
        const stagedFilename = destination.split(/[/\\]/).filter(Boolean).pop() ?? rawName;
        return {
          name: rawName,
          guestPath: `${mount.guest_path}/.claudaddy-attachments/${stagedFilename}`,
        };
      } catch (err) {
        notify(`保存粘贴附件失败: ${String(err)}`, true);
        return null;
      }
    },
    [profileId, resolveAttachmentMount, notify],
  );

  const consumeDroppedAttachments = useCallback(() => {
    setDroppedAttachments([]);
  }, []);

  // Native macOS Finder drag-drop into the detached workspace window
  useEffect(() => {
    if (profileDeleted) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent(async (event) => {
        if (disposed || event.payload.type !== "drop") return;
        if (!loggedInRef.current) return;
        const paths = event.payload.paths ?? [];
        if (paths.length === 0) return;
        const mount = resolveAttachmentMount();
        if (!mount) return;
        const staged: StagedAttachment[] = [];
        for (const sourcePath of paths) {
          try {
            const destination = await invoke<string>("stage_attachment", {
              profileId,
              hostDir: mount.host_path,
              sourcePath,
            });
            if (disposed) return;
            const stagedFilename =
              destination.split(/[/\\]/).filter(Boolean).pop() ?? "attachment";
            const displayName =
              sourcePath.split(/[/\\]/).filter(Boolean).pop() ?? stagedFilename;
            staged.push({
              name: displayName,
              guestPath: `${mount.guest_path}/.claudaddy-attachments/${stagedFilename}`,
            });
          } catch (err) {
            if (!disposed) notify(`添加拖入附件失败: ${String(err)}`, true);
          }
        }
        if (!disposed && staged.length > 0) {
          setDroppedAttachments((prev) => [...prev, ...staged]);
          setActiveTab("chat");
          notify(`已添加 ${staged.length} 个拖入附件`);
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        // Non-fatal
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [profileId, profileDeleted, resolveAttachmentMount, notify]);

  const handleChangeTranslationMode = useCallback(
    async (nextMode: TranslationMode) => {
      if (!profileId) return;
      setTranslationModeOverride(nextMode);
      try {
        const applied = await invoke<TranslationMode>("set_translation_mode", {
          profileId,
          mode: nextMode,
        });
        setTranslationModeOverride(applied);
        setRuntime((prev) => (prev ? { ...prev, mode: applied } : prev));
        setBoot((prev) =>
          prev
            ? {
                ...prev,
                profiles: prev.profiles.map((p) =>
                  p.id === profileId ? { ...p, translation_mode: applied } : p,
                ),
              }
            : prev,
        );
        notify(`已切换翻译模式：${MODE_LABELS[applied]}`);
      } catch (err) {
        setTranslationModeOverride(null);
        notify(`切换翻译模式失败: ${String(err)}`, true);
      }
    },
    [profileId, notify],
  );

  const sendPrompt = useCallback(
    async (original: string, displayText?: string): Promise<boolean> => {
      if (!profile || requestIdRef.current) return false;
      const mount = profile.project_mounts.find((m) => m.host_path === selectedDir);
      if (selectedDir && !mount) {
        notify("所选项目目录已取消授权，请重新选择目录", true);
        return false;
      }
      const resumed = resumeDirRef.current;
      const guestCwd =
        activeSessionId && resumed && resumed.sessionId === activeSessionId
          ? resumed.cwd
          : mount?.guest_path;

      sessionLoadSeqRef.current += 1;
      const requestId = crypto.randomUUID();
      const userMsgId = `u-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const trimmedOriginal = original.trim();
      const isControl =
        trimmedOriginal === "/context" ||
        trimmedOriginal === "/compact" ||
        trimmedOriginal.startsWith("/compact ") ||
        trimmedOriginal.startsWith("/context ");
      const willTranslate = !isControl && translationMode !== "off" && translatorReady;
      requestIdRef.current = requestId;
      chatReportedErrorRef.current = false;
      if (!activeSessionTitle && !isControl) {
        setActiveSessionTitle(shortTitle(displayText ?? original));
      }
      setItems((prev) => [
        ...prev,
        {
          id: userMsgId,
          role: "user",
          kind: "text",
          text: displayText ?? original,
          translating: willTranslate,
        },
      ]);
      setStreaming(true);
      streamingTextRef.current = "";
      setStreamingText("");
      setStreamingThinking("");

      let outboundPrompt = original;
      if (willTranslate) {
        setStreamingLabel("正在翻译输入…");
        try {
          const translated = await invoke<string>("translate_prompt", {
            profileId,
            text: original,
          });
          if (requestIdRef.current !== requestId) return false;
          const cleanTranslated = translated.trim();
          if (cleanTranslated) {
            outboundPrompt = cleanTranslated;
          }
          setItems((prev) =>
            prev.map((item) =>
              item.id === userMsgId
                ? {
                    ...item,
                    translating: false,
                    translated_text:
                      cleanTranslated && cleanTranslated !== original.trim()
                        ? cleanTranslated
                        : undefined,
                  }
                : item,
            ),
          );
        } catch (err) {
          if (requestIdRef.current !== requestId) return false;
          setItems((prev) =>
            prev.map((item) =>
              item.id === userMsgId ? { ...item, translating: false } : item,
            ),
          );
          notify(`输入翻译回退原文: ${String(err)}`, true);
        }
      }

      if (requestIdRef.current !== requestId) return false;
      setStreamingLabel("正在思考与处理…");

      try {
        await invoke("vm_agent_chat_send", {
          profileId,
          requestId,
          prompt: outboundPrompt,
          sessionId: activeSessionId,
          autoCompactWindow: normalizeCompactWindow(compactWindow) || undefined,
          cwd: guestCwd,
          model,
          permissionMode,
          effort: effort === "auto" ? undefined : effort,
        });
        return true;
      } catch (err) {
        if (requestIdRef.current !== requestId) return false;
        requestIdRef.current = null;
        streamingTextRef.current = "";
        setStreaming(false);
        setStreamingLabel("");
        notify(`发送失败: ${String(err)}`, true);
        setItems((prev) => [
          ...prev,
          {
            id: `err-${Date.now()}`,
            role: "assistant",
            kind: "error",
            text: String(err),
          },
        ]);
        return false;
      }
    },
    [
      profile,
      profileId,
      activeSessionTitle,
      selectedDir,
      activeSessionId,
      compactWindow,
      model,
      permissionMode,
      effort,
      translationMode,
      translatorReady,
      notify,
    ],
  );

  const abortChat = useCallback(async () => {
    requestIdRef.current = null;
    const partial = streamingTextRef.current.trim();
    streamingTextRef.current = "";
    setItems((prev) => {
      const cleared = prev.map((it) =>
        it.translating ? { ...it, translating: false } : it,
      );
      if (!partial) return cleared;
      return [
        ...cleared,
        {
          id: `tx-abort-${Date.now()}`,
          role: "assistant",
          kind: "text",
          text: partial,
        },
      ];
    });
    setStreamingText("");
    setStreamingThinking("");
    setStreaming(false);
    setStreamingLabel("");
    try {
      await invoke("vm_agent_chat_abort", { profileId });
    } catch {
      // Ignore abort errors
    }
  }, [profileId]);

  const openVmTerminal = useCallback(async () => {
    if (!profile) return;
    if (runtime?.vm.state !== "running") {
      notify("请先启动隔离虚拟机后再打开终端", true);
      return;
    }
    const label = `terminal-${profileId}`;
    try {
      const existing = await WebviewWindow.getByLabel(label);
      if (existing) {
        await existing.setFocus();
        return;
      }
      const params = new URLSearchParams({
        view: "terminal",
        profile: profileId,
        target: "vm",
        theme: "light",
        cwd: selectedDir ?? "",
      });
      const win = new WebviewWindow(label, {
        url: `index.html?${params}`,
        title: `${displayVmName(profile.name)} · 终端`,
        width: 960,
        height: 660,
        minWidth: 420,
        minHeight: 280,
        resizable: true,
        maximizable: true,
      });
      await new Promise<void>((resolve, reject) => {
        void win.once("tauri://created", () => resolve()).catch(reject);
        void win.once("tauri://error", (e) => reject(e.payload)).catch(reject);
      });
    } catch (err) {
      notify(`打开虚拟机终端失败: ${String(err)}`, true);
    }
  }, [profile, profileId, runtime?.vm.state, selectedDir, notify]);

  const startVm = useCallback(async () => {
    if (!profile) return;
    if (!profile.static_proxy_enabled && profile.kill_switch) {
      notify("请先在主窗口配置联网方式（静态/服务器 IP 或本机直连）", true);
      return;
    }
    setStartingVm(true);
    try {
      await invoke("start_profile_vm", { profileId });
      await refreshAgentStatus();
    } catch (err) {
      notify(`启动虚拟机失败: ${String(err)}`, true);
    } finally {
      setStartingVm(false);
    }
  }, [profile, profileId, notify, refreshAgentStatus]);

  const shareSession = useCallback(() => {
    const title = activeSessionTitle || "新建工作会话";
    const lines = [
      `# ${title}`,
      selectedDir ? `目录：${selectedDir}` : "",
      activeSessionId ? `会话 ID：${activeSessionId}` : "",
      ...items
        .filter((item) => item.kind === "text" && item.text)
        .slice(-6)
        .map((item) => `${item.role === "user" ? "用户" : "Claude"}：\n${item.text}`),
    ].filter(Boolean);
    void navigator.clipboard
      ?.writeText(lines.join("\n\n"))
      .then(() => notify("已复制会话内容到剪贴板"))
      .catch(() => notify("复制失败", true));
  }, [activeSessionTitle, selectedDir, activeSessionId, items, notify]);

  const projectGroups = useMemo<ProjectSessionGroup[]>(() => {
    const filteredSessions = sessions.filter((s) => {
      const isArchived = Boolean(sessionMeta.archived[s.session_id]);
      const isPinned = Boolean(sessionMeta.pinned[s.session_id]);
      if (showMode === "archived") return isArchived;
      if (showMode === "pinned") return !isArchived && isPinned;
      return !isArchived;
    });

    const sortList = (list: NativeSessionSummary[]) =>
      [...list].sort((a, b) => {
        const pinDiff =
          Number(Boolean(sessionMeta.pinned[b.session_id])) -
          Number(Boolean(sessionMeta.pinned[a.session_id]));
        if (pinDiff !== 0) return pinDiff;
        if (sortMode === "name") {
          return displaySessionTitle(a).localeCompare(displaySessionTitle(b), "zh-CN");
        }
        return (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0);
      });

    if (groupMode === "flat") {
      return [
        {
          key: "__all__",
          name: showMode === "archived" ? "已归档会话" : showMode === "pinned" ? "已置顶会话" : "全部会话",
          hostPath: selectedDir,
          sessions: sortList(filteredSessions),
        },
      ];
    }

    const map = new Map<string, ProjectSessionGroup>();
    if (showMode === "active") {
      for (const mount of profile?.project_mounts ?? []) {
        const displayName =
          mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name || "工作区";
        map.set(mount.host_path, {
          key: mount.host_path,
          name: displayName,
          hostPath: mount.host_path,
          sessions: [],
        });
      }
    }

    for (const session of filteredSessions) {
      const mount = profile?.project_mounts.find(
        (m) => session.cwd === m.guest_path || session.cwd.startsWith(`${m.guest_path}/`),
      );
      const groupKey = mount ? mount.host_path : `guest:${session.project_name || "workspace"}`;
      const groupName = mount
        ? mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name
        : session.project_name && session.project_name !== "workspace"
          ? session.project_name
          : "工作区";
      let group = map.get(groupKey);
      if (!group) {
        group = {
          key: groupKey,
          name: groupName,
          hostPath: mount?.host_path ?? null,
          sessions: [],
        };
        map.set(groupKey, group);
      }
      group.sessions.push(session);
    }

    const groups = Array.from(map.values()).map((g) => ({
      ...g,
      sessions: sortList(g.sessions),
    }));

    groups.sort((a, b) => {
      if (sortMode === "name") return a.name.localeCompare(b.name, "zh-CN");
      const aTime = a.sessions[0]?.updated_at_ms ?? 0;
      const bTime = b.sessions[0]?.updated_at_ms ?? 0;
      return bTime - aTime;
    });
    return groups;
  }, [
    sessions,
    sessionMeta.archived,
    sessionMeta.pinned,
    showMode,
    sortMode,
    groupMode,
    profile?.project_mounts,
    selectedDir,
    displaySessionTitle,
  ]);

  // Search Modal items (115347.png)
  const searchResults = useMemo(() => {
    const kw = searchQuery.trim().toLowerCase();
    const results: Array<{
      id: string;
      kind: "session" | "project" | "action";
      title: string;
      subtitle: string;
      onSelect: () => void;
    }> = [];

    if (searchTab === "all" || searchTab === "sessions") {
      for (const s of sessions) {
        const title = displaySessionTitle(s);
        const mount = profile?.project_mounts.find(
          (m) => s.cwd === m.guest_path || s.cwd.startsWith(`${m.guest_path}/`),
        );
        const proj =
          mount?.host_path.split("/").filter(Boolean).pop() || s.project_name || "工作区";
        if (kw && !`${title} ${proj}`.toLowerCase().includes(kw)) continue;
        results.push({
          id: `s:${s.session_id}`,
          kind: "session",
          title,
          subtitle: proj,
          onSelect: () => {
            setSearchModalOpen(false);
            void loadSession(s.session_id, title);
          },
        });
      }
    }

    if (searchTab === "all" || searchTab === "projects") {
      for (const mount of profile?.project_mounts ?? []) {
        const name = mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name;
        if (kw && !`${name} ${mount.host_path}`.toLowerCase().includes(kw)) continue;
        results.push({
          id: `p:${mount.host_path}`,
          kind: "project",
          title: name,
          subtitle: mount.host_path,
          onSelect: () => {
            setSearchModalOpen(false);
            handleSelectDir(mount.host_path);
          },
        });
      }
    }

    if (searchTab === "plugins") {
      results.push({
        id: "act:plugins",
        kind: "action",
        title: "打开外挂程式与 MCP 管理",
        subtitle: "连接器 · 插件 · Skills",
        onSelect: () => {
          setSearchModalOpen(false);
          setActiveTab("plugins");
        },
      });
    }

    return results.slice(0, 12);
  }, [searchQuery, searchTab, sessions, displaySessionTitle, profile?.project_mounts, loadSession, handleSelectDir]);

  useEffect(() => {
    setSearchSelectedIdx(0);
  }, [searchQuery, searchTab, searchModalOpen]);

  const currentSessionIndex = sessions.findIndex((s) => s.session_id === activeSessionId);
  const canGoBack = currentSessionIndex > 0;
  const canGoForward = currentSessionIndex >= 0 && currentSessionIndex < sessions.length - 1;
  const navigateSession = (delta: number) => {
    const next = currentSessionIndex + delta;
    if (next < 0 || next >= sessions.length) return;
    void loadSession(sessions[next].session_id, displaySessionTitle(sessions[next]));
  };

  const vmRunning = runtime?.vm.state === "running";
  const agentReady = Boolean(vmRunning && agentStatus?.available);
  const loggedIn = Boolean(agentReady && agentStatus?.claude_installed && agentStatus?.logged_in);
  const loggedInRef = useRef(loggedIn);
  loggedInRef.current = loggedIn;

  useEffect(() => {
    if (profileDeleted) {
      void stopActiveRunIfAny();
      streamingTextRef.current = "";
      setStreamingText("");
      setStreamingThinking("");
      setStreamingLabel("");
      setStreaming(false);
    }
  }, [profileDeleted, stopActiveRunIfAny]);

  useEffect(() => {
    if (runtime && runtime.vm.state !== "running" && requestIdRef.current) {
      requestIdRef.current = null;
      streamingTextRef.current = "";
      setStreamingText("");
      setStreamingThinking("");
      setStreamingLabel("");
      setStreaming(false);
      setItems((prev) =>
        prev.some((it) => it.translating)
          ? prev.map((it) => (it.translating ? { ...it, translating: false } : it))
          : prev,
      );
    }
  }, [runtime]);
  const accountHandle =
    agentStatus?.account_email?.split("@")[0] || agentStatus?.account_name || "未登录";
  const profileInitial = (accountHandle || profile?.name || "C").trim()[0]?.toUpperCase() ?? "C";
  const planBadge = agentStatus?.logged_in
    ? agentStatus.subscription_type
      ? agentStatus.subscription_type
          .replace(/^claude_/i, "")
          .replace(/^./, (c) => c.toUpperCase())
      : "Pro"
    : "未登录";
  const selectedDirName = selectedDir
    ? selectedDir.split("/").filter(Boolean).pop() ?? selectedDir
    : null;
  const vmEnvs = useMemo(
    () =>
      (boot?.profiles ?? []).map((p) => ({
        id: p.id,
        name: displayVmName(p.name),
        running: p.id === profileId ? vmRunning : p.proxy_running,
      })),
    [boot?.profiles, profileId, vmRunning],
  );

  if (!boot) {
    return (
      <div className="h-full w-full flex items-center justify-center bg-[#FCFCFB] text-[#8A8A86] text-sm">
        正在加载独立工作区…
      </div>
    );
  }

  if (profileDeleted || !profile) {
    return (
      <div className="h-full w-full flex flex-col items-center justify-center gap-3 bg-[#FCFCFB] px-6 text-center text-[#1F1E1D]">
        <Monitor className="w-8 h-8 text-[#C8C6C1]" />
        <div className="text-[16px] font-semibold">该虚拟机配置已被删除</div>
        <p className="text-[13px] text-[#8A8A86] max-w-[380px] leading-relaxed">
          当前窗口对应的虚拟机（{profileId || "未知配置"}）已不存在，为避免误操作其他虚拟机，已停止同步。
        </p>
        <div className="flex items-center gap-2 pt-1">
          <button
            type="button"
            onClick={() => void focusMainWindow()}
            className="rounded-lg border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3.5 py-1.5 text-[12.5px] cursor-pointer"
          >
            返回主窗口
          </button>
          <button
            type="button"
            onClick={() => void getCurrentWebviewWindow().close()}
            className="rounded-lg bg-[#1F1E1D] hover:bg-[#333230] text-white px-3.5 py-1.5 text-[12.5px] font-medium cursor-pointer"
          >
            关闭窗口
          </button>
        </div>
      </div>
    );
  }

  const vmIndex = (boot.profiles ?? []).findIndex((p) => p.id === profile.id);
  const vmDisplayTitle =
    vmIndex >= 0 ? `#${vmIndex + 1} ${displayVmName(profile.name)}` : displayVmName(profile.name);
  const exitIpText = (runtime?.vm.exit_ip || profile.last_exit_ip || "").trim();
  const configuredCountry = inferConfiguredCountryCode(profile.fingerprint);
  const actualCountry = (profile.last_country_code || "").trim().toUpperCase();
  const ipCountryMatched =
    Boolean(exitIpText) &&
    Boolean(actualCountry) &&
    Boolean(configuredCountry) &&
    actualCountry === configuredCountry;
  const ipCountryTitle = !exitIpText
    ? "点击刷新检测出口 IP"
    : ipCountryMatched
      ? `出口 IP：${exitIpText}（国家 ${actualCountry} 与设定地区一致 · 点击复制）`
      : actualCountry && configuredCountry
        ? `出口 IP：${exitIpText}（警告：出口国家 ${actualCountry} 与设定地区 ${configuredCountry} 不一致 · 点击复制）`
        : `出口 IP：${exitIpText}（尚未校验出口国家一致性 · 点击复制）`;

  return (
    <div className="h-full w-full flex flex-col bg-white text-[#1F1E1D] select-none overflow-hidden">
      {/* Seamless Light Overlay Titlebar with Dual Terracotta Pills */}
      <div
        data-tauri-drag-region
        className="h-[38px] shrink-0 bg-[#F7F7F6] border-b border-[#E8E8E6] pl-[78px] pr-4 flex items-center gap-2 titlebar-drag"
      >
        <span
          data-tauri-drag-region
          className="inline-flex items-center gap-1.5 rounded-full bg-[#D97757] px-3 py-[3px] text-[12px] font-medium text-white shadow-[0_1px_2px_rgba(217,119,87,0.24)]"
          title={`${vmDisplayTitle} · Claude Code`}
        >
          <span data-tauri-drag-region className="pointer-events-none">{vmDisplayTitle}</span>
          <span data-tauri-drag-region className="pointer-events-none opacity-75">·</span>
          <span data-tauri-drag-region className="pointer-events-none">Claude Code</span>
        </span>
        <button
          type="button"
          onClick={() => {
            if (exitIpText) {
              void navigator.clipboard
                ?.writeText(exitIpText)
                .then(() =>
                  notify(
                    ipCountryMatched
                      ? `已复制出口 IP：${exitIpText}`
                      : `已复制出口 IP：${exitIpText}，正在重新校验地区…`,
                  ),
                )
                .catch(() => notify("复制失败", true));
              if (!ipCountryMatched) {
                void probeExitIpSilently(true);
              }
            } else {
              void probeExitIpSilently(true);
              notify("正在检测出口 IP…");
            }
          }}
          title={ipCountryTitle}
          className="titlebar-no-drag inline-flex items-center gap-1.5 rounded-full border-[1.5px] border-[#D97757] bg-white px-3 py-[2px] text-[12px] font-mono font-medium tabular-nums text-[#D97757] hover:bg-[#FFF7F4] transition cursor-pointer"
        >
          <span>{exitIpText || (profile.static_proxy_enabled ? "IP 检测中" : "本机直连")}</span>
          {ipCountryMatched ? (
            <Check className="w-3.5 h-3.5 text-[#1D7A4C] stroke-[2.8] shrink-0" />
          ) : (
            <span className="font-sans font-bold text-[12.5px] leading-none text-[#D97706] shrink-0">
              !
            </span>
          )}
        </button>
      </div>

      <div className="flex-1 min-h-0 flex overflow-hidden">
      {!sidebarHidden && (
        <aside className="w-[264px] shrink-0 flex flex-col bg-[#F7F7F6] border-r border-[#E8E8E6]">
          {/* Sidebar top controls (115255.png) */}
          <div className="h-11 px-2.5 flex items-center justify-between shrink-0">
            <div className="flex items-center gap-0.5">
              <button
                type="button"
                onClick={() => setSidebarHidden(true)}
                title="收起侧栏（⌘B）"
                className="p-1.5 rounded-md text-[#5C5A55] hover:bg-[#EFEFED] hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <PanelLeft className="w-4 h-4" />
              </button>
              <button
                type="button"
                onClick={() => navigateSession(-1)}
                disabled={!canGoBack}
                title="上一个会话"
                className="p-1.5 rounded-md text-[#5C5A55] hover:bg-[#EFEFED] hover:text-[#1F1E1D] transition cursor-pointer disabled:opacity-30 disabled:cursor-default"
              >
                <ChevronLeft className="w-4 h-4" />
              </button>
              <button
                type="button"
                onClick={() => navigateSession(1)}
                disabled={!canGoForward}
                title="下一个会话"
                className="p-1.5 rounded-md text-[#5C5A55] hover:bg-[#EFEFED] hover:text-[#1F1E1D] transition cursor-pointer disabled:opacity-30 disabled:cursor-default"
              >
                <ChevronRight className="w-4 h-4" />
              </button>
            </div>

            <div className="inline-flex items-center rounded-lg border border-[#E8E8E6] bg-[#EFEFED] p-0.5">
              <button
                type="button"
                onClick={newSession}
                title="新建工作阶段（⌘N）"
                className="px-2 py-1 rounded-md text-[#5C5A55] hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <MessageSquare className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                onClick={() => void openVmTerminal()}
                title="打开虚拟机终端"
                className="px-2 py-1 rounded-md bg-white text-[#1F1E1D] shadow-2xs transition cursor-pointer"
              >
                <Code2 className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>

          {/* Official Nav Rows (115255.png): + 新增 / 🔍 搜寻 / 🔌 外挂程式 */}
          <div className="px-2.5 pt-1.5 pb-2 space-y-0.5 shrink-0">
            <button
              type="button"
              onClick={newSession}
              className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[14px] transition cursor-pointer ${
                activeTab === "chat" && !activeSessionId
                  ? "bg-[#E7E7E5] text-[#1F1E1D] font-medium"
                  : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
              }`}
            >
              <Plus className="w-4 h-4 text-[#4A4844]" />
              <span>新增</span>
            </button>

            <button
              type="button"
              onClick={openSearchModal}
              className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[14px] text-[#1F1E1D] hover:bg-[#F0EFEC] transition cursor-pointer"
            >
              <Search className="w-4 h-4 text-[#4A4844]" />
              <span className="flex-1 text-left">搜寻</span>
              <span className="text-[11px] text-[#9A9893]">⌘K</span>
            </button>

            <button
              type="button"
              onClick={() => setActiveTab((t) => (t === "plugins" ? "chat" : "plugins"))}
              className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[14px] transition cursor-pointer ${
                activeTab === "plugins"
                  ? "bg-[#E7E7E5] text-[#1F1E1D] font-medium"
                  : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
              }`}
            >
              <Plug className="w-4 h-4 text-[#4A4844]" />
              <span>外挂程式</span>
            </button>
          </div>

          {/* Filter status pill if viewing pinned or archived */}
          {showMode !== "active" && (
            <div className="px-3 pb-1 flex items-center justify-between text-[11.5px] text-[#0EA5E9]">
              <span>{showMode === "archived" ? "当前显示：已归档" : "当前显示：仅已置顶"}</span>
              <button
                type="button"
                onClick={() => setShowMode("active")}
                className="hover:underline cursor-pointer"
              >
                返回全部
              </button>
            </div>
          )}

          {/* Projects & Sessions Tree matching 115255.png + 115359.png + 115410.png */}
          <div className="flex-1 min-h-0 overflow-y-auto px-2.5 pt-2 pb-4 space-y-4">
            {projectGroups.length === 0 ? (
              <div className="px-2.5 pt-2 space-y-2 text-[12.5px] text-[#8A8A86] leading-relaxed">
                <p>暂无项目或历史会话。</p>
                <button
                  type="button"
                  onClick={() => void handlePickDir()}
                  className="text-[#0EA5E9] hover:text-[#0284C7] font-medium cursor-pointer"
                >
                  + 添加本机项目文件夹
                </button>
              </div>
            ) : (
              projectGroups.map((group) => {
                const collapsed = Boolean(collapsedProjects[group.key]);
                const projMenuOpen = projectMenu?.group.key === group.key;
                const openProjectMenuAt = (x: number, y: number) => {
                  setSessionMenu(null);
                  setProjectMenu((cur) =>
                    cur?.group.key === group.key
                      ? null
                      : {
                          group,
                          x: Math.min(x, window.innerWidth - 240),
                          y: Math.min(y, window.innerHeight - 260),
                        },
                  );
                };
                return (
                  <div key={group.key} className="space-y-0.5">
                    {/* Project Group Header (115410.png): "3Dchat_website ⌄" + hover Filter & + */}
                    <div
                      className={`relative group/proj flex items-center justify-between rounded-xl px-3 py-1.5 transition ${
                        projMenuOpen ? "bg-[#EFEFED]" : "hover:bg-[#EFEFED]"
                      }`}
                      data-project-menu
                      onContextMenu={(event) => {
                        event.preventDefault();
                        openProjectMenuAt(event.clientX + 6, event.clientY);
                      }}
                    >
                      <button
                        type="button"
                        onClick={() =>
                          setCollapsedProjects((prev) => ({
                            ...prev,
                            [group.key]: !prev[group.key],
                          }))
                        }
                        title={group.hostPath ?? group.name}
                        className="flex items-center gap-1 min-w-0 flex-1 text-left text-[13px] text-[#787570] group-hover/proj:text-[#1F1E1D] transition cursor-pointer"
                      >
                        <span className="truncate">{group.name}</span>
                        {collapsed ? (
                          <ChevronRight className="w-3.5 h-3.5 shrink-0" />
                        ) : (
                          <ChevronDown className="w-3.5 h-3.5 shrink-0" />
                        )}
                      </button>

                      <div className="flex items-center gap-0.5 shrink-0">
                        <button
                          type="button"
                          onClick={(event) => {
                            event.stopPropagation();
                            const rect = event.currentTarget.getBoundingClientRect();
                            openProjectMenuAt(rect.right + 10, rect.top);
                          }}
                          title="分组、排序与项目管理"
                          className={`p-1 rounded-lg transition cursor-pointer ${
                            projMenuOpen
                              ? "bg-[#E2E2DF] text-[#1F1E1D] opacity-100"
                              : "text-[#5C5A55] hover:bg-[#E2E2DF] opacity-0 group-hover/proj:opacity-100"
                          }`}
                        >
                          <ListFilter className="w-3.5 h-3.5" />
                        </button>
                        {group.hostPath && (
                          <button
                            type="button"
                            onClick={() => handleSelectDir(group.hostPath!)}
                            title={`在「${group.name}」新建对话`}
                            className="p-1 rounded-lg text-[#5C5A55] hover:bg-[#E2E2DF] hover:text-[#1F1E1D] opacity-0 group-hover/proj:opacity-100 transition cursor-pointer"
                          >
                            <Plus className="w-3.5 h-3.5" />
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Session Rows (115255.png + 115359.png) */}
                    {!collapsed &&
                      (group.sessions.length === 0 ? (
                        group.hostPath && (
                          <button
                            type="button"
                            onClick={() => handleSelectDir(group.hostPath!)}
                            className="w-full flex items-center rounded-xl px-3 py-[7px] text-left text-[13px] text-[#9A9893] hover:bg-[#F0EFEC] hover:text-[#4A4844] transition cursor-pointer"
                          >
                            <span className="truncate">新建对话…</span>
                          </button>
                        )
                      ) : (
                        group.sessions.map((session) => {
                          const title = displaySessionTitle(session);
                          const isActive =
                            activeTab === "chat" && activeSessionId === session.session_id;
                          const isRunning = streaming && activeSessionId === session.session_id;
                          const isPinned = Boolean(sessionMeta.pinned[session.session_id]);
                          const isUnread = Boolean(sessionMeta.unread[session.session_id]);
                          const menuOpen = sessionMenu?.session.session_id === session.session_id;
                          const openSessionMenuAt = (x: number, y: number) => {
                            setProjectMenu(null);
                            setSessionMenu((cur) =>
                              cur?.session.session_id === session.session_id
                                ? null
                                : {
                                    session,
                                    x: Math.min(x, window.innerWidth - 230),
                                    y: Math.min(y, window.innerHeight - 310),
                                  },
                            );
                          };
                          return (
                            <div
                              key={session.session_id}
                              className="relative group/sess"
                              data-session-menu
                              onContextMenu={(event) => {
                                event.preventDefault();
                                openSessionMenuAt(event.clientX + 6, event.clientY);
                              }}
                            >
                              <button
                                type="button"
                                title={`${title}${
                                  session.updated_at_ms
                                    ? ` · ${formatSessionTime(session.updated_at_ms)}`
                                    : ""
                                }`}
                                onClick={() => void loadSession(session.session_id, title)}
                                className={`w-full flex items-center gap-1.5 rounded-xl px-3 py-[7px] pr-8 text-left text-[14px] leading-[1.35] transition cursor-pointer ${
                                  isActive
                                    ? "bg-[#E7E7E5] text-[#1F1E1D] font-normal"
                                    : "text-[#1F1E1D] hover:bg-[#F0EFEC]"
                                }`}
                              >
                                {isUnread && (
                                  <span className="h-1.5 w-1.5 rounded-full bg-[#0EA5E9] shrink-0" />
                                )}
                                {isPinned && (
                                  <Pin className="w-3 h-3 text-[#8A8A86] shrink-0" />
                                )}
                                <span className="truncate flex-1">{title}</span>
                              </button>

                              {isRunning ? (
                                <span className="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2 flex items-center justify-center">
                                  <RunningSessionDots />
                                </span>
                              ) : (
                                <button
                                  type="button"
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    const rect = event.currentTarget.getBoundingClientRect();
                                    openSessionMenuAt(rect.right + 8, rect.top);
                                  }}
                                  title="会话操作"
                                  className={`absolute right-1.5 top-1/2 -translate-y-1/2 p-1 rounded-lg text-[#5C5A55] hover:bg-[#DCDCD9] hover:text-[#1F1E1D] transition cursor-pointer ${
                                    isActive || menuOpen
                                      ? "opacity-100"
                                      : "opacity-0 group-hover/sess:opacity-100"
                                  }`}
                                >
                                  <MoreHorizontal className="w-4 h-4" />
                                </button>
                              )}
                            </div>
                          );
                        })
                      ))}
                  </div>
                );
              })
            )}
          </div>

          {/* Account Footer matching 115134.png */}
          <div ref={accountMenuRef} className="relative border-t border-[#E8E8E6] px-2.5 py-2 shrink-0">
            {accountMenuOpen && (
              <div className="absolute bottom-full left-2.5 right-2.5 mb-2 z-40 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13.5px]">
                <div className="px-3 py-2 text-[12.5px] text-[#6E6B65] truncate">
                  {agentStatus?.account_email || accountHandle}
                </div>

                <button
                  type="button"
                  onClick={() => {
                    setAccountMenuOpen(false);
                    void focusMainWindow();
                  }}
                  className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <span className="inline-flex items-center gap-2.5">
                    <Settings className="w-4 h-4 text-[#4A4844]" />
                    设定
                  </span>
                  <span className="text-[12px] text-[#8A8A86]">⌘,</span>
                </button>

                <button
                  type="button"
                  onClick={() => {
                    setAccountMenuOpen(false);
                    void refreshAccountUsage(true, false);
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <Gauge className="w-4 h-4 text-[#4A4844]" />
                  <span>使用量</span>
                </button>

                <button
                  type="button"
                  onClick={() => setAccountLangOpen((v) => !v)}
                  className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <span className="inline-flex items-center gap-2.5">
                    <Globe className="w-4 h-4 text-[#4A4844]" />
                    语言与翻译
                  </span>
                  <span className="text-[12px] text-[#8A8A86]">{MODE_LABELS[translationMode]}</span>
                </button>

                {accountLangOpen && (
                  <div className="mx-2 my-1 grid grid-cols-3 gap-1 rounded-xl bg-[#F3F3F1] p-1">
                    {(["zh_only", "bilingual", "off"] as TranslationMode[]).map((mode) => (
                      <button
                        key={mode}
                        type="button"
                        onClick={() => void handleChangeTranslationMode(mode)}
                        className={`rounded-lg py-1 text-[12px] font-medium transition cursor-pointer ${
                          translationMode === mode
                            ? "bg-white text-[#0EA5E9] shadow-2xs"
                            : "text-[#6E6B65] hover:text-[#1F1E1D]"
                        }`}
                      >
                        {MODE_LABELS[mode]}
                      </button>
                    ))}
                  </div>
                )}

                <div className="my-1.5 border-t border-[#F0EFEC]" />

                <button
                  type="button"
                  onClick={() => {
                    setAccountMenuOpen(false);
                    void refreshAgentStatus();
                    void refreshSessions();
                    notify("已刷新账号与会话列表");
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <RefreshCw className="w-4 h-4 text-[#4A4844]" />
                  <span>刷新状态与会话</span>
                </button>

                {loggedIn && (
                  <>
                    <div className="my-1.5 border-t border-[#F0EFEC]" />
                    <button
                      type="button"
                      onClick={() => {
                        setAccountMenuOpen(false);
                        setConfirmLogout(true);
                      }}
                      className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#E7E7E5] cursor-pointer"
                    >
                      <LogOut className="w-4 h-4 text-[#4A4844]" />
                      <span>登出</span>
                    </button>
                  </>
                )}
              </div>
            )}

            <button
              type="button"
              onClick={() => setAccountMenuOpen((open) => !open)}
              title={agentStatus?.account_email || "账号与设置"}
              className={`w-full flex items-center gap-2.5 rounded-xl px-2 py-1.5 transition cursor-pointer ${
                accountMenuOpen ? "bg-[#E7E7E5]" : "hover:bg-[#F0EFEC]"
              }`}
            >
              <span className="w-7 h-7 rounded-full bg-[#0EA5E9] text-white text-[12.5px] font-semibold flex items-center justify-center shrink-0">
                {profileInitial}
              </span>
              <div className="min-w-0 flex-1 text-left truncate">
                <span className="text-[13.5px] font-medium text-[#1F1E1D]">{accountHandle}</span>
                <span className="text-[12.5px] text-[#8A8A86]"> · {planBadge}</span>
              </div>
              <ChevronDown
                className={`w-4 h-4 text-[#8A8A86] shrink-0 transition-transform ${
                  accountMenuOpen ? "rotate-180" : ""
                }`}
              />
            </button>
          </div>
        </aside>
      )}

      {/* Right Main Area */}
      <main className="flex-1 min-w-0 flex flex-col bg-white">
        {vmRunning && runtime?.mounts_pending_restart && <MountWarning key={profileId} profileId={profileId} notify={notify} change={runtime.mount_change} onRestarted={refreshAgentStatus}/>}
        <header className="h-11 shrink-0 px-4 border-b border-[#E8E8E6] flex items-center justify-between bg-white">
          <div ref={headerMenuRef} className="relative flex items-center gap-1 min-w-0">
            {sidebarHidden && (
              <button
                type="button"
                onClick={() => setSidebarHidden(false)}
                title="展开侧栏（⌘B）"
                className="p-1.5 rounded-md text-[#6E6B65] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <PanelLeft className="w-4 h-4" />
              </button>
            )}
            <button
              type="button"
              onClick={() => setHeaderMenuOpen((open) => !open)}
              className="inline-flex items-center gap-1.5 min-w-0 rounded-md px-1.5 py-1 hover:bg-[#F0EFEC] transition cursor-pointer"
            >
              <span className="text-[14px] font-medium text-[#1F1E1D] truncate">
                {activeTab === "plugins" ? "外挂程式" : activeSessionTitle || "新建工作会话"}
              </span>
              <ChevronDown className="w-3.5 h-3.5 text-[#8A8A86] shrink-0" />
            </button>

            {headerMenuOpen && (
              <div className="absolute left-0 top-full mt-1.5 z-40 w-72 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13px]">
                <div className="px-3 py-1.5 border-b border-[#F0EFEC]">
                  <div className="text-[11px] text-[#8A8A86]">当前项目目录</div>
                  <div className="mt-0.5 text-[12px] text-[#1F1E1D] font-mono truncate">
                    {selectedDir || "未选择（默认工作区）"}
                  </div>
                </div>
                {profile.project_mounts.length > 0 && (
                  <div className="py-1 border-b border-[#F0EFEC] max-h-48 overflow-y-auto">
                    <div className="px-3 py-1 text-[11px] text-[#8A8A86]">切换项目目录</div>
                    {profile.project_mounts.map((mount) => {
                      const label =
                        mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name;
                      const active = selectedDir === mount.host_path;
                      return (
                        <button
                          key={mount.host_path}
                          type="button"
                          onClick={() => {
                            setHeaderMenuOpen(false);
                            handleSelectDir(mount.host_path);
                          }}
                          title={mount.host_path}
                          className="w-full flex items-center gap-2 rounded-xl px-3 py-1.5 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                        >
                          <FolderOpen className="w-3.5 h-3.5 text-[#8A8A86] shrink-0" />
                          <span className="truncate flex-1">{label}</span>
                          {active && <span className="h-1.5 w-1.5 rounded-full bg-[#0EA5E9]" />}
                        </button>
                      );
                    })}
                  </div>
                )}
                <div className="pt-1 space-y-0.5">
                  <button
                    type="button"
                    onClick={() => {
                      setHeaderMenuOpen(false);
                      void handlePickDir();
                    }}
                    className="w-full flex items-center gap-2 rounded-xl px-3 py-1.5 text-left text-[#0EA5E9] hover:bg-[#F0F9FF] cursor-pointer"
                  >
                    <FolderPlus className="w-3.5 h-3.5" />
                    添加本机项目目录
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setHeaderMenuOpen(false);
                      newSession();
                    }}
                    className="w-full flex items-center gap-2 rounded-xl px-3 py-1.5 text-left text-[#3D3B37] hover:bg-[#F0EFEC] cursor-pointer"
                  >
                    <Plus className="w-3.5 h-3.5 text-[#6E6B65]" />
                    新建对话
                  </button>
                </div>
              </div>
            )}
          </div>

          <div className="flex items-center gap-0.5 shrink-0">
            <button
              type="button"
              onClick={() => {
                setActiveTab("chat");
                const el = document.getElementById("official-todo");
                if (displayTodos.length > 0 && el) {
                  el.scrollIntoView({ behavior: "smooth", block: "center" });
                } else {
                  notify("当前会话暂无任务清单");
                }
              }}
              title={
                displayTodos.length > 0
                  ? `定位任务清单（${displayTodos.filter((t) => t.status === "completed").length}/${displayTodos.length}）`
                  : "当前暂无任务清单"
              }
              className="relative p-1.5 rounded-md text-[#5C5A55] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <List className="w-4 h-4" />
              {displayTodos.length > 0 && (
                <span className="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-[#0EA5E9]" />
              )}
            </button>
            <button
              type="button"
              onClick={() => void openVmTerminal()}
              title="打开虚拟机终端"
              className="p-1.5 rounded-md text-[#5C5A55] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <Terminal className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => setActiveTab((t) => (t === "plugins" ? "chat" : "plugins"))}
              title="外挂程式与 MCP"
              className={`p-1.5 rounded-md transition cursor-pointer ${
                activeTab === "plugins"
                  ? "bg-[#E7E7E5] text-[#0EA5E9]"
                  : "text-[#5C5A55] hover:bg-[#F0EFEC] hover:text-[#1F1E1D]"
              }`}
            >
              <Plug className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => void handlePickDir()}
              title="添加本机项目目录"
              className="p-1.5 rounded-md text-[#5C5A55] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <FolderOpen className="w-4 h-4" />
            </button>
            <span className="w-px h-4 bg-[#E8E8E6] mx-1.5" />
            <button
              type="button"
              onClick={shareSession}
              title="复制会话内容"
              className="px-2 py-1 rounded-md text-[#3D3B37] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer inline-flex items-center gap-1.5 text-[13px]"
            >
              <Share className="w-3.5 h-3.5" />
              分享
            </button>
          </div>
        </header>

        {activeTab === "plugins" && (
          <OfficialPluginsView
            profileId={profileId}
            vmRunning={vmRunning}
            agentReady={agentReady}
            guestMcpPreview={runtime?.guest_mcp_preview}
            onNotify={notify}
          />
        )}
        {!loggedIn ? (
          <div className={activeTab === "plugins" ? "hidden" : "flex-1 grid place-content-center gap-3 text-center px-6 bg-white"}>
            <Monitor className="w-8 h-8 text-[#C8C6C1] mx-auto" />
            <div className="text-[16px] font-semibold text-[#1F1E1D]">
              {displayVmName(profile.name)} · Claude Code
            </div>
            <p className="text-[13px] text-[#8A8A86] max-w-[420px] leading-relaxed">
              {!vmRunning
                ? "虚拟机当前未运行。请启动隔离 VM，或在主窗口完成启动与登录后再刷新。"
                : !agentReady
                  ? "正在连接虚拟机内的 Claude Code Agent…"
                  : "请先在主窗口完成官方 Claude 账号登录，再回到这里刷新。"}
            </p>
            <div className="flex items-center justify-center gap-2">
              {!vmRunning && (
                <button
                  type="button"
                  disabled={startingVm}
                  onClick={() => void startVm()}
                  className="rounded-lg bg-[#0EA5E9] hover:bg-[#0284C7] text-white px-4 py-2 text-[12.5px] font-medium transition cursor-pointer disabled:opacity-50"
                >
                  {startingVm ? "正在启动…" : "启动隔离 VM"}
                </button>
              )}
              <button
                type="button"
                onClick={() => void refreshAgentStatus()}
                className="rounded-lg border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3 py-2 text-[12.5px] transition cursor-pointer"
              >
                刷新状态
              </button>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                className="rounded-lg border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3 py-2 text-[12.5px] transition cursor-pointer"
              >
                回主窗口
              </button>
            </div>
          </div>
        ) : (
          <div className={activeTab === "plugins" ? "hidden" : "flex-1 min-h-0 flex flex-col"}>
            <OfficialChatView
              context={{
                usage: contextUsage,
                threshold: compactWindow,
                sessionReady: Boolean(activeSessionId),
                lastCompactedAtMs,
                refreshing: refreshingContext,
                onOpen: () => {
                  if (activeSessionId && !streaming) {
                    void refreshContextUsage({ sessionId: activeSessionId, silent: true });
                  }
                },
                onRefresh: () => {
                  if (activeSessionId && !streaming) {
                    void refreshContextUsage({ sessionId: activeSessionId, silent: false });
                  }
                },
                setThreshold: tokens => {
                  const normalized = normalizeCompactWindow(tokens);
                  setCompactWindow(normalized);
                  setContextUsage(prev => {
                    if (!prev || prev.groups) return prev;
                    const cap = prev.capacity;
                    if (cap) {
                      return { ...prev, limit: normalized > 0 ? Math.min(normalized, cap) : cap };
                    }
                    return { ...prev, limit: normalized > 0 ? normalized : undefined };
                  });
                  if (activeSessionId) {
                    persistSessionPrefs({ compactWindow: normalized });
                    if (!streaming) {
                      void refreshContextUsage({
                        sessionId: activeSessionId,
                        threshold: normalized,
                        silent: true,
                      });
                    }
                  }
                },
              }}
              key={conversationKey}
              isActive={activeTab === "chat"}
              hasOpenModal={hasAnyModalOpen}
              droppedAttachments={droppedAttachments}
              onConsumeDroppedAttachments={consumeDroppedAttachments}
              items={items}
              todos={displayTodos}
              streamingText={streamingText}
              streamingThinking={streamingThinking}
              streaming={streaming}
              streamingLabel={streamingLabel}
              model={model}
              availableModels={availableModels}
              refreshingModels={refreshingModels}
              permissionMode={permissionMode}
              effort={effort}
              translationMode={translationMode}
              upstreamLang={profile.upstream_lang || "English"}
              translationModel={profile.translation_model || ""}
              translatorReady={translatorReady}
              claudeVersion={agentStatus?.claude_version}
              planBadge={planBadge}
              vmLabel={displayVmName(profile.name)}
              activeProfileId={profile.id}
              vmEnvs={vmEnvs}
              runtime={runtime}
              accountUsage={accountUsage}
              refreshingUsage={refreshingUsage}
              projectMounts={profile.project_mounts}
              selectedDir={selectedDir}
              selectedDirName={selectedDirName}
              sessionTitle={activeSessionTitle || "新建工作会话"}
              onChangeModel={handleChangeModel}
              onRefreshModels={() => refreshModels(false)}
              onChangePermissionMode={handleChangePermissionMode}
              onChangeEffort={handleChangeEffort}
              onChangeTranslationMode={handleChangeTranslationMode}
              onSelectDir={handleSelectDir}
              onSwitchProfile={handleSwitchProfile}
              onFocusMainWindow={focusMainWindow}
              onOpenPlugins={() => setActiveTab("plugins")}
              onRefreshStatus={refreshAgentStatus}
              onRefreshAccountUsage={(force) => refreshAccountUsage(Boolean(force), true)}
              onSendPrompt={sendPrompt}
              onAbortChat={abortChat}
              onNewSession={newSession}
              onNotify={notify}
              onPickDir={handlePickDir}
              onPickAttachment={handlePickAttachment}
              onStagePastedFile={handleStagePastedFile}
            />
          </div>
        )}
      </main>

      {/* Floating Official Project Group Menu (115410.png) */}
      {licenseDir && <ProjectLicenseDialog profileId={profileId} hostDir={licenseDir}
        close={created => {
          setLicenseDir(null);
          if (created) notify("已在项目根目录创建 MITNC-1.0 许可文件 LICENSE");
        }} />}
      {projectMenu && (
        <div
          data-project-menu
          style={{ left: projectMenu.x, top: projectMenu.y }}
          className="fixed z-[80] w-56 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13px]"
        >
          <button
            type="button"
            onClick={() => {
              setGroupMode((m) => (m === "folder" ? "flat" : "folder"));
              setProjectMenu(null);
            }}
            className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
          >
            <span>分组依据</span>
            <span className="text-[12px] text-[#8A8A86]">
              {groupMode === "folder" ? "文件夹" : "不分组"}
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setSortMode((m) => (m === "updated" ? "name" : "updated"));
              setProjectMenu(null);
            }}
            className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
          >
            <span>排序方式</span>
            <span className="text-[12px] text-[#8A8A86]">
              {sortMode === "updated" ? "上次更新时间" : "名称"}
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setShowMode((m) =>
                m === "active" ? "pinned" : m === "pinned" ? "archived" : "active",
              );
              setProjectMenu(null);
            }}
            className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
          >
            <span>显示</span>
            <span className="text-[12px] text-[#8A8A86]">
              {showMode === "active" ? "活跃" : showMode === "pinned" ? "仅置顶" : "已归档"}
            </span>
          </button>
          <div className="my-1 border-t border-[#F0EFEC]" />
          <button
            type="button"
            onClick={() => {
              setProjectMenu(null);
              void handlePickDir();
            }}
            className="w-full rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
          >
            添加项目文件夹
          </button>
          {projectMenu.group.hostPath && (
            <button type="button" className="w-full rounded-xl px-3 py-2 text-left hover:bg-[#F0EFEC] cursor-pointer"
              onClick={() => {
                setLicenseDir(projectMenu.group.hostPath);
                setProjectMenu(null);
              }}>
              添加 MITNC-1.0 许可…
            </button>
          )}
          {projectMenu.group.hostPath && (
            <button
              type="button"
              onClick={() => {
                const target = projectMenu.group;
                setProjectMenu(null);
                setPendingRemoveProject({ name: target.name, hostPath: target.hostPath! });
              }}
              className="w-full flex items-center gap-1.5 rounded-xl px-3 py-2 text-left text-[#DC2626] hover:bg-[#FEF2F2] cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5" />
              从左侧移除项目
            </button>
          )}
        </div>
      )}

      {/* Floating Official Session Context Menu (115359.png) */}
      {sessionMenu && (() => {
        const s = sessionMenu.session;
        const sid = s.session_id;
        const isPinned = Boolean(sessionMeta.pinned[sid]);
        const isUnread = Boolean(sessionMeta.unread[sid]);
        const isArchived = Boolean(sessionMeta.archived[sid]);
        return (
          <div
            data-session-menu
            style={{ left: sessionMenu.x, top: sessionMenu.y }}
            className="fixed z-[80] w-52 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13px]"
          >
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                void openVmTerminal();
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <span>在终端开启</span>
              <ChevronRight className="w-3.5 h-3.5 text-[#8A8A86]" />
            </button>
            <div className="my-1 border-t border-[#F0EFEC]" />
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                updateSessionMeta((prev) => ({
                  ...prev,
                  pinned: { ...prev.pinned, [sid]: !isPinned },
                }));
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Pin className="w-3.5 h-3.5 text-[#6E6B65]" />
                {isPinned ? "取消置顶" : "置顶"}
              </span>
              <span className="text-[11.5px] text-[#8A8A86]">P</span>
            </button>
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                updateSessionMeta((prev) => ({
                  ...prev,
                  unread: { ...prev.unread, [sid]: !isUnread },
                }));
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Mail className="w-3.5 h-3.5 text-[#6E6B65]" />
                {isUnread ? "标示为已读" : "标示为未读"}
              </span>
              <span className="text-[11.5px] text-[#8A8A86]">U</span>
            </button>
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                setPendingRenameSession(s);
                setRenameDraft(displaySessionTitle(s));
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Pencil className="w-3.5 h-3.5 text-[#6E6B65]" />
                重新命名
              </span>
              <span className="text-[11.5px] text-[#8A8A86]">R</span>
            </button>
            <div className="my-1 border-t border-[#F0EFEC]" />
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                const nextArchived = !isArchived;
                updateSessionMeta((prev) => ({
                  ...prev,
                  archived: { ...prev.archived, [sid]: nextArchived },
                }));
                if (nextArchived) {
                  const wasActive = activeSessionId === sid;
                  if (wasActive) {
                    void stopActiveRunIfAny().then(() => resetConversation());
                  }
                  setArchivedToast({
                    sessionId: sid,
                    title: displaySessionTitle(s),
                    wasActive,
                    remainingSec: 5,
                  });
                } else {
                  setArchivedToast((prev) => (prev?.sessionId === sid ? null : prev));
                  notify("已取消封存对话");
                }
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Archive className="w-3.5 h-3.5 text-[#6E6B65]" />
                {isArchived ? "取消封存" : "封存"}
              </span>
              <span className="text-[11.5px] text-[#8A8A86]">A</span>
            </button>
            <button
              type="button"
              onClick={() => {
                setSessionMenu(null);
                setPendingDeleteSession(s);
              }}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-left text-[#DC2626] hover:bg-[#FEF2F2] cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Trash2 className="w-3.5 h-3.5" />
                删除
              </span>
              <span className="text-[11.5px] opacity-70">D</span>
            </button>
          </div>
        );
      })()}

      {/* Official Centered Search Modal (115347.png) */}
      {searchModalOpen && (
        <div
          className="fixed inset-0 z-[85] bg-black/20 flex items-start justify-center pt-[10vh] px-4"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setSearchModalOpen(false);
          }}
        >
          <div
            className="w-full max-w-[620px] rounded-2xl border border-[#E8E8E6] bg-white shadow-2xl overflow-hidden"
            onKeyDown={(e) => {
              const tabs: SearchModalTab[] = ["all", "sessions", "projects", "plugins"];
              if (e.key === "Escape") {
                setSearchModalOpen(false);
              } else if (e.key === "ArrowDown" && searchResults.length > 0) {
                e.preventDefault();
                setSearchSelectedIdx((i) => (i + 1) % searchResults.length);
              } else if (e.key === "ArrowUp" && searchResults.length > 0) {
                e.preventDefault();
                setSearchSelectedIdx((i) => (i - 1 + searchResults.length) % searchResults.length);
              } else if (e.key === "ArrowRight" && !searchQuery) {
                const idx = tabs.indexOf(searchTab);
                setSearchTab(tabs[(idx + 1) % tabs.length]);
              } else if (e.key === "ArrowLeft" && !searchQuery) {
                const idx = tabs.indexOf(searchTab);
                setSearchTab(tabs[(idx - 1 + tabs.length) % tabs.length]);
              } else if (e.key === "Enter" && !e.nativeEvent.isComposing && searchResults[searchSelectedIdx]) {
                e.preventDefault();
                searchResults[searchSelectedIdx].onSelect();
              }
            }}
          >
            <div className="px-4 pt-3.5 pb-2.5 border-b border-[#F0EFEC] space-y-3">
              <div className="flex items-center gap-2">
                <input
                  ref={searchModalInputRef}
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="搜寻"
                  className="flex-1 bg-transparent text-[16px] text-[#1F1E1D] placeholder:text-[#9A9893] focus:outline-none select-text"
                />
                <button
                  type="button"
                  onClick={() => setSearchModalOpen(false)}
                  className="p-1 rounded-lg text-[#6E6B65] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>
              <div className="flex items-center gap-1.5 text-[13px]">
                {(
                  [
                    { id: "all", label: "全部" },
                    { id: "sessions", label: "工作阶段" },
                    { id: "projects", label: "项目" },
                    { id: "plugins", label: "外挂程式" },
                  ] as const
                ).map((t) => (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => setSearchTab(t.id)}
                    className={`rounded-lg px-2.5 py-1 transition cursor-pointer ${
                      searchTab === t.id
                        ? "bg-[#EFEFED] text-[#1F1E1D] font-medium"
                        : "text-[#5C5A55] hover:bg-[#F5F5F3]"
                    }`}
                  >
                    {t.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="max-h-[380px] overflow-y-auto p-2.5 space-y-3">
              <div className="space-y-0.5">
                <div className="px-2.5 py-1 text-[11.5px] text-[#8A8A86]">最近项目</div>
                {searchResults.length === 0 ? (
                  <div className="px-2.5 py-4 text-[13px] text-[#8A8A86]">没有匹配的结果</div>
                ) : (
                  searchResults.map((res, idx) => {
                    const selected = idx === searchSelectedIdx;
                    return (
                      <button
                        key={res.id}
                        type="button"
                        onMouseEnter={() => setSearchSelectedIdx(idx)}
                        onClick={res.onSelect}
                        className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left transition cursor-pointer ${
                          selected ? "bg-[#EFEFED]" : "hover:bg-[#F5F5F3]"
                        }`}
                      >
                        {res.kind === "project" ? (
                          <FolderOpen className="w-4 h-4 text-[#6E6B65] shrink-0" />
                        ) : res.kind === "action" ? (
                          <Plug className="w-4 h-4 text-[#6E6B65] shrink-0" />
                        ) : (
                          <Code2 className="w-4 h-4 text-[#6E6B65] shrink-0" />
                        )}
                        <span className="text-[14px] text-[#1F1E1D] truncate">{res.title}</span>
                        <span className="text-[13px] text-[#8A8A86] truncate">· {res.subtitle}</span>
                        {selected && (
                          <span className="ml-auto inline-flex items-center justify-center w-6 h-6 rounded-md bg-[#1F1E1D] text-white shrink-0">
                            <CornerDownLeft className="w-3.5 h-3.5" />
                          </span>
                        )}
                      </button>
                    );
                  })
                )}
              </div>

              <div className="space-y-0.5 pt-1 border-t border-[#F0EFEC]">
                <div className="px-2.5 py-1 text-[11.5px] text-[#8A8A86]">操作</div>
                <button
                  type="button"
                  onClick={() => {
                    setSearchModalOpen(false);
                    newSession();
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[14px] text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <MessageSquare className="w-4 h-4 text-[#5C5A55]" />
                  <span>新增工作阶段</span>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setSearchModalOpen(false);
                    void handlePickDir();
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[14px] text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <FolderPlus className="w-4 h-4 text-[#5C5A55]" />
                  <span>添加项目文件夹</span>
                </button>
              </div>
            </div>

            <div className="px-4 py-2.5 border-t border-[#F0EFEC] bg-[#FBFBFA] flex items-center justify-between text-[11.5px] text-[#8A8A86]">
              <div className="flex items-center gap-3">
                <span className="inline-flex items-center gap-1">
                  关闭
                  <kbd className="rounded border border-[#E8E8E6] bg-white px-1.5 py-px text-[10.5px]">
                    Esc
                  </kbd>
                </span>
                <span className="inline-flex items-center gap-1">
                  变更类型
                  <kbd className="rounded border border-[#E8E8E6] bg-white px-1 py-px text-[10.5px]">
                    ← →
                  </kbd>
                </span>
              </div>
              <span className="inline-flex items-center gap-1">
                开启
                <kbd className="rounded border border-[#E8E8E6] bg-white px-1.5 py-px text-[10.5px]">
                  ↵
                </kbd>
              </span>
            </div>
          </div>
        </div>
      )}

      {/* Rename Session Modal */}
      {pendingRenameSession && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[380px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-3">
            <div className="text-[15px] font-semibold text-[#1F1E1D]">重新命名对话</div>
            <input
              value={renameDraft}
              onChange={(e) => setRenameDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing && renameDraft.trim()) {
                  const sid = pendingRenameSession.session_id;
                  const nextTitle = renameDraft.trim();
                  updateSessionMeta((prev) => ({
                    ...prev,
                    titles: { ...prev.titles, [sid]: nextTitle },
                  }));
                  if (activeSessionId === sid) setActiveSessionTitle(nextTitle);
                  setPendingRenameSession(null);
                  notify("已更新会话名称");
                }
              }}
              autoFocus
              className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13.5px] text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
            />
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setPendingRenameSession(null)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3.5 py-1.5 text-[12.5px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={!renameDraft.trim()}
                onClick={() => {
                  const sid = pendingRenameSession.session_id;
                  const nextTitle = renameDraft.trim();
                  updateSessionMeta((prev) => ({
                    ...prev,
                    titles: { ...prev.titles, [sid]: nextTitle },
                  }));
                  if (activeSessionId === sid) setActiveSessionTitle(nextTitle);
                  setPendingRenameSession(null);
                  notify("已更新会话名称");
                }}
                className="rounded-xl bg-[#0EA5E9] hover:bg-[#0284C7] text-white px-3.5 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-45"
              >
                确定
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Confirm delete single session modal */}
      {pendingDeleteSession && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[360px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-3">
            <div className="text-[15px] font-semibold text-[#1F1E1D]">删除这个对话？</div>
            <p className="text-[13px] text-[#6E6B65] leading-relaxed break-words">
              将从虚拟机中永久删除「{displaySessionTitle(pendingDeleteSession)}」的对话记录，不会影响项目代码文件。
            </p>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                disabled={busyModal}
                onClick={() => setPendingDeleteSession(null)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3.5 py-1.5 text-[12.5px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={busyModal}
                onClick={() => void confirmDeleteSession()}
                className="rounded-xl bg-[#DC2626] hover:bg-[#B91C1C] text-white px-3.5 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-50"
              >
                {busyModal ? "删除中…" : "确认删除"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Confirm remove single project directory modal */}
      {pendingRemoveProject && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[380px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-3">
            <div className="text-[15px] font-semibold text-[#1F1E1D]">从工作区移除项目？</div>
            <p className="text-[13px] text-[#6E6B65] leading-relaxed break-words">
              将取消授权并从左侧移除「{pendingRemoveProject.name}」（仅解除工作区挂载，不删除本机磁盘上的任何文件）。
            </p>
            <div className="rounded-lg bg-[#F5F5F3] px-2.5 py-1.5 font-mono text-[11px] text-[#6E6B65] break-all">
              {pendingRemoveProject.hostPath}
            </div>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                disabled={busyModal}
                onClick={() => setPendingRemoveProject(null)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3.5 py-1.5 text-[12.5px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={busyModal}
                onClick={() => void confirmRemoveProject()}
                className="rounded-xl bg-[#DC2626] hover:bg-[#B91C1C] text-white px-3.5 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-50"
              >
                {busyModal ? "移除中…" : "确认移除"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Confirm logout modal */}
      {confirmLogout && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[360px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-3">
            <div className="text-[15px] font-semibold text-[#1F1E1D]">退出当前账号？</div>
            <p className="text-[13px] text-[#6E6B65] leading-relaxed">
              将清除「{displayVmName(profile.name)}」虚拟机内的 Claude 登录凭据，历史会话文件会保留。
            </p>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                disabled={busyModal}
                onClick={() => setConfirmLogout(false)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3.5 py-1.5 text-[12.5px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={busyModal}
                onClick={() => void handleLogout()}
                className="rounded-xl bg-[#DC2626] hover:bg-[#B91C1C] text-white px-3.5 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-50"
              >
                {busyModal ? "退出中…" : "确认登出"}
              </button>
            </div>
          </div>
        </div>
      )}

      {archivedToast && (
        <div
          role="status"
          className="fixed bottom-5 right-5 z-[110] w-[348px] max-w-[calc(100vw-32px)] rounded-2xl border border-[#2C2C2A] bg-[#1F1F1D] text-[#F5F5F3] p-4 shadow-2xl space-y-2.5"
        >
          <div className="flex items-start justify-between gap-3">
            <div className="space-y-1 min-w-0">
              <div className="text-[14px] font-semibold text-white">已封存对话</div>
              <p className="text-[12.5px] leading-relaxed text-[#B6B5B0]">
                在侧边栏筛选中可查看已封存的对话。
              </p>
            </div>
            <button
              type="button"
              aria-label="关闭提示"
              onClick={() => setArchivedToast(null)}
              className="p-1 rounded-lg text-[#9A9994] hover:bg-white/10 hover:text-white transition cursor-pointer shrink-0"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
          <div className="flex items-center justify-between gap-2 pt-0.5">
            <button
              type="button"
              onClick={() => {
                const target = archivedToast;
                setArchivedToast(null);
                updateSessionMeta((prev) => {
                  const archived = { ...prev.archived };
                  delete archived[target.sessionId];
                  return { ...prev, archived };
                });
                if (target.wasActive) {
                  void loadSession(target.sessionId, target.title);
                }
                notify("已复原对话");
              }}
              className="rounded-full bg-[#32322F] hover:bg-[#3F3F3B] border border-white/10 px-4 py-1.5 text-[12.5px] font-medium text-white transition cursor-pointer"
            >
              复原
            </button>
            <span className="text-[11.5px] text-[#8E8D88] tabular-nums">
              {archivedToast.remainingSec} 秒后自动关闭
            </span>
          </div>
        </div>
      )}

      {notice && (
        <div
          className={`fixed bottom-4 left-1/2 -translate-x-1/2 z-[100] rounded-xl px-4 py-2 text-[12.5px] shadow-lg border ${
            notice.error
              ? "bg-[#FDF2F2] border-[#F5C6C6] text-[#B42318]"
              : "bg-white border-[#E8E8E6] text-[#3D3B37]"
          }`}
        >
          {notice.text}
        </div>
      )}
      </div>
    </div>
  );
}
