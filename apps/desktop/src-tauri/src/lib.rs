mod cdp_browser;
mod diagnostics;
mod keychain;
mod pty;
mod singbox;
mod updater;
mod vm_agent;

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
use claudaddy_gateway::{
    ProxyProbeResult, SubscriptionNodeItem, detect_host_system_proxy,
    extract_clash_proxy_provider_urls, parse_subscription_nodes_with_warnings,
    probe_static_proxy, validate_any_proxy_spec,
};
use claudaddy_proxy::{
    EngineMetricsSnapshot, OpenAiCompatibleTranslator, RunningProxy, TranslationEngine,
    start_profile_proxy,
};
use claudaddy_vm::{
    BaseImageStatus, CdpTargetTab, ChromiumStatus, MacVzBackend, MountSpec, VmBackend, VmState,
    VmStatus, VzHostCapabilities, build_guest_mcp_config, probe_chromium_cdp,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

use crate::cdp_browser::{CdpBrowserManager, KeyInputEvent, MouseInputEvent};
use crate::pty::PtyManager;
use crate::singbox::SingBoxManager;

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
    pub last_ip_isp: Option<String>,
    pub last_ip_is_isp: Option<bool>,
    pub shared_dirs: Vec<String>,
    pub project_mounts: Vec<claudaddy_core::ResolvedProjectMount>,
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
    pub corrupted_profiles: Vec<claudaddy_core::CorruptedProfile>,
    pub active_profile_id: Option<String>,
    pub local_claude_version: Option<String>,
    pub apple_bridge_supported: bool,
    pub vz_capabilities: Option<VzHostCapabilities>,
    pub base_image: BaseImageStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileRuntimeStatus {
    pub mounts_pending_restart: bool,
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
    pub attachment: Option<String>,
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
    #[serde(default)]
    pub reuse_translation_from: Option<String>,
    pub static_proxy_spec: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub utc_plus_eight_confirmed: bool,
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
    #[serde(default)]
    pub reuse_from_profile_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StaticProxySettingsInput {
    pub profile_id: String,
    pub enabled: bool,
    pub raw_spec: Option<String>,
    pub kill_switch: bool,
    #[serde(default)]
    pub direct_confirmed: bool,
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
    proxy_operations: Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>,
    pty: PtyManager,
    vm_backend: Arc<MacVzBackend>,
    vm_console_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    cdp_browser: CdpBrowserManager,
    singbox: SingBoxManager,
    base_image_lock: Mutex<()>,
}

impl AppState {
    fn new() -> Self {
        Self::with_paths(AppPaths::resolve())
    }

    fn with_paths(paths: AppPaths) -> Self {
        let store = ProfileStore::new(paths.clone());
        let _ = store.ensure_default_profile();
        let vm_backend = Arc::new(MacVzBackend::new(paths, None));
        Self {
            store,
            proxies: Mutex::new(HashMap::new()),
            proxy_operations: Mutex::new(HashMap::new()),
            pty: PtyManager::new(),
            vm_backend,
            vm_console_tasks: Mutex::new(HashMap::new()),
            cdp_browser: CdpBrowserManager::new(),
            singbox: SingBoxManager::new(),
            base_image_lock: Mutex::new(()),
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

    /// Hydrate secrets from Keychain and, if the profile uses a multi-protocol node URI
    /// (`vless://`, `vmess://`, `trojan://`, `ss://`, `hysteria2://`, `singbox://`),
    /// ensure its dedicated local `sing-box` SOCKS5 bridge is running and rewrite
    /// `profile.static_proxy` to that loopback bridge.
    async fn resolve_runtime_profile(&self, raw: ProfileConfig) -> Result<ProfileConfig, String> {
        let mut hydrated = self.hydrate_profile_secrets(raw);
        let vm_dir = self.store.paths().profile_vm_dir(&hydrated.id);
        hydrated.static_proxy = self
            .singbox
            .ensure_effective_proxy(&hydrated.id, &vm_dir, &hydrated.static_proxy)
            .await?;
        Ok(hydrated)
    }

    fn build_profile_view(&self, raw: &ProfileConfig, running: bool) -> ProfileView {
        let hydrated = self.hydrate_profile_secrets(raw.clone());
        let eff_key = hydrated.translation.effective_api_key();
        let proxy_preview = hydrated
            .static_proxy
            .raw_spec
            .as_deref()
            .and_then(|s| validate_any_proxy_spec(s).ok());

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
            last_ip_isp: raw.static_proxy.last_ip_isp.clone(),
            last_ip_is_isp: raw.static_proxy.last_ip_is_isp,
            shared_dirs: raw.vm.shared_dirs.clone(),
            project_mounts: raw.vm.resolved_project_mounts(),
            vm_cpus: raw.vm.cpus,
            utc_plus_eight: raw.vm.utc_plus_eight,
            vm_memory_mb: raw.vm.memory_mb,
            apple_bridge_enabled: raw.vm.apple_bridge_enabled,
            fingerprint,
            proxy_running: running,
        }
    }

    async fn lock_proxy(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.proxy_operations.lock().await;
            locks.retain(|_, weak| weak.strong_count() > 0);
            if let Some(lock) = locks.get(id).and_then(std::sync::Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(id.to_owned(), Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    async fn ensure_proxy_started(&self, profile_id: &str) -> Result<String, String> {
        let _operation = self.lock_proxy(profile_id).await;
        self.start_proxy_locked(profile_id).await
    }

    async fn start_proxy_locked(&self, profile_id: &str) -> Result<String, String> {
        if let Some(existing) = self.proxies.lock().await.get(profile_id) {
            return Ok(existing.base_url());
        }
        let raw = self.store.load_profile(profile_id).map_err(|e| e.to_string())?;
        let hydrated = self.resolve_runtime_profile(raw).await?;
        let cache = ProfileCache::open(
            &hydrated.id,
            &self.store.paths().profile_cache_path(&hydrated.id),
        )
        .map_err(|e| e.to_string())?;
        let running = start_profile_proxy(hydrated, cache, Some(self.store.clone()))
            .await
            .map_err(|e| e.to_string())?;
        let url = running.base_url();
        self.proxies.lock().await.insert(profile_id.to_string(), running);
        Ok(url)
    }

    async fn restart_proxy_if_running(&self, profile_id: &str) -> Result<(), String> {
        let _operation = self.lock_proxy(profile_id).await;
        self.restart_proxy_locked(profile_id).await
    }

    async fn restart_proxy_locked(&self, profile_id: &str) -> Result<(), String> {
        let old = {
            let mut proxies = self.proxies.lock().await;
            proxies.remove(profile_id)
        };
        if let Some(old) = old {
            old.shutdown().await;
            self.start_proxy_locked(profile_id).await?;
        }
        Ok(())
    }

    async fn resolve_cdp_port(&self, profile_id: &str) -> Result<u16, String> {
        if let Some(p) = self.vm_backend.host_cdp_port(profile_id).await {
            return Ok(p);
        }
        Err("请先启动当前隔离虚拟机".into())
    }

    async fn resolve_agent_endpoint(&self, profile_id: &str) -> Result<(u16, String), String> {
        if let Some(ep) = self.vm_backend.host_agent_endpoint(profile_id).await {
            return Ok(ep);
        }
        Err("请先启动当前隔离虚拟机".into())
    }

    /// Automatically hot-apply VM / hardware fingerprint changes (MAC, machine_id, hostname,
    /// timezone, locale, UA, CPU/RAM) if the VM is currently running so users never have to
    /// manually stop/restart the VM after saving.
    async fn apply_vm_changes_immediately(&self, profile_id: &str) -> Result<bool, String> {
        let st = self.vm_backend.status(profile_id).await.map_err(|e| e.to_string())?;
        if st.state != VmState::Running {
            return Ok(false);
        }
        self.cdp_browser.disconnect(profile_id).await;
        if let Some(t) = self.vm_console_tasks.lock().await.remove(profile_id) {
            t.abort();
        }
        self.vm_backend.stop(profile_id).await.map_err(|e| e.to_string())?;
        let _ = self.ensure_proxy_started(profile_id).await?;
        let raw = self.store.load_profile(profile_id).map_err(|e| e.to_string())?;
        let hydrated = self.resolve_runtime_profile(raw).await?;
        let mounts = build_profile_mounts(&hydrated);
        self.vm_backend
            .start(&hydrated, &mounts)
            .await
            .map_err(|e| format!("配置已保存，但自动应用到运行中虚拟机失败：{e}"))?;
        Ok(true)
    }
}

fn build_profile_mounts(profile: &ProfileConfig) -> Vec<MountSpec> {
    profile.vm.resolved_project_mounts().into_iter().map(|mount| MountSpec {
        host_path: PathBuf::from(mount.host_path),
        guest_tag: mount.guest_name,
        guest_mount_point: mount.guest_path,
        read_only: false,
    }).collect()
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

/// Copy a user-picked host file into the selected project directory so the
/// guest Claude Code can read it, and return the staged host path. The caller
/// maps that path to the corresponding guest path and references it in the
/// prompt. Files are capped to keep chat requests reasonable.
#[tauri::command]
fn stage_attachment(host_dir: String, source_path: String) -> Result<String, String> {
    let source = PathBuf::from(&source_path);
    if !source.is_file() {
        return Err("附件不存在或不是文件".into());
    }
    let metadata = std::fs::metadata(&source).map_err(|e| format!("读取附件失败: {e}"))?;
    if metadata.len() > 25 * 1024 * 1024 {
        return Err("附件不能超过 25MB".into());
    }
    let directory = PathBuf::from(&host_dir);
    if !directory.is_dir() {
        return Err("项目目录不存在".into());
    }
    let raw_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment");
    let safe_name: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let folder = directory.join(".claudaddy-attachments");
    std::fs::create_dir_all(&folder).map_err(|e| format!("创建附件目录失败: {e}"))?;
    let destination = folder.join(format!("{stamp}-{safe_name}"));
    std::fs::copy(&source, &destination).map_err(|e| format!("复制附件失败: {e}"))?;
    Ok(destination.to_string_lossy().to_string())
}

#[tauri::command]
fn stage_attachment_bytes(
    host_dir: String,
    file_name: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("附件内容为空".into());
    }
    if bytes.len() > 25 * 1024 * 1024 {
        return Err("附件不能超过 25MB".into());
    }
    let directory = PathBuf::from(&host_dir);
    if !directory.is_dir() {
        return Err("项目目录不存在".into());
    }
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let final_name = if safe_name.trim_matches('.').is_empty() {
        "pasted-image.png".to_string()
    } else {
        safe_name
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let folder = directory.join(".claudaddy-attachments");
    std::fs::create_dir_all(&folder).map_err(|e| format!("创建附件目录失败: {e}"))?;
    let destination = folder.join(format!("{stamp}-{final_name}"));
    std::fs::write(&destination, &bytes).map_err(|e| format!("保存附件失败: {e}"))?;
    Ok(destination.to_string_lossy().to_string())
}

/// Translate short, display-only strings (TodoWrite labels, etc.) into the
/// profile's configured target language. This reuses the running proxy's
/// translation engine and SQLite cache when available, never mutates tool JSON,
/// and falls back to the original strings on any failure.
#[tauri::command]
async fn translate_ui_texts(
    state: State<'_, AppState>,
    profile_id: String,
    texts: Vec<String>,
) -> Result<Vec<String>, String> {
    if texts.is_empty() {
        return Ok(texts);
    }
    let raw = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    if raw.translation.mode == TranslationMode::Off {
        return Ok(texts);
    }

    let running_engine = {
        let proxies = state.proxies.lock().await;
        proxies
            .get(&profile_id)
            .map(|proxy| Arc::clone(proxy.state.engine()))
    };

    let engine = match running_engine {
        Some(engine) => engine,
        None => {
            let profile = state.resolve_runtime_profile(raw).await?;
            if profile.translation.effective_api_key().is_none() {
                return Ok(texts);
            }
            let cache = ProfileCache::open(
                &profile.id,
                &state.store.paths().profile_cache_path(&profile.id),
            )
            .map_err(|e| e.to_string())?;
            let translator = OpenAiCompatibleTranslator::routed(
                profile.translation.clone(),
                &profile.static_proxy,
            )
            .map_err(|e| e.to_string())?;
            Arc::new(TranslationEngine::new(
                Arc::new(translator),
                cache,
                profile.translation.target_lang.clone(),
                profile.translation.upstream_lang.clone(),
            ))
        }
    };

    Ok(engine.translate_ui_texts(&texts).await)
}

/// Translate a user prompt into the profile's configured upstream language before
/// it is sent to the official Claude Code CLI. Code blocks, paths, URLs and command
/// placeholders are masked by the same protective pipeline used by the proxy.
#[tauri::command]
async fn translate_prompt(
    state: State<'_, AppState>,
    profile_id: String,
    text: String,
) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(text);
    }
    let raw = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    if raw.translation.mode == TranslationMode::Off {
        return Ok(text);
    }

    let running_engine = {
        let proxies = state.proxies.lock().await;
        proxies
            .get(&profile_id)
            .map(|proxy| Arc::clone(proxy.state.engine()))
    };
    let engine = match running_engine {
        Some(engine) => engine,
        None => {
            let profile = state.resolve_runtime_profile(raw).await?;
            if profile.translation.effective_api_key().is_none() {
                return Err("尚未配置翻译 API Key".into());
            }
            let cache = ProfileCache::open(
                &profile.id,
                &state.store.paths().profile_cache_path(&profile.id),
            )
            .map_err(|e| e.to_string())?;
            let translator = OpenAiCompatibleTranslator::routed(
                profile.translation.clone(),
                &profile.static_proxy,
            )
            .map_err(|e| e.to_string())?;
            Arc::new(TranslationEngine::new(
                Arc::new(translator),
                cache,
                profile.translation.target_lang.clone(),
                profile.translation.upstream_lang.clone(),
            ))
        }
    };

    engine
        .translate_user_to_english(&text)
        .await
        .map_err(|e| e.to_string())
}

include!("commands/profile_commands.rs");
include!("commands/network_commands.rs");
include!("commands/vm_commands.rs");
include!("commands/official.rs");
include!("commands/guest_display.rs");
include!("commands/guest_commands.rs");
include!("commands/terminal_commands.rs");
include!("commands/system_commands.rs");

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let app_state = AppState::new();
    diagnostics::install_crash_hook(app_state.store.paths().data_dir().to_path_buf());

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
                let check_updates = MenuItemBuilder::with_id("check-for-updates", "Check for Updates…")
                    .build(app)?;
                let export_diag = MenuItemBuilder::with_id("export-diagnostics", "导出本地诊断与崩溃日志…")
                    .build(app)?;
                let app_submenu = SubmenuBuilder::new(app, "Claudaddy")
                    .item(&PredefinedMenuItem::about(app, Some("About Claudaddy"), None)?)
                    .item(&check_updates)
                    .item(&export_diag)
                    .separator()
                    .item(&PredefinedMenuItem::services(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::hide(app, Some("Hide Claudaddy"))?)
                    .item(&PredefinedMenuItem::hide_others(app, None)?)
                    .item(&PredefinedMenuItem::show_all(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::quit(app, Some("Quit Claudaddy"))?)
                    .build()?;
                let edit_submenu = SubmenuBuilder::new(app, "Edit")
                    .item(&PredefinedMenuItem::undo(app, None)?)
                    .item(&PredefinedMenuItem::redo(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::cut(app, None)?)
                    .item(&PredefinedMenuItem::copy(app, None)?)
                    .item(&PredefinedMenuItem::paste(app, None)?)
                    .item(&PredefinedMenuItem::select_all(app, None)?)
                    .build()?;
                let window_submenu = SubmenuBuilder::new(app, "Window")
                    .item(&PredefinedMenuItem::minimize(app, None)?)
                    .item(&PredefinedMenuItem::close_window(app, None)?)
                    .build()?;
                let menu = MenuBuilder::new(app)
                    .item(&app_submenu)
                    .item(&edit_submenu)
                    .item(&window_submenu)
                    .build()?;
                app.set_menu(menu)?;
            }
            Ok(())
        })
        .on_menu_event(|app, event| {
            let action = match event.id().as_ref() {
                "check-for-updates" => Some("check_for_updates"),
                "export-diagnostics" => Some("export_diagnostics"),
                _ => None,
            };
            if let Some(kind) = action {
                if let Some(main_win) = app.get_webview_window("main") {
                    let _ = main_win.show();
                    let _ = main_win.set_focus();
                }
                let _ = app.emit_to("main", "app-menu-action", kind);
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_state,
            create_profile,
            delete_profile,
            set_active_profile,
            set_translation_mode,
            save_translation_settings,
            apply_translation_to_all_profiles,
            get_saved_subscription,
            clear_saved_subscription,
            parse_proxy_subscription,
            save_static_proxy_settings,
            probe_profile_proxy,
            check_for_updates,
            install_signed_update,
            relaunch_app,
            record_frontend_crash,
            get_diagnostics_overview,
            export_diagnostics_bundle,
            reveal_in_finder,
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
            install_bundled_base_image,
            download_base_image,
            test_apple_bridge,
            translate_code_draft, guest_display,
            translate_ui_texts,
            translate_prompt,
            stage_attachment,
            stage_attachment_bytes,
            install_browser_translation_extensions,
            vm_agent_status,
            vm_agent_install_claude,
            vm_agent_auth_login,
            vm_agent_auth_submit_code,
            vm_agent_auth_cancel,
            vm_agent_auth_logout,
            vm_agent_list_sessions,
            vm_agent_get_session,
            vm_agent_delete_session,
            vm_agent_list_models,
            vm_agent_account_usage,
            vm_agent_list_plugins,
            vm_agent_toggle_mcp,
            vm_agent_add_mcp,
            vm_agent_remove_mcp,
            vm_agent_plugin_cli,
            vm_agent_chat_send,
            vm_agent_chat_abort,
            vm_browser_connect,
            vm_browser_disconnect,
            vm_browser_list_tabs,
            vm_browser_new_tab,
            vm_browser_close_tab,
            vm_browser_navigate,
            vm_browser_reload,
            vm_browser_language,
            vm_browser_stop,
            vm_browser_resize,
            vm_browser_eval,
            vm_browser_history,
            vm_browser_mouse,
            vm_browser_key,
            pty_spawn,
            pty_write,
            pty_resize,
            pty_close,
            vm_console_resize,
            open_in_system_terminal,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event
                && let Some(id) = window.label().strip_prefix("terminal-")
            {
                let _ = window.emit_to("main", "terminal-window-closed", id);
            }
            if let tauri::WindowEvent::Destroyed = event
                && window.label() == "main"
                && let Some(state) = window.try_state::<AppState>()
            {
                for (label, child) in window.app_handle().webview_windows() {
                    if label.starts_with("terminal-") { let _ = child.close(); }
                }
                state.pty.close_all();
                let cdp = state.cdp_browser.clone();
                let singbox = state.singbox.clone();
                let vm_backend = Arc::clone(&state.vm_backend);
                tauri::async_runtime::block_on(async move {
                    cdp.disconnect_all().await;
                    vm_backend.stop_all().await;
                    singbox.stop_all().await;
                });
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Claudaddy desktop application");
}

#[cfg(test)]
mod review_regressions;
