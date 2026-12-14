import { useCallback, useRef, useState } from "react";
import { type TerminalTarget } from "./components/TerminalPane";
import type {
  BootstrapState,
  BridgeExecOutput,
  ChatDisplayItem,
  ChatTodoItem,
  ImageDownloadProgress,
  NativeSessionSummary,
  ProfileRuntimeStatus,
  ProxyProbeResult,
  SubscriptionNodeItem,
  TranslationProviderKind,
  VmAgentStatus
} from "./types";
import { type PendingUtc8Target, type SettingsTab } from "./workspaceOptions";

export function useWorkspaceState() {
  const [boot, setBoot] = useState<BootstrapState | null>(null);
  const [activeId, setActiveId] = useState<string>("");
  const [runtimeMap, setRuntimeMap] = useState<
    Record<string, ProfileRuntimeStatus>
  >({});
  const currentProfile = useRef(activeId);
  currentProfile.current = activeId;
  const chatRequest = useRef<string | null>(null);
  const runtime = activeId ? runtimeMap[activeId] ?? null : null;
  const [selectedDir, setSelectedDir] = useState<string | null>(null);

  // Clean Claude Desktop layout state (Plan A: Graphical Code GUI by default, >_ toggles terminal)
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [viewMode, setViewMode] = useState<"gui" | "terminal">("gui");
  const [terminalTargets, setTerminalTargets] = useState<Record<string, TerminalTarget>>({});
  const terminalTarget = terminalTargets[activeId] ?? "vm";
  const setTerminalTarget = (target: TerminalTarget) =>
    setTerminalTargets(previous => ({ ...previous, [activeId]: target }));
  const [lightTerminal, setLightTerminal] = useState(true);
  const [launchNonce, setLaunchNonce] = useState(0);

  // Guest Agent Daemon & Image-5 Graphical Code Workspace state
  const [agentStatus, setAgentStatus] = useState<VmAgentStatus | null>(null);
  const [sessions, setSessions] = useState<NativeSessionSummary[]>([]);
  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [activeSessionTitle, setActiveSessionTitle] = useState<string>("");
  const [chatItems, setChatItems] = useState<ChatDisplayItem[]>([]);
  const [chatTodos, setChatTodos] = useState<ChatTodoItem[]>([]);
  const [streamingText, setStreamingText] = useState("");
  const [streamingThinking, setStreamingThinking] = useState("");
  const [chatStreaming, setChatStreaming] = useState(false);
  const [streamingLabel, setStreamingLabel] = useState("");
  const [chatModel, setChatModel] = useState("auto");
  const [chatPermMode, setChatPermMode] = useState("auto");
  const [installingClaude, setInstallingClaude] = useState(false);
  const [installClaudeLog, setInstallClaudeLog] = useState<string | null>(null);
  const [loginInProgress, setLoginInProgress] = useState(false);
  const [loginStatusText, setLoginStatusText] = useState<string | null>(null);
  const [oauthUrl, setOauthUrl] = useState<string | null>(null);
  const [oauthModalMode, setOauthModalMode] = useState(false);

  const streamingTextRef = useRef("");
  const autoClaudeInstallTriedRef = useRef<string | null>(null);

  // Modals & Popovers
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("translate");
  const [showProfileMenu, setShowProfileMenu] = useState(false);
  const [showCreateModal, setShowCreateModal] = useState(false);
  const [showVmBrowser, setShowVmBrowser] = useState(false);
  const [showAdvancedFp, setShowAdvancedFp] = useState(false);
  const [showAdvancedVmTools, setShowAdvancedVmTools] = useState(false);

  const profileMenuRef = useRef<HTMLDivElement | null>(null);
  const autoUnpackTriggeredRef = useRef(false);
  const agentStatusInFlightRef = useRef<Record<string, boolean>>({});
  const [startingVmIds, setStartingVmIds] = useState<Record<string, boolean>>(
    {},
  );

  // Form state — Static Proxy, Multi-Protocol Nodes & Subscription Importer
  const [proxyEnabled, setProxyEnabled] = useState(false);
  const [proxySpecInput, setProxySpecInput] = useState("");
  const [killSwitch, setKillSwitch] = useState(true);
  const [directNetStep, setDirectNetStep] = useState(0);
  const [probeResult, setProbeResult] = useState<ProxyProbeResult | null>(null);
  const [probing, setProbing] = useState(false);
  const [showSubImporter, setShowSubImporter] = useState(false);
  const [subInput, setSubInput] = useState("");
  const [subFetchProxy, setSubFetchProxy] = useState("");
  const [subHasSavedFetchProxy, setSubHasSavedFetchProxy] = useState(false);
  const [subFetchProxyPreview, setSubFetchProxyPreview] = useState<string | null>(null);
  const [subNodes, setSubNodes] = useState<SubscriptionNodeItem[]>([]);
  const [subHasSavedUrl, setSubHasSavedUrl] = useState(false);
  const [subUrlPreview, setSubUrlPreview] = useState<string | null>(null);
  const [subUpdatedAtMs, setSubUpdatedAtMs] = useState<number | null>(null);
  const [subSearch, setSubSearch] = useState("");
  const [subLoading, setSubLoading] = useState(false);
  const [applyingNodeId, setApplyingNodeId] = useState<string | null>(null);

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
  const [syncingTransKeys, setSyncingTransKeys] = useState(false);

  // Form state — VM & Device Fingerprint
  const [vmCpus, setVmCpus] = useState(4);
  const [utcEightConfirmed, setUtcEightConfirmed] = useState(false);
  const [pendingUtc8, setPendingUtc8] = useState<PendingUtc8Target | null>(
    null,
  );
  const [tzStep, setTzStep] = useState(0);
  const [customTzMode, setCustomTzMode] = useState(false);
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
  const [savingVmSettings, setSavingVmSettings] = useState(false);

  // New Profile form
  const [newProfileId, setNewProfileId] = useState("");
  const [newProfileName, setNewProfileName] = useState("");
  const [newProfileTimezone, setNewProfileTimezone] =
    useState("America/New_York");
  const [newProfileReuseTransFrom, setNewProfileReuseTransFrom] =
    useState<string>("__new__");
  const [newProfileProxy, setNewProfileProxy] = useState("");
  const [newProfileSubNodeId, setNewProfileSubNodeId] = useState("");
  const [newProfileKey, setNewProfileKey] = useState("");

  // Toast feedback
  const [toast, setToast] = useState<{ text: string; isError: boolean } | null>(
    null,
  );

  const notify = useCallback((text: string, isError = false) => {
    setToast({ text, isError });
  }, []);
  return {
    currentProfile, chatRequest, boot, setBoot, activeId, setActiveId, runtimeMap, setRuntimeMap, runtime, selectedDir, setSelectedDir,
    sidebarOpen, setSidebarOpen, viewMode, setViewMode, terminalTarget, setTerminalTarget, lightTerminal,
    setLightTerminal, launchNonce, setLaunchNonce, agentStatus,
    setAgentStatus, sessions, setSessions, activeSessionId, setActiveSessionId, activeSessionTitle,
    setActiveSessionTitle, chatItems, setChatItems, chatTodos, setChatTodos, streamingText, setStreamingText,
    streamingThinking, setStreamingThinking, chatStreaming, setChatStreaming, streamingLabel,
    setStreamingLabel, chatModel, setChatModel, chatPermMode, setChatPermMode, installingClaude,
    setInstallingClaude, installClaudeLog, setInstallClaudeLog, loginInProgress, setLoginInProgress,
    loginStatusText, setLoginStatusText, oauthUrl, setOauthUrl, oauthModalMode, setOauthModalMode,
    streamingTextRef, autoClaudeInstallTriedRef, showSettingsModal, setShowSettingsModal, settingsTab,
    setSettingsTab, showProfileMenu, setShowProfileMenu, showCreateModal, setShowCreateModal,
    showVmBrowser, setShowVmBrowser, showAdvancedFp, setShowAdvancedFp, showAdvancedVmTools,
    setShowAdvancedVmTools, profileMenuRef, autoUnpackTriggeredRef,
    agentStatusInFlightRef, startingVmIds, setStartingVmIds, proxyEnabled, setProxyEnabled, proxySpecInput,
    setProxySpecInput, killSwitch, setKillSwitch, directNetStep, setDirectNetStep, probeResult,
    setProbeResult, probing, setProbing, showSubImporter, setShowSubImporter, subInput, setSubInput,
    subFetchProxy, setSubFetchProxy, subHasSavedFetchProxy, setSubHasSavedFetchProxy,
    subFetchProxyPreview, setSubFetchProxyPreview,
    subNodes, setSubNodes, subHasSavedUrl, setSubHasSavedUrl, subUrlPreview, setSubUrlPreview,
    subUpdatedAtMs, setSubUpdatedAtMs, subSearch, setSubSearch, subLoading, setSubLoading, applyingNodeId,
    setApplyingNodeId, transProvider, setTransProvider, transBaseUrl, setTransBaseUrl, transModel,
    setTransModel, upstreamLang, setUpstreamLang, transLang, setTransLang, transKeyInput, setTransKeyInput,
    syncingTransKeys, setSyncingTransKeys, vmCpus, setVmCpus, utcEightConfirmed, setUtcEightConfirmed,
    pendingUtc8, setPendingUtc8, tzStep, setTzStep, customTzMode, setCustomTzMode, vmMemoryMb,
    setVmMemoryMb, appleBridgeEnabled, setAppleBridgeEnabled, fpTimezone, setFpTimezone, fpLocale,
    setFpLocale, fpAcceptLang, setFpAcceptLang, fpHostname, setFpHostname, fpMac, setFpMac, fpMachineId,
    setFpMachineId, fpUserAgent, setFpUserAgent, fpWidth, setFpWidth, fpHeight, setFpHeight,
    fpDpr, setFpDpr, syncUpstreamOnRegion, setSyncUpstreamOnRegion, manifestUrl, setManifestUrl,
    downloadProgress, setDownloadProgress, downloadingImage, setDownloadingImage, bridgeTestOutput,
    setBridgeTestOutput, savingVmSettings, setSavingVmSettings, newProfileId, setNewProfileId,
    newProfileName, setNewProfileName, newProfileTimezone, setNewProfileTimezone, newProfileReuseTransFrom,
    setNewProfileReuseTransFrom, newProfileProxy, setNewProfileProxy, newProfileSubNodeId, setNewProfileSubNodeId, newProfileKey, setNewProfileKey,
    toast, setToast, notify,
  };
}

export type WorkspaceState = ReturnType<typeof useWorkspaceState>;
