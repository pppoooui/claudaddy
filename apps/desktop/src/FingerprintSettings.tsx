import {
  ChevronDown,
  ChevronRight,
  RefreshCw,
  Save
} from "lucide-react";
import type { WorkspaceState } from "./useWorkspaceState";
import { ALL_TIMEZONE_OPTIONS, REGION_PRESETS, TIMEZONE_GROUPS, VIEWPORT_PRESETS, isUtcPlusEightTimezone, type RegionPreset } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "settingsTab" | "showAdvancedFp" | "setShowAdvancedFp" | "setUtcEightConfirmed"
  | "pendingUtc8" | "setPendingUtc8" | "tzStep" | "setTzStep"
  | "customTzMode" | "fpTimezone" | "setFpTimezone" | "fpLocale"
  | "setFpLocale" | "fpAcceptLang" | "setFpAcceptLang" | "fpHostname"
  | "setFpHostname" | "fpMac" | "setFpMac" | "fpMachineId"
  | "setFpMachineId" | "fpUserAgent" | "setFpUserAgent" | "fpWidth"
  | "setFpWidth" | "fpHeight" | "setFpHeight" | "fpDpr"
  | "setFpDpr" | "savingVmSettings"
> & {
  handleSelectRegionPreset: (preset: RegionPreset) => void;
  handleSelectTimezoneOption: (val: string) => void;
  handleConfirmUtc8Step: () => Promise<void>;
  handleRegenerateHardwareIds: () => Promise<void>;
  handleSaveVmSettings: () => Promise<void>;
};

