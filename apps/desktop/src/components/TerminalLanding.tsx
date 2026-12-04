import {
  ChevronDown,
  FolderOpen,
  Monitor,
  Play,
  ShieldCheck,
  Terminal as TerminalIcon,
} from "lucide-react";
import { PixelMascot, type TerminalTarget } from "./terminalAppearance";

interface Props {
  profileName: string;
  workingDir: string | null;
  sharedDirs: string[];
  baseImageReady: boolean;
  bundledAvailable: boolean;
  installingAll: boolean;
  installProgressText: string | null;
  fingerprintTimezone: string;
  staticProxyEnabled: boolean;
  onOneClickSetupAndStart: () => Promise<void>;
  onConfirmDirectNetwork: () => Promise<void>;
  onSelectDir: (dir: string) => void;
  onPickDir: () => Promise<void>;
  onOpenSettings: () => void;
  onOpenNetworkSettings: () => void;
  onSwitchTarget: (target: TerminalTarget) => void;
  onNotify: (msg: string, isError?: boolean) => void;
  bootingClaudeRef: React.RefObject<boolean>;
  bootTranscriptRef: React.RefObject<string>;
  startingVm: boolean;
  setBootingVeil: React.Dispatch<React.SetStateAction<boolean>>;
  showDirDropdown: boolean;
  setShowDirDropdown: React.Dispatch<React.SetStateAction<boolean>>;
  directStep: number;
  setDirectStep: React.Dispatch<React.SetStateAction<number>>;
  enablingDirect: boolean;
  setEnablingDirect: React.Dispatch<React.SetStateAction<boolean>>;
  networkLocked: boolean;
  directModeActive: boolean;
  handleStartAndLaunch: () => Promise<void>;
  showEmptyLanding: boolean;
  activeDirName: string | null;
}

