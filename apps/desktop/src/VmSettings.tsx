import { MountWarning } from "./PrivacySettings";
import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Download,
  ExternalLink,
  FolderOpen,
  Hammer,
  Plus,
  RefreshCw,
  Save,
  X
} from "lucide-react";
import { LightMetric } from "./LightMetric";
import type {
  BaseImageStatus,
  BootstrapState,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { displayVmName, formatRamMb } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "runtime" | "setShowSettingsModal" | "settingsTab" | "showAdvancedVmTools"
  | "setShowAdvancedVmTools" | "vmCpus" | "setVmCpus" | "vmMemoryMb"
  | "setVmMemoryMb" | "appleBridgeEnabled" | "setAppleBridgeEnabled" | "manifestUrl"
  | "setManifestUrl" | "downloadProgress" | "downloadingImage" | "bridgeTestOutput"
  | "savingVmSettings" | "selectedDir" | "notify"
> & {
  refreshRuntime: (id: string, opts: { force: boolean }) => Promise<unknown>;
  boot: BootstrapState;
  activeProfile: ProfileView;
  handleSaveVmSettings: () => Promise<void>;
  handleStartVm: () => Promise<boolean>;
  handleStopVm: () => Promise<void>;
  handleInstallBundledImage: (force?: boolean) => Promise<BaseImageStatus | null>;
  handleDownloadBaseImage: () => Promise<BaseImageStatus | null>;
  handleTestAppleBridge: () => Promise<void>;
  handleOpenSystemTerminal: () => Promise<void>;
  handleSelectDirectory: (dir: string | null) => void;
  handlePickProjectDir: () => Promise<void>;
  handleRemoveDir: (dirPath: string) => Promise<void>;
  vmRunning: boolean;
};

export function VmSettings({ boot, runtime, refreshRuntime, setShowSettingsModal, settingsTab, showAdvancedVmTools, setShowAdvancedVmTools,
  vmCpus, setVmCpus, vmMemoryMb, setVmMemoryMb, appleBridgeEnabled, setAppleBridgeEnabled,
  manifestUrl, setManifestUrl, downloadProgress, downloadingImage, bridgeTestOutput, savingVmSettings,
  selectedDir, notify, activeProfile, handleSaveVmSettings, handleStartVm, handleStopVm, handleInstallBundledImage,
  handleDownloadBaseImage, handleTestAppleBridge, handleOpenSystemTerminal, handleSelectDirectory,
  handlePickProjectDir, handleRemoveDir, vmRunning, }: Props) {
  const [installingTranslations, setInstallingTranslations] = useState(false);

  const handleInstallBrowserTranslations = async () => {
    setInstallingTranslations(true);
    try {
      await invoke("install_browser_translation_extensions", {
        profileId: activeProfile.id,
      });
      notify(
        "已安装谷歌翻译 + 沉浸式翻译扩展并重启隔离浏览器，请重新打开浏览器查看；若未生效可点「安装 / 重装」重试",
      );
    } catch (err) {
      notify(`安装浏览器翻译扩展失败: ${String(err)}`, true);
    } finally {
      setInstallingTranslations(false);
    }
  };

  return (<>
    {/* TAB 4: VM, Base Image & Advanced Tools */}
    {settingsTab === "vm" && (
      <>
        <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4 space-y-4">
          <div className="flex items-center justify-between">
            <div>
              <div className="text-[13px] font-medium text-[#1F1E1D]">
                macOS 原生隔离虚拟机（Virtualization.framework）
              </div>
              <div className="text-[11px] text-[#8E8A82] mt-0.5">
                当前状态：{runtime?.vm.state ?? "not_provisioned"}{" "}
                · 浏览器 CDP：
                {runtime?.chromium.available ? "在线" : "未连接"}
              </div>
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={async () => {
                  const started = await handleStartVm();
                  if (started) {
                    setShowSettingsModal(false);
                  }
                }}
                className="rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-3.5 py-1.5 text-xs font-medium cursor-pointer"
              >
                启动隔离 VM
              </button>
              <button
                type="button"
                onClick={handleStopVm}
                className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-1.5 text-xs cursor-pointer"
              >
                停止
              </button>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <LightMetric
              label={`实时 CPU 占用（配额 ${runtime?.vm.vcpu_count ?? activeProfile.vm_cpus} 核）`}
              value={
                vmRunning &&
                  typeof runtime?.vm.cpu_percent === "number"
                  ? `${runtime.vm.cpu_percent.toFixed(1)}%`
                  : vmRunning
                    ? "采集中…"
                    : "未运行"
              }
            />
            <LightMetric
              label="实时内存占用 / 上限"
              value={
                vmRunning &&
                  typeof runtime?.vm.memory_used_mb === "number"
                  ? `${formatRamMb(runtime.vm.memory_used_mb)} / ${formatRamMb(runtime?.vm.memory_limit_mb ?? activeProfile.vm_memory_mb)}`
                  : vmRunning
                    ? `采集中… / ${formatRamMb(activeProfile.vm_memory_mb)}`
                    : `0M / ${formatRamMb(activeProfile.vm_memory_mb)}`
              }
            />
          </div>

          <div className="grid grid-cols-2 gap-4">
            <div>
              <label className="block text-[12px] text-[#57544F] mb-1">
                vCPU 核心数
              </label>
              <input
                type="number"
                min={1}
                max={boot.vz_capabilities?.max_cpus ?? 16}
                value={vmCpus}
                onChange={(e) => setVmCpus(Number(e.target.value))}
                className="w-full rounded-xl bg-white border border-[#DFDDD6] px-3 py-1.5 text-[13px] font-mono text-[#1F1E1D]"
              />
            </div>
            <div>
              <label className="block text-[12px] text-[#57544F] mb-1">
                内存 (MB)
              </label>
              <input
                type="number"
                min={1024}
                max={boot.vz_capabilities?.max_memory_mb ?? 16384}
                step={512}
                value={vmMemoryMb}
                onChange={(e) =>
                  setVmMemoryMb(Number(e.target.value))
                }
                className="w-full rounded-xl bg-white border border-[#DFDDD6] px-3 py-1.5 text-[13px] font-mono text-[#1F1E1D]"
              />
            </div>
          </div>
        </div>

        {/* Base Image Status */}
        <div className="rounded-xl border border-[#ECEAE3] bg-white p-4 space-y-2.5">
          <div className="flex items-center justify-between text-[13px]">
            <span className="font-medium text-[#1F1E1D]">
              Debian arm64 全套内置镜像（不含 Claude Code）
            </span>
            <span
              className={`text-xs font-medium ${boot.base_image.ready
                  ? "text-[#1D7A4C]"
                  : "text-[#B45309]"
                }`}
            >
              {boot.base_image.ready
                ? `已就绪 (${boot.base_image.installed_version ?? "local"})`
                : boot.base_image.bundled_available
                  ? "已内置于安装包（离线秒解）"
                  : "首次使用需拉取校验"}
            </span>
          </div>
          {boot.base_image.bundled_available ? (
            <div className="flex items-center justify-between gap-3">
              <span className="text-[11px] text-[#8E8A82]">
                已预装 Debian 12 + Node 22 + Chromium + Playwright/DevTools MCP；Claude Code 于首次启动自动安装官方最新版。
              </span>
              <button
                type="button"
                onClick={() => handleInstallBundledImage(true)}
                disabled={downloadingImage}
                className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-50 shrink-0"
              >
                <RefreshCw className="w-3.5 h-3.5" />
                {downloadingImage ? "释放中…" : "离线释放 / 修复"}
              </button>
            </div>
          ) : (
            <div className="flex items-center gap-2">
              <input
                value={manifestUrl}
                onChange={(e) => setManifestUrl(e.target.value)}
                className="flex-1 rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-1.5 text-xs font-mono text-[#3D3A36]"
              />
              <button
                type="button"
                onClick={handleDownloadBaseImage}
                disabled={downloadingImage}
                className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-50"
              >
                <Download className="w-3.5 h-3.5" />
                {downloadingImage ? "拉取中…" : "拉取镜像"}
              </button>
            </div>
          )}
          {downloadProgress && (
            <div className="text-[11px] font-mono text-[#8E8A82]">
              {downloadProgress.stage === "extracting_bundle" &&
                downloadProgress.total_bytes > 0
                ? `离线释放 ${downloadProgress.file_name}: ${Math.min(100, Math.round((downloadProgress.downloaded_bytes / downloadProgress.total_bytes) * 100))}%`
                : `${downloadProgress.stage}: ${downloadProgress.file_name} (${Math.round(downloadProgress.downloaded_bytes / 1024)} KB)`}
            </div>
          )}
        </div>

        {/* Collapsible Maintenance & macOS Apple Bridge */}
        <div className="rounded-xl border border-[#ECEAE3] bg-[#FAF9F6]">
          <button
            type="button"
            onClick={() => setShowAdvancedVmTools((v) => !v)}
            className="w-full flex items-center justify-between px-4 py-3 text-[12px] font-medium text-[#57544F] cursor-pointer"
          >
            <span>维护工具与 macOS Apple 工具白名单桥接</span>
            {showAdvancedVmTools ? (
              <ChevronDown className="w-4 h-4" />
            ) : (
              <ChevronRight className="w-4 h-4" />
            )}
          </button>

          {showAdvancedVmTools && (
            <div className="px-4 pb-4 pt-3 border-t border-[#ECEAE3] space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-[12px] text-[#57544F]">
                  裸镜像首次补装 Claude Code、Chromium 与 MCP（需在 VM
                  root shell 中执行）
                </div>
                <button
                  type="button"
                  disabled={!vmRunning}
                  onClick={async () => {
                    try {
                      await invoke("install_guest_tools", {
                        profileId: activeProfile.id,
                      });
                      setShowSettingsModal(false);
                      notify("已提交安装命令，请查看终端输出");
                    } catch (error) {
                      notify(String(error), true);
                    }
                  }}
                  className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-40"
                >
                  安装 Claude、Chromium 与 MCP
                </button>
              </div>

              {boot.apple_bridge_supported && (
                <div className="pt-3 border-t border-[#ECEAE3] space-y-2">
                  <label className="inline-flex items-center gap-2 text-[13px] font-medium text-[#1F1E1D] cursor-pointer">
                    <input
                      type="checkbox"
                      checked={appleBridgeEnabled}
                      onChange={(e) =>
                        setAppleBridgeEnabled(e.target.checked)
                      }
                      className="rounded accent-[#D97757]"
                    />
                    启用 macOS Apple 工具白名单桥接（xcodebuild /
                    swift / simctl）。授权后，虚拟机可在读写项目中调用宿主机开发工具，构建脚本可能在 Mac 上执行。
                  </label>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={handleTestAppleBridge}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-1.5 text-xs cursor-pointer"
                    >
                      <Hammer className="w-3.5 h-3.5 text-[#D97757]" />
                      实测 Swift 桥接
                    </button>
                    <button
                      type="button"
                      onClick={handleOpenSystemTerminal}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-1.5 text-xs cursor-pointer"
                    >
                      <ExternalLink className="w-3.5 h-3.5" />
                      系统终端
                    </button>
                    {bridgeTestOutput && (
                      <span className="text-[11px] font-mono text-[#1D7A4C] truncate">
                        {bridgeTestOutput.stdout.split("\n")[0]}
                      </span>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        {/* Per-VM project directories — moved out of the shared sidebar */}
        <div className="rounded-xl border border-[#ECEAE3] bg-white p-4 space-y-2.5">
          <div className="flex items-start justify-between gap-3">
            <div>
              <div className="text-[13px] font-medium text-[#1F1E1D]">
                项目目录（仅「{displayVmName(activeProfile.name)}」）
              </div>
              <div className="text-[11px] text-[#8E8A82] mt-0.5">
                目录授权与工作目录选择仅作用于当前虚拟机；切换目录会开始新的工作会话。
              </div>
            </div>
            <button
              type="button"
              onClick={() => void handlePickProjectDir()}
              className="inline-flex items-center gap-1 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-xs font-medium cursor-pointer shrink-0"
            >
              <Plus className="w-3.5 h-3.5" />
              添加目录
            </button>
          </div>

          {runtime?.profile_id === activeProfile.id &&
            runtime.mounts_pending_restart && (
              <MountWarning key={activeProfile.id} profileId={activeProfile.id} notify={notify}
                change={runtime.mount_change} onRestarted={() => refreshRuntime(activeProfile.id, { force: true })}/>
            )}

          {activeProfile.project_mounts.length === 0 ? (
            <p className="rounded-lg bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-2.5 text-[12px] text-[#8E8A82] leading-relaxed">
              尚未授权项目目录。可点击「添加目录」，或直接把 Finder
              文件夹拖入窗口授权给隔离虚拟机。
            </p>
          ) : (
            <div className="space-y-1">
              {activeProfile.project_mounts.map(({ host_path: dir, guest_name: name }) => {
                const isSel = selectedDir === dir;
                return (
                  <div
                    key={dir}
                    className={`group flex items-center gap-2 rounded-lg border px-2.5 py-2 text-[12.5px] transition ${isSel
                        ? "border-[#E5C9BE] bg-[#FDF3EF]"
                        : "border-[#ECEAE3] bg-[#FAF9F6] hover:bg-[#F5F4F0]"
                      }`}
                  >
                    <span className="text-xs">{activeProfile.read_only_dirs.includes(dir) ? "只读" : "读写"}</span>
                    <button
                      type="button"
                      onClick={() => handleSelectDirectory(dir)}
                      title={dir}
                      className="flex items-center gap-2 min-w-0 flex-1 text-left cursor-pointer"
                    >
                      <FolderOpen className="w-3.5 h-3.5 text-[#8E8A82] shrink-0" />
                      <span className="truncate text-[#1F1E1D]">{name}</span>
                      {isSel && (
                        <span className="shrink-0 rounded-full bg-white px-1.5 py-0.5 text-[10px] text-[#B85435] border border-[#E5C9BE]">
                          当前
                        </span>
                      )}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleRemoveDir(dir)}
                      title="移除此目录授权"
                      className="p-0.5 text-[#9B968E] hover:text-[#C93B2B] transition cursor-pointer shrink-0"
                    >
                      <X className="w-3.5 h-3.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        <div className="rounded-xl border border-[#ECEAE3] bg-white p-4 flex items-start justify-between gap-3">
          <div>
            <div className="text-[13px] font-medium text-[#1F1E1D]">
              浏览器翻译扩展
            </div>
            <div className="text-[11px] text-[#8E8A82] mt-0.5 leading-relaxed">
              保持「跟随节点」的日文身份，只翻译隔离浏览器中实际显示的文字。
              将安装谷歌翻译官方扩展 + 沉浸式翻译，二者互为备选；安装后会重启隔离浏览器，请先关闭浏览器窗口。
            </div>
          </div>
          <button
            type="button"
            disabled={!vmRunning || installingTranslations}
            onClick={() => void handleInstallBrowserTranslations()}
            className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-xs font-medium whitespace-nowrap cursor-pointer disabled:opacity-50 shrink-0"
          >
            {installingTranslations && (
              <RefreshCw className="w-3.5 h-3.5 animate-spin" />
            )}
            {installingTranslations ? "正在安装…" : "安装 / 重装"}
          </button>
        </div>

        <div className="flex justify-end pt-1">
          <button
            type="button"
            disabled={savingVmSettings}
            onClick={handleSaveVmSettings}
            className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] disabled:opacity-60 text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
          >
            {savingVmSettings ? (
              <RefreshCw className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <Save className="w-3.5 h-3.5" />
            )}
            {savingVmSettings ? "正在应用生效…" : "保存虚拟机配置"}
          </button>
        </div>
      </>
    )}
  </>);
}
