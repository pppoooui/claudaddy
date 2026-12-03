import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Activity,
  ArrowUpCircle,
  Check,
  ChevronDown,
  ChevronRight,
  Code2,
  Cpu,
  Download,
  ExternalLink,
  Fingerprint,
  FolderOpen,
  Globe,
  Hammer,
  KeyRound,
  Languages,
  Moon,
  PanelLeft,
  Plus,
  RefreshCw,
  Save,
  Settings,
  ShieldCheck,
  Square,
  Sun,
  Terminal as TerminalIcon,
  Trash2,
  X,
} from "lucide-react";
import { TerminalPane, type TerminalTarget } from "./components/TerminalPane";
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

type SettingsTab = "translate" | "proxy" | "fingerprint" | "vm";

const MODE_LABELS: Record<TranslationMode, string> = {
  zh_only: "纯中文",
  bilingual: "双语",
  off: "原文",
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
}

const REGION_PRESETS: RegionPreset[] = [
  {
    id: "us-east",
    label: "美东 (NY)",
    countryCode: "US",
    timezone: "America/New_York",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
  },
  {
    id: "us-west",
    label: "美西 (LA)",
    countryCode: "US",
    timezone: "America/Los_Angeles",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
  },
  {
    id: "jp",
    label: "日本 (东京)",
    countryCode: "JP",
    timezone: "Asia/Tokyo",
    locale: "ja_JP.UTF-8",
    acceptLanguage: "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "kr",
    label: "韩国 (首尔)",
    countryCode: "KR",
    timezone: "Asia/Seoul",
    locale: "ko_KR.UTF-8",
    acceptLanguage: "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "gb",
    label: "英国 (伦敦)",
    countryCode: "GB",
    timezone: "Europe/London",
    locale: "en_GB.UTF-8",
    acceptLanguage: "en-GB,en;q=0.9",
  },
  {
    id: "de",
    label: "德国 (柏林)",
    countryCode: "DE",
    timezone: "Europe/Berlin",
    locale: "de_DE.UTF-8",
    acceptLanguage: "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "sg",
    label: "新加坡 (UTC+8)",
    countryCode: "SG",
    timezone: "Asia/Singapore",
    locale: "en_SG.UTF-8",
    acceptLanguage: "en-SG,en;q=0.9",
  },
  {
    id: "hk",
    label: "香港 (UTC+8)",
    countryCode: "HK",
    timezone: "Asia/Hong_Kong",
    locale: "zh_TW.UTF-8",
    acceptLanguage: "zh-HK,zh-TW;q=0.9,en-US;q=0.8,en;q=0.7",
  },
];

