mod cdp_browser;
mod keychain;
mod pty;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use claudaddy_bridge::{AppleHostBridge, BridgeExecOutput, BridgePolicy};
use claudaddy_core::{
    AppPaths, CacheStats, DeviceFingerprintConfig, ProfileCache, ProfileConfig, ProfileStore,
    TranslationMode, TranslationProviderKind, is_utc_plus_eight_timezone, redact_secret,
    validate_mac_address,
};
use claudaddy_gateway::{ProxyProbeResult, StaticProxySpec, probe_static_proxy};
use claudaddy_proxy::{EngineMetricsSnapshot, RunningProxy, start_profile_proxy};
use claudaddy_vm::{
    BaseImageStatus, CdpTargetTab, ChromiumStatus, MacVzBackend, MountSpec, VmBackend, VmStatus,
    VzHostCapabilities, build_guest_mcp_config, probe_chromium_cdp,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

use crate::cdp_browser::{CdpBrowserManager, KeyInputEvent, MouseInputEvent};
use crate::pty::PtyManager;

#[derive(Debug, Clone, Serialize)]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub proxy_bind_host: String,
    pub proxy_port: u16,
    pub local_base_url: String,
    pub upstream_base_url: String,
    pub translation_mode: TranslationMode,
    pub translation_provider: TranslationProviderKind,
    pub translation_base_url: String,
    pub translation_model: String,
    pub upstream_lang: String,
    pub translation_target_lang: String,
    pub has_translator_key: bool,
    pub translator_key_preview: Option<String>,
    pub static_proxy_enabled: bool,
    pub static_proxy_preview: Option<String>,
    pub kill_switch: bool,
    pub last_exit_ip: Option<String>,
    pub last_country_code: Option<String>,
    pub last_timezone: Option<String>,
    pub shared_dirs: Vec<String>,
    pub vm_cpus: u32,
    pub utc_plus_eight: bool,
    pub vm_memory_mb: u64,
    pub apple_bridge_enabled: bool,
    pub fingerprint: DeviceFingerprintConfig,
    pub proxy_running: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BootstrapState {
    pub app_version: String,
    pub host_os: String,
    pub host_arch: String,
    pub data_dir: String,
    pub profiles: Vec<ProfileView>,
    pub active_profile_id: Option<String>,
    pub local_claude_version: Option<String>,
    pub apple_bridge_supported: bool,
    pub vz_capabilities: Option<VzHostCapabilities>,
    pub base_image: BaseImageStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileRuntimeStatus {
    pub profile_id: String,
    pub proxy_running: bool,
    pub proxy_url: String,
    pub mode: TranslationMode,
    pub cache: CacheStats,
    pub metrics: EngineMetricsSnapshot,
    pub vm: VmStatus,
    pub chromium: ChromiumStatus,
    pub guest_mcp_preview: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct VmConsoleOutputPayload {
    pub profile_id: String,
    pub data: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateProfileInput {
    pub id: String,
    pub name: Option<String>,
    pub port: Option<u16>,
    pub mode: Option<TranslationMode>,
    pub deepseek_key: Option<String>,
    pub static_proxy_spec: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TranslationSettingsInput {
    pub profile_id: String,
    pub mode: TranslationMode,
    pub provider: TranslationProviderKind,
    pub base_url: String,
    pub model: String,
    pub upstream_lang: String,
    pub target_lang: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StaticProxySettingsInput {
    pub profile_id: String,
    pub enabled: bool,
    pub raw_spec: Option<String>,
    pub kill_switch: bool,
}

#[derive(Debug, Deserialize)]
pub struct VmSettingsInput {
    pub utc_plus_eight: bool,
    pub profile_id: String,
    pub cpus: u32,
    pub memory_mb: u64,
    pub apple_bridge_enabled: bool,
    #[serde(default)]
    pub fingerprint: Option<DeviceFingerprintConfig>,
}

#[derive(Debug, Deserialize)]
pub struct ApplyRegionFingerprintInput {
    pub profile_id: String,
    pub country_code: Option<String>,
    pub timezone: Option<String>,
    #[serde(default)]
    pub utc_plus_eight_confirmed: bool,
    #[serde(default)]
    pub sync_upstream_lang: bool,
}

pub struct AppState {
    store: ProfileStore,
    proxies: Mutex<HashMap<String, RunningProxy>>,
    pty: PtyManager,
    vm_backend: Arc<MacVzBackend>,
    vm_console_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    cdp_browser: CdpBrowserManager,
}

impl AppState {
    fn new() -> Self {
        let paths = AppPaths::resolve();
        let store = ProfileStore::new(paths.clone());
        let _ = store.ensure_default_profile();
        let vm_backend = Arc::new(MacVzBackend::new(paths, None));
        Self {
            store,
            proxies: Mutex::new(HashMap::new()),
            pty: PtyManager::new(),
            vm_backend,
            vm_console_tasks: Mutex::new(HashMap::new()),
            cdp_browser: CdpBrowserManager::new(),
        }
    }

    fn hydrate_profile_secrets(&self, mut profile: ProfileConfig) -> ProfileConfig {
        if let Some(kc_key) = keychain::get_secret(&profile.id, "translator_api_key") {
            profile.translation.api_key = Some(kc_key);
        }
        if let Some(kc_proxy) = keychain::get_secret(&profile.id, "static_proxy_spec") {
            profile.static_proxy.raw_spec = Some(kc_proxy);
        }
        profile
    }

    fn build_profile_view(&self, raw: &ProfileConfig, running: bool) -> ProfileView {
        let hydrated = self.hydrate_profile_secrets(raw.clone());
        let eff_key = hydrated.translation.effective_api_key();
        let proxy_preview = hydrated
            .static_proxy
            .raw_spec
            .as_deref()
            .and_then(|s| StaticProxySpec::parse(s).ok())
            .map(|p| p.redacted_display());

        let mut fingerprint = raw.fingerprint.clone();
        fingerprint.ensure_populated(&raw.id, raw.vm.utc_plus_eight);

        ProfileView {
            id: raw.id.clone(),
            name: raw.name.clone(),
            proxy_bind_host: raw.proxy_bind_host.clone(),
            proxy_port: raw.proxy_port,
            local_base_url: raw.local_base_url(),
            upstream_base_url: raw.upstream_base_url.clone(),
            translation_mode: raw.translation.mode,
            translation_provider: raw.translation.provider,
            translation_base_url: raw.translation.base_url.clone(),
            translation_model: raw.translation.model.clone(),
            upstream_lang: raw.translation.upstream_lang.clone(),
            translation_target_lang: raw.translation.target_lang.clone(),
            has_translator_key: eff_key.is_some(),
            translator_key_preview: eff_key.as_deref().map(redact_secret),
            static_proxy_enabled: raw.static_proxy.enabled,
            static_proxy_preview: proxy_preview,
            kill_switch: raw.static_proxy.kill_switch,
            last_exit_ip: raw.static_proxy.last_exit_ip.clone(),
            last_country_code: raw.static_proxy.last_country_code.clone(),
            last_timezone: raw.static_proxy.last_timezone.clone(),
            shared_dirs: raw.vm.shared_dirs.clone(),
            vm_cpus: raw.vm.cpus,
            utc_plus_eight: raw.vm.utc_plus_eight,
            vm_memory_mb: raw.vm.memory_mb,
            apple_bridge_enabled: raw.vm.apple_bridge_enabled,
            fingerprint,
            proxy_running: running,
        }
    }

    async fn ensure_proxy_started(&self, profile_id: &str) -> Result<String, String> {
        let mut guard = self.proxies.lock().await;
        if let Some(existing) = guard.get(profile_id) {
            return Ok(existing.base_url());
        }
        let raw = self.store.load_profile(profile_id).map_err(|e| e.to_string())?;
        let hydrated = self.hydrate_profile_secrets(raw);
        let cache = ProfileCache::open(
            &hydrated.id,
            &self.store.paths().profile_cache_path(&hydrated.id),
        )
        .map_err(|e| e.to_string())?;
        let running = start_profile_proxy(hydrated, cache, Some(self.store.clone()))
            .await
            .map_err(|e| e.to_string())?;
        let url = running.base_url();
        guard.insert(profile_id.to_string(), running);
        Ok(url)
    }

    async fn restart_proxy_if_running(&self, profile_id: &str) -> Result<(), String> {
        let was_running = {
            let mut guard = self.proxies.lock().await;
            if let Some(old) = guard.remove(profile_id) {
                old.shutdown().await;
                true
            } else {
                false
            }
        };
        if was_running {
            let _ = self.ensure_proxy_started(profile_id).await?;
        }
        Ok(())
    }

    async fn resolve_cdp_port(&self, profile_id: &str) -> Result<u16, String> {
        if let Some(p) = self.vm_backend.host_cdp_port(profile_id).await {
            return Ok(p);
        }
        Err("请先在「原生 VM · Chromium · 桥接」面板启动当前 Profile 的隔离虚拟机".into())
    }
}

fn detect_local_claude_version() -> Option<String> {
    let mut search_paths = vec![
        "/opt/homebrew/bin/claude",
        "/usr/local/bin/claude",
        "claude",
    ];
    let home_bin = std::env::var("HOME")
        .ok()
        .map(|h| format!("{h}/.npm-global/bin/claude"));
    if let Some(ref p) = home_bin {
        search_paths.insert(0, p.as_str());
    }

    for bin in search_paths {
        if let Ok(out) = std::process::Command::new(bin).arg("--version").output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

#[tauri::command]
async fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    let profiles_raw = state.store.list_profiles().map_err(|e| e.to_string())?;
    let global = state.store.load_global().map_err(|e| e.to_string())?;

    if let Some(active_id) = global
        .active_profile_id
        .as_deref()
        .or_else(|| profiles_raw.first().map(|p| p.id.as_str()))
    {
        let _ = state.ensure_proxy_started(active_id).await;
    }

    let running_ids: Vec<String> = state.proxies.lock().await.keys().cloned().collect();
    let profiles: Vec<ProfileView> = profiles_raw
        .iter()
        .map(|p| state.build_profile_view(p, running_ids.contains(&p.id)))
        .collect();

    let vz_capabilities = state.vm_backend.check_host_capabilities().await.ok();
    let base_image = state.vm_backend.image_manager().inspect_local_status();
    let local_claude_version = tokio::task::spawn_blocking(detect_local_claude_version)
        .await
        .ok()
        .flatten();

    Ok(BootstrapState {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        host_os: std::env::consts::OS.to_string(),
        host_arch: std::env::consts::ARCH.to_string(),
        data_dir: state.store.paths().data_dir().display().to_string(),
        profiles,
        active_profile_id: global.active_profile_id,
        local_claude_version,
        apple_bridge_supported: AppleHostBridge::is_supported_platform(),
        vz_capabilities,
        base_image,
    })
}

#[tauri::command]
async fn create_profile(
    state: State<'_, AppState>,
    input: CreateProfileInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .create_profile(&input.id, input.name.as_deref(), input.port)
        .map_err(|e| e.to_string())?;

    let configured = (|| -> Result<(), String> {
        if let Some(mode) = input.mode {
            profile.translation.mode = mode;
        }

        if let Some(key) = input.deepseek_key.as_deref()
            && !key.trim().is_empty()
        {
            match keychain::set_secret(&profile.id, "translator_api_key", key) {
                Ok(acct) => {
                    profile.translation.api_key = None;
                    profile.translation.api_key_ref = Some(acct);
                }
                Err(e) => return Err(format!("系统凭据存储失败：{e}")),
            }
        }

        if let Some(raw_proxy) = input.static_proxy_spec.as_deref()
            && !raw_proxy.trim().is_empty()
        {
            StaticProxySpec::parse(raw_proxy).map_err(|e| e.to_string())?;
            profile.static_proxy.enabled = true;
            profile.static_proxy.kill_switch = true;
            match keychain::set_secret(&profile.id, "static_proxy_spec", raw_proxy) {
                Ok(_) => profile.static_proxy.raw_spec = None,
                Err(e) => return Err(format!("系统凭据存储失败：{e}")),
            }
        }

        state
            .store
            .save_profile(&mut profile)
            .map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(error) = configured {
        keychain::delete_profile_secrets(&profile.id);
        state.store.delete_profile(&profile.id)
            .map_err(|cleanup| format!("{error}；未能清理新建配置：{cleanup}"))?;
        return Err(error);
    }
    let _ = state.store.set_active_profile(&profile.id);
    let _ = state.ensure_proxy_started(&profile.id).await;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn delete_profile(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.disconnect(&profile_id).await;
    if let Some(old) = state.proxies.lock().await.remove(&profile_id) {
        old.shutdown().await;
    }
    if let Some(t) = state.vm_console_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    let _ = state.vm_backend.stop(&profile_id).await;
    keychain::delete_profile_secrets(&profile_id);
    state
        .store
        .delete_profile(&profile_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_active_profile(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state
        .store
        .set_active_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    let _ = state.ensure_proxy_started(&profile_id).await;
    Ok(())
}

#[tauri::command]
async fn set_translation_mode(
    state: State<'_, AppState>,
    profile_id: String,
    mode: TranslationMode,
) -> Result<TranslationMode, String> {
    let mut profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    profile.translation.mode = mode;
    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;

    if let Some(proxy) = state.proxies.lock().await.get(&profile_id) {
        proxy.set_mode(mode).await;
    }
    Ok(mode)
}

#[tauri::command]
async fn save_translation_settings(
    state: State<'_, AppState>,
    input: TranslationSettingsInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;

    if !matches!(input.upstream_lang.as_str(), "English" | "Japanese" | "Korean") {
        return Err("不支持的上行语言".into());
    }
    profile.translation.upstream_lang = input.upstream_lang;
    profile.translation.mode = input.mode;
    profile.translation.provider = input.provider;
    profile.translation.base_url = input.base_url.trim().to_string();
    profile.translation.model = input.model.trim().to_string();
    profile.translation.target_lang = input.target_lang.trim().to_string();

    if let Some(new_key) = input.api_key {
        let trimmed = new_key.trim();
        match keychain::set_secret(&profile.id, "translator_api_key", trimmed) {
            Ok(acct) => {
                profile.translation.api_key = None;
                profile.translation.api_key_ref = (!trimmed.is_empty()).then_some(acct);
            }
            Err(e) => return Err(format!("系统凭据存储失败：{e}")),
        }
    }

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    state.restart_proxy_if_running(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn save_static_proxy_settings(
    state: State<'_, AppState>,
    input: StaticProxySettingsInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;

    profile.static_proxy.enabled = input.enabled;
    profile.static_proxy.kill_switch = input.kill_switch;

    if let Some(raw) = input.raw_spec {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            StaticProxySpec::parse(trimmed).map_err(|e| e.to_string())?;
        }
        match keychain::set_secret(&profile.id, "static_proxy_spec", trimmed) {
            Ok(_) => profile.static_proxy.raw_spec = None,
            Err(e) => return Err(format!("系统凭据存储失败：{e}")),
        }
    }

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    state.restart_proxy_if_running(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn probe_profile_proxy(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProxyProbeResult, String> {
    let mut raw = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let hydrated = state.hydrate_profile_secrets(raw.clone());
    let res = probe_static_proxy(&hydrated.static_proxy, None, Duration::from_secs(10)).await;

    if res.ok {
        raw.static_proxy.last_exit_ip = res.exit_ip.clone();
        raw.static_proxy.last_country_code = res.country_code.clone();
        raw.static_proxy.last_timezone = res.timezone.clone();
        let _ = state.store.save_profile(&mut raw);
    }
    Ok(res)
}

#[tauri::command]
async fn add_project_dir(
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    let path = PathBuf::from(dir_path.trim());
    if !path.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", path.display()));
    }
    let canonical = std::fs::canonicalize(&path)
        .unwrap_or(path)
        .display()
        .to_string();

    let mut profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    if !profile.vm.shared_dirs.contains(&canonical) {
        profile.vm.shared_dirs.push(canonical);
        state
            .store
            .save_profile(&mut profile)
            .map_err(|e| e.to_string())?;
    }
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn remove_project_dir(
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    let mut profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    profile.vm.shared_dirs.retain(|d| d != &dir_path);
    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn start_proxy(state: State<'_, AppState>, profile_id: String) -> Result<String, String> {
    state.ensure_proxy_started(&profile_id).await
}

#[tauri::command]
async fn stop_proxy(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    if let Some(old) = state.proxies.lock().await.remove(&profile_id) {
        old.shutdown().await;
    }
    Ok(())
}

#[tauri::command]
async fn get_profile_runtime_status(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProfileRuntimeStatus, String> {
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;

    let (proxy_running, proxy_url, mode, cache, metrics) = {
        let guard = state.proxies.lock().await;
        if let Some(p) = guard.get(&profile_id) {
            let mode = p.state.mode().await;
            let cache = p.state.engine().cache().stats().unwrap_or_default();
            let metrics = p.state.engine().metrics().snapshot();
            (true, p.base_url(), mode, cache, metrics)
        } else {
            let cache = ProfileCache::open(
                &profile.id,
                &state.store.paths().profile_cache_path(&profile.id),
            )
            .ok()
            .and_then(|c| c.stats().ok())
            .unwrap_or_default();
            (
                false,
                profile.local_base_url(),
                profile.translation.mode,
                cache,
                EngineMetricsSnapshot::default(),
            )
        }
    };

    let vm = state
        .vm_backend
        .status(&profile_id)
        .await
        .map_err(|e| e.to_string())?;

    let chromium = if let Some(cdp_port) = vm.chromium_cdp_port {
        probe_chromium_cdp(&format!("http://127.0.0.1:{cdp_port}")).await
    } else {
        ChromiumStatus {
            available: false,
            cdp_endpoint: "待启动隔离 VM".into(),
            browser_version: None,
            tabs: Vec::new(),
            error: Some("VM 未运行".into()),
        }
    };

    let guest_mcp_preview =
        build_guest_mcp_config("http://127.0.0.1:9222", profile.vm.apple_bridge_enabled);

    Ok(ProfileRuntimeStatus {
        profile_id,
        proxy_running,
        proxy_url,
        mode,
        cache,
        metrics,
        vm,
        chromium,
        guest_mcp_preview,
    })
}

#[tauri::command]
async fn update_vm_settings(
    state: State<'_, AppState>,
    input: VmSettingsInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;
    profile.vm.cpus = input.cpus.clamp(1, 16);
    profile.vm.memory_mb = input.memory_mb.clamp(1024, 32768);
    profile.vm.apple_bridge_enabled = input.apple_bridge_enabled;

    if let Some(mut fp) = input.fingerprint {
        let tz = fp.timezone.trim().to_string();
        if tz.is_empty()
            || !tz
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+' | '.'))
        {
            return Err("时区格式无效，请使用标准 IANA 时区（如 America/New_York、Asia/Tokyo）".into());
        }
        if is_utc_plus_eight_timezone(&tz) && !input.utc_plus_eight {
            return Err("切换到 UTC+8 时区前请先完成两次确认".into());
        }
        fp.timezone = tz;

        let locale = fp.locale.trim().to_string();
        if locale.is_empty() {
            return Err("POSIX Locale 不能为空（如 en_US.UTF-8）".into());
        }
        fp.locale = locale;

        let accept_lang = fp.accept_language.trim().to_string();
        if accept_lang.is_empty() {
            return Err("Accept-Language 不能为空（如 en-US,en;q=0.9）".into());
        }
        fp.accept_language = accept_lang;

        let hostname = fp.hostname.trim().to_ascii_lowercase();
        if hostname.is_empty()
            || hostname.len() > 63
            || !hostname
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            || hostname.starts_with('-')
            || hostname.ends_with('-')
        {
            return Err("主机名无效：仅支持字母、数字与连字符，且不能以连字符开头或结尾".into());
        }
        fp.hostname = hostname;

        let mac = fp.mac_address.trim().to_ascii_lowercase();
        if !validate_mac_address(&mac) {
            return Err("MAC 地址格式无效（需为 6 组十六进制单播地址，如 02:a1:b2:c3:d4:e5）".into());
        }
        fp.mac_address = mac;

        let mid = fp.machine_id.trim().to_ascii_lowercase();
        if mid.len() != 32 || !mid.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("machine_id 必须为 32 位十六进制字符".into());
        }
        fp.machine_id = mid;

        let ua = fp.user_agent.trim().replace("HeadlessChrome/", "Chrome/");
        if ua.is_empty() {
            return Err("User-Agent 不能为空".into());
        }
        fp.user_agent = ua;

        fp.viewport_width = fp.viewport_width.clamp(800, 3840);
        fp.viewport_height = fp.viewport_height.clamp(600, 2160);
        fp.device_scale_factor = if fp.device_scale_factor.is_finite() {
            fp.device_scale_factor.clamp(1.0, 3.0)
        } else {
            1.0
        };

        profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&fp.timezone);
        profile.fingerprint = fp;
    } else {
        profile.vm.utc_plus_eight = input.utc_plus_eight;
        if input.utc_plus_eight && !is_utc_plus_eight_timezone(&profile.fingerprint.timezone) {
            profile.fingerprint.apply_region_preset(Some("SG"), Some("Asia/Singapore"));
        } else if !input.utc_plus_eight && is_utc_plus_eight_timezone(&profile.fingerprint.timezone)
        {
            profile.fingerprint.apply_region_preset(Some("US"), Some("America/New_York"));
        }
    }

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn regenerate_profile_fingerprint(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProfileView, String> {
    let mut profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    profile
        .fingerprint
        .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    let salt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    profile
        .fingerprint
        .regenerate_hardware_ids(&profile.id, salt);
    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn apply_region_fingerprint(
    state: State<'_, AppState>,
    input: ApplyRegionFingerprintInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;
    profile
        .fingerprint
        .ensure_populated(&profile.id, profile.vm.utc_plus_eight);

    let mut preview = profile.fingerprint.clone();
    preview.apply_region_preset(input.country_code.as_deref(), input.timezone.as_deref());
    if is_utc_plus_eight_timezone(&preview.timezone) && !input.utc_plus_eight_confirmed {
        return Err("目标地区属于 UTC+8 时区，请先完成两次确认后再套用".into());
    }

    profile.fingerprint = preview;
    profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);

    let mut translation_changed = false;
    if input.sync_upstream_lang {
        let next_lang = profile.fingerprint.suggested_upstream_lang().to_string();
        if profile.translation.upstream_lang != next_lang {
            profile.translation.upstream_lang = next_lang;
            translation_changed = true;
        }
    }

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    if translation_changed {
        state.restart_proxy_if_running(&profile.id).await?;
    }
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn start_profile_vm(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<VmStatus, String> {
    let _ = state.ensure_proxy_started(&profile_id).await?;
    let raw = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let hydrated = state.hydrate_profile_secrets(raw);
    let mounts: Vec<MountSpec> = hydrated
        .vm
        .shared_dirs
        .iter()
        .enumerate()
        .map(|(i, dir)| {
            let p = PathBuf::from(dir);
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("project-{i}"));
            MountSpec {
                host_path: p,
                guest_tag: name.clone(),
                guest_mount_point: format!("/workspace/{name}"),
                read_only: false,
            }
        })
        .collect();

    state
        .vm_backend
        .start(&hydrated, &mounts)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn stop_profile_vm(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.disconnect(&profile_id).await;
    if let Some(t) = state.vm_console_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    state
        .vm_backend
        .stop(&profile_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn vm_console_attach(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<String, String> {
    let (history, mut rx) = state
        .vm_backend
        .subscribe_console(&profile_id)
        .await
        .map_err(|e| e.to_string())?;

    let mut tasks = state.vm_console_tasks.lock().await;
    if let Some(old) = tasks.remove(&profile_id) {
        old.abort();
    }

    let pid = profile_id.clone();
    let handle = tokio::spawn(async move {
        while let Ok(chunk) = rx.recv().await {
            let _ = app.emit(
                "vm-console-output",
                VmConsoleOutputPayload {
                    profile_id: pid.clone(),
                    data: chunk,
                },
            );
        }
    });
    tasks.insert(profile_id, handle);
    Ok(history)
}

#[tauri::command]
async fn install_guest_tools(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    let (history, _) = state.vm_backend.subscribe_console(&profile_id).await
        .map_err(|e| e.to_string())?;
    let history = history.replace("\x1b[?2004h", "");
    let prompt = history.lines().last().unwrap_or("").trim_end();
    if !prompt.ends_with('#') || !(prompt.contains("root@") || prompt == "#") {
        return Err("请在隔离 VM 中退出 Claude，进入 root shell 后按回车，再点击安装。".into());
    }
    // Encode the fixed installer so guest readline receives one command without
    // interpreting multiline paste, shell quotes or embedded control characters.
    use base64::Engine;
    let script = include_bytes!("../../../../platform/guest-image/install-interactive-tools.sh");
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    let command = format!("( set -o pipefail; echo '{encoded}' | base64 -d | bash ); echo 安装退出码=$?\n");
    state.vm_backend.write_console(&profile_id, command.as_bytes()).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn vm_console_write(
    state: State<'_, AppState>,
    profile_id: String,
    data: String,
) -> Result<(), String> {
    state
        .vm_backend
        .write_console(&profile_id, data.as_bytes())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn download_base_image(
    app: AppHandle,
    state: State<'_, AppState>,
    manifest_url: Option<String>,
) -> Result<BaseImageStatus, String> {
    let mgr = state.vm_backend.image_manager();
    mgr.download_and_verify(manifest_url.as_deref(), |progress| {
        let _ = app.emit("image-download-progress", progress);
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_apple_bridge(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<BridgeExecOutput, String> {
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let authorized: Vec<PathBuf> = profile.vm.shared_dirs.iter().map(PathBuf::from).collect();
    let cwd = authorized
        .first()
        .cloned()
        .ok_or_else(|| "请先至少添加一个授权项目目录再测试 Apple 工具桥接".to_string())?;

    let bridge = AppleHostBridge::new(BridgePolicy {
        enabled: profile.vm.apple_bridge_enabled,
        authorized_dirs: authorized,
        timeout_secs: 30,
    });
    bridge
        .execute_whitelisted_tool("apple_swift", &cwd, &["--version".into()])
        .await
        .map_err(|e| e.to_string())
}

// MARK: - Interactive CDP Screencast VM Browser Commands

#[tauri::command]
async fn vm_browser_connect(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    target_id: Option<String>,
    initial_url: Option<String>,
) -> Result<CdpTargetTab, String> {
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let mut fp = profile.fingerprint.clone();
    fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    state
        .cdp_browser
        .connect(
            app,
            profile_id,
            cdp_port,
            fp,
            profile.vm.cpus,
            target_id,
            initial_url,
        )
        .await
}

#[tauri::command]
async fn vm_browser_disconnect(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    state.cdp_browser.disconnect(&profile_id).await;
    Ok(())
}

#[tauri::command]
async fn vm_browser_list_tabs(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Vec<CdpTargetTab>, String> {
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
    CdpBrowserManager::list_tabs(cdp_port).await
}

#[tauri::command]
async fn vm_browser_new_tab(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    url: Option<String>,
) -> Result<CdpTargetTab, String> {
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let mut fp = profile.fingerprint.clone();
    fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    let target_url = url.as_deref().unwrap_or("https://claude.ai").to_string();
    // Create about:blank first so CDP fingerprint overrides are applied before navigating to target_url.
    let tab = CdpBrowserManager::create_tab(cdp_port, "about:blank").await?;
    state
        .cdp_browser
        .connect(
            app,
            profile_id,
            cdp_port,
            fp,
            profile.vm.cpus,
            Some(tab.id.clone()),
            Some(target_url),
        )
        .await
}

#[tauri::command]
async fn vm_browser_navigate(
    state: State<'_, AppState>,
    profile_id: String,
    url: String,
) -> Result<(), String> {
    state.cdp_browser.navigate(&profile_id, &url).await
}

#[tauri::command]
async fn vm_browser_reload(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.reload(&profile_id).await
}

#[tauri::command]
async fn vm_browser_history(
    state: State<'_, AppState>,
    profile_id: String,
    delta: i32,
) -> Result<(), String> {
    state.cdp_browser.history_delta(&profile_id, delta).await
}

#[tauri::command]
async fn vm_browser_mouse(
    state: State<'_, AppState>,
    profile_id: String,
    event: MouseInputEvent,
) -> Result<(), String> {
    state.cdp_browser.mouse_event(&profile_id, event).await
}

#[tauri::command]
async fn vm_browser_key(
    state: State<'_, AppState>,
    profile_id: String,
    event: KeyInputEvent,
) -> Result<(), String> {
    state.cdp_browser.key_event(&profile_id, event).await
}

// MARK: - Host PTY Commands

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn pty_spawn(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    auto_launch_claude: bool,
) -> Result<String, String> {
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    state.pty.spawn(
        app,
        pty::PtySpawnOptions {
            session_id,
            cwd,
            proxy_url: proxy_url.clone(),
            cols,
            rows,
            auto_launch_claude,
        },
    )?;
    Ok(proxy_url)
}

#[tauri::command]
fn pty_write(state: State<'_, AppState>, session_id: String, data: String) -> Result<(), String> {
    state.pty.write(&session_id, &data)
}

#[tauri::command]
fn pty_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.pty.resize(&session_id, cols, rows)
}

#[tauri::command]
fn pty_close(state: State<'_, AppState>, session_id: String) {
    state.pty.close(&session_id);
}

#[tauri::command]
async fn open_in_system_terminal(
    state: State<'_, AppState>,
    profile_id: String,
    cwd: Option<String>,
) -> Result<(), String> {
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    pty::open_in_system_terminal(cwd.as_deref(), &proxy_url)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_state,
            create_profile,
            delete_profile,
            set_active_profile,
            set_translation_mode,
            save_translation_settings,
            save_static_proxy_settings,
            probe_profile_proxy,
            add_project_dir,
            remove_project_dir,
            start_proxy,
            stop_proxy,
            get_profile_runtime_status,
            update_vm_settings,
            regenerate_profile_fingerprint,
            apply_region_fingerprint,
            start_profile_vm,
            stop_profile_vm,
            vm_console_attach,
            vm_console_write,
            install_guest_tools,
            download_base_image,
            test_apple_bridge,
            vm_browser_connect,
            vm_browser_disconnect,
            vm_browser_list_tabs,
            vm_browser_new_tab,
            vm_browser_navigate,
            vm_browser_reload,
            vm_browser_history,
            vm_browser_mouse,
            vm_browser_key,
            pty_spawn,
            pty_write,
            pty_resize,
            pty_close,
            open_in_system_terminal,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event
                && window.label() == "main"
                && let Some(state) = window.try_state::<AppState>()
            {
                state.pty.close_all();
                let cdp = state.cdp_browser.clone();
                let vm_backend = Arc::clone(&state.vm_backend);
                tauri::async_runtime::block_on(async move {
                    cdp.disconnect_all().await;
                    vm_backend.stop_all().await;
                });
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running ClauDaddy desktop application");
}
