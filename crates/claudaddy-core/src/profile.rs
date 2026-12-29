use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};

pub const DEFAULT_UPSTREAM_BASE_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-chat";
pub const DEFAULT_PROXY_START_PORT: u16 = 18081;
/// Clean desktop Chromium UA matching Debian 12 arm64 Chromium 156 without `HeadlessChrome`.
pub const DEFAULT_CHROMIUM_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranslationMode {
    /// Target language only (e.g. pure Chinese UI output).
    ZhOnly,
    /// Original English prose alongside target language translation (default).
    #[default]
    Bilingual,
    /// Translation completely bypassed (100% raw passthrough).
    Off,
}

impl fmt::Display for TranslationMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            TranslationMode::ZhOnly => "zh_only",
            TranslationMode::Bilingual => "bilingual",
            TranslationMode::Off => "off",
        };
        f.pad(s)
    }
}

impl FromStr for TranslationMode {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zh_only" | "zh" | "target" | "target_only" | "cn" => Ok(TranslationMode::ZhOnly),
            "bilingual" | "dual" | "both" => Ok(TranslationMode::Bilingual),
            "off" | "none" | "disabled" | "raw" => Ok(TranslationMode::Off),
            other => Err(CoreError::InvalidTranslationMode(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranslationProviderKind {
    #[default]
    #[serde(rename = "deepseek")]
    DeepSeek,
    OpenAiCompatible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationConfig {
    #[serde(default)]
    pub mode: TranslationMode,
    #[serde(default)]
    pub provider: TranslationProviderKind,
    #[serde(default = "default_deepseek_base_url")]
    pub base_url: String,
    #[serde(default = "default_deepseek_model")]
    pub model: String,
    /// Phase 1 local key (optional; env fallback supported).
    /// Phase 3 migrates secrets to OS Keychain / Credential Manager referenced via `api_key_ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_ref: Option<String>,
    #[serde(default = "default_upstream_lang")]
    pub upstream_lang: String,
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    /// Never mutate extended thinking blocks by default so Anthropic cryptographic signatures stay valid.
    #[serde(default)]
    pub translate_thinking: bool,
}

fn default_deepseek_base_url() -> String {
    DEFAULT_DEEPSEEK_BASE_URL.to_string()
}

fn default_deepseek_model() -> String {
    DEFAULT_DEEPSEEK_MODEL.to_string()
}

fn default_upstream_lang() -> String { "English".into() }

fn default_target_lang() -> String {
    "zh-CN".to_string()
}

fn default_timeout_ms() -> u64 {
    15_000
}

fn default_max_concurrency() -> usize {
    4
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            mode: TranslationMode::Bilingual,
            provider: TranslationProviderKind::DeepSeek,
            base_url: default_deepseek_base_url(),
            model: default_deepseek_model(),
            api_key: None,
            api_key_ref: None,
            upstream_lang: default_upstream_lang(),
            target_lang: default_target_lang(),
            timeout_ms: default_timeout_ms(),
            max_concurrency: default_max_concurrency(),
            translate_thinking: false,
        }
    }
}

impl TranslationConfig {
    /// Resolve the active API key without leaking secrets to logs.
    pub fn effective_api_key(&self) -> Option<String> {
        if let Some(k) = &self.api_key {
            let t = k.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        if let Ok(k) = std::env::var("CLAUDADDY_TRANSLATOR_API_KEY") {
            let t = k.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        if self.provider == TranslationProviderKind::DeepSeek
            && let Ok(k) = std::env::var("DEEPSEEK_API_KEY")
        {
            let t = k.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        None
    }

    pub fn cache_namespace(&self) -> String {
        format!("{}::{}", self.base_url.trim_end_matches('/'), self.model)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticProxyConfig {
    /// Whether upstream Claude / VM egress MUST route through the static residential proxy.
    #[serde(default)]
    pub enabled: bool,
    /// Supported formats: `socks5://user:pass@host:port`, `http://user:pass@host:port`,
    /// or shorthand `host:port:user:pass` / `host:port`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_spec: Option<String>,
    /// Optional OS Keychain / Credential Manager reference when `raw_spec` is stored securely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_ref: Option<String>,
    /// Kill Switch: when `enabled == true`, refuse any direct host fallback if proxy fails.
    #[serde(default = "default_true")]
    pub kill_switch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_country_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ip_isp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ip_is_isp: Option<bool>,
}

fn default_true() -> bool {
    true
}

impl Default for StaticProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            raw_spec: None,
            spec_ref: None,
            kill_switch: true,
            expected_country: None,
            last_exit_ip: None,
            last_country_code: None,
            last_timezone: None,
            last_ip_isp: None,
            last_ip_is_isp: None,
        }
    }
}

mod fingerprint;
mod mounts;
mod store;
mod store_lock;
pub use fingerprint::*;
pub use mounts::*;
pub use store::{CorruptedProfile, ProfileListReport, ProfileStore};
pub use store_lock::is_vm_lock_held;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CliPrivacy {
    pub disable_telemetry: bool,
    pub disable_error_reporting: bool,
    pub disable_feedback_survey: bool,
    pub disable_feedback_command: bool,
    pub disable_bug_command: bool,
    pub disable_nonessential_traffic: bool,
}
impl Default for CliPrivacy {
    fn default() -> Self {
        Self {
            disable_telemetry: true,
            disable_error_reporting: true,
            disable_feedback_survey: true,
            disable_feedback_command: true,
            disable_bug_command: true,
            disable_nonessential_traffic: false,
        }
    }
}
impl CliPrivacy {
    pub fn flags(&self) -> [(&'static str, bool); 6] {
        [
            ("DISABLE_TELEMETRY", self.disable_telemetry),
            ("DISABLE_ERROR_REPORTING", self.disable_error_reporting),
            ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", self.disable_feedback_survey),
            ("DISABLE_FEEDBACK_COMMAND", self.disable_feedback_command),
            ("DISABLE_BUG_COMMAND", self.disable_bug_command),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", self.disable_nonessential_traffic),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmProfileConfig {
    #[serde(default)]
    pub utc_plus_eight: bool,
    #[serde(default = "default_vm_cpus")]
    pub cpus: u32,
    #[serde(default = "default_vm_memory_mb")]
    pub memory_mb: u64,
    #[serde(default = "default_vm_disk_gb")]
    pub disk_size_gb: u32,
    #[serde(default)]
    pub shared_dirs: Vec<String>,
    #[serde(default)]
    pub read_only_dirs: Vec<String>,
    #[serde(default)]
    pub cli_privacy: CliPrivacy,
    /// Stable unique guest mount name mapping (`host_path -> guest_name` under `/workspace/<guest_name>`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shared_dir_aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub chromium_cdp_port: u16,
    /// macOS-only optional Xcode / iOS Simulator whitelisted MCP bridge over Vsock.
    #[serde(default)]
    pub apple_bridge_enabled: bool,
}

fn default_vm_cpus() -> u32 {
    4
}

fn default_vm_memory_mb() -> u64 {
    4096
}

fn default_vm_disk_gb() -> u32 {
    40
}

impl Default for VmProfileConfig {
    fn default() -> Self {
        Self {
            utc_plus_eight: false,
            cpus: default_vm_cpus(),
            memory_mb: default_vm_memory_mb(),
            disk_size_gb: default_vm_disk_gb(),
            shared_dirs: Vec::new(),
            read_only_dirs: Vec::new(),
            cli_privacy: CliPrivacy::default(),
            shared_dir_aliases: BTreeMap::new(),
            chromium_cdp_port: 0,
            apple_bridge_enabled: false,
        }
    }
}

impl VmProfileConfig {
    /// Resolve deterministic, collision-free guest mount descriptors for all `shared_dirs`.
    pub fn resolved_project_mounts(&self) -> Vec<ResolvedProjectMount> {
        let mut mounts = resolve_project_mounts(&self.shared_dirs, &self.shared_dir_aliases);
        for m in &mut mounts {
            m.read_only = self.read_only_dirs.contains(&m.host_path);
        }
        mounts
    }

    /// Ensure `shared_dir_aliases` is synchronized with `shared_dirs` and return resolved mounts.
    pub fn sync_project_mounts(&mut self) -> Vec<ResolvedProjectMount> {
        self.read_only_dirs.retain(|d| self.shared_dirs.contains(d));
        let mut mounts = sync_project_mount_aliases(&self.shared_dirs, &mut self.shared_dir_aliases);
        for m in &mut mounts {
            m.read_only = self.read_only_dirs.contains(&m.host_path);
        }
        mounts
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_bind_host")]
    pub proxy_bind_host: String,
    pub proxy_port: u16,
    #[serde(default = "default_upstream_base_url")]
    pub upstream_base_url: String,
    #[serde(default)]
    pub translation: TranslationConfig,
    #[serde(default)]
    pub static_proxy: StaticProxyConfig,
    #[serde(default)]
    pub vm: VmProfileConfig,
    #[serde(default = "DeviceFingerprintConfig::empty_for_deserialize")]
    pub fingerprint: DeviceFingerprintConfig,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_bind_host() -> String {
    "127.0.0.1".to_string()
}

fn default_upstream_base_url() -> String {
    DEFAULT_UPSTREAM_BASE_URL.to_string()
}

impl ProfileConfig {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        proxy_port: u16,
    ) -> CoreResult<Self> {
        let id = id.into();
        validate_profile_id(&id)?;
        let now = Utc::now();
        let salt = fingerprint::random_entropy_u128();
        let fingerprint = DeviceFingerprintConfig::generate_for_profile(&id, salt);
        Ok(Self {
            id,
            name: name.into(),
            proxy_bind_host: default_bind_host(),
            proxy_port,
            upstream_base_url: default_upstream_base_url(),
            translation: TranslationConfig::default(),
            static_proxy: StaticProxyConfig::default(),
            vm: VmProfileConfig::default(),
            fingerprint,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn local_base_url(&self) -> String {
        format!("http://{}:{}", self.proxy_bind_host, self.proxy_port)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GlobalConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_retention_days: Option<u16>,
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
}

fn default_schema_version() -> u32 {
    1
}

pub fn validate_profile_id(id: &str) -> CoreResult<()> {
    if id.is_empty() || id.len() > 48 {
        return Err(CoreError::InvalidProfileId(id.to_string()));
    }
    let valid = id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !valid || id.starts_with('-') || id.starts_with('_') {
        return Err(CoreError::InvalidProfileId(id.to_string()));
    }
    Ok(())
}

/// Redact sensitive secrets (API keys, OAuth tokens, passwords) before logging or displaying.
pub fn redact_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return "<empty>".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

#[cfg(test)]
mod tests;
