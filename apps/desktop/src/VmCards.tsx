import {
  Check,
  Play,
  Plus,
  RefreshCw,
  Settings,
  Square,
  Trash2,
  X
} from "lucide-react";
import type {
  BootstrapState,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { displayVmName, formatRamMb, type SettingsTab } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "runtimeMap" | "setOauthUrl" | "setOauthModalMode" | "setShowSettingsModal"
  | "setSettingsTab" | "setShowVmBrowser" | "startingVmIds"
> & {
  boot: BootstrapState;
  activeProfile: ProfileView;
  handleSelectProfile: (pid: string) => Promise<void>;
  openCreateModal: () => void;
  handleDeleteProfile: (pid: string) => Promise<void>;
  handleStartVmFor: (pid: string, silent?: boolean) => Promise<void>;
  handleStopVmFor: (pid: string) => Promise<void>;
};

export function VmCards({ boot, runtimeMap, setOauthUrl, setOauthModalMode, setShowSettingsModal, setSettingsTab, setShowVmBrowser,
  startingVmIds, activeProfile, handleSelectProfile, openCreateModal, handleDeleteProfile,
  handleStartVmFor, handleStopVmFor, }: Props) {
  return (<>
    {/* Per-VM Stacked Cards: Each VM has Image-1 status bar immediately followed by Image-2 Settings + 4 ✓/✕ + 检测 */}
    <div className="space-y-2 pt-1">
      <div className="px-2 flex items-center justify-between text-[11px] font-medium text-[#8E8A82]">
        <span>多虚拟机 ({boot.profiles.length})</span>
        <button
          type="button"
          onClick={openCreateModal}
          className="inline-flex items-center gap-0.5 text-[#D97757] hover:text-[#B85435] cursor-pointer"
        >
          <Plus className="w-3 h-3" />
          新建
        </button>
      </div>

      {boot.profiles.map((p, vmIdx) => {
        const vmNum = vmIdx + 1;
        const isSelected = p.id === activeProfile.id;
        const pRuntime = runtimeMap[p.id] ?? null;
        const pRunning = pRuntime?.vm.state === "running";
        const pStarting = Boolean(startingVmIds[p.id]) && !pRunning;
        const pBrowserOnline = Boolean(pRuntime?.chromium.available);
        const pDirectMode = !p.static_proxy_enabled && !p.kill_switch;
        const pProxyReady =
          p.static_proxy_enabled && Boolean(p.static_proxy_preview);

        const badges = [
          {
            label: "VM",
            ok: boot.base_image.ready && pRunning,
            warnOnly: boot.base_image.ready && !pRunning,
            title: pRunning
              ? "隔离虚拟机已运行"
              : pStarting
                ? "正在自动启动隔离虚拟机…"
                : boot.base_image.ready
                  ? "底座镜像已就绪（点击启动或设置）"
                  : "未释放底座镜像",
            tab: "vm" as SettingsTab,
          },
          {
            label: pDirectMode ? "直连" : "IP",
            ok: pProxyReady || pDirectMode,
            warnOnly: pDirectMode,
            title: pProxyReady
              ? `独立代理 IP 已启用 (${p.last_exit_ip ?? p.static_proxy_preview})`
              : pDirectMode
                ? "已二次确认本机网络直连"
                : "尚未选择联网方式（点击设置静态/服务器 IP 或本机直连）",
            tab: "proxy" as SettingsTab,
          },
          {
            label: "译",
            ok: p.has_translator_key || p.translation_mode === "off",
            warnOnly: false,
            title: p.has_translator_key
              ? "翻译 API Key 已就绪"
              : p.translation_mode === "off"
                ? "已关闭翻译（原文直通）"
                : "尚未配置翻译 API Key（点击填写，或右上角切到「原文」）",
            tab: "translate" as SettingsTab,
          },
          {
            label: "浏",
            ok: pBrowserOnline,
            warnOnly: pRunning && !pBrowserOnline,
            title: pBrowserOnline
              ? "内置 Chromium 浏览器在线"
              : pRunning || pStarting
                ? "内置浏览器正在随虚拟机启动…"
                : "内置浏览器未启动",
            tab: "vm" as SettingsTab,
          },
        ];

        return (
          <div
            key={p.id}
            onClick={() => {
              if (!isSelected) handleSelectProfile(p.id);
            }}
            className={`rounded-xl border px-2.5 py-2 space-y-1.5 transition cursor-pointer ${isSelected
                ? "bg-white border-[#D97757] ring-1 ring-[#D97757]/20 shadow-[0_1px_4px_rgba(217,119,87,0.10)]"
                : "bg-[#EFECE6]/75 border-[#E5E2DA] hover:bg-white/80"
              }`}
          >
            {/* Line 1: #N + ● VM Name + Running/Starting/Stopped + Stop/Start */}
            <div className="flex items-center justify-between gap-1.5 text-[11.5px]">
              <div className="flex items-center gap-1.5 min-w-0">
                <span
                  className={`inline-flex items-center justify-center rounded px-1 py-0.5 text-[9.5px] font-mono font-semibold leading-none shrink-0 ${isSelected
                      ? "bg-[#D97757] text-white"
                      : "bg-[#E2DFD7] text-[#6B6862]"
                    }`}
                >
                  #{vmNum}
                </span>
                <span
                  className={`h-2 w-2 rounded-full shrink-0 ${pRunning
                      ? "bg-[#1D7A4C]"
                      : pStarting
                        ? "bg-[#D97757] animate-pulse"
                        : "bg-[#C2BEB5]"
                    }`}
                />
                <span className="font-medium text-[#1F1E1D] truncate">
                  {displayVmName(p.name)}
                </span>
                <span className="text-[10.5px] text-[#8E8A82] shrink-0">
                  {pRunning ? "运行中" : pStarting ? "启动中…" : "已停止"}
                </span>
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                {pRunning ? (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      handleStopVmFor(p.id);
                    }}
                    className="inline-flex items-center gap-1 text-[11px] text-[#8E8A82] hover:text-[#C93B2B] transition cursor-pointer"
                  >
                    <Square className="w-2.5 h-2.5 fill-current" />
                    停止
                  </button>
                ) : pStarting ? (
                  <span className="inline-flex items-center gap-1 text-[11px] text-[#D97757]">
                    <RefreshCw className="w-2.5 h-2.5 animate-spin" />
                    启动中
                  </span>
                ) : (
                  <button
                    type="button"
                    onClick={async (e) => {
                      e.stopPropagation();
                      if (!isSelected) await handleSelectProfile(p.id);
                      await handleStartVmFor(p.id);
                    }}
                    className="inline-flex items-center gap-0.5 text-[11px] font-medium text-[#D97757] hover:text-[#B85435] transition cursor-pointer"
                  >
                    <Play className="w-2.5 h-2.5 fill-current" />
                    启动
                  </button>
                )}
                {boot.profiles.length > 1 && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      handleDeleteProfile(p.id);
                    }}
                    title="删除此虚拟机"
                    className="p-0.5 text-[#9B968E] hover:text-[#C93B2B] transition cursor-pointer"
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                )}
              </div>
            </div>

            {/* Real-time per-VM CPU & Memory telemetry */}
            <div className="flex items-center justify-between gap-2 text-[10px] font-mono text-[#76726A]">
              {pRunning ? (
                <>
                  <span
                    title={`虚拟机实时 CPU 占用（配额 ${pRuntime?.vm.vcpu_count ?? p.vm_cpus} 核）`}
                    className={
                      (pRuntime?.vm.cpu_percent ?? 0) >= 80
                        ? "text-[#C93B2B] font-medium"
                        : undefined
                    }
                  >
                    CPU{" "}
                    {typeof pRuntime?.vm.cpu_percent === "number"
                      ? `${pRuntime.vm.cpu_percent.toFixed(1)}%`
                      : "…"}
                  </span>
                  <span
                    title="虚拟机实时内存占用 / 配置上限"
                    className={
                      typeof pRuntime?.vm.memory_used_mb === "number" &&
                        (pRuntime?.vm.memory_limit_mb ?? p.vm_memory_mb) >
                        0 &&
                        pRuntime.vm.memory_used_mb /
                        (pRuntime?.vm.memory_limit_mb ??
                          p.vm_memory_mb) >=
                        0.8
                        ? "text-[#B45309] font-medium"
                        : undefined
                    }
                  >
                    内存{" "}
                    {typeof pRuntime?.vm.memory_used_mb === "number"
                      ? `${formatRamMb(pRuntime.vm.memory_used_mb)} / ${formatRamMb(pRuntime?.vm.memory_limit_mb ?? p.vm_memory_mb)}`
                      : `— / ${formatRamMb(p.vm_memory_mb)}`}
                  </span>
                </>
              ) : (
                <>
                  <span>CPU {p.vm_cpus} 核</span>
                  <span>上限 {formatRamMb(p.vm_memory_mb)}</span>
                </>
              )}
            </div>

            {/* Line 2 (Image 2 right under Image 1): ⚙ 设置 + 4 ✓/✕ + 检测 */}
            <div className="flex items-center justify-between gap-1 pt-0.5 border-t border-[#F2F0EA]">
              <button
                type="button"
                onClick={async (e) => {
                  e.stopPropagation();
                  if (!isSelected) await handleSelectProfile(p.id);
                  setShowSettingsModal(true);
                }}
                className="inline-flex items-center gap-1 text-[11.5px] font-medium text-[#4A4742] hover:text-[#1F1E1D] cursor-pointer shrink-0"
              >
                <Settings className="w-3.5 h-3.5 text-[#6B6862]" />
                设置
              </button>

              <div className="flex items-center gap-1 shrink-0">
                {badges.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    title={item.title}
                    onClick={async (e) => {
                      e.stopPropagation();
                      if (!isSelected) await handleSelectProfile(p.id);
                      setSettingsTab(item.tab);
                      setShowSettingsModal(true);
                    }}
                    className={`inline-flex items-center gap-0.5 rounded-md px-1 py-0.5 text-[10px] font-medium border transition cursor-pointer ${item.ok && !item.warnOnly
                        ? "bg-[#EDF7F0] border-[#CBEAD5] text-[#1D7A4C]"
                        : item.warnOnly
                          ? "bg-[#FFF8EB] border-[#F2D59B] text-[#9A6700]"
                          : "bg-[#FDF2F2] border-[#F5D0D0] text-[#B42318]"
                      }`}
                  >
                    <span>{item.label}</span>
                    {item.ok ? (
                      <Check className="w-2.5 h-2.5 stroke-[2.8]" />
                    ) : (
                      <X className="w-2.5 h-2.5 stroke-[2.8]" />
                    )}
                  </button>
                ))}
                <button
                  type="button"
                  title="用此虚拟机内置 Chromium 打开 https://ip.net.coffee/claude/ 检测出口 IP 与环境"
                  onClick={async (e) => {
                    e.stopPropagation();
                    if (!isSelected) await handleSelectProfile(p.id);
                    if (!pRunning) {
                      try {
                        await handleStartVmFor(p.id);
                      } catch {
                        return;
                      }
                    }
                    setOauthModalMode(false);
                    setOauthUrl("https://ip.net.coffee/claude/");
                    setShowVmBrowser(true);
                  }}
                  className="inline-flex items-center rounded-md px-1.5 py-0.5 text-[10px] font-medium border border-[#E5C9BE] bg-[#FDF3EF] text-[#B85435] hover:bg-[#F9E4DC] transition cursor-pointer shrink-0"
                >
                  检测
                </button>
              </div>
            </div>
          </div>
        );
      })}
    </div>
  </>);
}
