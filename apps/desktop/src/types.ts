export type TranslationMode = "zh_only" | "bilingual" | "off";
export type TranslationProviderKind = "deepseek" | "open_ai_compatible";

export interface DeviceFingerprintConfig {
  timezone: string;
  locale: string;
  accept_language: string;
  hostname: string;
  mac_address: string;
  machine_id: string;
  user_agent: string;
  viewport_width: number;
  viewport_height: number;
  device_scale_factor: number;
}

export interface ProfileView {
  id: string;
  name: string;
  proxy_bind_host: string;
  proxy_port: number;
  local_base_url: string;
  upstream_base_url: string;
  translation_mode: TranslationMode;
  translation_provider: TranslationProviderKind;
  translation_base_url: string;
  translation_model: string;
  upstream_lang: string;
  translation_target_lang: string;
  has_translator_key: boolean;
  translator_key_preview: string | null;
  static_proxy_enabled: boolean;
  static_proxy_preview: string | null;
  kill_switch: boolean;
  last_exit_ip: string | null;
  last_country_code: string | null;
  last_timezone: string | null;
  shared_dirs: string[];
  vm_cpus: number;
  utc_plus_eight: boolean;
  vm_memory_mb: number;
  apple_bridge_enabled: boolean;
  fingerprint: DeviceFingerprintConfig;
  proxy_running: boolean;
}

export interface VzHostCapabilities {
  supported: boolean;
  arch: string;
  min_cpus: number;
  max_cpus: number;
  min_memory_mb: number;
  max_memory_mb: number;
}

export interface BaseImageStatus {
  ready: boolean;
  boot_mode: string;
  image_dir: string;
  kernel_path: string;
  initrd_path: string;
  rootfs_path: string;
  missing_files: string[];
  installed_version: string | null;
  default_manifest_url: string;
}

export interface BootstrapState {
  app_version: string;
  host_os: string;
  host_arch: string;
  data_dir: string;
  profiles: ProfileView[];
  active_profile_id: string | null;
  local_claude_version: string | null;
  apple_bridge_supported: boolean;
  vz_capabilities: VzHostCapabilities | null;
  base_image: BaseImageStatus;
}

export interface CacheStats {
  translation_entries: number;
  roundtrip_entries: number;
  total_hits: number;
}

export interface EngineMetricsSnapshot {
  requests_total: number;
  messages_requests: number;
  streaming_responses: number;
  api_key_requests: number;
  oauth_requests: number;
  cache_hits: number;
  cache_misses: number;
  translator_calls: number;
  translator_fallbacks: number;
  roundtrip_restores: number;
}

export interface VmStatus {
  profile_id: string;
  backend: string;
  state: "not_provisioned" | "stopped" | "starting" | "running" | "error";
  exit_ip: string | null;
  timezone: string | null;
  chromium_cdp_port: number | null;
  claude_cli_version: string | null;
}

export interface ChromiumStatus {
  available: boolean;
  cdp_endpoint: string;
  browser_version: string | null;
  tabs: Array<{
    id: string;
    title: string;
    url: string;
    type: string;
  }>;
  error: string | null;
}

export interface ProfileRuntimeStatus {
  profile_id: string;
  proxy_running: boolean;
  proxy_url: string;
  mode: TranslationMode;
  cache: CacheStats;
  metrics: EngineMetricsSnapshot;
  vm: VmStatus;
  chromium: ChromiumStatus;
  guest_mcp_preview: Record<string, unknown>;
}

export interface ProxyProbeResult {
  ok: boolean;
  latency_ms: number;
  exit_ip: string | null;
  country: string | null;
  country_code: string | null;
  timezone: string | null;
  error: string | null;
}

export interface ImageDownloadProgress {
  file_name: string;
  downloaded_bytes: number;
  total_bytes: number;
  stage: string;
}

export interface BridgeExecOutput {
  exit_code: number;
  stdout: string;
  stderr: string;
}
