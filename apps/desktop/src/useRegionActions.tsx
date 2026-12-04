import { invoke } from "@tauri-apps/api/core";
import type {
  DeviceFingerprintConfig,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { ALL_TIMEZONE_OPTIONS, isUtcPlusEightTimezone, type RegionPreset } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "probeResult" | "vmCpus" | "utcEightConfirmed" | "setUtcEightConfirmed"
  | "pendingUtc8" | "setPendingUtc8" | "tzStep" | "setTzStep"
  | "setCustomTzMode" | "vmMemoryMb" | "appleBridgeEnabled" | "fpTimezone"
  | "setFpTimezone" | "fpLocale" | "setFpLocale" | "fpAcceptLang"
  | "setFpAcceptLang" | "fpHostname" | "fpMac" | "fpMachineId"
  | "fpUserAgent" | "fpWidth" | "fpHeight" | "fpDpr"
  | "syncUpstreamOnRegion" | "savingVmSettings" | "setSavingVmSettings" | "notify"
> & {
  activeProfile: ProfileView | null;
  refreshRuntime: (pid: string) => Promise<void>;
  updateProfileInState: (updated: ProfileView) => void;
};

export function useRegionActions({ probeResult, vmCpus, utcEightConfirmed, setUtcEightConfirmed, pendingUtc8, setPendingUtc8,
  tzStep, setTzStep, setCustomTzMode, vmMemoryMb, appleBridgeEnabled, fpTimezone, setFpTimezone,
  fpLocale, setFpLocale, fpAcceptLang, setFpAcceptLang, fpHostname, fpMac, fpMachineId, fpUserAgent,
  fpWidth, fpHeight, fpDpr, syncUpstreamOnRegion, savingVmSettings, setSavingVmSettings, notify,
  activeProfile, refreshRuntime, updateProfileInState, }: Props) {
  const handleSelectRegionPreset = (preset: RegionPreset) => {
    if (isUtcPlusEightTimezone(preset.timezone) && !utcEightConfirmed) {
      setPendingUtc8({
        label: preset.label,
        timezone: preset.timezone,
        locale: preset.locale,
        acceptLanguage: preset.acceptLanguage,
        countryCode: preset.countryCode,
        applyDirectly: false,
      });
      setTzStep(1);
      return;
    }
    setPendingUtc8(null);
    setTzStep(0);
    setCustomTzMode(false);
    setFpTimezone(preset.timezone);
    setFpLocale(preset.locale);
    setFpAcceptLang(preset.acceptLanguage);
    setUtcEightConfirmed(isUtcPlusEightTimezone(preset.timezone));
  };

  const handleSelectTimezoneOption = (val: string) => {
    if (val === "__custom__") {
      setCustomTzMode(true);
      return;
    }
    const found = ALL_TIMEZONE_OPTIONS.find((o) => o.timezone === val);
    if (!found) return;
    if (isUtcPlusEightTimezone(found.timezone) && !utcEightConfirmed) {
      setPendingUtc8({
        label: found.label,
        timezone: found.timezone,
        locale: found.locale,
        acceptLanguage: found.acceptLanguage,
        countryCode: found.countryCode,
        applyDirectly: false,
      });
      setTzStep(1);
      return;
    }
    setCustomTzMode(false);
    setPendingUtc8(null);
    setTzStep(0);
    setFpTimezone(found.timezone);
    setFpLocale(found.locale);
    setFpAcceptLang(found.acceptLanguage);
    setUtcEightConfirmed(isUtcPlusEightTimezone(found.timezone));
  };

  const handleApplyProbeRegion = async () => {
    if (!activeProfile) return;
    const tz = probeResult?.timezone ?? activeProfile.last_timezone;
    const cc = probeResult?.country_code ?? activeProfile.last_country_code;
    if (!tz && !cc) {
      notify("请先执行一次出口测速", true);
      return;
    }
    if (tz && isUtcPlusEightTimezone(tz) && !utcEightConfirmed) {
      setPendingUtc8({
        label: `${cc ? `${cc} · ` : ""}${tz}`,
        timezone: tz,
        countryCode: cc ?? undefined,
        applyDirectly: true,
      });
      setTzStep(1);
      return;
    }
    setSavingVmSettings(true);
    try {
      const updated = await invoke<ProfileView>("apply_region_fingerprint", {
        input: {
          profile_id: activeProfile.id,
          country_code: cc ?? null,
          timezone: tz ?? null,
          utc_plus_eight_confirmed: tz ? isUtcPlusEightTimezone(tz) : false,
          sync_upstream_lang: syncUpstreamOnRegion,
        },
      });
      updateProfileInState(updated);
      refreshRuntime(activeProfile.id);
      setTimeout(() => refreshRuntime(activeProfile.id), 2500);
      notify(`已按出口地区对齐指纹并立即生效：${updated.fingerprint.timezone}`);
    } catch (err) {
      notify(`套用失败: ${String(err)}`, true);
    } finally {
      setSavingVmSettings(false);
    }
  };

  const handleConfirmUtc8Step = async () => {
    if (!pendingUtc8 || !activeProfile) return;
    if (tzStep < 2) {
      setTzStep(2);
      return;
    }
    const target = pendingUtc8;
    setPendingUtc8(null);
    setTzStep(0);
    setUtcEightConfirmed(true);

    if (target.applyDirectly) {
      setSavingVmSettings(true);
      try {
        const updated = await invoke<ProfileView>("apply_region_fingerprint", {
          input: {
            profile_id: activeProfile.id,
            country_code: target.countryCode ?? null,
            timezone: target.timezone,
            utc_plus_eight_confirmed: true,
            sync_upstream_lang: syncUpstreamOnRegion,
          },
        });
        updateProfileInState(updated);
        refreshRuntime(activeProfile.id);
        setTimeout(() => refreshRuntime(activeProfile.id), 2500);
        notify(`已二次确认并立即生效 UTC+8 指纹（${updated.fingerprint.timezone}）`);
      } catch (err) {
        notify(`套用失败: ${String(err)}`, true);
      } finally {
        setSavingVmSettings(false);
      }
      return;
    }

    setFpTimezone(target.timezone);
    setCustomTzMode(
      !ALL_TIMEZONE_OPTIONS.some((o) => o.timezone === target.timezone),
    );
    if (target.locale) setFpLocale(target.locale);
    if (target.acceptLanguage) setFpAcceptLang(target.acceptLanguage);
    notify(`已二次确认 UTC+8（${target.timezone}），点击「保存设备指纹」立即生效`);
  };

  const handleRegenerateHardwareIds = async () => {
    if (!activeProfile) return;
    setSavingVmSettings(true);
    try {
      const updated = await invoke<ProfileView>(
        "regenerate_profile_fingerprint",
        { profileId: activeProfile.id },
      );
      updateProfileInState(updated);
      refreshRuntime(activeProfile.id);
      setTimeout(() => refreshRuntime(activeProfile.id), 2500);
      notify("已重新生成独立主机名、MAC 与 machine_id 并立即生效");
    } catch (err) {
      notify(`重置失败: ${String(err)}`, true);
    } finally {
      setSavingVmSettings(false);
    }
  };

  const handleSaveVmSettings = async () => {
    if (!activeProfile || savingVmSettings) return;
    const targetIsUtc8 = isUtcPlusEightTimezone(fpTimezone);
    if (targetIsUtc8 && !utcEightConfirmed) {
      setPendingUtc8({
        label: fpTimezone,
        timezone: fpTimezone,
        locale: fpLocale,
        acceptLanguage: fpAcceptLang,
        applyDirectly: false,
      });
      setTzStep(1);
      notify("切换到 UTC+8 时区前请先完成两次确认", true);
      return;
    }

    const fingerprint: DeviceFingerprintConfig = {
      timezone: fpTimezone.trim(),
      locale: fpLocale.trim(),
      accept_language: fpAcceptLang.trim(),
      hostname: fpHostname.trim(),
      mac_address: fpMac.trim(),
      machine_id: fpMachineId.trim(),
      user_agent: fpUserAgent.trim(),
      viewport_width: Number(fpWidth) || 1440,
      viewport_height: Number(fpHeight) || 900,
      device_scale_factor: Number(fpDpr) || 1,
    };

    setSavingVmSettings(true);
    try {
      const updated = await invoke<ProfileView>("update_vm_settings", {
        input: {
          profile_id: activeProfile.id,
          cpus: vmCpus,
          utc_plus_eight: targetIsUtc8,
          memory_mb: vmMemoryMb,
          apple_bridge_enabled: appleBridgeEnabled,
          fingerprint,
        },
      });
      updateProfileInState(updated);
      refreshRuntime(activeProfile.id);
      setTimeout(() => refreshRuntime(activeProfile.id), 2500);
      notify("设备指纹与虚拟机配置已保存并立即生效（无需手动重启）");
    } catch (err) {
      notify(`保存失败: ${String(err)}`, true);
    } finally {
      setSavingVmSettings(false);
    }
  };

  return {
    handleSelectRegionPreset, handleSelectTimezoneOption, handleApplyProbeRegion, handleConfirmUtc8Step,
    handleRegenerateHardwareIds, handleSaveVmSettings,
  };
}
