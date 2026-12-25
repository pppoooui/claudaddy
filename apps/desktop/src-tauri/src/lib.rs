mod cdp_browser;
mod diagnostics;
mod keychain;
mod pty;
mod singbox;
mod updater;
mod vm_agent;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use claudaddy_bridge::{AppleHostBridge, BridgeExecOutput, BridgePolicy};
use claudaddy_core::{
    AppPaths, CacheStats, DeviceFingerprintConfig, ProfileCache, ProfileConfig, ProfileStore,
    TranslationMode, TranslationProviderKind, is_utc_plus_eight_timezone, redact_secret,
    validate_mac_address,
};
use claudaddy_gateway::{
    ProxyProbeResult, SubscriptionNodeItem, detect_host_system_proxy,
    extract_clash_proxy_provider_urls, is_blocked_ip, is_singbox_node_spec,
    parse_subscription_nodes_with_warnings, probe_static_proxy, validate_any_proxy_spec,
    validate_public_hostname,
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
    #[serde(default)]
    pub subscription_node_id: Option<String>,
    pub kill_switch: bool,
    #[serde(default)]
    pub direct_confirmed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyTranslationAllResult {
    pub updated_count: usize,
    pub saved_count: usize,
    pub hot_applied_count: usize,
    pub pending_start_count: usize,
    pub failed_profiles: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrowserAction {
    Zoom { zoom_pct: u32 },
    CopySelection,
    InspectPoint { x: f64, y: f64 },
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
    vm_operations: Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>,
    pty: PtyManager,
    vm_backend: Arc<MacVzBackend>,
    vm_console_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    vm_agent_streams: vm_agent::VmAgentStreamManager,
    guest_display_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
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
            vm_operations: Mutex::new(HashMap::new()),
            pty: PtyManager::new(),
            vm_backend,
            vm_console_tasks: Mutex::new(HashMap::new()),
            vm_agent_streams: vm_agent::VmAgentStreamManager::new(),
            guest_display_tasks: Mutex::new(HashMap::new()),
            cdp_browser: CdpBrowserManager::new(),
            singbox: SingBoxManager::new(),
            base_image_lock: Mutex::new(()),
        }
    }

    fn hydrate_profile_secrets(&self, mut profile: ProfileConfig) -> ProfileConfig {
        // Honor explicit profile.json values (e.g. written by CLI) over Keychain.
        let has_inline_api_key = profile
            .translation
            .api_key
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_inline_api_key
            && profile.translation.api_key_ref.is_some()
            && let Some(kc_key) = keychain::get_secret(&profile.id, "translator_api_key")
        {
            profile.translation.api_key = Some(kc_key);
        }

        let has_inline_proxy = profile
            .static_proxy
            .raw_spec
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_inline_proxy
            && (profile.static_proxy.spec_ref.is_some() || profile.static_proxy.enabled)
            && let Some(kc_proxy) = keychain::get_secret(&profile.id, "static_proxy_spec")
        {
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

    async fn lock_vm(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.vm_operations.lock().await;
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
        let _vm_guard = self.lock_vm(profile_id).await;
        let st = self.vm_backend.status(profile_id).await.map_err(|e| e.to_string())?;
        if st.state != VmState::Running {
            return Ok(false);
        }
        self.cdp_browser.disconnect(profile_id).await;
        self.vm_agent_streams.abort_profile(profile_id).await;
        if let Some(t) = self.vm_console_tasks.lock().await.remove(profile_id) {
            t.abort();
        }
        if let Some(t) = self.guest_display_tasks.lock().await.remove(profile_id) {
            t.abort();
        }
        self.vm_backend.stop(profile_id).await.map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(
            self.store
                .paths()
                .profile_vm_dir(profile_id)
                .join("official-display"),
        );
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

fn require_main_or_workspace(window: &tauri::Window) -> Result<(), String> {
    let label = window.label();
    if label == "main" || label.starts_with("workspace-") {
        Ok(())
    } else {
        Err(format!("当前窗口 ({label}) 无权调用此操作"))
    }
}

fn require_not_guest_display(window: &tauri::Window) -> Result<(), String> {
    let label = window.label();
    if label.starts_with("desktop-") {
        Err("访客桌面窗口无权调用宿主机终端/控制台接口".into())
    } else {
        Ok(())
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

const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;

#[cfg(unix)]
fn unix_o_nofollow_flag() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x0100
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        0o100000
    }
    #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
    {
        0o400000
    }
}

fn is_sensitive_source_path(canon_source: &Path, data_dir: &Path) -> bool {
    let data_canon = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if canon_source == data_canon || canon_source.starts_with(&data_canon) {
        return true;
    }
    for sys in [
        Path::new("/etc"),
        Path::new("/private/etc"),
        Path::new("/System"),
        Path::new("/var/root"),
        Path::new("/private/var/root"),
    ] {
        if canon_source == sys || canon_source.starts_with(sys) {
            return true;
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let home_canon = std::fs::canonicalize(&home).unwrap_or(home);
        for rel in [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            "Library/Keychains",
        ] {
            let blocked = home_canon.join(rel);
            if canon_source == blocked || canon_source.starts_with(&blocked) {
                return true;
            }
        }
    }
    false
}

fn resolve_authorized_attachment_dir(
    state: &AppState,
    profile_id: &str,
    host_dir: &str,
) -> Result<PathBuf, String> {
    let profile = state
        .store
        .load_profile(profile_id)
        .map_err(|e| e.to_string())?;
    let directory = PathBuf::from(host_dir);
    if !directory.is_dir() {
        return Err("项目目录不存在".into());
    }
    let canon_dir =
        std::fs::canonicalize(&directory).map_err(|e| format!("无法规范化项目目录: {e}"))?;

    let authorized = profile.vm.shared_dirs.iter().any(|shared| {
        std::fs::canonicalize(shared)
            .map(|c| c == canon_dir)
            .unwrap_or(false)
    });
    if !authorized {
        return Err("目标目录不属于当前虚拟机的已授权共享目录".into());
    }

    let folder = canon_dir.join(".claudaddy-attachments");
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("安全拦截：附件目录 .claudaddy-attachments 是符号链接，已拒绝写入".into());
            }
            if !meta.is_dir() {
                return Err("附件目录路径不是有效文件夹".into());
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&folder).map_err(|e| format!("创建附件目录失败: {e}"))?;
        }
        Err(err) => return Err(format!("检查附件目录失败: {err}")),
    }

    let canon_folder =
        std::fs::canonicalize(&folder).map_err(|e| format!("无法规范化附件目录: {e}"))?;
    if !canon_folder.starts_with(&canon_dir) || canon_folder == canon_dir {
        return Err("安全拦截：附件目录超出项目目录边界".into());
    }
    Ok(canon_folder)
}

fn open_exclusive_attachment_file(
    folder: &Path,
    safe_name: &str,
) -> Result<(PathBuf, std::fs::File), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let nonce = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let destination = folder.join(format!("{stamp}-{nonce}-{safe_name}"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
        opts.custom_flags(unix_o_nofollow_flag());
    }
    let file = opts
        .open(&destination)
        .map_err(|e| format!("创建附件文件失败: {e}"))?;
    Ok((destination, file))
}

fn sanitize_attachment_name(raw_name: &str, fallback: &str) -> String {
    let clean: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('.');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        clean
    }
}

fn stage_attachment_impl(
    state: &AppState,
    profile_id: &str,
    host_dir: &str,
    source_path: &str,
) -> Result<String, String> {
    let source = PathBuf::from(source_path);
    let src_lmeta = std::fs::symlink_metadata(&source).map_err(|_| "附件不存在或无法读取".to_string())?;
    if src_lmeta.file_type().is_symlink() {
        return Err("安全拦截：不允许通过符号链接添加附件".into());
    }
    if !src_lmeta.is_file() {
        return Err("附件不存在或不是常规文件".into());
    }
    let canon_source =
        std::fs::canonicalize(&source).map_err(|e| format!("读取附件路径失败: {e}"))?;
    if is_sensitive_source_path(&canon_source, state.store.paths().data_dir()) {
        return Err("安全拦截：禁止从系统敏感目录或凭据目录读取附件".into());
    }

    let mut read_opts = std::fs::OpenOptions::new();
    read_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        read_opts.custom_flags(unix_o_nofollow_flag());
    }
    let src_file = read_opts
        .open(&canon_source)
        .map_err(|e| format!("打开附件失败: {e}"))?;
    let meta = src_file
        .metadata()
        .map_err(|e| format!("读取附件元信息失败: {e}"))?;
    if !meta.is_file() {
        return Err("附件不是常规文件".into());
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err("附件不能超过 25MB".into());
    }

    let folder = resolve_authorized_attachment_dir(state, profile_id, host_dir)?;
    let raw_name = canon_source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment");
    let safe_name = sanitize_attachment_name(raw_name, "attachment");
    let (destination, mut dst_file) = open_exclusive_attachment_file(&folder, &safe_name)?;

    let mut limited = src_file.take(MAX_ATTACHMENT_BYTES + 1);
    let copied = std::io::copy(&mut limited, &mut dst_file).map_err(|e| {
        let _ = std::fs::remove_file(&destination);
        format!("复制附件失败: {e}")
    })?;
    if copied > MAX_ATTACHMENT_BYTES {
        drop(dst_file);
        let _ = std::fs::remove_file(&destination);
        return Err("附件不能超过 25MB".into());
    }
    dst_file.flush().map_err(|e| format!("写入附件失败: {e}"))?;
    Ok(destination.to_string_lossy().to_string())
}