export function FingerprintSettings({ settingsTab, showAdvancedFp, setShowAdvancedFp, setUtcEightConfirmed, pendingUtc8, setPendingUtc8,
  tzStep, setTzStep, customTzMode, fpTimezone, setFpTimezone, fpLocale, setFpLocale, fpAcceptLang,
  setFpAcceptLang, fpHostname, setFpHostname, fpMac, setFpMac, fpMachineId, setFpMachineId,
  fpUserAgent, setFpUserAgent, fpWidth, setFpWidth, fpHeight, setFpHeight, fpDpr, setFpDpr,
  savingVmSettings, handleSelectRegionPreset, handleSelectTimezoneOption, handleConfirmUtc8Step,
  handleRegenerateHardwareIds, handleSaveVmSettings, }: Props) {
  return (<>
    {/* TAB 3: Device Fingerprint & Region */}
    {settingsTab === "fingerprint" && (
      <>
        <div className="space-y-2.5">
          <div className="flex items-center justify-between">
            <span className="text-[13px] font-medium text-[#1F1E1D]">
              一键选择目标地区（自动同步时区、Locale 与浏览器语言）
            </span>
            <button
              type="button"
              onClick={handleRegenerateHardwareIds}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[#DFDDD6] hover:bg-[#F5F4F0] text-[#57544F] px-2.5 py-1 text-[11px] cursor-pointer"
            >
              <RefreshCw className="w-3 h-3" />
              重置硬件指纹
            </button>
          </div>

          <div className="flex flex-wrap gap-2">
            {REGION_PRESETS.map((preset) => {
              const active = fpTimezone === preset.timezone;
              const isU8 = isUtcPlusEightTimezone(preset.timezone);
              return (
                <button
                  key={preset.id}
                  type="button"
                  onClick={() => handleSelectRegionPreset(preset)}
                  className={`rounded-xl px-3 py-1.5 text-[12px] font-medium transition cursor-pointer border ${active
                      ? "bg-[#FDF3EF] border-[#D97757] text-[#B85435]"
                      : isU8
                        ? "bg-[#FFFBF2] border-[#EFE0B9] text-[#8A5A00] hover:bg-[#FFF5DF]"
                        : "bg-[#FAF9F6] border-[#E6E4DD] text-[#3D3A36] hover:bg-[#F0EFEA]"
                    }`}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>

          {pendingUtc8 && !pendingUtc8.applyDirectly && (
            <div className="rounded-xl bg-[#FFF8EB] border border-[#F2D59B] px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2 text-[12px]">
              <span className="text-[#8A5A00]">
                目标时区 <code>{pendingUtc8.timezone}</code> 属于
                UTC+8，切换前需两次确认：
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={handleConfirmUtc8Step}
                  className="rounded-lg bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1 font-medium cursor-pointer"
                >
                  {tzStep === 1
                    ? "确认切换至 UTC+8（1/2）"
                    : "再次确认（2/2）"}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setPendingUtc8(null);
                    setTzStep(0);
                  }}
                  className="rounded-lg border border-[#DFDDD6] bg-white px-2.5 py-1 text-[#57544F] cursor-pointer"
                >
                  取消
                </button>
              </div>
            </div>
          )}
        </div>

        <div className="grid grid-cols-2 gap-4">
          <div className="space-y-1.5">
            <label className="flex items-center justify-between text-[12px] text-[#57544F]">
              <span>默认时区（按地区与美国东西海岸细分）</span>
              <span className="font-mono text-[10px] text-[#8E8A82]">
                {fpTimezone}
              </span>
            </label>
            <select
              value={
                customTzMode ||
                  !ALL_TIMEZONE_OPTIONS.some(
                    (o) => o.timezone === fpTimezone,
                  )
                  ? "__custom__"
                  : fpTimezone
              }
              onChange={(e) =>
                handleSelectTimezoneOption(e.target.value)
              }
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            >
              {TIMEZONE_GROUPS.map((grp) => (
                <optgroup key={grp.group} label={grp.group}>
                  {grp.options.map((opt) => (
                    <option key={opt.timezone} value={opt.timezone}>
                      {opt.label}
                    </option>
                  ))}
                </optgroup>
              ))}
              <option value="__custom__">
                自定义 IANA 时区…
              </option>
            </select>
            {(customTzMode ||
              !ALL_TIMEZONE_OPTIONS.some(
                (o) => o.timezone === fpTimezone,
              )) && (
                <input
                  value={fpTimezone}
                  placeholder="例如: America/Detroit 或 Europe/Zurich"
                  onChange={(e) => {
                    const val = e.target.value;
                    setFpTimezone(val);
                    if (!isUtcPlusEightTimezone(val)) {
                      setUtcEightConfirmed(false);
                      setPendingUtc8(null);
                      setTzStep(0);
                    }
                  }}
                  className="w-full rounded-xl bg-white border border-[#DFDDD6] px-3 py-1.5 text-[12px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              )}
          </div>
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              浏览器视口分辨率 & DPR
            </label>
            <div className="flex gap-2">
              <select
                value={`${fpWidth}x${fpHeight}`}
                onChange={(e) => {
                  const [w, h] = e.target.value
                    .split("x")
                    .map(Number);
                  if (w && h) {
                    setFpWidth(w);
                    setFpHeight(h);
                  }
                }}
                className="flex-1 rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
              >
                {VIEWPORT_PRESETS.map((v) => (
                  <option key={v.label} value={`${v.w}x${v.h}`}>
                    {v.label}
                  </option>
                ))}
              </select>
              <select
                value={String(fpDpr)}
                onChange={(e) => setFpDpr(Number(e.target.value))}
                className="w-20 rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-2.5 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
              >
                <option value="1">1x</option>
                <option value="2">2x</option>
              </select>
            </div>
          </div>
        </div>

        {/* Collapsible Advanced Hardware Fingerprint Details */}
        <div className="rounded-xl border border-[#ECEAE3] bg-[#FAF9F6]">
          <button
            type="button"
            onClick={() => setShowAdvancedFp((v) => !v)}
            className="w-full flex items-center justify-between px-4 py-3 text-[12px] font-medium text-[#57544F] cursor-pointer"
          >
            <span>
              高级硬件与浏览器指纹参数（主机名、MAC、machine_id、UA）
            </span>
            {showAdvancedFp ? (
              <ChevronDown className="w-4 h-4" />
            ) : (
              <ChevronRight className="w-4 h-4" />
            )}
          </button>

          {showAdvancedFp && (
            <div className="px-4 pb-4 pt-1 border-t border-[#ECEAE3] grid grid-cols-2 gap-3.5">
              <div>
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  系统 Locale（UTF-8 为字符编码，非 UTC+8 时区）
                </label>
                <input
                  value={fpLocale}
                  onChange={(e) => setFpLocale(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
              <div>
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  Accept-Language
                </label>
                <input
                  value={fpAcceptLang}
                  onChange={(e) => setFpAcceptLang(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
              <div>
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  VM 主机名 (hostname)
                </label>
                <input
                  value={fpHostname}
                  onChange={(e) => setFpHostname(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
              <div>
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  Virtio 网卡 MAC 地址
                </label>
                <input
                  value={fpMac}
                  onChange={(e) => setFpMac(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
              <div className="col-span-2">
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  /etc/machine-id（32 位十六进制）
                </label>
                <input
                  value={fpMachineId}
                  onChange={(e) => setFpMachineId(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
              <div className="col-span-2">
                <label className="block text-[11px] text-[#6B6862] mb-1">
                  桌面 User-Agent（自动剔除 HeadlessChrome）
                </label>
                <input
                  value={fpUserAgent}
                  onChange={(e) => setFpUserAgent(e.target.value)}
                  className="w-full rounded-lg bg-white border border-[#DFDDD6] px-2.5 py-1.5 text-xs font-mono text-[#1F1E1D]"
                />
              </div>
            </div>
          )}
        </div>

        <div className="flex items-center justify-between pt-2">
          <span className="text-[11px] text-[#8E8A82]">
            保存后将自动热应用到当前虚拟机，无需手动重启
          </span>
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
            {savingVmSettings ? "正在应用生效…" : "保存设备指纹"}
          </button>
        </div>
      </>
    )}
  </>);
}
