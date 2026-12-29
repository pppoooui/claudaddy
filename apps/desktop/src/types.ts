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

export interface CliPrivacy {
  disable_telemetry: boolean;
  disable_error_reporting: boolean;
  disable_feedback_survey: boolean;
  disable_feedback_command: boolean;
  disable_bug_command: boolean;
  disable_nonessential_traffic: boolean;
}

export interface ProfileView {
  cli_privacy: CliPrivacy;
  read_only_dirs: string[];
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
  last_ip_isp?: string | null;
  last_ip_is_isp?: boolean | null;
  shared_dirs: string[];
  project_mounts: { host_path: string; guest_path: string; guest_name: string; read_only: boolean }[];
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
  bundled_available: boolean;
  bundled_version: string | null;
}

export interface BootstrapState {
  log_retention_days: number;
  app_version: string;
  host_os: string;
  host_arch: string;
  data_dir: string;
  profiles: ProfileView[];
  corrupted_profiles: { id: string; path: string; error: string }[];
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
  oldest_created_at?: number | null;
  last_hit_at?: number | null;
  lifetime_prompt_tokens?: number;
  lifetime_completion_tokens?: number;
  lifetime_total_tokens?: number;
  lifetime_saved_tokens?: number;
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
  translator_prompt_tokens?: number;
  translator_completion_tokens?: number;
  translator_total_tokens?: number;
  translator_total_latency_ms?: number;
  cache_saved_tokens?: number;
  last_cache_hit_at?: number;
}

export interface VmStatus {
  profile_id: string;
  backend: string;
  state: "not_provisioned" | "stopped" | "starting" | "running" | "error";
  exit_ip: string | null;
  timezone: string | null;
  chromium_cdp_port: number | null;
  claude_cli_version: string | null;
  cpu_percent?: number | null;
  memory_used_mb?: number | null;
  memory_limit_mb?: number | null;
  vcpu_count?: number | null;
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
  mounts_pending_restart: boolean;
  mount_change: "added" | "restricted" | "writable" | null;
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
  isp?: string | null;
  org?: string | null;
  is_isp?: boolean | null;
  error: string | null;
}

export interface SubscriptionNodeItem {
  node_id: string;
  name: string;
  protocol: string;
  server: string;
  port: number;
  redacted_preview: string;
}

export interface SavedSubscriptionCatalog {
  has_saved_url: boolean;
  source_url_preview: string | null;
  has_saved_fetch_proxy?: boolean;
  fetch_proxy_preview?: string | null;
  updated_at_ms: number | null;
  nodes: SubscriptionNodeItem[];
}

export interface ApplyTranslationAllResult {
  updated_count: number;
  saved_count: number;
  hot_applied_count: number;
  pending_start_count: number;
  failed_profiles: string[];
}

export interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  signature_verified: boolean;
  can_auto_install: boolean;
  incremental_mode: string;
  download_size_bytes: number | null;
  pub_date: string | null;
  notes: string;
  release_url: string;
  manifest_source: string;
  message: string;
}

export interface UpdateDownloadProgress {
  downloaded_bytes: number;
  total_bytes: number;
  stage: string;
}

export interface UpdateInstallResult {
  installed_version: string;
  incremental_used: boolean;
  vm_image_reused: boolean;
  relaunch_required: boolean;
  message: string;
}

export interface CrashLogEntry {
  file_name: string;
  size_bytes: number;
  modified_at_ms: number;
  source: string;
}

export interface DiagnosticsOverview {
  log_dir: string;
  crash_count: number;
  frontend_error_lines: number;
  total_log_bytes: number;
  recent_crashes: CrashLogEntry[];
}

export interface DiagnosticsExportResult {
  output_path: string;
  size_bytes: number;
  included_files: string[];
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

export interface VmProjectDir {
  name: string;
  guest_path: string;
}

export interface VmAgentStatus {
  available: boolean;
  claude_installed?: boolean;
  claude_version?: string | null;
  logged_in?: boolean;
  auth_method?: string | null;
  account_email?: string | null;
  account_name?: string | null;
  subscription_type?: string | null;
  projects?: VmProjectDir[];
  installing_claude?: boolean;
  login_in_progress?: boolean;
  active_chat?: boolean;
  error?: string;
}

export interface NativeSessionSummary {
  session_id: string;
  title: string;
  cwd: string;
  project_name: string;
  updated_at_ms: number;
  message_count: number;
}

export interface ChatTodoItem {
  content: string;
  status: "pending" | "in_progress" | "completed" | string;
  /** Display-only translation; never written back to the TodoWrite payload. */
  translated?: string;
}

export interface ChatDisplayItem {
  id: string;
  role: "user" | "assistant";
  kind: "text" | "thinking" | "tool" | "error";
  text?: string;
  /** Full translated text sent upstream (display-only in secondary workspace). */
  translated_text?: string;
  /** True while user's prompt is being translated before sending to Claude. */
  translating?: boolean;
  tool_name?: string;
  label?: string;
  detail?: string;
  file_path?: string;
  added?: number;
  removed?: number;
  done?: boolean;
  is_error?: boolean;
  result_preview?: string;
}

export interface NativeSessionTranscript {
  last_usage?: unknown;
  last_compacted_at_ms?: number | null;
  session_id: string;
  cwd: string;
  items: ChatDisplayItem[];
  todos: ChatTodoItem[];
}