fn stage_attachment_bytes_impl(
    state: &AppState,
    profile_id: &str,
    host_dir: &str,
    file_name: &str,
    bytes: &[u8],
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("附件内容为空".into());
    }
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err("附件不能超过 25MB".into());
    }
    let folder = resolve_authorized_attachment_dir(state, profile_id, host_dir)?;
    let final_name = sanitize_attachment_name(file_name, "pasted-image.png");
    let (destination, mut dst_file) = open_exclusive_attachment_file(&folder, &final_name)?;
    dst_file.write_all(bytes).map_err(|e| {
        let _ = std::fs::remove_file(&destination);
        format!("保存附件失败: {e}")
    })?;
    dst_file.flush().map_err(|e| format!("刷新附件失败: {e}"))?;
    Ok(destination.to_string_lossy().to_string())
}

/// Copy a user-picked host file into the selected authorized project directory so the
/// guest Claude Code can read it, and return the staged host path.
#[tauri::command]
fn stage_attachment(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    host_dir: String,
    source_path: String,
) -> Result<String, String> {
    require_main_or_workspace(&window)?;
    stage_attachment_impl(&state, &profile_id, &host_dir, &source_path)
}

#[tauri::command]
fn stage_attachment_bytes(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    host_dir: String,
    file_name: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    require_main_or_workspace(&window)?;
    stage_attachment_bytes_impl(&state, &profile_id, &host_dir, &file_name, &bytes)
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

    let mut _ephemeral_sb = None;
    let engine = match running_engine {
        Some(engine) => engine,
        None => {
            let mut profile = state.hydrate_profile_secrets(raw);
            if profile.translation.effective_api_key().is_none() {
                return Ok(texts);
            }
            let vm_dir = state.store.paths().profile_vm_dir(&profile.id);
            let (eff_proxy, guard) = state
                .singbox
                .resolve_ephemeral_proxy(&profile.id, &vm_dir, &profile.static_proxy)
                .await?;
            profile.static_proxy = eff_proxy;
            _ephemeral_sb = guard;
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
    let mut _ephemeral_sb = None;
    let engine = match running_engine {
        Some(engine) => engine,
        None => {
            let mut profile = state.hydrate_profile_secrets(raw);
            if profile.translation.effective_api_key().is_none() {
                return Err("尚未配置翻译 API Key".into());
            }
            let vm_dir = state.store.paths().profile_vm_dir(&profile.id);
            let (eff_proxy, guard) = state
                .singbox
                .resolve_ephemeral_proxy(&profile.id, &vm_dir, &profile.static_proxy)
                .await?;
            profile.static_proxy = eff_proxy;
            _ephemeral_sb = guard;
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

include!("commands/project_license.rs");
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
                let app_submenu = SubmenuBuilder::new(app, "Claudaddy")
                    .item(&PredefinedMenuItem::about(app, Some("About Claudaddy"), None)?)
                    .item(&check_updates)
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
            clear_subscription_fetch_proxy,
            parse_proxy_subscription,
            save_static_proxy_settings,
            probe_profile_proxy,
            check_for_updates,
            install_signed_update,
            relaunch_app,
            open_external_url,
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
            preview_mitnc,
            add_project_mitnc,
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
            vm_agent_context_usage,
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
            vm_browser_action,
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
                && let Some(id) = window.label().strip_prefix("desktop-")
            {
                let pid = id.to_string();
                let app_h = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(st) = app_h.try_state::<AppState>()
                        && let Some(handle) = st.guest_display_tasks.lock().await.remove(&pid)
                    {
                        handle.abort();
                    }
                });
            }
            if let tauri::WindowEvent::Destroyed = event
                && window.label() == "main"
            {
                cleanup_all_runtime(window.app_handle());
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building Claudaddy desktop application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                cleanup_all_runtime(app_handle);
            }
        });
}

