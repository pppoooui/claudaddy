import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Box,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  FolderOpen,
  Globe,
  List,
  MessageSquare,
  Monitor,
  MoreHorizontal,
  PanelLeft,
  Plus,
  Search,
  Share,
  Terminal,
  Wrench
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
  VmAgentStatus
} from "../types";
import { displayVmName, summarizeLiveTool } from "../workspaceOptions";
import { OfficialChatView } from "./OfficialChatView";

interface AgentStreamMsg {
  profile_id: string;
  request_id?: string;
  event: Record<string, unknown>;
}

interface SessionListResponse {
  sessions?: NativeSessionSummary[];
}

const shortTitle = (text: string) =>
  text.length > 36 ? `${text.slice(0, 36)}…` : text;

const formatSessionTime = (ms: number) => {
  if (!ms || !Number.isFinite(ms)) return "";
  const date = new Date(ms);
  const now = new Date();
  if (date.toDateString() === now.toDateString()) {
    return date.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" });
  }
  return date.toLocaleDateString("zh-CN", { month: "numeric", day: "numeric" });
};

export function DetachedWorkspace({ query }: { query: URLSearchParams }) {
  const profileId = query.get("profile") ?? "";
  const initialDir = query.get("dir") || null;
  const initialSessionId = query.get("session") || null;
  const initialSessionTitle = query.get("title") || "";

  const [boot, setBoot] = useState<BootstrapState | null>(null);
  const [runtime, setRuntime] = useState<ProfileRuntimeStatus | null>(null);
  const [agentStatus, setAgentStatus] = useState<VmAgentStatus | null>(null);
  const [sessions, setSessions] = useState<NativeSessionSummary[]>([]);
  const [selectedDir, setSelectedDir] = useState<string | null>(initialDir);
  const [activeSessionId, setActiveSessionId] = useState<string | null>(initialSessionId);
  const [activeSessionTitle, setActiveSessionTitle] = useState(initialSessionTitle);
  const [items, setItems] = useState<ChatDisplayItem[]>([]);
  const [todos, setTodos] = useState<ChatTodoItem[]>([]);
  const [streamingText, setStreamingText] = useState("");
  const [streamingThinking, setStreamingThinking] = useState("");
  const [streaming, setStreaming] = useState(false);
  const [streamingLabel, setStreamingLabel] = useState("");
  const [model, setModel] = useState(query.get("model") || "auto");
  const [permissionMode, setPermissionMode] = useState(query.get("permission") || "auto");
  const [effort, setEffort] = useState(query.get("effort") || "auto");
  const [search, setSearch] = useState("");
  const [sidebarHidden, setSidebarHidden] = useState(false);
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const [startingVm, setStartingVm] = useState(false);

  const requestIdRef = useRef<string | null>(null);
  const streamingTextRef = useRef("");
  const chatReportedErrorRef = useRef(false);
  const initialSessionLoadedRef = useRef(false);
  streamingTextRef.current = streamingText;

  const notify = useCallback((text: string, isError = false) => {
    setNotice({ text, error: isError });
    setTimeout(() => setNotice(null), 4200);
  }, []);

  const bootProfile = useMemo(
    () => boot?.profiles.find((p) => p.id === profileId) ?? boot?.profiles[0] ?? null,
    [boot, profileId],
  );
  const profile: ProfileView | null = bootProfile;

  const refreshAgentStatus = useCallback(async () => {
    if (!profileId) return;
    try {
      setAgentStatus(await invoke<VmAgentStatus>("vm_agent_status", { profileId }));
    } catch {
      // VM not running / transient
    }
    try {
      setRuntime(await invoke<ProfileRuntimeStatus>("get_profile_runtime_status", { profileId }));
    } catch {
      // Ignore transient runtime errors
    }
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

  useEffect(() => {
    invoke<BootstrapState>("get_bootstrap_state")
      .then(setBoot)
      .catch((err) => notify(`加载工作区配置失败: ${String(err)}`, true));
  }, [notify]);

  useEffect(() => {
    void refreshAgentStatus();
    const timer = setInterval(() => { void refreshAgentStatus(); }, 4000);
    return () => clearInterval(timer);
  }, [refreshAgentStatus]);

  useEffect(() => {
    void refreshSessions();
  }, [refreshSessions, agentStatus?.logged_in]);

  const loadSession = useCallback(async (sessionId: string, title?: string) => {
    if (!profile) return;
    try {
      const data = await invoke<NativeSessionTranscript>("vm_agent_get_session", {
        profileId,
        sessionId,
      });
      const mount = profile.project_mounts.find(
        (m) => data.cwd === m.guest_path || data.cwd.startsWith(`${m.guest_path}/`),
      );
      if (data.cwd !== "/workspace" && data.cwd !== "/root" && !mount) {
        notify("该历史会话的项目目录已取消授权，无法打开", true);
        return;
      }
      requestIdRef.current = null;
      setActiveSessionId(data.session_id || sessionId);
      setActiveSessionTitle(title || "");
      setSelectedDir(mount?.host_path ?? null);
      setItems(data.items ?? []);
      setTodos(data.todos ?? []);
      setStreamingText("");
      setStreamingThinking("");
      setStreaming(false);
      setStreamingLabel("");
    } catch (err) {
      notify(`加载历史会话失败: ${String(err)}`, true);
    }
  }, [profile, profileId, notify]);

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

  const handleChatEvent = useCallback((event: Record<string, unknown>) => {
    const type = String(event.type ?? "");

    if (type === "system" && typeof event.session_id === "string") {
      setActiveSessionId(event.session_id);
      return;
    }

    if (type === "stream_event") {
      const inner = event.event as Record<string, unknown> | undefined;
      if (!inner) return;
      if (inner.type === "content_block_delta") {
        const delta = inner.delta as Record<string, unknown> | undefined;
        if (delta?.type === "text_delta" && typeof delta.text === "string") {
          setStreamingText((prev) => prev + delta.text);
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

    if (type === "assistant") {
      const message = event.message as { content?: Array<Record<string, unknown>> } | undefined;
      const blocks = Array.isArray(message?.content) ? message.content : [];
      if (blocks.length === 0) return;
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
      const message = event.message as { content?: Array<Record<string, unknown>> } | undefined;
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
      if (typeof event.session_id === "string") setActiveSessionId(event.session_id);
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
      if (!chatReportedErrorRef.current && !event.cancelled && typeof event.exit_code === "number" && event.exit_code !== 0) {
        appendItem({
          id: `err-${Date.now()}`,
          role: "assistant",
          kind: "error",
          text: String(event.stderr || `Claude 退出码 ${event.exit_code}`),
        });
      }
      chatReportedErrorRef.current = false;
      const leftover = streamingTextRef.current.trim();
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
    }
  }, [appendItem, refreshSessions]);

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

  const resetConversation = useCallback(() => {
    requestIdRef.current = null;
    setActiveSessionId(null);
    setActiveSessionTitle("");
    setItems([]);
    setTodos([]);
    setStreamingText("");
    setStreamingThinking("");
    setStreaming(false);
    setStreamingLabel("");
  }, []);

  const newSession = useCallback(() => {
    if (requestIdRef.current) {
      void invoke("vm_agent_chat_abort", { profileId }).catch(() => { });
    }
    resetConversation();
  }, [profileId, resetConversation]);

  const handleSelectDir = useCallback((dir: string) => {
    setSelectedDir(dir);
    newSession();
  }, [newSession]);

  const handlePickDir = useCallback(async () => {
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
      setBoot((previous) =>
        previous
          ? {
            ...previous,
            profiles: previous.profiles.map((p) => (p.id === updated.id ? updated : p)),
          }
          : previous,
      );
      setSelectedDir(picked);
      newSession();
    } catch (err) {
      notify(`添加目录失败: ${String(err)}`, true);
    }
  }, [profileId, newSession, notify]);

  const handlePickAttachment = useCallback(async () => {
    if (!profile) return null;
    const mount = profile.project_mounts.find((m) => m.host_path === selectedDir);
    if (!mount) {
      notify("请先在左侧选择一个项目目录，附件会放进这个目录", true);
      return null;
    }
    const picked = await openDialog({
      multiple: false,
      directory: false,
      title: "选择要发送给 Claude 的附件",
    });
    if (typeof picked !== "string" || !picked) return null;
    try {
      const destination = await invoke<string>("stage_attachment", {
        hostDir: selectedDir,
        sourcePath: picked,
      });
      const filename = destination.split("/").filter(Boolean).pop() ?? "attachment";
      return {
        name: filename,
        guestPath: `${mount.guest_path}/.claudaddy-attachments/${filename}`,
      };
    } catch (err) {
      notify(`添加附件失败: ${String(err)}`, true);
      return null;
    }
  }, [profile, selectedDir, notify]);

  const sendPrompt = useCallback(async (original: string, displayText?: string) => {
    if (!profile || requestIdRef.current) return;
    const requestId = crypto.randomUUID();
    requestIdRef.current = requestId;
    chatReportedErrorRef.current = false;
    if (!activeSessionTitle) setActiveSessionTitle(shortTitle(original));
    setItems((prev) => [
      ...prev,
      {
        id: `u-${Date.now()}`,
        role: "user",
        kind: "text",
        text: displayText ?? original,
      },
    ]);
    setStreaming(true);
    setStreamingText("");
    setStreamingThinking("");
    setStreamingLabel("正在翻译输入…");
    try {
      const translated = await invoke<string>("translate_prompt", {
        profileId,
        text: original,
      });
      if (requestIdRef.current !== requestId) return;
      setStreamingLabel("正在思考与处理…");
      const mount = profile.project_mounts.find((m) => m.host_path === selectedDir);
      await invoke("vm_agent_chat_send", {
        profileId,
        requestId,
        prompt: translated.trim() ? translated : original,
        sessionId: activeSessionId,
        cwd: mount?.guest_path,
        model,
        permissionMode,
        effort: effort === "auto" ? undefined : effort,
      });
    } catch (err) {
      if (requestIdRef.current !== requestId) return;
      requestIdRef.current = null;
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
    }
  }, [profile, profileId, activeSessionTitle, selectedDir, activeSessionId, model, permissionMode, notify]);

  const abortChat = useCallback(async () => {
    requestIdRef.current = null;
    try {
      await invoke("vm_agent_chat_abort", { profileId });
    } catch {
      // Ignore
    }
    setStreaming(false);
    setStreamingLabel("");
  }, [profileId]);

  const focusMainWindow = useCallback(async () => {
    const main = await WebviewWindow.getByLabel("main");
    await main?.setFocus();
  }, []);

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

  const groupedSessions = useMemo(() => {
    const keyword = search.trim().toLowerCase();
    const groups = new Map<string, NativeSessionSummary[]>();
    for (const session of sessions) {
      if (keyword) {
        const haystack = `${session.title} ${session.project_name}`.toLowerCase();
        if (!haystack.includes(keyword)) continue;
      }
      const mount = profile?.project_mounts.find(
        (m) => session.cwd === m.guest_path || session.cwd.startsWith(`${m.guest_path}/`),
      );
      const key = mount
        ? mount.host_path.split("/").filter(Boolean).pop() || mount.guest_name
        : session.project_name && session.project_name !== "workspace"
          ? session.project_name
          : "工作区";
      const list = groups.get(key) ?? [];
      list.push(session);
      groups.set(key, list);
    }
    return Array.from(groups.entries());
  }, [sessions, search]);

  const currentSessionIndex = sessions.findIndex((s) => s.session_id === activeSessionId);
  const canGoBack = currentSessionIndex > 0;
  const canGoForward = currentSessionIndex >= 0 && currentSessionIndex < sessions.length - 1;
  const navigateSession = (delta: number) => {
    const next = currentSessionIndex + delta;
    if (next < 0 || next >= sessions.length) return;
    void loadSession(sessions[next].session_id, sessions[next].title);
  };

  const vmRunning = runtime?.vm.state === "running";
  const agentReady = Boolean(vmRunning && agentStatus?.available);
  const loggedIn = Boolean(agentReady && agentStatus?.claude_installed && agentStatus?.logged_in);
  const accountHandle = agentStatus?.account_email?.split("@")[0] || agentStatus?.account_name || "未登录";
  const profileInitial = (accountHandle || profile?.name || "C")
    .trim()[0]?.toUpperCase() ?? "C";
  const planBadge = agentStatus?.logged_in
    ? agentStatus.subscription_type
      ? agentStatus.subscription_type.replace(/^claude_/i, "").replace(/^./, (c) => c.toUpperCase())
      : "Pro"
    : "未登录";

  if (!boot || !profile) {
    return (
      <div className="h-full w-full flex items-center justify-center bg-[#F9F8F6] text-[#8E8A82] text-sm">
        正在加载独立工作区…
      </div>
    );
  }

  return (
    <div className="h-full w-full flex bg-[#FCFCFB] text-[#1F1E1D] select-none overflow-hidden">
      {!sidebarHidden && (
        <aside className="w-[300px] shrink-0 flex flex-col bg-[#FBFBFA] border-r border-[#E8E8E6]">
          <div className="h-11 px-2 flex items-center gap-0.5 border-b border-[#E8E8E6] shrink-0">
            <button
              type="button"
              onClick={() => setSidebarHidden(true)}
              title="收起侧栏"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <PanelLeft className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => navigateSession(-1)}
              disabled={!canGoBack}
              title="上一个会话"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer disabled:opacity-35 disabled:cursor-default"
            >
              <ChevronLeft className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => navigateSession(1)}
              disabled={!canGoForward}
              title="下一个会话"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer disabled:opacity-35 disabled:cursor-default"
            >
              <ChevronRight className="w-4 h-4" />
            </button>
            <div className="ml-auto flex items-center gap-0.5">
              <button
                type="button"
                onClick={newSession}
                title="新对话"
                className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
              >
                <MessageSquare className="w-4 h-4" />
              </button>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                title="打开终端"
                className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
              >
                <Code2 className="w-4 h-4" />
              </button>
            </div>
          </div>

          <div className="px-2.5 pt-2 space-y-0.5 shrink-0">
            <button
              type="button"
              onClick={newSession}
              className="w-full flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[14px] font-medium text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
            >
              <Plus className="w-4 h-4 text-[#57544F]" />
              新增
            </button>
            <div className="relative px-0.5">
              <Search className="w-4 h-4 text-[#8A8A86] absolute left-2.5 top-1/2 -translate-y-1/2" />
              <input
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="搜寻"
                className="w-full rounded-lg border-0 bg-transparent pl-8 pr-2.5 py-2 text-[14px] text-[#1F1E1D] placeholder:text-[#8A8A86] focus:outline-none focus:bg-[#F0EFEC]"
              />
            </div>
          </div>

          <div className="flex-1 min-h-0 overflow-y-auto px-2.5 pt-4 pb-3 space-y-4">
            <div className="px-1 space-y-0.5">
              <div className="w-full flex items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-[14px] font-medium text-[#1F1E1D]">
                <FolderOpen className="w-4 h-4 text-[#57544F]" />
                项目
                <span className="rounded bg-[#F0EFEC] px-1.5 py-px text-[9.5px] font-normal text-[#8A8A86]">测试版</span>
              </div>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                className="w-full flex items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-[14px] text-[#4A4742] hover:bg-[#F0EFEC] cursor-pointer"
              >
                <Box className="w-4 h-4 text-[#6B6862]" />
                成品
              </button>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                className="w-full flex items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-[14px] text-[#4A4742] hover:bg-[#F0EFEC] cursor-pointer"
              >
                <Wrench className="w-4 h-4 text-[#6B6862]" />
                外挂程式
              </button>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                className="w-full flex items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-[14px] text-[#4A4742] hover:bg-[#F0EFEC] cursor-pointer"
              >
                <MoreHorizontal className="w-4 h-4 text-[#6B6862]" />
                更多
              </button>
            </div>
            {groupedSessions.length === 0 ? (
              <div className="px-2 text-[11.5px] text-[#8A8A86] leading-relaxed">
                暂无历史会话。完成登录后，Claude Code 的会话会显示在这里。
              </div>
            ) : (
              groupedSessions.map(([projectName, projectSessions]) => (
                <div key={projectName} className="space-y-0.5">
                  <div className="px-2 mb-1 flex items-center gap-1 text-[13px] font-medium text-[#8A8A86]">
                    <FolderOpen className="w-3 h-3 shrink-0" />
                    <span className="truncate">{projectName}</span>
                    <ChevronDown className="w-3 h-3 shrink-0" />
                  </div>
                  {projectSessions.map((session) => (
                    <button
                      key={session.session_id}
                      type="button"
                      title={session.title}
                      onClick={() => void loadSession(session.session_id, session.title)}
                      className={`w-full flex items-center rounded-md px-2 py-1.5 text-left text-[14.5px] transition cursor-pointer ${activeSessionId === session.session_id
                        ? "bg-[#F0EFEC] text-[#1F1E1D] font-medium"
                        : "text-[#4A4742] hover:bg-[#F0EFEC]/70"
                        }`}
                    >
                      <span className="truncate">{session.title || "未命名会话"}</span>
                      <span className="ml-auto shrink-0 text-[10.5px] text-[#B0ADA6] tabular-nums">
                        {formatSessionTime(session.updated_at_ms)}
                      </span>
                    </button>
                  ))}
                </div>
              ))
            )}

            {profile.project_mounts.length > 0 && (
              <div>
                <div className="px-2 mb-1 flex items-center justify-between text-[12px] font-medium text-[#8A8A86]">
                  <span>项目目录</span>
                  <button
                    type="button"
                    onClick={() => void handlePickDir()}
                    className="text-[#0EA5E9] hover:text-[#0284C7] cursor-pointer"
                    title="添加项目目录"
                  >
                    <Plus className="w-3 h-3" />
                  </button>
                </div>
                {profile.project_mounts.map(({ host_path: dir, guest_name: name }) => {
                  const active = selectedDir === dir;
                  return (
                    <button
                      key={dir}
                      type="button"
                      onClick={() => handleSelectDir(dir)}
                      title={dir}
                      className={`w-full flex items-center gap-2 rounded-lg px-2 py-1.5 text-left text-[13.5px] transition cursor-pointer ${active
                        ? "bg-[#F0EFEC] text-[#1F1E1D] font-medium"
                        : "text-[#4A4742] hover:bg-[#F0EFEC]/70"
                        }`}
                    >
                      <FolderOpen className="w-3.5 h-3.5 text-[#8A8A86] shrink-0" />
                      <span className="truncate">{name}</span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="p-2 border-t border-[#E8E8E6] shrink-0">
            <button
              type="button"
              onClick={() => void focusMainWindow()}
              title="账号与设置"
              className="w-full flex items-center gap-2.5 rounded-lg border border-[#E8E8E6] bg-white px-2.5 py-2 hover:bg-[#FAFAF9] cursor-pointer"
            >
              <span className="w-8 h-8 rounded-full bg-[#2563EB] text-white text-[13px] font-semibold flex items-center justify-center shrink-0">
                {profileInitial}
              </span>
              <div className="min-w-0 flex-1 text-left truncate">
                <span className="text-[13.5px] font-medium text-[#1F1E1D] truncate">{accountHandle}</span>
                <span className="text-[12.5px] text-[#8A8A86]"> · {planBadge}</span>
              </div>
              <ChevronDown className="w-4 h-4 text-[#8A8A86] shrink-0" />
            </button>
          </div>
        </aside>
      )}

      <main className="flex-1 min-w-0 flex flex-col bg-[#FCFCFB]">
        <header className="h-11 shrink-0 px-3.5 border-b border-[#E8E8E6] flex items-center justify-between bg-[#FCFCFB]">
          <div className="flex items-center gap-1.5 min-w-0">
            {sidebarHidden && (
              <button
                type="button"
                onClick={() => setSidebarHidden(false)}
                title="展开侧栏"
                className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
              >
                <PanelLeft className="w-4 h-4" />
              </button>
            )}
            <span className="text-[15px] font-medium text-[#1F1E1D] truncate">
              {activeSessionTitle || "新建工作会话"}
            </span>
            <ChevronDown className="w-3.5 h-3.5 text-[#8A8A86] shrink-0" />
          </div>
          <div className="flex items-center gap-0.5 shrink-0">
            <button
              type="button"
              onClick={() => void focusMainWindow()}
              title="打开终端"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <Terminal className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={newSession}
              title="新建会话"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <Plus className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => void focusMainWindow()}
              title="打开隔离浏览器"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <Globe className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => void handlePickDir()}
              title="添加项目目录"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <FolderOpen className="w-4 h-4" />
            </button>
            <span className="w-px h-4 bg-[#E8E8E6] mx-1" />
            <button
              type="button"
              onClick={() => document.getElementById("official-todo")?.scrollIntoView({ behavior: "smooth", block: "center" })}
              title="任务列表"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <List className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => {
                void navigator.clipboard?.writeText(`${activeSessionTitle}
${selectedDir ?? ""}`)
                  .then(() => notify("已复制会话信息"))
                  .catch(() => notify("复制失败", true));
              }}
              title="分享会话信息"
              className="px-1.5 py-1 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer inline-flex items-center gap-1 text-[12px]"
            >
              <Share className="w-4 h-4" />
              分享
            </button>
            <button
              type="button"
              onClick={() => void focusMainWindow()}
              title="更多设置"
              className="p-1.5 rounded-md text-[#6B6862] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
            >
              <MoreHorizontal className="w-4 h-4" />
            </button>
          </div>
        </header>

        {!loggedIn ? (
          <div className="flex-1 grid place-content-center gap-3 text-center px-6 bg-[#FCFCFB]">
            <Monitor className="w-8 h-8 text-[#C9C9C5] mx-auto" />
            <div className="text-[16px] font-semibold text-[#1F1E1D]">
              {displayVmName(profile.name)} · Claude Code
            </div>
            <p className="text-[12.5px] text-[#8A8A86] max-w-[420px] leading-relaxed">
              {!vmRunning
                ? "虚拟机当前未运行。请启动隔离 VM，或在主窗口完成启动/登录后再刷新。"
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
                  className="rounded-lg bg-[#0EA5E9] hover:bg-[#0284C7] text-white px-4 py-2 text-[12.5px] font-medium cursor-pointer disabled:opacity-50"
                >
                  {startingVm ? "正在启动…" : "启动隔离 VM"}
                </button>
              )}
              <button
                type="button"
                onClick={() => void refreshAgentStatus()}
                className="rounded-lg border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3 py-2 text-[12.5px] cursor-pointer"
              >
                刷新状态
              </button>
              <button
                type="button"
                onClick={() => void focusMainWindow()}
                className="rounded-lg border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-3 py-2 text-[12.5px] cursor-pointer"
              >
                回主窗口
              </button>
            </div>
          </div>
        ) : (
          <OfficialChatView
            items={items}
            todos={todos}
            streamingText={streamingText}
            streamingThinking={streamingThinking}
            streaming={streaming}
            streamingLabel={streamingLabel}
            model={model}
            permissionMode={permissionMode}
            effort={effort}
            sessionTitle={activeSessionTitle || "新建工作会话"}
            onChangeModel={setModel}
            onChangePermissionMode={setPermissionMode}
            onChangeEffort={setEffort}
            onSendPrompt={sendPrompt}
            onAbortChat={abortChat}
            onNotify={notify}
            onPickDir={handlePickDir}
            onPickAttachment={handlePickAttachment}
          />
        )}
      </main>

      {notice && (
        <div className={`fixed bottom-4 left-1/2 -translate-x-1/2 z-[100] rounded-xl px-4 py-2 text-[12px] shadow-lg border ${notice.error
          ? "bg-[#FDF2F2] border-[#F5C6C6] text-[#B42318]"
          : "bg-white border-[#E8E8E6] text-[#3D3A36]"
          }`}>
          {notice.text}
        </div>
      )}
    </div>
  );
}