export function TerminalLanding({ profileName, workingDir, sharedDirs, baseImageReady, bundledAvailable, installingAll, installProgressText,
  fingerprintTimezone, staticProxyEnabled, onOneClickSetupAndStart, onConfirmDirectNetwork,
  onSelectDir, onPickDir, onOpenSettings, onOpenNetworkSettings, onSwitchTarget, onNotify,
  bootingClaudeRef, bootTranscriptRef, startingVm, setBootingVeil, showDirDropdown, setShowDirDropdown,
  directStep, setDirectStep, enablingDirect, setEnablingDirect, networkLocked, directModeActive,
  handleStartAndLaunch, showEmptyLanding, activeDirName, }: Props) {
  return (<>
    {/* Serene Claude Desktop-style centered empty state before VM starts */}
    {showEmptyLanding && (
      <div className="flex-1 flex flex-col items-center justify-center px-6 pb-12 bg-white">
        <div className="w-full max-w-[440px]">
          {/* Iconic pixel mascot perched cleanly on top-right of the card */}
          <div className="flex justify-end pr-4 -mb-1.5 relative z-10">
            <PixelMascot />
          </div>

          {/* Clean stacked card */}
          <div className="rounded-2xl border border-[#E6E4DD] bg-white shadow-[0_2px_8px_rgba(31,30,29,0.04)] divide-y divide-[#F0EFEA]">
            {/* Row 1: Profile & Isolation Environment */}
            <div className="flex items-center justify-between px-4 py-3.5">
              <div className="flex items-center gap-2.5 min-w-0">
                <Monitor className="w-4 h-4 text-[#6B6862] shrink-0" />
                <span className="text-[14px] font-medium text-[#1F1E1D] truncate">
                  {profileName}
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <span className="inline-flex items-center gap-1 rounded-full bg-[#F5F4F0] px-2.5 py-0.5 text-[11px] text-[#6B6862]">
                  {staticProxyEnabled && (
                    <ShieldCheck className="w-3 h-3 text-[#1D7A4C]" />
                  )}
                  {fingerprintTimezone}
                </span>
              </div>
            </div>

            {/* Row 2: Project Folder Picker */}
            <div className="relative">
              <button
                type="button"
                onClick={() => setShowDirDropdown((v) => !v)}
                className="w-full flex items-center justify-between px-4 py-3 text-[13px] text-[#57544F] hover:bg-[#FAF9F6] transition cursor-pointer rounded-b-2xl"
              >
                <span className="inline-flex items-center gap-2 truncate">
                  <FolderOpen className="w-4 h-4 text-[#8E8A82] shrink-0" />
                  {activeDirName ?? "选择工作目录（可选）"}
                </span>
                <ChevronDown className="w-4 h-4 text-[#8E8A82] shrink-0" />
              </button>

              {showDirDropdown && (
                <div className="absolute left-0 right-0 top-full mt-1.5 z-30 rounded-xl border border-[#E6E4DD] bg-white shadow-lg py-1.5 text-[13px]">
                  {sharedDirs.map((dir) => {
                    const label = dir.split("/").filter(Boolean).pop() ?? dir;
                    const isSel = dir === workingDir;
                    return (
                      <button
                        key={dir}
                        type="button"
                        onClick={() => {
                          onSelectDir(dir);
                          setShowDirDropdown(false);
                        }}
                        className={`w-full flex items-center justify-between px-3.5 py-2 text-left hover:bg-[#F5F4F0] cursor-pointer ${isSel
                            ? "text-[#1F1E1D] font-medium"
                            : "text-[#57544F]"
                          }`}
                      >
                        <span className="truncate">{label}</span>
                        {isSel && (
                          <span className="h-1.5 w-1.5 rounded-full bg-[#D97757] shrink-0" />
                        )}
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    onClick={async () => {
                      setShowDirDropdown(false);
                      await onPickDir();
                    }}
                    className="w-full flex items-center gap-2 px-3.5 py-2 text-left text-[#D97757] hover:bg-[#FDF3EF] cursor-pointer border-t border-[#F0EFEA] mt-1 pt-2"
                  >
                    <FolderOpen className="w-3.5 h-3.5" />
                    添加新的本机项目文件夹…
                  </button>
                </div>
              )}
            </div>
          </div>

          {/* Primary Start / One-Click Setup Action Card */}
          <div className="mt-3 rounded-2xl border border-[#E6E4DD] bg-white px-4 py-3 shadow-[0_1px_4px_rgba(31,30,29,0.03)] flex items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[13px] font-medium text-[#1F1E1D]">
                {baseImageReady
                  ? "启动 100% 原版 Claude Code"
                  : bundledAvailable
                    ? installingAll
                      ? "正在离线释放内置隔离环境"
                      : "一键释放内置隔离环境并启动"
                    : "一键下载并安装全套隔离环境"}
              </div>
              <div className="text-[11px] text-[#8E8A82] mt-0.5 truncate">
                {installProgressText
                  ? installProgressText
                  : baseImageReady
                    ? staticProxyEnabled
                      ? "独立代理 IP 隔离网络 · 浏览器与 MCP 已就绪"
                      : directModeActive
                        ? "已二次确认本机网络直连 · 浏览器与 MCP 已就绪"
                        : "请先选择联网方式：配置静态/服务器 IP 或二次确认本机直连"
                    : bundledAvailable
                      ? "安装包已内置 Debian + Node + Chromium + MCP，离线秒解（不含 Claude Code）"
                      : "自动拉取底座镜像并启动隔离虚拟机，无需手敲命令"}
              </div>
            </div>
            <button
              type="button"
              onClick={
                baseImageReady
                  ? () => {
                    if (networkLocked) {
                      setDirectStep((s) => (s === 0 ? 1 : s));
                      onNotify(
                        "请先配置独立/服务器 IP，或完成下方「本机网络直连」两次确认后再启动",
                        true,
                      );
                      return;
                    }
                    handleStartAndLaunch();
                  }
                  : async () => {
                    setBootingVeil(true);
                    bootingClaudeRef.current = true;
                    bootTranscriptRef.current = "";
                    try {
                      await onOneClickSetupAndStart();
                    } catch {
                      setBootingVeil(false);
                      bootingClaudeRef.current = false;
                    }
                  }
              }
              disabled={startingVm || installingAll}
              className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium shadow-xs transition cursor-pointer disabled:opacity-50 shrink-0"
            >
              <Play className="w-3.5 h-3.5 fill-current" />
              {installingAll
                ? bundledAvailable
                  ? "释放中…"
                  : "安装中…"
                : startingVm
                  ? "启动中…"
                  : baseImageReady
                    ? "启动"
                    : bundledAvailable
                      ? "一键启动"
                      : "一键全安装"}
            </button>
          </div>

          {/* Inline Network Selection / 2-Step Direct Network Confirmation when Kill Switch is blocking */}
          {networkLocked && (
            <div className="mt-2.5 rounded-2xl border border-[#F2D59B] bg-[#FFFBF2] px-4 py-3 text-[12px] space-y-2">
              <div className="text-[#8A5A00] leading-relaxed">
                {directStep === 0
                  ? "防泄漏锁（Kill Switch）生效中：虚拟机默认禁止直连外网。请配置静态住宅/服务器 IP，或两次确认使用本机网络："
                  : directStep === 1
                    ? "风险提示（1/2）：本机网络直连将复用宿主机网络（兼容本机直连、系统代理或 TUN/VPN），不再强制独立住宅 IP 隔离。"
                    : "最终确认（2/2）：点击下方按钮后立即放通本机网络，即可自动安装并启动官方 Claude Code。"}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={onOpenNetworkSettings}
                  className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-3 py-1.5 text-[12px] font-medium cursor-pointer"
                >
                  配置静态 / 服务器 IP
                </button>
                <button
                  type="button"
                  disabled={enablingDirect}
                  onClick={async () => {
                    if (directStep < 2) {
                      setDirectStep((s) => s + 1);
                      return;
                    }
                    setEnablingDirect(true);
                    try {
                      await onConfirmDirectNetwork();
                      setDirectStep(0);
                    } finally {
                      setEnablingDirect(false);
                    }
                  }}
                  className="rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1.5 text-[12px] font-medium cursor-pointer disabled:opacity-50"
                >
                  {enablingDirect
                    ? "正在启用…"
                    : directStep === 0
                      ? "使用本机网络直连（需两次确认）"
                      : directStep === 1
                        ? "确认使用本机网络（1/2）"
                        : "再次确认生效（2/2）"}
                </button>
                {directStep > 0 && (
                  <button
                    type="button"
                    onClick={() => setDirectStep(0)}
                    className="rounded-xl border border-[#DFDDD6] bg-white px-2.5 py-1.5 text-[12px] text-[#57544F] cursor-pointer"
                  >
                    取消
                  </button>
                )}
              </div>
            </div>
          )}

          {/* Subtle footer links */}
          <div className="mt-4 flex items-center justify-center gap-4 text-[12px] text-[#8E8A82]">
            <button
              type="button"
              onClick={onOpenSettings}
              className="hover:text-[#1F1E1D] transition cursor-pointer"
            >
              代理、翻译与指纹设置
            </button>
            <span className="text-[#DCDAD2]">·</span>
            <button
              type="button"
              onClick={() => onSwitchTarget("host")}
              className="inline-flex items-center gap-1 hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <TerminalIcon className="w-3 h-3" />
              切换本机终端
            </button>
          </div>
        </div>
      </div>
    )}

  </>);
}