static CLEANUP_DONE: AtomicBool = AtomicBool::new(false);

fn cleanup_all_runtime(app: &AppHandle) {
    if CLEANUP_DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    for (label, child) in app.webview_windows() {
        if label.starts_with("terminal-")
            || label.starts_with("workspace-")
            || label.starts_with("desktop-")
        {
            let _ = child.close();
        }
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.pty.close_all();
        let cdp = state.cdp_browser.clone();
        let singbox = state.singbox.clone();
        let vm_backend = Arc::clone(&state.vm_backend);
        let agent_streams = state.vm_agent_streams.clone();
        tauri::async_runtime::block_on(async {
            for (_, handle) in state.vm_console_tasks.lock().await.drain() {
                handle.abort();
            }
            for (_, handle) in state.guest_display_tasks.lock().await.drain() {
                handle.abort();
            }
            agent_streams.abort_all().await;
            cdp.disconnect_all().await;

            let running_proxies: Vec<RunningProxy> = state
                .proxies
                .lock()
                .await
                .drain()
                .map(|(_, p)| p)
                .collect();
            let _ = tokio::time::timeout(Duration::from_secs(5), async {
                for proxy in running_proxies {
                    proxy.shutdown().await;
                }
            })
            .await;

            vm_backend.stop_all().await;
            if let Ok(profiles) = state.store.list_profiles() {
                for p in profiles {
                    let _ = std::fs::remove_file(
                        state
                            .store
                            .paths()
                            .profile_vm_dir(&p.id)
                            .join("official-display"),
                    );
                }
            }
            singbox.stop_all().await;
        });
    }
}

#[cfg(test)]
mod review_regressions;
