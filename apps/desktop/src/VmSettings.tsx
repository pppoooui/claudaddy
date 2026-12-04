import { invoke } from "@tauri-apps/api/core";
import {
  ChevronDown,
  ChevronRight,
  Download,
  ExternalLink,
  Hammer,
  RefreshCw,
  Save
} from "lucide-react";
import { LightMetric } from "./LightMetric";
import type {
  BaseImageStatus,
  BootstrapState,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { formatRamMb } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "runtime" | "setShowSettingsModal" | "settingsTab" | "showAdvancedVmTools"
  | "setShowAdvancedVmTools" | "vmCpus" | "setVmCpus" | "vmMemoryMb"
  | "setVmMemoryMb" | "appleBridgeEnabled" | "setAppleBridgeEnabled" | "manifestUrl"
  | "setManifestUrl" | "downloadProgress" | "downloadingImage" | "bridgeTestOutput"
  | "savingVmSettings" | "notify"
> & {
  boot: BootstrapState;
  activeProfile: ProfileView;
  handleSaveVmSettings: () => Promise<void>;
  handleStartVm: () => Promise<void>;
  handleStopVm: () => Promise<void>;
  handleInstallBundledImage: (force?: boolean) => Promise<BaseImageStatus>;
  handleDownloadBaseImage: () => Promise<BaseImageStatus>;
  handleTestAppleBridge: () => Promise<void>;
  handleOpenSystemTerminal: () => Promise<void>;
  vmRunning: boolean;
};

export function VmSettings({ boot, runtime, setShowSettingsModal, settingsTab, showAdvancedVmTools, setShowAdvancedVmTools,
  vmCpus, setVmCpus, vmMemoryMb, setVmMemoryMb, appleBridgeEnabled, setAppleBridgeEnabled,
  manifestUrl, setManifestUrl, downloadProgress, downloadingImage, bridgeTestOutput, savingVmSettings,
  notify, activeProfile, handleSaveVmSettings, handleStartVm, handleStopVm, handleInstallBundledImage,
  handleDownloadBaseImage, handleTestAppleBridge, handleOpenSystemTerminal, vmRunning, }: Props) {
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
                  await handleStartVm();
                  setShowSettingsModal(false);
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
                    swift / simctl）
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
