import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Activity,
  Cpu,
  Download,
  Fingerprint,
  FolderOpen,
  Globe,
  Hammer,
  KeyRound,
  Languages,
  Plus,
  RefreshCw,
  Save,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { TerminalPane } from "./components/TerminalPane";
import { VmBrowserModal } from "./components/VmBrowserModal";
import type {
  BaseImageStatus,
  BootstrapState,
  BridgeExecOutput,
  DeviceFingerprintConfig,
  ImageDownloadProgress,
  ProfileRuntimeStatus,
  ProfileView,
  ProxyProbeResult,
  TranslationMode,
  TranslationProviderKind,
} from "./types";

type DockTab = "proxy" | "translate" | "dirs" | "vm";

const MODE_LABELS: Record<TranslationMode, string> = {
  zh_only: "纯中文",
  bilingual: "双语对照",
  off: "关闭",
};

const UTC_PLUS_EIGHT_TZS = new Set([
  "asia/shanghai",
  "asia/chongqing",
  "asia/harbin",
  "asia/urumqi",
  "asia/hong_kong",
  "asia/macau",
  "asia/taipei",
  "asia/singapore",
  "asia/kuala_lumpur",
  "asia/manila",
  "asia/makassar",
  "asia/brunei",
  "asia/kuching",
  "asia/irkutsk",
  "asia/ulaanbaatar",
  "australia/perth",
  "etc/gmt-8",
  "prc",
  "hongkong",
  "singapore",
  "roc",
]);

function isUtcPlusEightTimezone(tz: string): boolean {
  return UTC_PLUS_EIGHT_TZS.has(tz.trim().toLowerCase());
}

interface RegionPreset {
  id: string;
  label: string;
  countryCode: string;
  timezone: string;
  locale: string;
  acceptLanguage: string;
  upstreamLang: string;
}

const REGION_PRESETS: RegionPreset[] = [
  {
    id: "us-east",
    label: "美东 (NY)",
    countryCode: "US",
    timezone: "America/New_York",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
    upstreamLang: "English",
  },
  {
    id: "us-west",
    label: "美西 (LA)",
    countryCode: "US",
    timezone: "America/Los_Angeles",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
    upstreamLang: "English",
  },
  {
    id: "jp",
    label: "日本 (东京)",
    countryCode: "JP",
    timezone: "Asia/Tokyo",
    locale: "ja_JP.UTF-8",
    acceptLanguage: "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7",
    upstreamLang: "Japanese",
  },
  {
    id: "kr",
    label: "韩国 (首尔)",
    countryCode: "KR",
    timezone: "Asia/Seoul",
    locale: "ko_KR.UTF-8",
    acceptLanguage: "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7",
    upstreamLang: "Korean",
  },
  {
    id: "gb",
    label: "英国 (伦敦)",
    countryCode: "GB",
    timezone: "Europe/London",
    locale: "en_GB.UTF-8",
    acceptLanguage: "en-GB,en;q=0.9",
    upstreamLang: "English",
  },
  {
    id: "de",
    label: "德国 (柏林)",
    countryCode: "DE",
    timezone: "Europe/Berlin",
    locale: "de_DE.UTF-8",
    acceptLanguage: "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7",
    upstreamLang: "English",
  },
  {
    id: "sg",
    label: "新加坡 (UTC+8)",
    countryCode: "SG",
    timezone: "Asia/Singapore",
    locale: "en_SG.UTF-8",
    acceptLanguage: "en-SG,en;q=0.9",
    upstreamLang: "English",
  },
  {
    id: "hk",
    label: "香港 (UTC+8)",
    countryCode: "HK",
    timezone: "Asia/Hong_Kong",
    locale: "zh_TW.UTF-8",
    acceptLanguage: "zh-HK,zh-TW;q=0.9,en-US;q=0.8,en;q=0.7",
    upstreamLang: "English",
  },
];

const VIEWPORT_PRESETS: Array<{ label: string; w: number; h: number }> = [
  { label: "1440×900 (默认笔记本)", w: 1440, h: 900 },
  { label: "1512×982 (MacBook Pro 14)", w: 1512, h: 982 },
  { label: "1920×1080 (Full HD)", w: 1920, h: 1080 },
  { label: "1366×768 (标准便携屏)", w: 1366, h: 768 },
];

interface PendingUtc8Target {
  label: string;
  timezone: string;
  locale?: string;
  acceptLanguage?: string;
  countryCode?: string;
  applyDirectly?: boolean;
}