const VIEWPORT_PRESETS: Array<{ label: string; w: number; h: number }> = [
  { label: "1440×900", w: 1440, h: 900 },
  { label: "1512×982", w: 1512, h: 982 },
  { label: "1920×1080", w: 1920, h: 1080 },
  { label: "1366×768", w: 1366, h: 768 },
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
  const [selectedDir, setSelectedDir] = useState<string | null>(null);

  // Clean Claude Desktop layout state
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [terminalTarget, setTerminalTarget] = useState<TerminalTarget>("vm");
  const [lightTerminal, setLightTerminal] = useState(true);
  const [launchNonce, setLaunchNonce] = useState(0);
  const [commandSignal, setCommandSignal] = useState<{
    id: number;
    cmd: string;
  } | null>(null);

  // Modals & Popovers
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("translate");
  const [showProfileMenu, setShowProfileMenu] = useState(false);
  const [showCreateModal, setShowCreateModal] = useState(false);
  const [showVmBrowser, setShowVmBrowser] = useState(false);
  const [showAdvancedFp, setShowAdvancedFp] = useState(false);
  const [showAdvancedVmTools, setShowAdvancedVmTools] = useState(false);

  const profileMenuRef = useRef<HTMLDivElement | null>(null);

  // Form state — Static Proxy
  const [proxyEnabled, setProxyEnabled] = useState(false);
  const [proxySpecInput, setProxySpecInput] = useState("");
  const [killSwitch, setKillSwitch] = useState(true);
  const [probeResult, setProbeResult] = useState<ProxyProbeResult | null>(null);
  const [probing, setProbing] = useState(false);

  // Form state — Translation
  const [transProvider, setTransProvider] =
    useState<TranslationProviderKind>("deepseek");
  const [transBaseUrl, setTransBaseUrl] = useState(
    "https://api.deepseek.com/v1",
  );
  const [transModel, setTransModel] = useState("deepseek-chat");
  const [upstreamLang, setUpstreamLang] = useState("English");
  const [transLang, setTransLang] = useState("zh-CN");
  const [transKeyInput, setTransKeyInput] = useState("");

  // Form state — VM & Device Fingerprint
  const [vmCpus, setVmCpus] = useState(4);
  const [utcEightConfirmed, setUtcEightConfirmed] = useState(false);
  const [pendingUtc8, setPendingUtc8] = useState<PendingUtc8Target | null>(
    null,
  );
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

  // New Profile form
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
    const t = setTimeout(() => setToast(null), 3800);
    return () => clearTimeout(t);
  }, [toast]);

  // Close profile menu on outside click
  useEffect(() => {
    if (!showProfileMenu) return;
    const onDocClick = (e: MouseEvent) => {
      if (
        profileMenuRef.current &&
        !profileMenuRef.current.contains(e.target as Node)
      ) {
        setShowProfileMenu(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [showProfileMenu]);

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

  // Sync form states when active profile changes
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
    setShowProfileMenu(false);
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
      notify(`已创建隔离 Profile「${created.name}」`);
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
      setShowProfileMenu(false);
      notify(`已删除 Profile「${pid}」`);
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
      notify(`已实时切换为：${MODE_LABELS[mode]}`);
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
      notify("翻译配置已保存并热生效");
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
      notify("静态住宅代理配置已保存并热生效");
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
          `测速通过：${res.exit_ip ?? "-"} (${res.country ?? "-"}) · ${res.latency_ms}ms`,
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
        notify(`已添加目录: ${picked.split("/").filter(Boolean).pop() ?? picked}`);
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
      notify(`已按出口地区对齐指纹：${updated.fingerprint.timezone}`);
    } catch (err) {
      notify(`套用失败: ${String(err)}`, true);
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
        notify(`已二次确认并套用 UTC+8 指纹（${updated.fingerprint.timezone}）`);
      } catch (err) {
        notify(`套用失败: ${String(err)}`, true);
      }
      return;
    }

    setFpTimezone(target.timezone);
    if (target.locale) setFpLocale(target.locale);
    if (target.acceptLanguage) setFpAcceptLang(target.acceptLanguage);
    notify(`已二次确认 UTC+8（${target.timezone}），点击保存生效`);
  };

  const handleRegenerateHardwareIds = async () => {
    if (!activeProfile) return;
    try {
      const updated = await invoke<ProfileView>(
        "regenerate_profile_fingerprint",
        { profileId: activeProfile.id },
      );
      updateProfileInState(updated);
      notify("已重新生成独立主机名、MAC 与 machine_id");
    } catch (err) {
      notify(`重置失败: ${String(err)}`, true);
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
      notify("设置已保存（重启隔离 VM 后生效）");
    } catch (err) {
      notify(`保存失败: ${String(err)}`, true);
    }
  };

  const handleStartVm = async () => {
    if (!activeProfile) return;
    try {
      await invoke("start_profile_vm", { profileId: activeProfile.id });
      refreshRuntime(activeProfile.id);
    } catch (err) {
      notify(`启动 VM 失败: ${String(err)}`, true);
      throw err;
    }
  };

  const handleStopVm = async () => {
    if (!activeProfile) return;
    try {
      await invoke("stop_profile_vm", { profileId: activeProfile.id });
      refreshRuntime(activeProfile.id);
      notify("隔离虚拟机已关闭");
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
      notify("Debian arm64 基础镜像已就绪");
      return status;
    } catch (err) {
      notify(`镜像拉取失败: ${String(err)}`, true);
      throw err;
    } finally {
      setDownloadingImage(false);
    }
  };

  const handleOneClickSetupAndStart = async () => {
    if (!boot?.base_image.ready) {
      await handleDownloadBaseImage();
    }
    await handleStartVm();
  };

  const handleTestAppleBridge = async () => {
    if (!activeProfile) return;
    try {
      const out = await invoke<BridgeExecOutput>("test_apple_bridge", {
        profileId: activeProfile.id,
      });
      setBridgeTestOutput(out);
      notify("Apple 白名单桥接验证成功");
    } catch (err) {
      notify(`Apple 桥接测试失败: ${String(err)}`, true);
    }
  };

  const handleOpenSystemTerminal = async () => {
    if (!activeProfile) return;
    try {
      await invoke("open_in_system_terminal", {
        profileId: activeProfile.id,
        cwd: selectedDir,
      });
      notify("已在 macOS 系统终端打开并注入代理地址");
    } catch (err) {
      notify(`打开系统终端失败: ${String(err)}`, true);
    }
  };

  if (!boot || !activeProfile) {
    return (
      <div className="h-full w-full flex items-center justify-center bg-[#F9F8F6] text-[#8E8A82] text-sm">
        正在初始化 ClauDaddy…
      </div>
    );
  }

  const vmRunning = runtime?.vm.state === "running";
  const activeDirLabel = selectedDir
    ? selectedDir.split("/").filter(Boolean).pop() ?? selectedDir
    : "新建工作会话";
  const profileInitial = (
    activeProfile.name.trim()[0] ||
    activeProfile.id[0] ||
    "C"
  ).toUpperCase();

  return (
    <div className="h-full w-full flex bg-[#F9F8F6] text-[#1F1E1D] select-none overflow-hidden">
      {/* Left Sidebar — Clean Claude Desktop Light Style */}
      {sidebarOpen && (
        <aside className="w-[252px] shrink-0 flex flex-col bg-[#F5F4F0] border-r border-[#E6E4DD]">
          {/* macOS Traffic-Light Safe Header */}
          <div className="h-11 pl-[76px] pr-2.5 flex items-center justify-between titlebar-drag shrink-0">
            <button
              type="button"
              onClick={() => setSidebarOpen(false)}
              title="收起侧栏"
              className="titlebar-no-drag p-1.5 rounded-lg text-[#6B6862] hover:bg-[#EAE8E1] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <PanelLeft className="w-4 h-4" />
            </button>

            {/* VM / Host Segmented Pill matching Claude Desktop top-right pill */}
            <div className="titlebar-no-drag inline-flex items-center rounded-lg bg-[#EAE8E1] p-0.5">
              <button
                type="button"
                onClick={() => setTerminalTarget("vm")}
                title="隔离虚拟机终端"
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition cursor-pointer ${
                  terminalTarget === "vm"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                }`}
              >
                <Cpu className="w-3.5 h-3.5" />
                VM
              </button>
              <button
                type="button"
                onClick={() => setTerminalTarget("host")}
                title="本机终端"
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition cursor-pointer ${
                  terminalTarget === "host"
                    ? "bg-white text-[#1F1E1D] shadow-2xs"
                    : "text-[#6B6862] hover:text-[#1F1E1D]"
                }`}
              >
                <Code2 className="w-3.5 h-3.5" />
                本机
              </button>
            </div>
          </div>

          {/* Primary Actions (Clean Claude Sidebar List) */}
          <div className="px-2.5 pt-1.5 space-y-0.5 shrink-0">
            <button
              type="button"
              onClick={() => setLaunchNonce((n) => n + 1)}
              className="w-full flex items-center gap-2.5 rounded-xl bg-[#EAE8E1]/90 hover:bg-[#E2DFD6] px-3 py-2 text-[13px] font-medium text-[#1F1E1D] transition cursor-pointer"
            >
              <Plus className="w-4 h-4 text-[#57544F]" />
              启动原版 Claude
            </button>

            <button
              type="button"
              onClick={() => setShowVmBrowser(true)}
              className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <span className="inline-flex items-center gap-2.5">
                <Globe className="w-4 h-4 text-[#6B6862]" />
                隔离浏览器
              </span>
              {runtime?.chromium.available && (
                <span
                  className="h-2 w-2 rounded-full bg-[#1D7A4C]"
                  title="Chromium CDP 在线"
                />
              )}
            </button>

            <button
              type="button"
              onClick={handlePickProjectDir}
              className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <FolderOpen className="w-4 h-4 text-[#6B6862]" />
              添加项目目录
            </button>

            <button
              type="button"
              onClick={() =>
                setCommandSignal({ id: Date.now(), cmd: "claude update\n" })
              }
              className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] text-[#3D3A36] hover:bg-[#EAE8E1]/70 transition cursor-pointer"
            >
              <ArrowUpCircle className="w-4 h-4 text-[#6B6862]" />
              更新 Claude Code
            </button>
          </div>

          {/* Authorized Project Folders Tree */}
          <div className="flex-1 min-h-0 overflow-y-auto px-2.5 pt-5 pb-3">
            <div className="px-2.5 mb-1.5 flex items-center justify-between text-[11px] font-medium text-[#8E8A82]">
              <span>项目目录</span>
              {activeProfile.shared_dirs.length > 0 && (
                <span>{activeProfile.shared_dirs.length}</span>
              )}
            </div>

            {activeProfile.shared_dirs.length === 0 ? (
              <div className="px-2.5 py-2 text-[12px] text-[#9B968E] leading-relaxed">
                可直接将 Finder 文件夹拖入窗口授权给隔离 VM
              </div>
            ) : (
              <div className="space-y-0.5">
                {activeProfile.shared_dirs.map((dir) => {
                  const name = dir.split("/").filter(Boolean).pop() ?? dir;
                  const isSel = selectedDir === dir;
                  return (
                    <div
                      key={dir}
                      onClick={() => setSelectedDir(dir)}
                      title={dir}
                      className={`group flex items-center justify-between rounded-xl px-2.5 py-2 text-[13px] cursor-pointer transition ${
                        isSel
                          ? "bg-[#EAE8E1] text-[#1F1E1D] font-medium"
                          : "text-[#4A4742] hover:bg-[#EAE8E1]/60"
                      }`}
                    >
                      <span className="truncate">{name}</span>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleRemoveDir(dir);
                        }}
                        title="移除目录授权"
                        className="opacity-0 group-hover:opacity-100 p-0.5 text-[#8E8A82] hover:text-[#C93B2B] transition cursor-pointer shrink-0"
                      >
                        <X className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Quiet Running VM Indicator */}
            {vmRunning && (
              <div className="mt-5 mx-1 rounded-xl bg-[#ECEAE3]/70 border border-[#E3E0D7] px-3 py-2 flex items-center justify-between text-[11px]">
                <span className="inline-flex items-center gap-1.5 text-[#3D3A36]">
                  <span className="h-2 w-2 rounded-full bg-[#1D7A4C]" />
                  隔离 VM 运行中
                </span>
                <button
                  type="button"
                  onClick={handleStopVm}
                  className="inline-flex items-center gap-1 text-[#8E8A82] hover:text-[#C93B2B] transition cursor-pointer"
                >
                  <Square className="w-2.5 h-2.5 fill-current" />
                  停止
                </button>
              </div>
            )}
          </div>

          {/* Pinned Bottom Footer: Settings + 4 Status Checkmarks RIGHT ABOVE Profile Pill (Image 2) */}
          <div
            ref={profileMenuRef}
            className="p-2.5 border-t border-[#E6E4DD] space-y-1.5 relative shrink-0"
          >
            {/* Dedicated Settings Row with 4 instant ✓ / ✕ status indicators */}
            <div className="flex items-center justify-between gap-1 rounded-xl px-2 py-1.5 hover:bg-[#EAE8E1]/70 transition">
              <button
                type="button"
                onClick={() => setShowSettingsModal(true)}
                className="inline-flex items-center gap-1.5 text-[13px] font-medium text-[#3D3A36] hover:text-[#1F1E1D] cursor-pointer shrink-0"
              >
                <Settings className="w-4 h-4 text-[#6B6862]" />
                设置
              </button>

              <div className="flex items-center gap-1 shrink-0">
                {[
                  {
                    label: "VM",
                    ok: boot.base_image.ready && vmRunning,
                    warnOnly: boot.base_image.ready && !vmRunning,
                    title: vmRunning
                      ? "隔离 VM 已运行"
                      : boot.base_image.ready
                        ? "底座镜像已就绪（点击启动或设置 VM）"
                        : "未安装底座镜像",
                    tab: "vm" as SettingsTab,
                  },
                  {
                    label: "IP",
                    ok:
                      activeProfile.static_proxy_enabled &&
                      Boolean(activeProfile.static_proxy_preview),
                    warnOnly: false,
                    title:
                      activeProfile.static_proxy_enabled &&
                      activeProfile.static_proxy_preview
                        ? `静态住宅 IP 已启用 (${activeProfile.last_exit_ip ?? activeProfile.static_proxy_preview})`
                        : "未启用静态住宅 IP",
                    tab: "proxy" as SettingsTab,
                  },
                  {
                    label: "译",
                    ok:
                      activeProfile.has_translator_key ||
                      activeProfile.translation_mode === "off",
                    warnOnly: false,
                    title: activeProfile.has_translator_key
                      ? "翻译 API Key 已就绪"
                      : activeProfile.translation_mode === "off"
                        ? "已关闭翻译（原文直通）"
                        : "尚未配置翻译 API Key",
                    tab: "translate" as SettingsTab,
                  },
                  {
                    label: "浏",
                    ok: Boolean(runtime?.chromium.available),
                    warnOnly: false,
                    title: runtime?.chromium.available
                      ? "VM 内置浏览器 CDP 在线"
                      : "VM 浏览器未启动",
                    tab: "vm" as SettingsTab,
                  },
                ].map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    title={item.title}
                    onClick={() => {
                      setSettingsTab(item.tab);
                      setShowSettingsModal(true);
                    }}
                    className={`inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-[10px] font-medium border transition cursor-pointer ${
                      item.ok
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
              </div>
            </div>

            {/* Profile Switcher Pill (matching Image 2) */}
            <button
              type="button"
              onClick={() => setShowProfileMenu((v) => !v)}
              className="w-full flex items-center justify-between rounded-xl border border-[#D8D5CD] bg-white hover:border-[#C2BEB5] px-2.5 py-2 shadow-[0_1px_2px_rgba(0,0,0,0.03)] transition cursor-pointer"
            >
              <div className="flex items-center gap-2.5 min-w-0">
                <span className="w-7 h-7 rounded-full bg-[#2563EB] text-white text-xs font-semibold flex items-center justify-center shrink-0">
                  {profileInitial}
                </span>
                <div className="flex items-center gap-1 min-w-0 text-[13px]">
                  <span className="font-medium text-[#1F1E1D] truncate">
                    {activeProfile.name}
                  </span>
                  <span className="text-[#8E8A82] shrink-0">
                    · {MODE_LABELS[activeProfile.translation_mode]}
                  </span>
                </div>
              </div>
              <ChevronDown className="w-4 h-4 text-[#8E8A82] shrink-0" />
            </button>

            {/* Upward Profile Switcher Popover */}
            {showProfileMenu && (
              <div className="absolute left-2.5 right-2.5 bottom-full mb-2 z-40 rounded-xl border border-[#E2E0D8] bg-white shadow-xl py-1.5 text-[13px]">
                <div className="px-3 py-1 text-[11px] font-medium text-[#8E8A82]">
                  隔离 Profiles
                </div>
                <div className="max-h-56 overflow-y-auto">
                  {boot.profiles.map((p) => {
                    const selected = p.id === activeProfile.id;
                    return (
                      <div
                        key={p.id}
                        onClick={() => handleSelectProfile(p.id)}
                        className="group flex items-center justify-between px-3 py-2 hover:bg-[#F5F4F0] cursor-pointer"
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          <span
                            className={`h-2 w-2 rounded-full shrink-0 ${
                              p.proxy_running ? "bg-[#1D7A4C]" : "bg-[#C8C5BC]"
                            }`}
                          />
                          <div className="min-w-0">
                            <div className="text-[#1F1E1D] font-medium truncate">
                              {p.name}
                            </div>
                            <div className="text-[10px] font-mono text-[#8E8A82]">
                              :{p.proxy_port} · {p.fingerprint.timezone}
                            </div>
                          </div>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          {selected && (
                            <Check className="w-3.5 h-3.5 text-[#D97757]" />
                          )}
                          {boot.profiles.length > 1 && (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                handleDeleteProfile(p.id);
                              }}
                              title="删除此 Profile"
                              className="opacity-0 group-hover:opacity-100 p-1 text-[#8E8A82] hover:text-[#C93B2B] cursor-pointer"
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
                <div className="border-t border-[#F0EFEA] mt-1 pt-1 px-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      setShowProfileMenu(false);
                      setShowCreateModal(true);
                    }}
                    className="w-full flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-[#D97757] hover:bg-[#FDF3EF] cursor-pointer"
                  >
                    <Plus className="w-3.5 h-3.5" />
                    新建隔离 Profile
                  </button>
                </div>
              </div>
            )}
          </div>
        </aside>
      )}

      {/* Right Main Canvas — 100% Calm White Workspace */}
      <main className="flex-1 min-w-0 flex flex-col bg-white">
        {/* Ultra-clean Top Header (matching Image 1) */}
        <header className="h-11 shrink-0 px-4 border-b border-[#EFECE6] flex items-center justify-between titlebar-drag bg-white">
          <div
            className={`flex items-center gap-2 min-w-0 ${
              sidebarOpen ? "" : "pl-[68px]"
            }`}
          >
            {!sidebarOpen && (
              <button
                type="button"
                onClick={() => setSidebarOpen(true)}
                title="展开侧栏"
                className="titlebar-no-drag p-1.5 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
              >
                <PanelLeft className="w-4 h-4" />
              </button>
            )}
            <span className="text-[13px] font-medium text-[#57544F] truncate">
              {activeDirLabel}
            </span>
          </div>

          {/* Subtle Top-Right Actions (matching Image 1's >_ 🌐 📁) */}
          <div className="titlebar-no-drag flex items-center gap-1.5 shrink-0">
            {/* Minimal 3-way Translation Switcher */}
            <div className="inline-flex items-center rounded-lg bg-[#F5F4F0] p-0.5 mr-1">
              {(["zh_only", "bilingual", "off"] as TranslationMode[]).map(
                (mode) => (
                  <button
                    key={mode}
                    type="button"
                    onClick={() => handleHotSwitchMode(mode)}
                    className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition cursor-pointer ${
                      activeProfile.translation_mode === mode
                        ? "bg-white text-[#1F1E1D] shadow-2xs"
                        : "text-[#78746D] hover:text-[#1F1E1D]"
                    }`}
                  >
                    {MODE_LABELS[mode]}
                  </button>
                ),
              )}
            </div>

            <button
              type="button"
              onClick={handleOpenSystemTerminal}
              title="在 macOS 原生终端打开"
              className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <TerminalIcon className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => setShowVmBrowser(true)}
              title="打开隔离 VM 浏览器"
              className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <Globe className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={handlePickProjectDir}
              title="添加项目目录"
              className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              <FolderOpen className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={() => setLightTerminal((v) => !v)}
              title={lightTerminal ? "切换深色终端背景" : "切换浅色终端背景"}
              className="p-1.5 rounded-lg text-[#57544F] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] transition cursor-pointer"
            >
              {lightTerminal ? (
                <Moon className="w-4 h-4" />
              ) : (
                <Sun className="w-4 h-4" />
              )}
            </button>
          </div>
        </header>

        {/* Full-Height Workspace / Original Claude Code Terminal */}
        <TerminalPane
          key={activeProfile.id}
          profileId={activeProfile.id}
          profileName={activeProfile.name}
          workingDir={selectedDir}
          sharedDirs={activeProfile.shared_dirs}
          vmRunning={vmRunning}
          baseImageReady={boot.base_image.ready}
          installingAll={downloadingImage}
          installProgressText={
            downloadProgress
              ? `${downloadProgress.stage}: ${downloadProgress.file_name} (${Math.round(downloadProgress.downloaded_bytes / 1024)} KB)`
              : null
          }
          target={terminalTarget}
          lightTheme={lightTerminal}
          fingerprintTimezone={activeProfile.fingerprint.timezone}
          staticProxyEnabled={activeProfile.static_proxy_enabled}
          launchNonce={launchNonce}
          commandSignal={commandSignal}
          onStartVm={handleStartVm}
          onOneClickSetupAndStart={handleOneClickSetupAndStart}
          onSelectDir={setSelectedDir}
          onPickDir={handlePickProjectDir}
          onOpenSettings={() => setShowSettingsModal(true)}
          onSwitchTarget={setTerminalTarget}
          onNotify={notify}
        />
      </main>

      {/* Unified Settings Modal (opened via the Settings row above bottom Profile pill) */}
      {showSettingsModal && (
        <div
          onClick={() => setShowSettingsModal(false)}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px] p-4"
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="w-[900px] max-w-[95vw] h-[640px] max-h-[88vh] rounded-2xl bg-white border border-[#E5E3DC] shadow-2xl flex overflow-hidden select-text"
          >
            {/* Modal Left Nav */}
            <div className="w-52 shrink-0 bg-[#F7F6F2] border-r border-[#EAE8E1] p-3 flex flex-col justify-between select-none">
              <div>
                <div className="px-2.5 pt-1 pb-3 text-[15px] font-semibold text-[#1F1E1D]">
                  设置
                </div>
                <nav className="space-y-1">
                  {[
                    {
                      id: "translate" as SettingsTab,
                      label: "双向流式翻译",
                      icon: Languages,
                    },
                    {
                      id: "proxy" as SettingsTab,
                      label: "静态住宅 IP",
                      icon: ShieldCheck,
                    },
                    {
                      id: "fingerprint" as SettingsTab,
                      label: "设备指纹与地区",
                      icon: Fingerprint,
                    },
                    {
                      id: "vm" as SettingsTab,
                      label: "虚拟机与工具",
                      icon: Cpu,
                    },
                  ].map((item) => {
                    const Icon = item.icon;
                    const active = settingsTab === item.id;
                    return (
                      <button
                        key={item.id}
                        type="button"
                        onClick={() => setSettingsTab(item.id)}
                        className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] transition cursor-pointer ${
                          active
                            ? "bg-[#EAE8E1] text-[#1F1E1D] font-medium"
                            : "text-[#57544F] hover:bg-[#EFECE6]"
                        }`}
                      >
                        <Icon className="w-4 h-4 shrink-0" />
                        {item.label}
                      </button>
                    );
                  })}
                </nav>
              </div>

              <div className="px-2.5 pt-3 border-t border-[#E6E4DD] space-y-1 text-[11px] text-[#8E8A82]">
                <div className="font-medium text-[#57544F]">
                  ClauDaddy v{boot.app_version}
                </div>
                <div>
                  虚拟化：
                  {boot.vz_capabilities?.supported ? "已就绪" : "未检测"}
                </div>
                <div>
                  底座镜像：{boot.base_image.ready ? "已就绪" : "待下载"}
                </div>
              </div>
            </div>

            {/* Modal Right Content */}
            <div className="flex-1 min-w-0 flex flex-col bg-white">
              <div className="flex items-center justify-between px-6 py-4 border-b border-[#EFECE6] shrink-0">
                <div>
                  <h2 className="text-[15px] font-semibold text-[#1F1E1D]">
                    {settingsTab === "translate" && "双向流式翻译"}
                    {settingsTab === "proxy" && "静态住宅 IP 与出口自检"}
                    {settingsTab === "fingerprint" && "设备指纹与地区参数"}
                    {settingsTab === "vm" && "隔离虚拟机与高级工具"}
                  </h2>
                  <p className="text-[12px] text-[#8E8A82] mt-0.5">
                    当前配置 Profile：{activeProfile.name}（独立端口 :
                    {activeProfile.proxy_port}）
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => setShowSettingsModal(false)}
                  className="p-1.5 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] hover:text-[#1F1E1D] cursor-pointer"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>

              <div className="flex-1 overflow-y-auto p-6 space-y-5">
                {/* TAB 1: Translation */}
                {settingsTab === "translate" && (
                  <>
                    <div className="flex items-center justify-between rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4">
                      <div>
                        <div className="text-[13px] font-medium text-[#1F1E1D]">
                          实时翻译模式（热切换）
                        </div>
                        <div className="text-[11px] text-[#8E8A82] mt-0.5">
                          代码块、命令、tool_use 与 thinking 零延迟原样透传
                        </div>
                      </div>
                      <div className="inline-flex rounded-xl bg-[#ECEAE3] p-0.5">
                        {(["zh_only", "bilingual", "off"] as TranslationMode[]).map(
                          (mode) => (
                            <button
                              key={mode}
                              type="button"
                              onClick={() => handleHotSwitchMode(mode)}
                              className={`px-3 py-1 rounded-lg text-xs font-medium transition cursor-pointer ${
                                activeProfile.translation_mode === mode
                                  ? "bg-white text-[#1F1E1D] shadow-2xs"
                                  : "text-[#6B6862] hover:text-[#1F1E1D]"
                              }`}
                            >
                              {MODE_LABELS[mode]}
                            </button>
                          ),
                        )}
                      </div>
                    </div>

                    <div className="grid grid-cols-2 gap-4">
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
                          翻译引擎（宿主机直连，不耗静态 IP）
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
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        >
                          <option value="deepseek">DeepSeek（默认推荐）</option>
                          <option value="open_ai_compatible">
                            自定义 OpenAI 兼容
                          </option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
                          模型名称 (Model)
                        </label>
                        <input
                          value={transModel}
                          onChange={(e) => setTransModel(e.target.value)}
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
                          发给 Claude 的语言
                        </label>
                        <select
                          value={upstreamLang}
                          onChange={(e) => setUpstreamLang(e.target.value)}
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        >
                          <option value="English">英语 (English)</option>
                          <option value="Japanese">日语 (Japanese)</option>
                          <option value="Korean">韩语 (Korean)</option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
                          回复显示语言
                        </label>
                        <input
                          value={transLang}
                          onChange={(e) => setTransLang(e.target.value)}
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
                          API Base URL
                        </label>
                        <input
                          value={transBaseUrl}
                          onChange={(e) => setTransBaseUrl(e.target.value)}
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>
                      <div>
                        <label className="flex items-center justify-between text-[12px] text-[#57544F] mb-1.5">
                          <span className="inline-flex items-center gap-1">
                            <KeyRound className="w-3.5 h-3.5 text-[#1D7A4C]" />
                            API Key（存入钥匙串）
                          </span>
                          {activeProfile.translator_key_preview && (
                            <span className="font-mono text-[11px] text-[#1D7A4C]">
                              已存 {activeProfile.translator_key_preview}
                            </span>
                          )}
                        </label>
                        <input
                          type="password"
                          placeholder={
                            activeProfile.has_translator_key
                              ? "留空保持当前密钥不变"
                              : "sk-..."
                          }
                          value={transKeyInput}
                          onChange={(e) => setTransKeyInput(e.target.value)}
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>
                    </div>

                    <div className="grid grid-cols-4 gap-2.5 pt-1">
                      <LightMetric
                        label="代理状态"
                        value={runtime?.proxy_running ? "运行中" : "已停止"}
                      />
                      <LightMetric
                        label="API Key / OAuth"
                        value={`${runtime?.metrics.api_key_requests ?? 0} / ${runtime?.metrics.oauth_requests ?? 0}`}
                      />
                      <LightMetric
                        label="缓存条目 / 命中"
                        value={`${runtime?.cache.translation_entries ?? 0} / ${runtime?.cache.total_hits ?? 0}`}
                      />
                      <LightMetric
                        label="上下文无损还原"
                        value={`${runtime?.metrics.roundtrip_restores ?? 0}`}
                      />
                    </div>

                    <div className="flex justify-end pt-2">
                      <button
                        type="button"
                        onClick={handleSaveTranslation}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
                      >
                        <Save className="w-3.5 h-3.5" />
                        保存翻译配置
                      </button>
                    </div>
                  </>
                )}

                {/* TAB 2: Static Residential IP */}
                {settingsTab === "proxy" && (
                  <>
                    <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4 space-y-3">
                      <div className="flex flex-wrap items-center justify-between gap-3">
                        <label className="inline-flex items-center gap-2 text-[13px] font-medium text-[#1F1E1D] cursor-pointer">
                          <input
                            type="checkbox"
                            checked={proxyEnabled}
                            onChange={(e) => setProxyEnabled(e.target.checked)}
                            className="rounded accent-[#D97757]"
                          />
                          启用静态住宅 IP 代理（接管 100% VM 与 Claude 流量）
                        </label>
                        <label className="inline-flex items-center gap-2 text-[12px] text-[#1D7A4C] cursor-pointer">
                          <input
                            type="checkbox"
                            checked={killSwitch}
                            onChange={(e) => setKillSwitch(e.target.checked)}
                            className="rounded accent-[#1D7A4C]"
                          />
                          Kill Switch 断线即断网
                        </label>
                      </div>

                      <div>
                        <label className="flex items-center justify-between text-[12px] text-[#57544F] mb-1.5">
                          <span>
                            代理地址（支持 host:port:user:pass / socks5:// / http://）
                          </span>
                          {activeProfile.static_proxy_preview && (
                            <span className="font-mono text-[11px] text-[#1D7A4C]">
                              {activeProfile.static_proxy_preview}
                            </span>
                          )}
                        </label>
                        <input
                          type="password"
                          placeholder={
                            activeProfile.static_proxy_preview
                              ? "留空保持当前 Keychain 代理凭据不变"
                              : "例如: 203.0.113.10:1080:user:pass"
                          }
                          value={proxySpecInput}
                          onChange={(e) => setProxySpecInput(e.target.value)}
                          className="w-full rounded-xl bg-white border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>

                      <div className="flex items-center gap-2.5 pt-1">
                        <button
                          type="button"
                          onClick={handleSaveProxy}
                          className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
                        >
                          <Save className="w-3.5 h-3.5" />
                          保存代理配置
                        </button>
                        <button
                          type="button"
                          onClick={handleProbeProxy}
                          disabled={probing}
                          className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-4 py-2 text-[13px] font-medium transition cursor-pointer disabled:opacity-50"
                        >
                          <Activity className="w-3.5 h-3.5 text-[#1D7A4C]" />
                          {probing ? "正在测速…" : "一键测速与出口自检"}
                        </button>
                      </div>
                    </div>

                    {/* Local Health Lamp */}
                    <div className="rounded-xl border border-[#ECEAE3] bg-white p-4 space-y-3">
                      <div className="flex items-center justify-between">
                        <span className="text-[13px] font-medium text-[#1F1E1D]">
                          纯本地出口健康灯（零遥测）
                        </span>
                        <span
                          className={`text-xs font-mono ${
                            probeResult
                              ? probeResult.ok
                                ? "text-[#1D7A4C]"
                                : "text-[#C93B2B]"
                              : "text-[#8E8A82]"
                          }`}
                        >
                          {probeResult
                            ? probeResult.ok
                              ? `正常 · ${probeResult.latency_ms}ms`
                              : "异常"
                            : "待测速"}
                        </span>
                      </div>

                      <div className="grid grid-cols-2 gap-3 text-[12px] font-mono text-[#3D3A36]">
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
                          出口时区：
                          {probeResult?.timezone ??
                            activeProfile.last_timezone ??
                            "—"}
                        </div>
                        <div>
                          当前指纹时区：
                          <span className="text-[#D97757]">
                            {activeProfile.fingerprint.timezone}
                          </span>
                        </div>
                      </div>

                      {probeResult?.error && (
                        <div className="rounded-lg bg-[#FDF2F2] border border-[#F5C6C6] px-3 py-2 text-xs font-mono text-[#B42318] break-all">
                          {probeResult.error}
                        </div>
                      )}

                      {(probeResult?.timezone ||
                        activeProfile.last_timezone) && (
                        <div className="pt-3 border-t border-[#F0EFEA] space-y-2.5">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <label className="inline-flex items-center gap-1.5 text-[12px] text-[#57544F] cursor-pointer">
                              <input
                                type="checkbox"
                                checked={syncUpstreamOnRegion}
                                onChange={(e) =>
                                  setSyncUpstreamOnRegion(e.target.checked)
                                }
                                className="rounded accent-[#D97757]"
                              />
                              同时同步发给 Claude 的语言
                            </label>
                            <button
                              type="button"
                              onClick={handleApplyProbeRegion}
                              className="inline-flex items-center gap-1.5 rounded-xl bg-[#FAF9F6] hover:bg-[#EFECE6] border border-[#DFDDD6] text-[#1F1E1D] px-3 py-1.5 text-[12px] font-medium cursor-pointer"
                            >
                              <Fingerprint className="w-3.5 h-3.5 text-[#D97757]" />
                              按测速出口套用推荐指纹
                            </button>
                          </div>

                          {pendingUtc8 && pendingUtc8.applyDirectly && (
                            <div className="rounded-xl bg-[#FFF8EB] border border-[#F2D59B] p-3 flex flex-wrap items-center justify-between gap-2 text-[12px]">
                              <span className="text-[#8A5A00]">
                                检测到出口为 UTC+8（{pendingUtc8.label}
                                ），切换需两次确认：
                              </span>
                              <div className="flex items-center gap-2">
                                <button
                                  type="button"
                                  onClick={handleConfirmUtc8Step}
                                  className="rounded-lg bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1 font-medium cursor-pointer"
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
                                  className="rounded-lg border border-[#DFDDD6] bg-white px-2.5 py-1 text-[#57544F] cursor-pointer"
                                >
                                  取消
                                </button>
                              </div>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </>
                )}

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
                              className={`rounded-xl px-3 py-1.5 text-[12px] font-medium transition cursor-pointer border ${
                                active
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
                      <div>
                        <label className="block text-[12px] text-[#57544F] mb-1.5">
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
                          className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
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
                              系统 Locale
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
                        已内置禁用 WebRTC 非代理 UDP 与 AutomationControlled
                      </span>
                      <button
                        type="button"
                        onClick={handleSaveVmSettings}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
                      >
                        <Save className="w-3.5 h-3.5" />
                        保存设备指纹
                      </button>
                    </div>
                  </>
                )}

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
                          Debian arm64 基础镜像
                        </span>
                        <span
                          className={`text-xs font-medium ${
                            boot.base_image.ready
                              ? "text-[#1D7A4C]"
                              : "text-[#B45309]"
                          }`}
                        >
                          {boot.base_image.ready
                            ? `已就绪 (${boot.base_image.installed_version ?? "local"})`
                            : "首次使用需拉取校验"}
                        </span>
                      </div>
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
                      {downloadProgress && (
                        <div className="text-[11px] font-mono text-[#8E8A82]">
                          {downloadProgress.stage}: {downloadProgress.file_name}{" "}
                          ({Math.round(downloadProgress.downloaded_bytes / 1024)}{" "}
                          KB)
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
                        onClick={handleSaveVmSettings}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
                      >
                        <Save className="w-3.5 h-3.5" />
                        保存虚拟机配置
                      </button>
                    </div>
                  </>
                )}
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Interactive VM Chromium Browser Modal */}
      {showVmBrowser && (
        <VmBrowserModal
          profileId={activeProfile.id}
          profileName={activeProfile.name}
          exitIp={activeProfile.last_exit_ip}
          fingerprintTimezone={activeProfile.fingerprint.timezone}
          initialViewportWidth={activeProfile.fingerprint.viewport_width}
          initialViewportHeight={activeProfile.fingerprint.viewport_height}
          vmRunning={vmRunning}
          onClose={() => setShowVmBrowser(false)}
          onStartVm={handleStartVm}
          onNotify={notify}
        />
      )}

      {/* Clean Light Create Profile Modal */}
      {showCreateModal && (
        <div
          onClick={() => setShowCreateModal(false)}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px]"
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="w-[420px] rounded-2xl bg-white border border-[#E5E3DC] p-5 shadow-2xl space-y-4 select-text"
          >
            <div className="flex items-center justify-between">
              <h2 className="text-[15px] font-semibold text-[#1F1E1D]">
                新建独立隔离 Profile
              </h2>
              <button
                type="button"
                onClick={() => setShowCreateModal(false)}
                className="p-1 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="space-y-3 text-xs">
              <div>
                <label className="block text-[#57544F] mb-1">
                  Profile ID（唯一标识，如 work-us）
                </label>
                <input
                  value={newProfileId}
                  onChange={(e) => setNewProfileId(e.target.value)}
                  placeholder="work-us"
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
              <div>
                <label className="block text-[#57544F] mb-1">显示名称</label>
                <input
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  placeholder="美国工作号"
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
              <div>
                <label className="block text-[#57544F] mb-1">
                  DeepSeek API Key（可选，存入钥匙串）
                </label>
                <input
                  type="password"
                  value={newProfileKey}
                  onChange={(e) => setNewProfileKey(e.target.value)}
                  placeholder="sk-..."
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
              <div>
                <label className="block text-[#57544F] mb-1">
                  静态住宅代理（可选，host:port:user:pass）
                </label>
                <input
                  type="password"
                  value={newProfileProxy}
                  onChange={(e) => setNewProfileProxy(e.target.value)}
                  placeholder="203.0.113.10:1080:user:pass"
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
            </div>
            <div className="flex justify-end gap-2 pt-2">
              <button
                type="button"
                onClick={() => setShowCreateModal(false)}
                className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#57544F] px-3.5 py-1.5 text-xs cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                onClick={handleCreateProfile}
                className="rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-1.5 text-xs font-medium cursor-pointer"
              >
                创建 Profile
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Subtle Floating Toast */}
      {toast && (
        <div
          className={`fixed bottom-4 right-4 z-50 max-w-md rounded-xl px-4 py-2.5 text-xs font-medium shadow-lg border ${
            toast.isError
              ? "bg-[#FDF2F2] border-[#F5C6C6] text-[#B42318]"
              : "bg-[#1F1E1D] border-[#33312E] text-[#FAF9F6]"
          }`}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}

function LightMetric({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-2">
      <div className="text-[10px] text-[#8E8A82]">{label}</div>
      <div className="text-[13px] font-mono font-medium text-[#1F1E1D] mt-0.5">
        {value}
      </div>
    </div>
  );
}
