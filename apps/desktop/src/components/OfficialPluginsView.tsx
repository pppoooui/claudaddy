import { invoke } from "@tauri-apps/api/core";
import {
  Blocks,
  BookOpen,
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  Globe,
  Monitor,
  MoreHorizontal,
  RefreshCw,
  Search,
  Server,
  Sparkles,
  Trash2,
  X
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { confirm as confirmRisk } from "@tauri-apps/plugin-dialog";

function permissionHint(name: string, transport: string) {
  if (transport !== "stdio") return "外部网络 · 工具参数可能发往第三方";
  if (name === "claudaddy-apple-bridge") return "宿主机工具桥接 · 在读写目录运行开发工具";
  if (["playwright","chrome-devtools"].includes(name)) return "隔离浏览器 · 可操作已登录页面";
  return "VM 工作区 · 进程可能读取共享文件并访问网络";
}

interface McpServerItem {
  name: string;
  enabled: boolean;
  managed: boolean;
  transport: string;
  command: string;
  args: string[];
  url: string;
}

interface PluginItem {
  id: string;
  version: string;
  scope: string;
  enabled: boolean;
  installed_at: string;
}

interface SkillItem {
  name: string;
  kind: "skill" | "command" | string;
  path: string;
}

interface PluginsStateResponse {
  mcp_servers: McpServerItem[];
  plugins: PluginItem[];
  skills: SkillItem[];
}

interface Props {
  profileId: string;
  vmRunning: boolean;
  agentReady: boolean;
  guestMcpPreview?: Record<string, unknown>;
  onNotify: (text: string, isError?: boolean) => void;
}

type FilterTab = "all" | "mcp" | "plugins" | "skills";

interface RecommendedMcp {
  name: string;
  title: string;
  desc: string;
  provider: string;
  command: string;
  args: string;
  icon: "book" | "brain" | "globe" | "folder" | "server" | "sparkles";
}

const RECOMMENDED_MCPS: RecommendedMcp[] = [
  {
    name: "context7",
    title: "Context7 文档查询",
    desc: "实时拉取最新版开源库官方文档与代码示例，避免过时 API",
    provider: "Upstash · npx MCP",
    command: "npx",
    args: "-y @upstash/context7-mcp@latest",
    icon: "book",
  },
  {
    name: "sequential-thinking",
    title: "Sequential Thinking",
    desc: "结构化分步推理与复杂问题拆解，适合架构设计与深度排查",
    provider: "ModelContextProtocol · npx MCP",
    command: "npx",
    args: "-y @modelcontextprotocol/server-sequential-thinking",
    icon: "brain",
  },
  {
    name: "memory",
    title: "Knowledge Graph Memory",
    desc: "跨会话持久化的本地知识图谱记忆存储",
    provider: "ModelContextProtocol · npx MCP",
    command: "npx",
    args: "-y @modelcontextprotocol/server-memory",
    icon: "sparkles",
  },
  {
    name: "fetch",
    title: "Web Fetch",
    desc: "在隔离虚拟机内直接抓取网页并转换为干净的 Markdown",
    provider: "ModelContextProtocol · uvx MCP",
    command: "uvx",
    args: "mcp-server-fetch",
    icon: "globe",
  },
  {
    name: "filesystem",
    title: "Filesystem Tools",
    desc: "扩展工作区内的目录搜索与批量文件操作能力",
    provider: "ModelContextProtocol · npx MCP",
    command: "npx",
    args: "-y @modelcontextprotocol/server-filesystem /workspace",
    icon: "folder",
  },
  {
    name: "everything",
    title: "MCP Reference Tools",
    desc: "官方 MCP 参考测试套件，用于调试自定义 MCP 链路",
    provider: "ModelContextProtocol · npx MCP",
    command: "npx",
    args: "-y @modelcontextprotocol/server-everything",
    icon: "server",
  },
];

function RecommendedIcon({ kind }: { kind: RecommendedMcp["icon"] }) {
  const cls = "w-5 h-5 text-[#0EA5E9]";
  switch (kind) {
    case "book":
      return <BookOpen className={cls} />;
    case "brain":
      return <Brain className={cls} />;
    case "globe":
      return <Globe className={cls} />;
    case "folder":
      return <FolderOpen className={cls} />;
    case "sparkles":
      return <Sparkles className={cls} />;
    default:
      return <Server className={cls} />;
  }
}

export function OfficialPluginsView({
  profileId,
  vmRunning,
  agentReady,
  guestMcpPreview,
  onNotify,
}: Props) {
  const [state, setState] = useState<PluginsStateResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [tab, setTab] = useState<FilterTab>("all");
  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [rowMenuKey, setRowMenuKey] = useState<string | null>(null);

  const [modalMode, setModalMode] = useState<"mcp" | "plugin" | null>(null);
  const [mcpName, setMcpName] = useState("");
  const [mcpTransport, setMcpTransport] = useState<"stdio" | "http" | "sse">("stdio");
  const [mcpCommand, setMcpCommand] = useState("npx");
  const [mcpArgs, setMcpArgs] = useState("");
  const [mcpUrl, setMcpUrl] = useState("");
  const [pluginSpec, setPluginSpec] = useState("");

  const rootRef = useRef<HTMLDivElement | null>(null);
  const profileIdRef = useRef(profileId);
  profileIdRef.current = profileId;
  const loadSeqRef = useRef(0);

  // Reset plugin/MCP/error state when switching active VM profile
  useEffect(() => {
    loadSeqRef.current += 1;
    setState(null);
    setLoading(false);
    setErrorText(null);
    setBusyKey(null);
    setSearch("");
    setTab("all");
    setAddMenuOpen(false);
    setRowMenuKey(null);
    setModalMode(null);
  }, [profileId]);

  useEffect(() => {
    if (!addMenuOpen && !rowMenuKey && !modalMode) return;
    const onDown = (event: MouseEvent) => {
      const target = event.target as HTMLElement | null;
      if (addMenuOpen && !target?.closest("[data-add-plugin-menu]")) {
        setAddMenuOpen(false);
      }
      if (rowMenuKey && !target?.closest("[data-plugin-row-menu]")) {
        setRowMenuKey(null);
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setAddMenuOpen(false);
        setRowMenuKey(null);
        setModalMode(null);
      }
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [addMenuOpen, rowMenuKey, modalMode]);

  const loadPlugins = useCallback(async () => {
    if (!profileId || !vmRunning || !agentReady) return;
    const targetId = profileId;
    const seq = ++loadSeqRef.current;
    setLoading(true);
    setErrorText(null);
    try {
      const data = await invoke<PluginsStateResponse>("vm_agent_list_plugins", { profileId: targetId });
      if (profileIdRef.current !== targetId || loadSeqRef.current !== seq) return;
      setState({
        mcp_servers: Array.isArray(data.mcp_servers) ? data.mcp_servers : [],
        plugins: Array.isArray(data.plugins) ? data.plugins : [],
        skills: Array.isArray(data.skills) ? data.skills : [],
      });
    } catch (err) {
      if (profileIdRef.current !== targetId || loadSeqRef.current !== seq) return;
      setErrorText(String(err));
    } finally {
      if (profileIdRef.current === targetId && loadSeqRef.current === seq) {
        setLoading(false);
      }
    }
  }, [profileId, vmRunning, agentReady]);

  useEffect(() => {
    void loadPlugins();
  }, [loadPlugins]);

  const handleToggleMcp = async (item: McpServerItem) => {
    if (!item.enabled && (item.name === "claudaddy-apple-bridge" || item.transport !== "stdio") &&
        !await confirmRisk(permissionHint(item.name,item.transport) + "。确认授权启用？", {kind:"warning"})) return;
    const targetId = profileId;
    setBusyKey(`mcp:${item.name}`);
    try {
      const next = await invoke<PluginsStateResponse>("vm_agent_toggle_mcp", {
        profileId: targetId,
        name: item.name,
        enabled: !item.enabled,
      });
      if (profileIdRef.current !== targetId) return;
      setState(next);
      onNotify(`${item.name} 已${!item.enabled ? "启用" : "停用"}（下次对话生效）`);
    } catch (err) {
      if (profileIdRef.current !== targetId) return;
      onNotify(`切换 MCP 失败: ${String(err)}`, true);
    } finally {
      if (profileIdRef.current === targetId) setBusyKey(null);
    }
  };

  const handleRemoveMcp = async (name: string) => {
    const targetId = profileId;
    setBusyKey(`mcp:${name}`);
    try {
      const next = await invoke<PluginsStateResponse>("vm_agent_remove_mcp", {
        profileId: targetId,
        name,
      });
      if (profileIdRef.current !== targetId) return;
      setState(next);
      onNotify(`已移除 MCP 服务：${name}`);
    } catch (err) {
      if (profileIdRef.current !== targetId) return;
      onNotify(`移除 MCP 失败: ${String(err)}`, true);
    } finally {
      if (profileIdRef.current === targetId) setBusyKey(null);
    }
  };

  const handleAddMcp = async () => {
    if (!await confirmRisk(permissionHint(mcpName.trim(),mcpTransport) + "。请核对服务来源，确认授权添加？", {kind:"warning"})) return;
    const targetId = profileId;
    setBusyKey("mcp:add");
    try {
      const next = await invoke<PluginsStateResponse>("vm_agent_add_mcp", {
        profileId: targetId,
        name: mcpName.trim(),
        transport: mcpTransport,
        command: mcpTransport === "stdio" ? mcpCommand.trim() : undefined,
        args: mcpTransport === "stdio" ? mcpArgs.trim() : undefined,
        url: mcpTransport !== "stdio" ? mcpUrl.trim() : undefined,
      });
      if (profileIdRef.current !== targetId) return;
      setState(next);
      setMcpName("");
      setMcpArgs("");
      setMcpUrl("");
      setModalMode(null);
      onNotify("已保存 MCP 服务到虚拟机 ~/.claude.json");
    } catch (err) {
      if (profileIdRef.current !== targetId) return;
      onNotify(`添加 MCP 失败: ${String(err)}`, true);
    } finally {
      if (profileIdRef.current === targetId) setBusyKey(null);
    }
  };

  const handlePluginAction = async (
    action: "install" | "uninstall" | "enable" | "disable",
    target: string,
  ) => {
    const cleanTarget = target.trim();
    if (!cleanTarget) return;
    const targetId = profileId;
    setBusyKey(`plugin:${action}:${cleanTarget}`);
    try {
      const res = await invoke<{ ok?: boolean; output?: string; state?: PluginsStateResponse }>(
        "vm_agent_plugin_cli",
        { profileId: targetId, action, target: cleanTarget },
      );
      if (profileIdRef.current !== targetId) return;
      if (res.state) setState(res.state);
      else await loadPlugins();
      if (profileIdRef.current !== targetId) return;
      if (action === "install") {
        setPluginSpec("");
        setModalMode(null);
      }
      onNotify(res.output ? res.output.split("\n")[0].slice(0, 100) : `插件操作 ${action} 已完成`);
    } catch (err) {
      if (profileIdRef.current !== targetId) return;
      onNotify(`插件操作失败: ${String(err)}`, true);
    } finally {
      if (profileIdRef.current === targetId) setBusyKey(null);
    }
  };

  const fallbackPreviewServers = useMemo<McpServerItem[]>(
    () =>
      Object.entries(
        ((guestMcpPreview as { mcpServers?: Record<string, Record<string, unknown>> } | undefined)
          ?.mcpServers ?? {}),
      ).map(([name, cfg]) => ({
        name,
        enabled: true,
        managed: true,
        transport: typeof cfg?.url === "string" ? String(cfg.type || "http") : "stdio",
        command: typeof cfg?.command === "string" ? cfg.command : "",
        args: Array.isArray(cfg?.args) ? cfg.args.map(String) : [],
        url: typeof cfg?.url === "string" ? cfg.url : "",
      })),
    [guestMcpPreview],
  );

  const keyword = search.trim().toLowerCase();
  const allMcps = state?.mcp_servers ?? fallbackPreviewServers;
  const installedMcpNames = useMemo(() => new Set(allMcps.map((m) => m.name)), [allMcps]);

  const visibleMcps = useMemo(
    () =>
      allMcps.filter((m) => {
        if (!keyword) return true;
        return `${m.name} ${m.command} ${m.args.join(" ")} ${m.url}`.toLowerCase().includes(keyword);
      }),
    [allMcps, keyword],
  );

  const visiblePlugins = useMemo(
    () =>
      (state?.plugins ?? []).filter((p) => {
        if (!keyword) return true;
        return `${p.id} ${p.scope}`.toLowerCase().includes(keyword);
      }),
    [state?.plugins, keyword],
  );

  const visibleSkills = useMemo(
    () =>
      (state?.skills ?? []).filter((s) => {
        if (!keyword) return true;
        return `${s.name} ${s.kind} ${s.path}`.toLowerCase().includes(keyword);
      }),
    [state?.skills, keyword],
  );

  const visibleRecommended = useMemo(
    () =>
      RECOMMENDED_MCPS.filter((r) => {
        if (!keyword) return true;
        return `${r.name} ${r.title} ${r.desc} ${r.provider}`.toLowerCase().includes(keyword);
      }),
    [keyword],
  );

  const showMcp = tab === "all" || tab === "mcp";
  const showPlugins = tab === "all" || tab === "plugins";
  const showSkills = tab === "all" || tab === "skills";

  return (
    <div ref={rootRef} className="flex-1 min-h-0 overflow-y-auto bg-white">
      <div className="max-w-[900px] mx-auto w-full px-10 py-8 space-y-7">
        {/* Header matching 115324.png */}
        <div className="flex items-center justify-between">
          <h1 className="text-[24px] font-semibold tracking-tight text-[#1F1E1D]">外挂程式</h1>
          <button
            type="button"
            onClick={() => void loadPlugins()}
            disabled={loading || !agentReady}
            title="刷新虚拟机插件与 MCP"
            className="p-2 rounded-lg text-[#6E6B65] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer disabled:opacity-40"
          >
            <RefreshCw className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />
          </button>
        </div>

        {/* Search + Filter Pills + Dark "新增 ⌄" button matching 115324.png */}
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="relative flex-1 min-w-[220px]">
            <Search className="w-4 h-4 text-[#8A8A86] absolute left-3.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜寻"
              className="w-full h-10 rounded-xl bg-[#F3F3F1] border border-transparent focus:border-[#0EA5E9] focus:bg-white pl-10 pr-8 text-[14px] text-[#1F1E1D] placeholder:text-[#8A8A86] focus:outline-none transition select-text"
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch("")}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 p-0.5 text-[#8A8A86] hover:text-[#1F1E1D] cursor-pointer"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}
          </div>

          <div className="inline-flex items-center gap-0.5 rounded-xl bg-[#F3F3F1] p-1 text-[13px]">
            {(
              [
                { id: "all", label: "全部" },
                { id: "mcp", label: "连接器" },
                { id: "plugins", label: "插件" },
                { id: "skills", label: "Skills" },
              ] as const
            ).map((item) => (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`px-3 h-8 rounded-lg transition cursor-pointer ${
                  tab === item.id
                    ? "bg-white text-[#1F1E1D] font-medium shadow-2xs border border-[#E8E8E6]"
                    : "text-[#5C5A55] hover:text-[#1F1E1D]"
                }`}
              >
                {item.label}
              </button>
            ))}
          </div>

          <div className="relative" data-add-plugin-menu>
            <button
              type="button"
              disabled={!agentReady || Boolean(errorText)}
              onClick={() => setAddMenuOpen((v) => !v)}
              className="inline-flex items-center gap-1.5 h-10 rounded-xl bg-[#1F1E1D] hover:bg-[#333230] text-white px-4 text-[13.5px] font-medium transition cursor-pointer disabled:opacity-40"
            >
              <span>新增</span>
              <ChevronDown className="w-3.5 h-3.5 opacity-80" />
            </button>

            {addMenuOpen && (
              <div className="absolute right-0 top-full mt-1.5 z-30 w-52 rounded-2xl border border-[#E8E8E6] bg-white p-1.5 shadow-xl text-[13px]">
                <button
                  type="button"
                  onClick={() => {
                    setAddMenuOpen(false);
                    setMcpName("");
                    setMcpTransport("stdio");
                    setMcpCommand("npx");
                    setMcpArgs("");
                    setMcpUrl("");
                    setModalMode("mcp");
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <Server className="w-4 h-4 text-[#6E6B65]" />
                  新增 MCP 连接器
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setAddMenuOpen(false);
                    setPluginSpec("");
                    setModalMode("plugin");
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                >
                  <Blocks className="w-4 h-4 text-[#6E6B65]" />
                  安装 Claude Code 插件
                </button>
              </div>
            )}
          </div>
        </div>

        {!vmRunning && (
          <div className="rounded-xl border border-[#E8E8E6] bg-[#FBFBFA] px-4 py-3 text-[13px] text-[#6E6B65]">
            虚拟机尚未启动，以下仅展示预设 MCP 预览；启动虚拟机后即可实时启停或新增连接器与插件。
          </div>
        )}

        {errorText && (
          <div className="rounded-xl border border-[#F2D59B] bg-[#FFFBF2] px-4 py-3 text-[13px] text-[#8A5A00]">
            {errorText}
          </div>
        )}

        {/* Section 1: 您的外挂程式 (Installed MCPs + Plugins + Skills) */}
        <section className="space-y-2">
          <div className="flex items-center justify-between">
            <h2 className="text-[15px] font-semibold text-[#1F1E1D]">您的外挂程式</h2>
            <span className="text-[12.5px] text-[#8A8A86]">
              共 {allMcps.length + (state?.plugins.length ?? 0) + (state?.skills.length ?? 0)} 项
            </span>
          </div>

          <div className="divide-y divide-[#F0EFEC]">
            {showMcp &&
              visibleMcps.map((item) => {
                const detail = item.url || [item.command, ...item.args].filter(Boolean).join(" ");
                const busy = busyKey === `mcp:${item.name}`;
                const rKey = `mcp:${item.name}`;
                return (
                  <div
                    key={rKey}
                    className="py-3.5 flex items-center justify-between gap-4 group"
                  >
                    <div className="flex items-center gap-3.5 min-w-0 flex-1">
                      <div className="w-9 h-9 rounded-lg border border-[#E8E8E6] bg-white flex items-center justify-center text-[#1F1E1D] shrink-0">
                        {item.managed ? (
                          <Monitor className="w-4 h-4" />
                        ) : (
                          <Server className="w-4 h-4 text-[#0EA5E9]" />
                        )}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className="text-[14.5px] font-medium text-[#1F1E1D] truncate">
                            {item.name}
                          </span>
                          {!item.enabled && (
                            <span className="rounded bg-[#F3F3F1] px-1.5 py-px text-[11px] text-[#8A8A86]">
                              已停用
                            </span>
                          )}
                        </div>
                        <div className="mt-0.5 flex items-center gap-1.5 text-[12.5px] text-[#8A8A86] truncate">
                          <span className="rounded bg-[#F3F3F1] px-1.5 py-px text-[11px] text-[#6E6B65] shrink-0">
                            {item.managed ? "内建" : "自定义"}
                          </span>
                          <span>·</span>
                          <span className="truncate">
                            {item.transport === "stdio" ? "VM 内 MCP 服务器" : `远程 ${item.transport.toUpperCase()} MCP`}
                            {detail ? ` · ${detail}` : ""}
                          </span>
                        </div>
                        <p className="mt-1 text-xs leading-5 text-[#855438]">{permissionHint(item.name,item.transport)}</p>
                      </div>
                    </div>

                    <div className="flex items-center gap-2.5 shrink-0">
                      <button
                        type="button"
                        disabled={!state || busy}
                        onClick={() => void handleToggleMcp(item)}
                        title={item.enabled ? "停用此 MCP" : "启用此 MCP"}
                        className={`relative w-9 h-5 rounded-full transition cursor-pointer disabled:opacity-40 ${
                          item.enabled ? "bg-[#0EA5E9]" : "bg-[#D1D1D0]"
                        }`}
                      >
                        <span
                          className={`absolute top-0.5 left-0.5 w-4 h-4 rounded-full bg-white shadow-xs transition-transform ${
                            item.enabled ? "translate-x-4" : "translate-x-0"
                          }`}
                        />
                      </button>

                      <div className="relative" data-plugin-row-menu>
                        <button
                          type="button"
                          onClick={() => setRowMenuKey((cur) => (cur === rKey ? null : rKey))}
                          className="p-1.5 rounded-lg text-[#8A8A86] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] transition cursor-pointer"
                        >
                          <MoreHorizontal className="w-4 h-4" />
                        </button>
                        {rowMenuKey === rKey && (
                          <div className="absolute right-0 top-full mt-1 z-30 w-40 rounded-xl border border-[#E8E8E6] bg-white p-1 shadow-lg text-[12.5px]">
                            <button
                              type="button"
                              onClick={() => {
                                setRowMenuKey(null);
                                void navigator.clipboard
                                  ?.writeText(detail || item.name)
                                  .then(() => onNotify("已复制启动配置"))
                                  .catch(() => { });
                              }}
                              className="w-full rounded-lg px-2.5 py-1.5 text-left text-[#1F1E1D] hover:bg-[#F0EFEC] cursor-pointer"
                            >
                              复制配置命令
                            </button>
                            {!item.managed && state && (
                              <button
                                type="button"
                                onClick={() => {
                                  setRowMenuKey(null);
                                  void handleRemoveMcp(item.name);
                                }}
                                className="w-full flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-left text-[#DC2626] hover:bg-[#FEF2F2] cursor-pointer"
                              >
                                <Trash2 className="w-3.5 h-3.5" />
                                移除连接器
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    </div>
                  </div>
                );
              })}

            {showPlugins &&
              visiblePlugins.map((plugin) => {
                const busy =
                  busyKey === `plugin:enable:${plugin.id}` ||
                  busyKey === `plugin:disable:${plugin.id}` ||
                  busyKey === `plugin:uninstall:${plugin.id}`;
                return (
                  <div
                    key={`pl:${plugin.id}`}
                    className="py-3.5 flex items-center justify-between gap-4"
                  >
                    <div className="flex items-center gap-3.5 min-w-0 flex-1">
                      <div className="w-9 h-9 rounded-lg border border-[#E8E8E6] bg-white flex items-center justify-center text-[#0EA5E9] shrink-0">
                        <Blocks className="w-4 h-4" />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="text-[14.5px] font-medium text-[#1F1E1D] truncate">
                          {plugin.id}
                        </div>
                        <div className="mt-0.5 flex items-center gap-1.5 text-[12.5px] text-[#8A8A86]">
                          <span className="rounded bg-[#F3F3F1] px-1.5 py-px text-[11px] text-[#6E6B65]">
                            插件
                          </span>
                          <span>·</span>
                          <span>
                            {[plugin.version ? `v${plugin.version}` : "", plugin.scope]
                              .filter(Boolean)
                              .join(" · ") || "Claude Code 插件"}
                          </span>
                        </div>
                      </div>
                    </div>
                    <div className="flex items-center gap-2.5 shrink-0">
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void handlePluginAction("uninstall", plugin.id)}
                        title="卸载插件"
                        className="p-1.5 rounded-lg text-[#8A8A86] hover:bg-[#FEF2F2] hover:text-[#DC2626] transition cursor-pointer disabled:opacity-40"
                      >
                        <Trash2 className="w-4 h-4" />
                      </button>
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() =>
                          void handlePluginAction(
                            plugin.enabled ? "disable" : "enable",
                            plugin.id,
                          )
                        }
                        className={`relative w-9 h-5 rounded-full transition cursor-pointer disabled:opacity-40 ${
                          plugin.enabled ? "bg-[#0EA5E9]" : "bg-[#D1D1D0]"
                        }`}
                      >
                        <span
                          className={`absolute top-0.5 left-0.5 w-4 h-4 rounded-full bg-white shadow-xs transition-transform ${
                            plugin.enabled ? "translate-x-4" : "translate-x-0"
                          }`}
                        />
                      </button>
                    </div>
                  </div>
                );
              })}

            {showSkills &&
              visibleSkills.map((skill) => (
                <div
                  key={`sk:${skill.path}`}
                  className="py-3.5 flex items-center justify-between gap-4"
                >
                  <div className="flex items-center gap-3.5 min-w-0 flex-1">
                    <div className="w-9 h-9 rounded-lg border border-[#E8E8E6] bg-white flex items-center justify-center text-[#0EA5E9] shrink-0">
                      <Sparkles className="w-4 h-4" />
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="text-[14.5px] font-medium text-[#1F1E1D] font-mono truncate">
                        {skill.name}
                      </div>
                      <div className="mt-0.5 flex items-center gap-1.5 text-[12.5px] text-[#8A8A86] truncate">
                        <span className="rounded bg-[#F3F3F1] px-1.5 py-px text-[11px] text-[#6E6B65]">
                          {skill.kind === "command" ? "斜线指令" : "Skill"}
                        </span>
                        <span>·</span>
                        <span className="truncate font-mono text-[11.5px]">{skill.path}</span>
                      </div>
                    </div>
                  </div>
                </div>
              ))}

            {(!showMcp || visibleMcps.length === 0) &&
              (!showPlugins || visiblePlugins.length === 0) &&
              (!showSkills || visibleSkills.length === 0) && (
              <div className="py-6 text-[13px] text-[#8A8A86]">没有匹配的已安装外挂程式。</div>
            )}
          </div>
        </section>

        {/* Section 2: 常用 MCP 连接器 (2-column grid matching 115324.png "最常使用") */}
        {(tab === "all" || tab === "mcp") && visibleRecommended.length > 0 && (
          <section className="space-y-3 pt-1">
            <div className="flex items-center justify-between">
              <h2 className="text-[15px] font-semibold text-[#1F1E1D]">最常使用</h2>
              <button
                type="button"
                disabled={!agentReady || Boolean(errorText)}
                onClick={() => {
                  setMcpName("");
                  setMcpTransport("stdio");
                  setMcpCommand("npx");
                  setMcpArgs("");
                  setMcpUrl("");
                  setModalMode("mcp");
                }}
                className="inline-flex items-center gap-1 text-[13px] text-[#4A4844] hover:text-[#1F1E1D] transition cursor-pointer disabled:opacity-40"
              >
                <span>自定义新增</span>
                <ChevronRight className="w-3.5 h-3.5" />
              </button>
            </div>

            <div className="grid grid-cols-1 md:grid-cols-2 gap-x-8 gap-y-1">
              {visibleRecommended.map((item) => {
                const alreadyAdded = installedMcpNames.has(item.name);
                return (
                  <button
                    key={item.name}
                    type="button"
                    disabled={!agentReady || Boolean(errorText)}
                    onClick={() => {
                      setMcpName(item.name);
                      setMcpTransport("stdio");
                      setMcpCommand(item.command);
                      setMcpArgs(item.args);
                      setMcpUrl("");
                      setModalMode("mcp");
                    }}
                    className="w-full py-4 border-b border-[#F0EFEC] flex items-start gap-3.5 text-left hover:bg-[#FBFBFA] rounded-lg px-2 -mx-2 transition cursor-pointer disabled:opacity-50"
                  >
                    <div className="w-10 h-10 rounded-xl border border-[#E8E8E6] bg-white flex items-center justify-center shrink-0 mt-0.5">
                      <RecommendedIcon kind={item.icon} />
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="text-[14.5px] font-medium text-[#1F1E1D] truncate">
                          {item.title}
                        </span>
                        {alreadyAdded && (
                          <span className="inline-flex items-center gap-0.5 rounded-full bg-[#F0F9FF] text-[#0284C7] px-2 py-px text-[11px] font-medium shrink-0">
                            <Check className="w-3 h-3" />
                            已接入
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 text-[13px] text-[#6E6B65] line-clamp-2 leading-snug">
                        {item.desc}
                      </div>
                      <div className="mt-1 text-[12px] text-[#9A9893]">{item.provider}</div>
                    </div>
                  </button>
                );
              })}
            </div>
          </section>
        )}
      </div>

      {/* Add MCP Modal */}
      {modalMode === "mcp" && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[460px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <div className="text-[15.5px] font-semibold text-[#1F1E1D]">新增 MCP 连接器</div>
              <button
                type="button"
                onClick={() => setModalMode(null)}
                className="p-1 rounded-lg text-[#8A8A86] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-3">
              <div>
                <label className="block text-[12px] text-[#6E6B65] mb-1">服务名称</label>
                <input
                  value={mcpName}
                  onChange={(e) => setMcpName(e.target.value)}
                  placeholder="例如 context7 / github"
                  className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13.5px] text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
                />
              </div>

              <div>
                <label className="block text-[12px] text-[#6E6B65] mb-1">传输协议</label>
                <div className="grid grid-cols-3 gap-1 rounded-xl bg-[#F3F3F1] p-1">
                  {(["stdio", "http", "sse"] as const).map((t) => (
                    <button
                      key={t}
                      type="button"
                      onClick={() => setMcpTransport(t)}
                      className={`rounded-lg py-1.5 text-[12.5px] font-medium transition cursor-pointer ${
                        mcpTransport === t
                          ? "bg-white text-[#0EA5E9] shadow-2xs"
                          : "text-[#6E6B65] hover:text-[#1F1E1D]"
                      }`}
                    >
                      {t.toUpperCase()}
                    </button>
                  ))}
                </div>
              </div>

              {mcpTransport === "stdio" ? (
                <>
                  <div>
                    <label className="block text-[12px] text-[#6E6B65] mb-1">启动命令</label>
                    <input
                      value={mcpCommand}
                      onChange={(e) => setMcpCommand(e.target.value)}
                      placeholder="npx"
                      className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
                    />
                  </div>
                  <div>
                    <label className="block text-[12px] text-[#6E6B65] mb-1">参数（空格分隔）</label>
                    <input
                      value={mcpArgs}
                      onChange={(e) => setMcpArgs(e.target.value)}
                      placeholder="-y @upstash/context7-mcp@latest"
                      className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
                    />
                  </div>
                </>
              ) : (
                <div>
                  <label className="block text-[12px] text-[#6E6B65] mb-1">远程 MCP URL</label>
                  <input
                    value={mcpUrl}
                    onChange={(e) => setMcpUrl(e.target.value)}
                    placeholder="https://example.com/mcp"
                    className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
                  />
                </div>
              )}
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setModalMode(null)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-4 py-2 text-[13px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={busyKey === "mcp:add" || !mcpName.trim()}
                onClick={() => void handleAddMcp()}
                className="rounded-xl bg-[#0EA5E9] hover:bg-[#0284C7] text-white px-4 py-2 text-[13px] font-medium cursor-pointer disabled:opacity-45"
              >
                {busyKey === "mcp:add" ? "保存中…" : "保存并启用"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Install Plugin Modal */}
      {modalMode === "plugin" && (
        <div className="fixed inset-0 z-[90] bg-black/25 flex items-center justify-center p-4">
          <div className="w-full max-w-[460px] rounded-2xl border border-[#E8E8E6] bg-white p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <div className="text-[15.5px] font-semibold text-[#1F1E1D]">安装 Claude Code 插件</div>
              <button
                type="button"
                onClick={() => setModalMode(null)}
                className="p-1 rounded-lg text-[#8A8A86] hover:bg-[#F0EFEC] hover:text-[#1F1E1D] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="space-y-1.5">
              <label className="block text-[12px] text-[#6E6B65]">插件标识（通过 VM 内 `claude plugin install` 安装）</label>
              <input
                value={pluginSpec}
                onChange={(e) => setPluginSpec(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing && pluginSpec.trim()) {
                    void handlePluginAction("install", pluginSpec);
                  }
                }}
                placeholder="例如 frontend-design@claude-plugins-official"
                className="w-full rounded-xl border border-[#D1D1D0] bg-white px-3 py-2 text-[13.5px] text-[#1F1E1D] focus:border-[#0EA5E9] focus:outline-none select-text"
              />
            </div>
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setModalMode(null)}
                className="rounded-xl border border-[#E8E8E6] bg-white hover:bg-[#F5F5F3] px-4 py-2 text-[13px] text-[#4A4844] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                disabled={!pluginSpec.trim() || Boolean(busyKey?.startsWith("plugin:install:"))}
                onClick={() => void handlePluginAction("install", pluginSpec)}
                className="rounded-xl bg-[#0EA5E9] hover:bg-[#0284C7] text-white px-4 py-2 text-[13px] font-medium cursor-pointer disabled:opacity-45"
              >
                {busyKey?.startsWith("plugin:install:") ? "安装中…" : "安装"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