export default function App() {
  const [boot, setBoot] = useState<BootstrapState | null>(null);
  const [activeId, setActiveId] = useState<string>("");
  const [runtime, setRuntime] = useState<ProfileRuntimeStatus | null>(null);
  const [activeTab, setActiveTab] = useState<DockTab>("vm");
  const [dockCollapsed, setDockCollapsed] = useState(true);
  const [selectedDir, setSelectedDir] = useState<string | null>(null);

  // Form state — Static Proxy
  const [proxyEnabled, setProxyEnabled] = useState(false);
  const [proxySpecInput, setProxySpecInput] = useState("");
  const [killSwitch, setKillSwitch] = useState(true);
  const [probeResult, setProbeResult] = useState<ProxyProbeResult | null>(null);
  const [probing, setProbing] = useState(false);

  // Form state — Translation
  const [transProvider, setTransProvider] =
    useState<TranslationProviderKind>("deepseek");
  const [transBaseUrl, setTransBaseUrl] = useState("https://api.deepseek.com/v1");
  const [transModel, setTransModel] = useState("deepseek-chat");
  const [upstreamLang, setUpstreamLang] = useState("English");
  const [transLang, setTransLang] = useState("zh-CN");
  const [transKeyInput, setTransKeyInput] = useState("");

  // Form state — VM, Device Fingerprint & Image & Bridge
  const [vmCpus, setVmCpus] = useState(4);
  const [utcEightConfirmed, setUtcEightConfirmed] = useState(false);
  const [pendingUtc8, setPendingUtc8] = useState<PendingUtc8Target | null>(null);
  const [tzStep, setTzStep] = useState(0);
  const [vmMemoryMb, setVmMemoryMb] = useState(4096);
  const [appleBridgeEnabled, setAppleBridgeEnabled] = useState(false);
  const [fpTimezone, setFpTimezone] = useState("America/New_York");
  const [fpLocale, setFpLocale] = useState("en_US.UTF-8");
  const [fpAcceptLang, setFpAcceptLang] = useState("en-US,en;q=0.9");
  const [fpHostname, setFpHostname] = useState("devbox-default");
  const [fpMac, setFpMac] = useState("");
  const [fpMachineId, setFpMachineId] = useState("");
  const [fpUserAgent, setFpUserAgent] = useState("");
  const [fpWidth, setFpWidth] = useState(1440);
  const [fpHeight, setFpHeight] = useState(900);
  const [fpDpr, setFpDpr] = useState(1);
  const [syncUpstreamOnRegion, setSyncUpstreamOnRegion] = useState(true);
  const [manifestUrl, setManifestUrl] = useState("");
  const [downloadProgress, setDownloadProgress] =
    useState<ImageDownloadProgress | null>(null);
  const [downloadingImage, setDownloadingImage] = useState(false);
  const [bridgeTestOutput, setBridgeTestOutput] =
    useState<BridgeExecOutput | null>(null);

  // Create Profile modal & Interactive VM Browser modal
  const [showCreateModal, setShowCreateModal] = useState(false);
  const [showVmBrowser, setShowVmBrowser] = useState(false);
  const [newProfileId, setNewProfileId] = useState("");
  const [newProfileName, setNewProfileName] = useState("");
  const [newProfileProxy, setNewProfileProxy] = useState("");
  const [newProfileKey, setNewProfileKey] = useState("");

  // Toast feedback
  const [toast, setToast] = useState<{ text: string; isError: boolean } | null>(
    null,
  );

  const notify = useCallback((text: string, isError = false) => {
    setToast({ text, isError });
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 4200);
    return () => clearTimeout(t);
  }, [toast]);

  const activeProfile: ProfileView | null = useMemo(() => {
    if (!boot) return null;
    return (
      boot.profiles.find((p) => p.id === activeId) ?? boot.profiles[0] ?? null
    );
  }, [boot, activeId]);

  const loadBootstrap = useCallback(async () => {
    try {
      const state = await invoke<BootstrapState>("get_bootstrap_state");
      setBoot(state);
      setManifestUrl((prev) => prev || state.base_image.default_manifest_url);
      setActiveId((prev) => {
        if (prev && state.profiles.some((p) => p.id === prev)) return prev;
        return state.active_profile_id ?? state.profiles[0]?.id ?? "";
      });
    } catch (err) {
      notify(`加载配置失败: ${String(err)}`, true);
    }
  }, [notify]);

  const refreshRuntime = useCallback(async (pid: string) => {
    if (!pid) return;
    try {
      const st = await invoke<ProfileRuntimeStatus>(
        "get_profile_runtime_status",
        { profileId: pid },
      );
      setRuntime(st);
    } catch {
      // Ignore transient refresh errors
    }
  }, []);

  useEffect(() => {
    loadBootstrap();
  }, [loadBootstrap]);

  // Sync forms when active profile changes
  useEffect(() => {
    if (!activeProfile) return;
    setProxyEnabled(activeProfile.static_proxy_enabled);
    setProxySpecInput("");
    setKillSwitch(activeProfile.kill_switch);
    setProbeResult(null);

    setTransProvider(activeProfile.translation_provider);
    setTransBaseUrl(activeProfile.translation_base_url);
    setTransModel(activeProfile.translation_model);
    setUpstreamLang(activeProfile.upstream_lang);
    setTransLang(activeProfile.translation_target_lang);
    setTransKeyInput("");

    setVmCpus(activeProfile.vm_cpus);
    setUtcEightConfirmed(
      activeProfile.utc_plus_eight ||
        isUtcPlusEightTimezone(activeProfile.fingerprint.timezone),
    );
    setPendingUtc8(null);
    setTzStep(0);
    setVmMemoryMb(activeProfile.vm_memory_mb);
    setAppleBridgeEnabled(activeProfile.apple_bridge_enabled);
    setFpTimezone(activeProfile.fingerprint.timezone);
    setFpLocale(activeProfile.fingerprint.locale);
    setFpAcceptLang(activeProfile.fingerprint.accept_language);
    setFpHostname(activeProfile.fingerprint.hostname);
    setFpMac(activeProfile.fingerprint.mac_address);
    setFpMachineId(activeProfile.fingerprint.machine_id);
    setFpUserAgent(activeProfile.fingerprint.user_agent);
    setFpWidth(activeProfile.fingerprint.viewport_width);
    setFpHeight(activeProfile.fingerprint.viewport_height);
    setFpDpr(activeProfile.fingerprint.device_scale_factor);
    setBridgeTestOutput(null);

    setSelectedDir((prev) => {
      if (prev && activeProfile.shared_dirs.includes(prev)) return prev;
      return activeProfile.shared_dirs[0] ?? null;
    });

    refreshRuntime(activeProfile.id);
    const interval = setInterval(() => refreshRuntime(activeProfile.id), 3500);
    return () => clearInterval(interval);
  }, [activeProfile, refreshRuntime]);

  // Listen to native macOS folder drag-and-drop & base image download progress
  useEffect(() => {
    let unlistenDrop: (() => void) | null = null;
    let unlistenImg: (() => void) | null = null;

    listen<{ paths?: string[] }>("tauri://drag-drop", async (ev) => {
      const paths = ev.payload?.paths ?? [];
      if (!activeId || paths.length === 0) return;
      for (const dirPath of paths) {
        try {
          const updated = await invoke<ProfileView>("add_project_dir", {
            profileId: activeId,
            dirPath,
          });
          setBoot((b) =>
            b
              ? {
                  ...b,
                  profiles: b.profiles.map((p) =>
                    p.id === updated.id ? updated : p,
                  ),
                }
              : b,
          );
          setSelectedDir(dirPath);
          notify(`已授权项目目录: ${dirPath}`);
        } catch (err) {
          notify(String(err), true);
        }
      }
    }).then((fn) => {
      unlistenDrop = fn;
    });

    listen<ImageDownloadProgress>("image-download-progress", (ev) => {
      setDownloadProgress(ev.payload);
    }).then((fn) => {
      unlistenImg = fn;
    });

    return () => {
      unlistenDrop?.();
      unlistenImg?.();
    };
  }, [activeId, notify]);

  const updateProfileInState = (updated: ProfileView) => {
    setBoot((b) =>
      b
        ? {
            ...b,
            profiles: b.profiles.map((p) =>
              p.id === updated.id ? updated : p,
            ),
          }
        : b,
    );
  };

  const handleSelectProfile = async (pid: string) => {
    setActiveId(pid);
    try {
      await invoke("set_active_profile", { profileId: pid });
      await loadBootstrap();
    } catch (err) {
      notify(`切换 Profile 失败: ${String(err)}`, true);
    }
  };

  const handleCreateProfile = async () => {
    const slug = newProfileId
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, "-");
    if (!slug) {
      notify("请输入有效的 Profile ID（小写字母、数字、- 或 _）", true);
      return;
    }
    try {
      const created = await invoke<ProfileView>("create_profile", {
        input: {
          id: slug,
          name: newProfileName.trim() || slug,
          mode: "zh_only",
          deepseek_key: newProfileKey.trim() || null,
          static_proxy_spec: newProfileProxy.trim() || null,
        },
      });
      setShowCreateModal(false);
      setNewProfileId("");
      setNewProfileName("");
      setNewProfileProxy("");
      setNewProfileKey("");
      await loadBootstrap();
      setActiveId(created.id);
      notify(`已创建隔离 Profile「${created.name}」(${created.local_base_url})`);
    } catch (err) {
      notify(`创建失败: ${String(err)}`, true);
    }
  };

  const handleDeleteProfile = async (pid: string) => {
    if (!boot || boot.profiles.length <= 1) {
      notify("至少保留一个 Profile", true);
      return;
    }
    try {
      await invoke("delete_profile", { profileId: pid });
      notify(`已删除 Profile「${pid}」及其隔离缓存`);
      await loadBootstrap();
    } catch (err) {
      notify(`删除失败: ${String(err)}`, true);
    }
  };

  const handleHotSwitchMode = async (mode: TranslationMode) => {
    if (!activeProfile) return;
    try {
      await invoke("set_translation_mode", {
        profileId: activeProfile.id,
        mode,
      });
      updateProfileInState({ ...activeProfile, translation_mode: mode });
      refreshRuntime(activeProfile.id);
      notify(`已实时切换翻译模式：${MODE_LABELS[mode]}（无需重启终端）`);
    } catch (err) {
      notify(`切换模式失败: ${String(err)}`, true);
    }
  };

  const handleSaveTranslation = async () => {
    if (!activeProfile) return;
    try {
      const updated = await invoke<ProfileView>("save_translation_settings", {
        input: {
          profile_id: activeProfile.id,
          mode: activeProfile.translation_mode,
          provider: transProvider,
          base_url: transBaseUrl,
          model: transModel,
          upstream_lang: upstreamLang,
          target_lang: transLang,
          api_key: transKeyInput.trim() ? transKeyInput.trim() : null,
        },
      });
      updateProfileInState(updated);
      setTransKeyInput("");
      notify("翻译配置已保存（API Key 已加密存入 macOS Keychain）");
    } catch (err) {
      notify(`保存失败: ${String(err)}`, true);
    }
  };

  const handleSaveProxy = async () => {
    if (!activeProfile) return;
    try {
      const updated = await invoke<ProfileView>("save_static_proxy_settings", {
        input: {
          profile_id: activeProfile.id,
          enabled: proxyEnabled,
          raw_spec: proxySpecInput.trim() ? proxySpecInput.trim() : null,
          kill_switch: killSwitch,
        },
      });
      updateProfileInState(updated);
      setProxySpecInput("");
      notify("静态住宅代理与 Kill Switch 已更新并热重载");
    } catch (err) {
      notify(`代理格式或保存失败: ${String(err)}`, true);
    }
  };

  const handleProbeProxy = async () => {
    if (!activeProfile) return;
    setProbing(true);
    try {
      const res = await invoke<ProxyProbeResult>("probe_profile_proxy", {
        profileId: activeProfile.id,
      });
      setProbeResult(res);
      await loadBootstrap();
      if (res.ok) {
        notify(
          `测速通过：${res.exit_ip ?? "-"} (${res.country ?? "-"} / ${res.timezone ?? "-"}) · ${res.latency_ms}ms`,
        );
      } else {
        notify(`自检未通过: ${res.error ?? "代理不可达"}`, true);
      }
    } catch (err) {
      notify(`测速失败: ${String(err)}`, true);
    } finally {
      setProbing(false);
    }
  };

  const handlePickProjectDir = async () => {
    if (!activeProfile) return;
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "选择授权给 Claude Code 的本机项目目录",
      });
      if (typeof picked === "string" && picked) {
        const updated = await invoke<ProfileView>("add_project_dir", {
          profileId: activeProfile.id,
          dirPath: picked,
        });
        updateProfileInState(updated);
        setSelectedDir(picked);
        notify(`已授权目录: ${picked}`);
      }
    } catch (err) {
      notify(`添加目录失败: ${String(err)}`, true);
    }
  };

  const handleRemoveDir = async (dirPath: string) => {
    if (!activeProfile) return;
    try {
      const updated = await invoke<ProfileView>("remove_project_dir", {
        profileId: activeProfile.id,
        dirPath,
      });
      updateProfileInState(updated);
      if (selectedDir === dirPath) {
        setSelectedDir(updated.shared_dirs[0] ?? null);
      }
    } catch (err) {
      notify(String(err), true);
    }
  };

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
    setFpTimezone(preset.timezone);
    setFpLocale(preset.locale);
    setFpAcceptLang(preset.acceptLanguage);
    setUtcEightConfirmed(isUtcPlusEightTimezone(preset.timezone));
    notify(`已填充「${preset.label}」指纹参数，点击下方「保存 VM 与设备指纹」生效`);
  };

  const handleApplyProbeRegion = async () => {
    if (!activeProfile) return;
    const tz = probeResult?.timezone ?? activeProfile.last_timezone;
    const cc = probeResult?.country_code ?? activeProfile.last_country_code;
    if (!tz && !cc) {
      notify("请先执行一次出口测速获取地区信息", true);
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
      notify(
        `已按出口地区对齐指纹：${updated.fingerprint.timezone} / ${updated.fingerprint.locale}${syncUpstreamOnRegion ? `（上行语言：${updated.upstream_lang}）` : ""}`,
      );
    } catch (err) {
      notify(`套用出口指纹失败: ${String(err)}`, true);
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
        notify(`已二次确认并套用 UTC+8 地区指纹（${updated.fingerprint.timezone}）`);
      } catch (err) {
        notify(`套用失败: ${String(err)}`, true);
      }
      return;
    }

    setFpTimezone(target.timezone);
    if (target.locale) setFpLocale(target.locale);
    if (target.acceptLanguage) setFpAcceptLang(target.acceptLanguage);
    notify(`已二次确认 UTC+8 时区（${target.timezone}），点击「保存 VM 与设备指纹」写入配置`);
  };

  const handleRegenerateHardwareIds = async () => {
    if (!activeProfile) return;
    try {
      const updated = await invoke<ProfileView>(
        "regenerate_profile_fingerprint",
        { profileId: activeProfile.id },
      );
      updateProfileInState(updated);
      notify("已重新生成独立主机名、随机单播 MAC 与 machine_id（重启隔离 VM 生效）");
    } catch (err) {
      notify(`重新生成硬件指纹失败: ${String(err)}`, true);
    }
  };

  const handleSaveVmSettings = async () => {
    if (!activeProfile) return;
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
      notify("切换到 UTC+8 时区前，请先点击下方确认按钮完成两次确认", true);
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
      notify("VM 与设备指纹参数已保存（重启隔离 VM 后生效，内置浏览器重连即生效）");
    } catch (err) {
      notify(`保存 VM 与指纹设置失败: ${String(err)}`, true);
    }
  };

  const handleStartVm = async () => {
    if (!activeProfile) return;
    try {
      await invoke("start_profile_vm", { profileId: activeProfile.id });
      refreshRuntime(activeProfile.id);
      notify(`Profile「${activeProfile.name}」原生隔离虚拟机已启动`);
    } catch (err) {
      notify(`启动 VM 失败: ${String(err)}`, true);
    }
  };

  const handleStopVm = async () => {
    if (!activeProfile) return;
    try {
      await invoke("stop_profile_vm", { profileId: activeProfile.id });
      refreshRuntime(activeProfile.id);
      notify("隔离虚拟机已安全关闭");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleDownloadBaseImage = async () => {
    setDownloadingImage(true);
    setDownloadProgress(null);
    try {
      const status = await invoke<BaseImageStatus>("download_base_image", {
        manifestUrl: manifestUrl.trim() || null,
      });
      setBoot((b) => (b ? { ...b, base_image: status } : b));
      notify("Debian arm64 基础镜像下载并通过完整性校验");
    } catch (err) {
      notify(`镜像拉取失败: ${String(err)}`, true);
    } finally {
      setDownloadingImage(false);
    }
  };

  const handleTestAppleBridge = async () => {
    if (!activeProfile) return;
    try {
      const out = await invoke<BridgeExecOutput>("test_apple_bridge", {
        profileId: activeProfile.id,
      });
      setBridgeTestOutput(out);
      notify("Apple 白名单桥接验证成功（swift --version 已返回）");
    } catch (err) {
      notify(`Apple 桥接测试失败: ${String(err)}`, true);
    }
  };

  const handleOpenVmBrowser = () => {
    setShowVmBrowser(true);
  };

  if (!boot || !activeProfile) {
    return (
      <div className="h-full w-full flex items-center justify-center bg-[#0b0d12] text-zinc-400 text-sm">
        正在初始化 ClauDaddy 核心引擎...
      </div>
    );
  }

  return (
    <div className="h-full w-full flex flex-col bg-[#0b0d12] text-[#e6e9f0] select-none">
      {/* macOS Overlay Titlebar */}
      <header className="titlebar-drag h-11 shrink-0 flex items-center justify-between pl-20 pr-4 bg-[#10131b] border-b border-white/[0.07]">
        <div className="flex items-center gap-3 min-w-0">
          <span className="text-sm font-semibold tracking-tight text-white">
            ClauDaddy
          </span>
          <span className="text-[11px] font-mono text-zinc-500">
            v{boot.app_version} · {boot.host_os}/{boot.host_arch}
          </span>
          <span className="h-3.5 w-px bg-white/10" />
          <span className="text-xs text-zinc-300 truncate">
            {activeProfile.name}
          </span>
          <span
            className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10px] font-medium ${
              activeProfile.static_proxy_enabled
                ? "bg-emerald-500/15 text-emerald-300 border border-emerald-500/25"
                : "bg-amber-500/15 text-amber-300 border border-amber-500/25"
            }`}
          >
            {activeProfile.static_proxy_enabled ? (
              <>
                <ShieldCheck className="w-3 h-3" />
                静态 IP {activeProfile.kill_switch ? "+ Kill Switch" : ""}
              </>
            ) : (
              <>
                <ShieldAlert className="w-3 h-3" />
                本机直连（未设静态 IP）
              </>
            )}
          </span>
        </div>

        <button aria-expanded={!dockCollapsed} aria-controls="workspace-settings"
          className="titlebar-no-drag rounded-md bg-white/10 px-3 py-1 text-xs"
          onClick={() => setDockCollapsed(value => !value)}>
          {dockCollapsed ? "设置" : "返回终端"}
        </button>
      </header>

      {/* Main Layout: Sidebar + Right Workspace */}
      <div className="flex-1 min-h-0 flex">
        {/* Left Sidebar — Multi-Profile Isolation */}
        {!dockCollapsed && <aside className="w-56 shrink-0 flex flex-col bg-[#0e1118] border-r border-white/[0.07]">
          <div className="flex items-center justify-between px-3 py-2.5 border-b border-white/[0.06]">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
              隔离 Profiles
            </span>
            <button
              onClick={() => setShowCreateModal(true)}
              className="inline-flex items-center gap-1 rounded-md bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-300 px-2 py-0.5 text-xs font-medium transition cursor-pointer"
            >
              <Plus className="w-3 h-3" />
              新建
            </button>
          </div>

          <div className="flex-1 overflow-y-auto p-2 space-y-1">
            {boot.profiles.map((p) => {
              const selected = p.id === activeProfile.id;
              return (
                <div
                  key={p.id}
                  onClick={() => handleSelectProfile(p.id)}
                  className={`group flex items-center justify-between rounded-lg px-2.5 py-2 cursor-pointer transition ${
                    selected
                      ? "bg-indigo-500/15 border border-indigo-400/30 text-white"
                      : "border border-transparent hover:bg-white/[0.04] text-zinc-300"
                  }`}
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5">
                      <span
                        className={`h-2 w-2 rounded-full shrink-0 ${
                          p.proxy_running ? "bg-emerald-400" : "bg-zinc-600"
                        }`}
                      />
                      <span className="text-xs font-medium truncate">
                        {p.name}
                      </span>
                    </div>
                    <div className="mt-1 flex items-center gap-1.5 text-[10px] font-mono text-zinc-400">
                      <span>:{p.proxy_port}</span>
                      <span>·</span>
                      <span>{MODE_LABELS[p.translation_mode]}</span>
                      {p.static_proxy_enabled && (
                        <Shield className="w-2.5 h-2.5 text-emerald-400" />
                      )}
                    </div>
                  </div>
                  {boot.profiles.length > 1 && (
                    <button
                      onClick={(e) => {
                        e.stopPropagation();
                        handleDeleteProfile(p.id);
                      }}
                      title="删除此 Profile"
                      className="opacity-0 group-hover:opacity-100 p-1 text-zinc-500 hover:text-rose-400 transition cursor-pointer"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  )}
                </div>
              );
            })}
          </div>

          {/* Hardware & Native Engine Status Footer */}
          <div className="p-3 border-t border-white/[0.06] bg-[#0b0e14] space-y-1.5 text-[11px]">
            <div className="flex items-center justify-between">
              <span className="text-zinc-500">虚拟化引擎</span>
              <span
                className={
                  boot.vz_capabilities?.supported
                    ? "text-emerald-400 font-medium"
                    : "text-amber-400"
                }
              >
                {boot.vz_capabilities?.supported
                  ? "Virtualization.framework"
                  : "未检测"}
              </span>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-zinc-500">基础镜像</span>
              <span
                className={
                  boot.base_image.ready ? "text-emerald-400" : "text-zinc-400"
                }
              >
                {boot.base_image.ready
                  ? `就绪 (${boot.base_image.installed_version ?? "local"})`
                  : "待下载"}
              </span>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-zinc-500">本机 Claude</span>
              <span className="text-zinc-300 font-mono truncate max-w-[110px]">
                {boot.local_claude_version ?? "未安装"}
              </span>
            </div>
          </div>
        </aside>}

        {/* Right Main Workspace: 4-Module Control Dock + Embedded Original Terminal */}
        <main className="flex-1 min-w-0 flex flex-col">
          {!dockCollapsed && (
            <section id="workspace-settings" aria-label="设置" className="min-h-0 overflow-auto flex-1 bg-[#12151e] border-b border-white/[0.07]">
              {/* 4 Minimal Module Tabs */}
              <div className="flex items-center gap-1 px-4 pt-2.5 border-b border-white/[0.06]">
                {[
                  {
                    id: "translate" as DockTab,
                    label: "双向流式翻译",
                    icon: Languages,
                  },
                  {
                    id: "proxy" as DockTab,
                    label: "静态住宅 IP & 自检",
                    icon: ShieldCheck,
                  },
                  {
                    id: "dirs" as DockTab,
                    label: `项目目录 (${activeProfile.shared_dirs.length})`,
                    icon: FolderOpen,
                  },
                  {
                    id: "vm" as DockTab,
                    label: "虚拟机与浏览器 MCP",
                    icon: Cpu,
                  },
                ].map((tab) => {
                  const Icon = tab.icon;
                  const active = activeTab === tab.id;
                  return (
                    <button
                      key={tab.id}
                      onClick={() => setActiveTab(tab.id)}
                      className={`inline-flex items-center gap-1.5 px-3 py-2 text-xs font-medium border-b-2 transition cursor-pointer ${
                        active
                          ? "border-indigo-400 text-white"
                          : "border-transparent text-zinc-400 hover:text-zinc-200"
                      }`}
                    >
                      <Icon className="w-3.5 h-3.5" />
                      {tab.label}
                    </button>
                  );
                })}
              </div>

              {/* Active Module Body */}
              <div className="p-4  select-text">
                {activeTab === "translate" && (<>         {/* Live 3-way Translation Mode Hot Switcher */}
        <div className="titlebar-no-drag flex items-center gap-2">
          <div className="inline-flex rounded-lg bg-[#090b10] p-0.5 border border-white/[0.08]">
            {(["zh_only", "bilingual", "off"] as TranslationMode[]).map(
              (mode) => (
                <button
                  key={mode}
                  onClick={() => handleHotSwitchMode(mode)}
                  className={`px-2.5 py-1 rounded-md text-xs font-medium transition cursor-pointer ${
                    activeProfile.translation_mode === mode
                      ? "bg-indigo-500 text-white shadow-sm"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  {MODE_LABELS[mode]}
                </button>
              ),
            )}
          </div>

        </div>
                  <div className="grid grid-cols-12 gap-4 items-start">
                    <div className="col-span-8 space-y-3">
                      <div className="grid grid-cols-3 gap-2.5">
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            翻译引擎（宿主机直连）
                          </label>
                          <select
                            value={transProvider}
                            onChange={(e) => {
                              const val = e.target
                                .value as TranslationProviderKind;
                              setTransProvider(val);
                              if (val === "deepseek") {
                                setTransBaseUrl("https://api.deepseek.com/v1");
                                setTransModel("deepseek-chat");
                              }
                            }}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none focus:border-indigo-400"
                          >
                            <option value="deepseek">DeepSeek（默认推荐）</option>
                            <option value="open_ai_compatible">
                              自定义 OpenAI 兼容
                            </option>
                          </select>
                        </div>
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            Model
                          </label>
                          <input
                            value={transModel}
                            onChange={(e) => setTransModel(e.target.value)}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
                          />
                        </div>
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            发给 Claude 的语言
                          </label>
                          <select
                            value={upstreamLang}
                            onChange={(e) => setUpstreamLang(e.target.value)}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none focus:border-indigo-400"
                          >
                            <option value="English">英语 (English)</option>
                            <option value="Japanese">日语 (Japanese)</option>
                            <option value="Korean">韩语 (Korean)</option>
                          </select>
                        </div>
                      </div>

                      <div className="grid grid-cols-3 gap-2.5">
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            回复显示语言
                          </label>
                          <input
                            value={transLang}
                            onChange={(e) => setTransLang(e.target.value)}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
                          />
                        </div>
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            API Base URL
                          </label>
                          <input
                            value={transBaseUrl}
                            onChange={(e) => setTransBaseUrl(e.target.value)}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
                          />
                        </div>
                        <div>
                          <label className="flex items-center justify-between text-[11px] text-zinc-400 mb-1">
                            <span className="inline-flex items-center gap-1">
                              <KeyRound className="w-3 h-3 text-emerald-400" />
                              API Key (Keychain)
                            </span>
                            {activeProfile.translator_key_preview && (
                              <span className="font-mono text-emerald-400 text-[10px]">
                                {activeProfile.translator_key_preview}
                              </span>
                            )}
                          </label>
                          <input
                            type="password"
                            placeholder={
                              activeProfile.has_translator_key
                                ? "留空保持当前密钥"
                                : "DeepSeek Key (sk-...)"
                            }
                            value={transKeyInput}
                            onChange={(e) => setTransKeyInput(e.target.value)}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
                          />
                        </div>
                      </div>

                      <div className="flex items-center justify-between">
                        <span className="text-[11px] text-zinc-400">
                          代码块、`tool_use`、`thinking` 与系统标签零延迟原样透传；翻译请求宿主机直连不耗静态 IP。
                        </span>
                        <button
                          onClick={handleSaveTranslation}
                          className="rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-3.5 py-1.5 text-xs font-medium transition cursor-pointer"
                        >
                          保存并热应用
                        </button>
                      </div>
                    </div>

                    {/* Live Proxy & Cache Metrics Card */}
                    <div className="col-span-4 rounded-lg bg-[#0b0d12] border border-white/[0.07] p-3 space-y-2">
                      <div className="flex items-center justify-between text-xs">
                        <span className="font-medium text-zinc-200">
                          实时代理指标
                        </span>
                        <span className="font-mono text-[11px] text-emerald-400">
                          {runtime?.proxy_running ? "运行中" : "已停止"}
                        </span>
                      </div>
                      <div className="grid grid-cols-2 gap-2 text-[11px]">
                        <MetricPill
                          label="API Key / OAuth"
                          value={`${runtime?.metrics.api_key_requests ?? 0} / ${runtime?.metrics.oauth_requests ?? 0}`}
                        />
                        <MetricPill
                          label="缓存条目 / 命中"
                          value={`${runtime?.cache.translation_entries ?? 0} / ${runtime?.cache.total_hits ?? 0}`}
                        />
                        <MetricPill
                          label="英文无损还原"
                          value={`${runtime?.metrics.roundtrip_restores ?? 0}`}
                        />
                        <MetricPill
                          label="翻译调用 / 降级"
                          value={`${runtime?.metrics.translator_calls ?? 0} / ${runtime?.metrics.translator_fallbacks ?? 0}`}
                        />
                      </div>
                    </div>
                  </div>
                </>)}

                {activeTab === "proxy" && (
                  <div className="grid grid-cols-12 gap-4 items-start">
                    <div className="col-span-7 space-y-3">
                      <div className="flex items-center justify-between">
                        <label className="inline-flex items-center gap-2 text-xs text-zinc-200 cursor-pointer">
                          <input
                            type="checkbox"
                            checked={proxyEnabled}
                            onChange={(e) => setProxyEnabled(e.target.checked)}
                            className="rounded accent-indigo-500"
                          />
                          启用静态住宅 IP 代理（接管 100% Claude 与 VM 流量）
                        </label>
                        <label className="inline-flex items-center gap-2 text-xs text-emerald-300 cursor-pointer">
                          <input
                            type="checkbox"
                            checked={killSwitch}
                            onChange={(e) => setKillSwitch(e.target.checked)}
                            className="rounded accent-emerald-500"
                          />
                          Kill Switch 断线即断网
                        </label>
                      </div>

                      <div>
                        <label className="flex items-center justify-between text-[11px] text-zinc-400 mb-1">
                          <span>
                            代理地址（支持直接粘贴 host:port:user:pass / socks5:// / http://）
                          </span>
                          {activeProfile.static_proxy_preview && (
                            <span className="font-mono text-emerald-400 text-[10px]">
                              {activeProfile.static_proxy_preview}
                            </span>
                          )}
                        </label>
                        <input
                          type="password"
                          placeholder={
                            activeProfile.static_proxy_preview
                              ? "留空保持当前 Keychain 代理凭据不变"
                              : "例如: 203.0.113.10:1080:user:pass 或 socks5://user:pass@host:1080"
                          }
                          value={proxySpecInput}
                          onChange={(e) => setProxySpecInput(e.target.value)}
                          className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1.5 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
                        />
                      </div>

                      <div className="flex items-center gap-2">
                        <button
                          onClick={handleSaveProxy}
                          className="rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-3.5 py-1.5 text-xs font-medium transition cursor-pointer"
                        >
                          保存代理配置
                        </button>
                        <button
                          onClick={handleProbeProxy}
                          disabled={probing}
                          className="inline-flex items-center gap-1.5 rounded-md bg-emerald-500/20 hover:bg-emerald-500/30 text-emerald-300 border border-emerald-500/30 px-3 py-1.5 text-xs font-medium transition cursor-pointer disabled:opacity-50"
                        >
                          <Activity className="w-3.5 h-3.5" />
                          {probing ? "正在测速自检..." : "一键测速与出口自检"}
                        </button>
                      </div>
                    </div>

                    {/* Local Zero-Telemetry Health Lamp */}
                    <div className="col-span-5 rounded-lg bg-[#0b0d12] border border-white/[0.07] p-3 space-y-2 text-xs">
                      <div className="flex items-center justify-between">
                        <span className="font-medium text-zinc-200">
                          纯本地出口健康灯（零遥测）
                        </span>
                        <span
                          className={`inline-flex items-center gap-1 text-[11px] font-mono ${
                            probeResult
                              ? probeResult.ok
                                ? "text-emerald-400"
                                : "text-rose-400"
                              : "text-zinc-400"
                          }`}
                        >
                          {probeResult
                            ? probeResult.ok
                              ? `正常 · ${probeResult.latency_ms}ms`
                              : "异常"
                            : "待测速"}
                        </span>
                      </div>
                      <div className="space-y-1 text-[11px] font-mono text-zinc-300">
                        <div>
                          出口 IP：
                          {probeResult?.exit_ip ??
                            activeProfile.last_exit_ip ??
                            "—"}
                        </div>
                        <div>
                          国家/地区：
                          {probeResult?.country
                            ? `${probeResult.country} (${probeResult.country_code ?? ""})`
                            : activeProfile.last_country_code ?? "—"}
                        </div>
                        <div>
                          出口所在地时区：
                          {probeResult?.timezone ??
                            activeProfile.last_timezone ??
                            "—"}
                        </div>
                        <div>
                          当前已应用指纹时区：
                          <span className="text-indigo-300">
                            {activeProfile.fingerprint.timezone}
                          </span>
                        </div>
                        {probeResult?.error && (
                          <div className="text-rose-400 break-all">
                            {probeResult.error}
                          </div>
                        )}
                      </div>

                      {(probeResult?.timezone || activeProfile.last_timezone) && (
                        <div className="pt-2 border-t border-white/[0.06] space-y-2">
                          <label className="inline-flex items-center gap-1.5 text-[11px] text-zinc-400 cursor-pointer">
                            <input
                              type="checkbox"
                              checked={syncUpstreamOnRegion}
                              onChange={(e) =>
                                setSyncUpstreamOnRegion(e.target.checked)
                              }
                              className="rounded accent-indigo-500"
                            />
                            同时同步发给 Claude 的语言（JP→日语 / KR→韩语 / 其他→英语）
                          </label>
                          <div className="flex flex-wrap items-center gap-2">
                            <button
                              type="button"
                              onClick={handleApplyProbeRegion}
                              className="inline-flex items-center gap-1.5 rounded-md bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-200 border border-indigo-400/35 px-2.5 py-1 text-[11px] font-medium cursor-pointer"
                            >
                              <Fingerprint className="w-3.5 h-3.5" />
                              按测速出口套用推荐指纹
                            </button>
                          </div>
                          {pendingUtc8 && pendingUtc8.applyDirectly && (
                            <div className="rounded-md bg-amber-500/10 border border-amber-500/35 p-2 space-y-1.5 text-[11px]">
                              <div className="text-amber-200">
                                检测到出口时区为 UTC+8（{pendingUtc8.label}），请确认是否套用：
                              </div>
                              <div className="flex items-center gap-2">
                                <button
                                  type="button"
                                  onClick={handleConfirmUtc8Step}
                                  className="rounded bg-amber-500 hover:bg-amber-400 text-zinc-950 font-medium px-2.5 py-0.5 cursor-pointer"
                                >
                                  {tzStep === 1
                                    ? "确认切换至 UTC+8（1/2）"
                                    : "再次确认生效（2/2）"}
                                </button>
                                <button
                                  type="button"
                                  onClick={() => {
                                    setPendingUtc8(null);
                                    setTzStep(0);
                                  }}
                                  className="rounded bg-white/[0.07] hover:bg-white/[0.12] text-zinc-300 px-2 py-0.5 cursor-pointer"
                                >
                                  取消
                                </button>
                              </div>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </div>
                )}

                {activeTab === "dirs" && (
                  <div className="space-y-3">
                    <div className="flex items-center justify-between">
                      <span className="text-xs text-zinc-400">
                        仅暴露已授权文件夹（支持直接将 Finder 文件夹拖入窗口，点击选中后终端自动 cd 进入）：
                      </span>
                      <button
                        onClick={handlePickProjectDir}
                        className="inline-flex items-center gap-1.5 rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-3 py-1.5 text-xs font-medium transition cursor-pointer"
                      >
                        <FolderOpen className="w-3.5 h-3.5" />
                        选择项目文件夹
                      </button>
                    </div>

                    {activeProfile.shared_dirs.length === 0 ? (
                      <div className="rounded-lg border border-dashed border-white/15 bg-[#0b0d12] p-5 text-center text-xs text-zinc-400">
                        尚未添加项目目录。点击右上角选择文件夹，或直接从 Finder 拖入窗口即可授权。
                      </div>
                    ) : (
                      <div className="grid grid-cols-2 gap-2">
                        {activeProfile.shared_dirs.map((dir) => {
                          const isSel = selectedDir === dir;
                          return (
                            <div
                              key={dir}
                              onClick={() => setSelectedDir(dir)}
                              className={`flex items-center justify-between rounded-lg px-3 py-2 border cursor-pointer transition ${
                                isSel
                                  ? "bg-indigo-500/15 border-indigo-400/40 text-white"
                                  : "bg-[#0b0d12] border-white/[0.08] text-zinc-300 hover:border-white/20"
                              }`}
                            >
                              <div className="min-w-0">
                                <div className="text-xs font-medium truncate">
                                  {dir.split("/").filter(Boolean).pop() ?? dir}
                                </div>
                                <div className="text-[10px] font-mono text-zinc-400 truncate">
                                  {dir}
                                </div>
                              </div>
                              <button
                                onClick={(e) => {
                                  e.stopPropagation();
                                  handleRemoveDir(dir);
                                }}
                                className="p-1 text-zinc-500 hover:text-rose-400 cursor-pointer"
                                title="移除目录授权"
                              >
                                <X className="w-3.5 h-3.5" />
                              </button>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}

                {activeTab === "vm" && (
                  <div className="grid grid-cols-12 gap-4">
                    {/* Native VM + Base Image Onboarding */}
                    <div className="col-span-7 space-y-3">
                      <div className="flex items-center justify-between">
                        <div className="flex items-center gap-2">
                          <span className="text-xs font-medium text-zinc-200">
                            macOS 原生隔离虚拟机（Virtualization.framework + APFS CoW）
                          </span>
                          <span className="rounded bg-white/[0.06] px-1.5 py-0.5 text-[10px] font-mono text-zinc-300">
                            {runtime?.vm.state ?? "not_provisioned"}
                          </span>
                        </div>
                        <div className="flex items-center gap-1.5">
                          <button
                            onClick={handleStartVm}
                            className="rounded-md bg-emerald-600 hover:bg-emerald-500 text-white px-2.5 py-1 text-xs font-medium cursor-pointer"
                          >
                            启动隔离 VM
                          </button>
                          <button
                            onClick={handleStopVm}
                            className="rounded-md bg-white/[0.07] hover:bg-white/[0.12] text-zinc-200 px-2.5 py-1 text-xs cursor-pointer"
                          >
                            停止
                          </button>
                        </div>
                      </div>

                      <div className="grid grid-cols-2 gap-2.5">
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
                            vCPU 核心数
                          </label>
                          <input
                            type="number"
                            min={1}
                            max={boot.vz_capabilities?.max_cpus ?? 16}
                            value={vmCpus}
                            onChange={(e) => setVmCpus(Number(e.target.value))}
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1 text-xs font-mono text-zinc-100"
                          />
                        </div>
                        <div>
                          <label className="block text-[11px] text-zinc-400 mb-1">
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
                            className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-2.5 py-1 text-xs font-mono text-zinc-100"
                          />
                        </div>
                      </div>

                      {/* Per-Profile Device Fingerprint & Region Alignment */}
                      <div className="rounded-lg bg-[#0b0d12] border border-white/[0.08] p-3 space-y-2.5">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5 text-xs font-medium text-zinc-100">
                            <Fingerprint className="w-3.5 h-3.5 text-indigo-400" />
                            <span>设备指纹与地区参数（重启 VM 生效 · 浏览器重连即生效）</span>
                          </div>
                          <button
                            type="button"
                            onClick={handleRegenerateHardwareIds}
                            className="inline-flex items-center gap-1 rounded bg-white/[0.07] hover:bg-white/[0.13] text-zinc-200 px-2 py-0.5 text-[11px] cursor-pointer shrink-0"
                            title="为当前 Profile 重新生成独立主机名、随机本地单播 MAC 与 machine_id"
                          >
                            <RefreshCw className="w-3 h-3" />
                            重置硬件指纹
                          </button>
                        </div>

                        {/* Region Quick Presets */}
                        <div className="flex flex-wrap gap-1.5">
                          {REGION_PRESETS.map((preset) => {
                            const active = fpTimezone === preset.timezone;
                            const isU8 = isUtcPlusEightTimezone(preset.timezone);
                            return (
                              <button
                                key={preset.id}
                                type="button"
                                onClick={() => handleSelectRegionPreset(preset)}
                                className={`rounded-md px-2 py-0.5 text-[11px] transition cursor-pointer border ${
                                  active
                                    ? "bg-indigo-500/25 border-indigo-400/50 text-white"
                                    : isU8
                                      ? "bg-amber-500/10 border-amber-500/25 text-amber-200 hover:bg-amber-500/20"
                                      : "bg-white/[0.04] border-white/[0.08] text-zinc-300 hover:bg-white/[0.09]"
                                }`}
                              >
                                {preset.label}
                              </button>
                            );
                          })}
                        </div>

                        {/* Two-step UTC+8 Confirmation Guard */}
                        {pendingUtc8 && !pendingUtc8.applyDirectly && (
                          <div className="rounded-md bg-amber-500/10 border border-amber-500/35 px-2.5 py-2 flex flex-wrap items-center justify-between gap-2 text-[11px]">
                            <span className="text-amber-200">
                              目标时区 <code>{pendingUtc8.timezone}</code> 属于 UTC+8，切换前需两次确认：
                            </span>
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                onClick={handleConfirmUtc8Step}
                                className="rounded bg-amber-500 hover:bg-amber-400 text-zinc-950 font-medium px-2.5 py-0.5 cursor-pointer"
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
                                className="rounded bg-white/[0.08] hover:bg-white/[0.14] text-zinc-200 px-2 py-0.5 cursor-pointer"
                              >
                                取消
                              </button>
                            </div>
                          </div>
                        )}

                        <div className="grid grid-cols-3 gap-2">
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              IANA 时区
                            </label>
                            <input
                              value={fpTimezone}
                              onChange={(e) => {
                                const val = e.target.value;
                                setFpTimezone(val);
                                if (!isUtcPlusEightTimezone(val)) {
                                  setUtcEightConfirmed(false);
                                  setPendingUtc8(null);
                                  setTzStep(0);
                                }
                              }}
                              placeholder="America/New_York"
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-100"
                            />
                          </div>
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              系统 Locale
                            </label>
                            <input
                              value={fpLocale}
                              onChange={(e) => setFpLocale(e.target.value)}
                              placeholder="en_US.UTF-8"
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-100"
                            />
                          </div>
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              Accept-Language
                            </label>
                            <input
                              value={fpAcceptLang}
                              onChange={(e) => setFpAcceptLang(e.target.value)}
                              placeholder="en-US,en;q=0.9"
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-100"
                            />
                          </div>
                        </div>

                        <div className="grid grid-cols-3 gap-2">
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              VM 主机名 (hostname)
                            </label>
                            <input
                              value={fpHostname}
                              onChange={(e) => setFpHostname(e.target.value)}
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-100"
                            />
                          </div>
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              Virtio 网卡 MAC 地址
                            </label>
                            <input
                              value={fpMac}
                              onChange={(e) => setFpMac(e.target.value)}
                              placeholder="02:a1:b2:c3:d4:e5"
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-100"
                            />
                          </div>
                          <div>
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              视口分辨率 & DPR
                            </label>
                            <div className="flex gap-1">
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
                                className="flex-1 min-w-0 rounded bg-[#12151e] border border-white/10 px-1.5 py-1 text-[11px] font-mono text-zinc-100"
                              >
                                {VIEWPORT_PRESETS.map((v) => (
                                  <option key={v.label} value={`${v.w}x${v.h}`}>
                                    {v.w}×{v.h}
                                  </option>
                                ))}
                              </select>
                              <select
                                value={String(fpDpr)}
                                onChange={(e) => setFpDpr(Number(e.target.value))}
                                className="w-14 rounded bg-[#12151e] border border-white/10 px-1 py-1 text-[11px] font-mono text-zinc-100"
                              >
                                <option value="1">1x</option>
                                <option value="2">2x</option>
                              </select>
                            </div>
                          </div>
                        </div>

                        <div className="grid grid-cols-12 gap-2">
                          <div className="col-span-5">
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              /etc/machine-id (32位 hex)
                            </label>
                            <input
                              value={fpMachineId}
                              onChange={(e) => setFpMachineId(e.target.value)}
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-300"
                            />
                          </div>
                          <div className="col-span-7">
                            <label className="block text-[10px] text-zinc-400 mb-0.5">
                              桌面 User-Agent（自动剔除 HeadlessChrome）
                            </label>
                            <input
                              value={fpUserAgent}
                              onChange={(e) => setFpUserAgent(e.target.value)}
                              className="w-full rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-300"
                            />
                          </div>
                        </div>

                        <div className="flex items-center justify-between pt-1">
                          <span className="text-[10px] text-zinc-500">
                            WebRTC 非代理 UDP 已禁用 · CDP 自动同步时区/语言/Client Hints/`navigator.webdriver=false`
                          </span>
                          <button
                            type="button"
                            onClick={handleSaveVmSettings}
                            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-3 py-1 text-xs font-medium cursor-pointer shrink-0"
                          >
                            <Save className="w-3.5 h-3.5" />
                            保存 VM 与设备指纹
                          </button>
                        </div>
                      </div>

                      {/* First-run Debian arm64 Base Image SHA-256 Download */}
                      <div className="rounded-lg bg-[#0b0d12] border border-white/[0.07] p-2.5 space-y-2">
                        <div className="flex items-center justify-between text-[11px]">
                          <span className="text-zinc-300 font-medium">
                            Debian arm64 基础镜像
                          </span>
                          <span
                            className={
                              boot.base_image.ready
                                ? "text-emerald-400"
                                : "text-amber-400"
                            }
                          >
                            {boot.base_image.ready ? "已就绪" : "首次启动需下载校验"}
                          </span>
                        </div>
                        <div className="flex items-center gap-2">
                          <input
                            value={manifestUrl}
                            onChange={(e) => setManifestUrl(e.target.value)}
                            className="flex-1 rounded bg-[#12151e] border border-white/10 px-2 py-1 text-[11px] font-mono text-zinc-300"
                          />
                          <button
                            onClick={handleDownloadBaseImage}
                            disabled={downloadingImage}
                            className="inline-flex items-center gap-1 rounded bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-300 border border-indigo-400/30 px-2.5 py-1 text-xs cursor-pointer disabled:opacity-50"
                          >
                            <Download className="w-3 h-3" />
                            {downloadingImage ? "校验中..." : "拉取镜像"}
                          </button>
                        </div>
                        {downloadProgress && (
                          <div className="text-[10px] font-mono text-zinc-400">
                            {downloadProgress.stage}: {downloadProgress.file_name}{" "}
                            ({Math.round(downloadProgress.downloaded_bytes / 1024)}{" "}
                            KB)
                          </div>
                        )}
                      </div>
                    </div>

                    {/* Right Column: Chromium CDP & Optional macOS Apple Tools Host Bridge */}
                    <div className="col-span-5 space-y-2.5">
                      <div className="rounded-lg bg-[#0b0d12] border border-white/[0.07] p-3 space-y-2">
                        <div className="flex items-center justify-between text-xs">
                          <span className="font-medium text-zinc-200">
                            VM 内置 Chromium（CDP / MCP）
                          </span>
                          <span
                            className={`text-[10px] font-mono ${
                              runtime?.chromium.available
                                ? "text-emerald-400"
                                : "text-zinc-500"
                            }`}
                          >
                            {runtime?.chromium.available ? "CDP 在线" : "待 VM 启动"}
                          </span>
                        </div>
                        <p className="text-xs text-zinc-400">Chrome DevTools MCP 和 Playwright MCP 连接 VM 内的 Chromium。CDP 状态仅表示浏览器是否可连接。</p>
                        <p className="text-xs text-zinc-400">安装前请在 VM 终端登录 root 并退出 Claude。安装日志在终端显示。</p>
                        <div className="flex flex-wrap gap-2 text-xs">
                          <button disabled={runtime?.vm.state !== "running"} className="rounded bg-indigo-600 px-2 py-1 disabled:opacity-40"
                            onClick={async () => {
                              try {
                                await invoke("install_guest_tools", { profileId: activeProfile.id });
                                setDockCollapsed(true);
                                notify("已提交安装命令，请查看 VM 终端输出");
                              } catch (error) { notify(String(error), true); }
                            }}>安装 Claude、Chromium 与 MCP</button>
                          <button onClick={handleOpenVmBrowser} className="rounded bg-white/10 px-2 py-1"><Globe className="inline w-3 h-3" /> 打开 VM 浏览器</button>
                        </div>
                      </div>

                      {boot.apple_bridge_supported && (
                        <div className="rounded-lg bg-[#0b0d12] border border-white/[0.07] p-3 space-y-2">
                          <div className="flex items-center justify-between">
                            <label className="inline-flex items-center gap-2 text-xs font-medium text-zinc-200 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={appleBridgeEnabled}
                                onChange={(e) =>
                                  setAppleBridgeEnabled(e.target.checked)
                                }
                                className="rounded accent-indigo-500"
                              />
                              macOS Apple 工具白名单桥接
                            </label>
                            <button
                              onClick={handleSaveVmSettings}
                              className="rounded bg-indigo-500 hover:bg-indigo-400 text-white px-2.5 py-1 text-[11px] cursor-pointer"
                            >
                              保存
                            </button>
                          </div>
                          <div className="text-[11px] text-zinc-400">
                            仅允许在已授权项目目录内调用本机 `xcodebuild` / `swift` / `xcrun simctl`。
                          </div>
                          <div className="flex items-center gap-2">
                            <button
                              onClick={handleTestAppleBridge}
                              className="inline-flex items-center gap-1 rounded bg-white/[0.07] hover:bg-white/[0.12] text-zinc-200 px-2.5 py-1 text-[11px] cursor-pointer"
                            >
                              <Hammer className="w-3 h-3 text-amber-400" />
                              实测 Swift 桥接
                            </button>
                            {bridgeTestOutput && (
                              <span className="text-[10px] font-mono text-emerald-400 truncate">
                                {bridgeTestOutput.stdout.split("\n")[0]}
                              </span>
                            )}
                          </div>
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>
            </section>
          )}

          {/* Embedded 100% Original Claude Code Terminal (Host or Isolated VM Console) */}
          <TerminalPane key={activeProfile.id}
            profileId={activeProfile.id}
            proxyUrl={activeProfile.local_base_url}
            workingDir={selectedDir}
            vmRunning={runtime?.vm.state === "running"}
            dockCollapsed={dockCollapsed}
            onStartVm={handleStartVm}
            onOpenSettings={() => {
              setActiveTab("vm");
              setDockCollapsed(false);
            }}
            onNotify={notify}
          />
        </main>
      </div>

      {/* Interactive VM Chromium CDP Screencast Browser */}
      {showVmBrowser && (
        <VmBrowserModal
          profileId={activeProfile.id}
          profileName={activeProfile.name}
          exitIp={activeProfile.last_exit_ip}
          fingerprintTimezone={activeProfile.fingerprint.timezone}
          initialViewportWidth={activeProfile.fingerprint.viewport_width}
          initialViewportHeight={activeProfile.fingerprint.viewport_height}
          vmRunning={runtime?.vm.state === "running"}
          onClose={() => setShowVmBrowser(false)}
          onStartVm={handleStartVm}
          onNotify={notify}
        />
      )}

      {/* Create Profile Modal */}
      {showCreateModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-xs">
          <div className="w-[420px] rounded-xl bg-[#141824] border border-white/10 p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold text-white">
                新建独立隔离 Profile
              </h2>
              <button
                onClick={() => setShowCreateModal(false)}
                className="text-zinc-400 hover:text-white cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="space-y-3 text-xs">
              <div>
                <label className="block text-zinc-400 mb-1">
                  Profile ID（唯一标识，如 work-us）
                </label>
                <input
                  value={newProfileId}
                  onChange={(e) => setNewProfileId(e.target.value)}
                  placeholder="work-us"
                  className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-3 py-1.5 font-mono text-white"
                />
              </div>
              <div>
                <label className="block text-zinc-400 mb-1">显示名称</label>
                <input
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  placeholder="美国工作号"
                  className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-3 py-1.5 text-white"
                />
              </div>
              <div>
                <label className="block text-zinc-400 mb-1">
                  DeepSeek API Key（可选，存入 Keychain）
                </label>
                <input
                  type="password"
                  value={newProfileKey}
                  onChange={(e) => setNewProfileKey(e.target.value)}
                  placeholder="sk-..."
                  className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-3 py-1.5 font-mono text-white"
                />
              </div>
              <div>
                <label className="block text-zinc-400 mb-1">
                  静态住宅代理（可选，host:port:user:pass）
                </label>
                <input
                  type="password"
                  value={newProfileProxy}
                  onChange={(e) => setNewProfileProxy(e.target.value)}
                  placeholder="203.0.113.10:1080:user:pass"
                  className="w-full rounded-md bg-[#0b0d12] border border-white/10 px-3 py-1.5 font-mono text-white"
                />
              </div>
            </div>
            <div className="flex justify-end gap-2 pt-2">
              <button
                onClick={() => setShowCreateModal(false)}
                className="rounded-md bg-white/[0.06] hover:bg-white/[0.11] text-zinc-300 px-3 py-1.5 text-xs cursor-pointer"
              >
                取消
              </button>
              <button
                onClick={handleCreateProfile}
                className="rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-4 py-1.5 text-xs font-medium cursor-pointer"
              >
                创建 Profile
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Floating Status Toast */}
      {toast && (
        <div
          className={`fixed bottom-4 right-4 z-50 max-w-md rounded-lg px-3.5 py-2 text-xs font-medium shadow-xl border ${
            toast.isError
              ? "bg-rose-950/95 border-rose-500/40 text-rose-200"
              : "bg-zinc-900/95 border-indigo-400/35 text-zinc-100"
          }`}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}

function MetricPill({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded bg-[#12151e] border border-white/[0.06] px-2 py-1.5">
      <div className="text-[10px] text-zinc-500">{label}</div>
      <div className="text-xs font-mono font-medium text-zinc-200 mt-0.5">
        {value}
      </div>
    </div>
  );
}
