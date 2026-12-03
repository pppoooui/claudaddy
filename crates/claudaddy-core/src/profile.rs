use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{CoreError, CoreResult};
use crate::paths::AppPaths;

pub const DEFAULT_UPSTREAM_BASE_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-chat";
pub const DEFAULT_PROXY_START_PORT: u16 = 18081;
/// Clean desktop Chromium UA matching Debian 12 arm64 Chromium 156 without `HeadlessChrome`.
pub const DEFAULT_CHROMIUM_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranslationMode {
    /// Target language only (e.g. pure Chinese UI output, default).
    #[default]
    ZhOnly,
    /// Original English prose alongside target language translation.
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
            mode: TranslationMode::ZhOnly,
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
}

fn default_true() -> bool {
    true
}

impl Default for StaticProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            raw_spec: None,
            kill_switch: true,
            expected_country: None,
            last_exit_ip: None,
            last_country_code: None,
            last_timezone: None,
        }
    }
}

/// Per-profile persistent VM & Chromium device fingerprint configuration.
///
/// Aligns OS timezone, POSIX locale, browser `Accept-Language`, desktop User-Agent (stripped of
/// `HeadlessChrome`), screen viewport/DPR, fixed Virtio NIC MAC address, `/etc/machine-id`, and
/// workstation hostname so every isolated Profile presents one stable, internally consistent machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceFingerprintConfig {
    /// Standard IANA timezone (e.g. `America/New_York`, `Asia/Tokyo`, `Europe/London`).
    #[serde(default = "default_fp_timezone")]
    pub timezone: String,
    /// POSIX UTF-8 locale (e.g. `en_US.UTF-8`, `ja_JP.UTF-8`, `ko_KR.UTF-8`, `en_GB.UTF-8`).
    #[serde(default = "default_fp_locale")]
    pub locale: String,
    /// Browser `Accept-Language` & `navigator.languages` value (e.g. `en-US,en;q=0.9`).
    #[serde(default = "default_fp_accept_language")]
    pub accept_language: String,
    /// Persistent per-profile workstation hostname (RFC 1123 lowercase label).
    #[serde(default)]
    pub hostname: String,
    /// Persistent locally-administered unicast MAC address (`02:xx:xx:xx:xx:xx`).
    #[serde(default)]
    pub mac_address: String,
    /// Persistent 32-character lowercase hex `/etc/machine-id`.
    #[serde(default)]
    pub machine_id: String,
    /// Desktop Chromium User-Agent (never contains `HeadlessChrome`).
    #[serde(default = "default_fp_user_agent")]
    pub user_agent: String,
    /// Browser desktop viewport width in CSS pixels.
    #[serde(default = "default_fp_viewport_w")]
    pub viewport_width: u32,
    /// Browser desktop viewport height in CSS pixels.
    #[serde(default = "default_fp_viewport_h")]
    pub viewport_height: u32,
    /// Browser device pixel ratio (1.0 or 2.0).
    #[serde(default = "default_fp_dpr")]
    pub device_scale_factor: f64,
}

fn default_fp_timezone() -> String {
    "America/New_York".to_string()
}

fn default_fp_locale() -> String {
    "en_US.UTF-8".to_string()
}

fn default_fp_accept_language() -> String {
    "en-US,en;q=0.9".to_string()
}

fn default_fp_user_agent() -> String {
    DEFAULT_CHROMIUM_USER_AGENT.to_string()
}

fn default_fp_viewport_w() -> u32 {
    1440
}

fn default_fp_viewport_h() -> u32 {
    900
}

fn default_fp_dpr() -> f64 {
    1.0
}

impl Default for DeviceFingerprintConfig {
    fn default() -> Self {
        Self {
            timezone: default_fp_timezone(),
            locale: default_fp_locale(),
            accept_language: default_fp_accept_language(),
            hostname: String::new(),
            mac_address: String::new(),
            machine_id: String::new(),
            user_agent: default_fp_user_agent(),
            viewport_width: default_fp_viewport_w(),
            viewport_height: default_fp_viewport_h(),
            device_scale_factor: default_fp_dpr(),
        }
    }
}

impl DeviceFingerprintConfig {
    /// Generate a fresh unique hardware identity (`hostname`, `mac_address`, `machine_id`)
    /// seeded by profile ID + entropy salt.
    pub fn generate_for_profile(profile_id: &str, salt: u128) -> Self {
        let mut cfg = Self::default();
        cfg.regenerate_hardware_ids(profile_id, salt);
        cfg
    }

    /// Re-roll per-profile hardware identifiers (`hostname`, `mac_address`, `machine_id`) while
    /// preserving region/locale/viewport preferences.
    pub fn regenerate_hardware_ids(&mut self, profile_id: &str, salt: u128) {
        let mut hasher = Sha256::new();
        hasher.update(b"claudaddy-fp-v1:");
        hasher.update(profile_id.as_bytes());
        hasher.update(b":");
        hasher.update(salt.to_le_bytes());
        let digest = hasher.finalize();

        // Locally-administered unicast MAC: bit 1 = 1 (local), bit 0 = 0 (unicast) -> (b & 0xFE) | 0x02
        let b0 = (digest[0] & 0xFE) | 0x02;
        self.mac_address = format!(
            "{b0:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            digest[1], digest[2], digest[3], digest[4], digest[5]
        );
        self.machine_id = hex::encode(&digest[6..22]); // 32 lowercase hex chars
        self.hostname = format!("dev-ws-{:02x}{:02x}{:02x}", digest[22], digest[23], digest[24]);
    }

    /// Ensure missing/invalid hardware identity fields are populated (for legacy profile upgrades).
    pub fn ensure_populated(&mut self, profile_id: &str, legacy_utc_plus_eight: bool) {
        if self.timezone.trim().is_empty() {
            self.timezone = if legacy_utc_plus_eight {
                "Asia/Singapore".to_string()
            } else {
                default_fp_timezone()
            };
        } else if self.timezone == "Etc/GMT-8" {
            // Migrate non-standard Etc/GMT-8 to a realistic IANA UTC+8 timezone
            self.timezone = "Asia/Singapore".to_string();
        }
        if self.locale.trim().is_empty() {
            self.locale = timezone_to_locale_and_accept(&self.timezone).0.to_string();
        }
        if self.accept_language.trim().is_empty() {
            self.accept_language = timezone_to_locale_and_accept(&self.timezone).1.to_string();
        }
        if self.user_agent.trim().is_empty() || self.user_agent.contains("HeadlessChrome") {
            self.user_agent = default_fp_user_agent();
        }
        if self.viewport_width < 800 || self.viewport_height < 600 {
            self.viewport_width = default_fp_viewport_w();
            self.viewport_height = default_fp_viewport_h();
        }
        if !(0.5..=3.0).contains(&self.device_scale_factor) {
            self.device_scale_factor = default_fp_dpr();
        }

        if self.mac_address.trim().is_empty()
            || !validate_mac_address(&self.mac_address)
            || self.machine_id.len() != 32
            || !self.machine_id.bytes().all(|b| b.is_ascii_hexdigit())
            || self.hostname.trim().is_empty()
        {
            let fallback = Self::generate_for_profile(profile_id, 0);
            if self.mac_address.trim().is_empty() || !validate_mac_address(&self.mac_address) {
                self.mac_address = fallback.mac_address;
            }
            if self.machine_id.len() != 32
                || !self.machine_id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                self.machine_id = fallback.machine_id;
            }
            if self.hostname.trim().is_empty() {
                self.hostname = fallback.hostname;
            }
        }
    }

    /// Apply region-aligned timezone, POSIX locale, and `Accept-Language` from a probe's
    /// `(country_code, timezone_hint)` while keeping hardware IDs intact.
    pub fn apply_region_preset(&mut self, country_code: Option<&str>, tz_hint: Option<&str>) {
        let cc = country_code
            .map(|c| c.trim().to_ascii_uppercase())
            .unwrap_or_default();
        let tz = tz_hint
            .map(str::trim)
            .filter(|t| !t.is_empty() && t.contains('/'))
            .map(str::to_string)
            .unwrap_or_else(|| match cc.as_str() {
                "JP" => "Asia/Tokyo".to_string(),
                "KR" => "Asia/Seoul".to_string(),
                "GB" | "UK" => "Europe/London".to_string(),
                "DE" => "Europe/Berlin".to_string(),
                "SG" => "Asia/Singapore".to_string(),
                "AU" => "Australia/Sydney".to_string(),
                "CA" => "America/Toronto".to_string(),
                "HK" => "Asia/Hong_Kong".to_string(),
                "TW" => "Asia/Taipei".to_string(),
                _ => "America/New_York".to_string(),
            });
        let (locale, accept_lang) = timezone_to_locale_and_accept(&tz);
        self.timezone = tz;
        self.locale = locale.to_string();
        self.accept_language = accept_lang.to_string();
    }

    /// Primary BCP-47 language tag (e.g. `en-US`, `ja-JP`, `ko-KR`) for Chromium `--lang` and CDP.
    pub fn primary_bcp47_lang(&self) -> String {
        self.accept_language
            .split(',')
            .next()
            .unwrap_or("en-US")
            .split(';')
            .next()
            .unwrap_or("en-US")
            .trim()
            .to_string()
    }

    /// Clean comma-separated BCP-47 language list (without `;q=...` weights) for Chromium's
    /// `--accept-lang` CLI flag so `navigator.languages` contains pure BCP-47 tags.
    pub fn chrome_accept_lang_list(&self) -> String {
        let mut tags: Vec<&str> = Vec::new();
        for part in self.accept_language.split(',') {
            let tag = part.split(';').next().unwrap_or("").trim();
            if !tag.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                tags.push(tag);
            }
        }
        if tags.is_empty() {
            "en-US,en".to_string()
        } else {
            tags.join(",")
        }
    }

    /// Suggested natural upstream language for Claude matching this fingerprint's region.
    pub fn suggested_upstream_lang(&self) -> &'static str {
        if self.timezone.starts_with("Asia/Tokyo") || self.locale.starts_with("ja_") {
            "Japanese"
        } else if self.timezone.starts_with("Asia/Seoul") || self.locale.starts_with("ko_") {
            "Korean"
        } else {
            "English"
        }
    }
}

pub fn timezone_to_locale_and_accept(tz: &str) -> (&'static str, &'static str) {
    if tz.starts_with("Asia/Tokyo") {
        ("ja_JP.UTF-8", "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7")
    } else if tz.starts_with("Asia/Seoul") {
        ("ko_KR.UTF-8", "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7")
    } else if tz.starts_with("Europe/London") {
        ("en_GB.UTF-8", "en-GB,en;q=0.9,en-US;q=0.8")
    } else if tz.starts_with("Europe/Berlin") {
        ("de_DE.UTF-8", "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7")
    } else if tz.starts_with("Australia/") {
        ("en_AU.UTF-8", "en-AU,en;q=0.9,en-US;q=0.8")
    } else if tz.starts_with("Asia/Singapore") {
        ("en_SG.UTF-8", "en-SG,en;q=0.9,en-US;q=0.8")
    } else if tz.starts_with("Asia/Hong_Kong") {
        ("en_GB.UTF-8", "en-HK,en;q=0.9,zh-HK;q=0.8")
    } else if tz.starts_with("Asia/Taipei") {
        ("zh_TW.UTF-8", "zh-TW,zh;q=0.9,en-US;q=0.8")
    } else if tz.starts_with("Asia/Shanghai") || tz == "Etc/GMT-8" {
        ("zh_CN.UTF-8", "zh-CN,zh;q=0.9,en-US;q=0.8")
    } else {
        ("en_US.UTF-8", "en-US,en;q=0.9")
    }
}

/// Returns true if the given IANA timezone is a UTC+8 zone (requires explicit 2-step user confirmation).
pub fn is_utc_plus_eight_timezone(tz: &str) -> bool {
    matches!(
        tz.trim(),
        "Asia/Shanghai"
            | "Asia/Chongqing"
            | "Asia/Harbin"
            | "Asia/Urumqi"
            | "Asia/Hong_Kong"
            | "Asia/Macau"
            | "Asia/Taipei"
            | "Asia/Singapore"
            | "Asia/Kuala_Lumpur"
            | "Asia/Manila"
            | "Australia/Perth"
            | "Etc/GMT-8"
            | "PRC"
    )
}

/// Validate a colon-separated 6-octet unicast MAC address (e.g. `02:4a:7b:11:22:33`).
pub fn validate_mac_address(mac: &str) -> bool {
    let parts: Vec<&str> = mac.trim().split(':').collect();
    if parts.len() != 6 {
        return false;
    }
    let mut octets = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return false;
        }
        match u8::from_str_radix(p, 16) {
            Ok(v) => octets[i] = v,
            Err(_) => return false,
        }
    }
    // Reject multicast (LSB of first octet == 1), all-zero, and broadcast MACs
    (octets[0] & 0x01) == 0
        && octets != [0, 0, 0, 0, 0, 0]
        && octets != [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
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
            chromium_cdp_port: 0,
            apple_bridge_enabled: false,
        }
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
    #[serde(default)]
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
        let salt = now.timestamp_nanos_opt().unwrap_or(0) as u128;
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

/// Persistent multi-profile store managing isolated profile directories on disk.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    paths: AppPaths,
}

impl ProfileStore {
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn ensure_layout(&self) -> CoreResult<()> {
        fs::create_dir_all(self.paths.profiles_dir())?;
        Ok(())
    }

    pub fn load_global(&self) -> CoreResult<GlobalConfig> {
        let path = self.paths.global_config_path();
        if !path.exists() {
            return Ok(GlobalConfig::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save_global(&self, cfg: &GlobalConfig) -> CoreResult<()> {
        self.ensure_layout()?;
        write_json_atomic(&self.paths.global_config_path(), cfg)
    }

    pub fn list_profiles(&self) -> CoreResult<Vec<ProfileConfig>> {
        let dir = self.paths.profiles_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut profiles = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let cfg_path = entry.path().join("profile.json");
            if !cfg_path.exists() {
                continue;
            }
            let raw = fs::read_to_string(cfg_path)?;
            let mut profile: ProfileConfig = serde_json::from_str(&raw)?;
            profile
                .fingerprint
                .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
            profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);
            profiles.push(profile);
        }
        profiles.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        Ok(profiles)
    }

    pub fn load_profile(&self, profile_id: &str) -> CoreResult<ProfileConfig> {
        validate_profile_id(profile_id)?;
        let path = self.paths.profile_config_path(profile_id);
        if !path.exists() {
            return Err(CoreError::ProfileNotFound(profile_id.to_string()));
        }
        let raw = fs::read_to_string(path)?;
        let mut profile: ProfileConfig = serde_json::from_str(&raw)?;
        profile
            .fingerprint
            .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
        profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);
        Ok(profile)
    }

    pub fn next_available_port(&self) -> CoreResult<u16> {
        let existing = self.list_profiles()?;
        let mut candidate = DEFAULT_PROXY_START_PORT;
        while existing.iter().any(|p| p.proxy_port == candidate) {
            candidate = candidate.saturating_add(1);
        }
        Ok(candidate)
    }

    pub fn create_profile(
        &self,
        id: &str,
        name: Option<&str>,
        port: Option<u16>,
    ) -> CoreResult<ProfileConfig> {
        validate_profile_id(id)?;
        self.ensure_layout()?;

        let cfg_path = self.paths.profile_config_path(id);
        if cfg_path.exists() {
            return Err(CoreError::ProfileAlreadyExists(id.to_string()));
        }

        let existing = self.list_profiles()?;
        let assigned_port = match port {
            Some(p) if p > 0 => {
                if let Some(conflict) = existing.iter().find(|x| x.proxy_port == p) {
                    return Err(CoreError::PortConflict(p, conflict.id.clone()));
                }
                p
            }
            _ => self.next_available_port()?,
        };

        let display_name = name.unwrap_or(id);
        let profile = ProfileConfig::new(id, display_name, assigned_port)?;

        fs::create_dir_all(self.paths.profile_vm_dir(id))?;
        write_json_atomic(&cfg_path, &profile)?;

        let mut global = self.load_global()?;
        if global.active_profile_id.is_none() {
            global.active_profile_id = Some(profile.id.clone());
            self.save_global(&global)?;
        }

        Ok(profile)
    }

    pub fn save_profile(&self, profile: &mut ProfileConfig) -> CoreResult<()> {
        validate_profile_id(&profile.id)?;
        self.ensure_layout()?;

        if profile.proxy_port > 0 {
            let existing = self.list_profiles()?;
            if let Some(conflict) = existing
                .iter()
                .find(|x| x.id != profile.id && x.proxy_port == profile.proxy_port)
            {
                return Err(CoreError::PortConflict(
                    profile.proxy_port,
                    conflict.id.clone(),
                ));
            }
        }

        profile
            .fingerprint
            .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
        profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);
        profile.updated_at = Utc::now();
        fs::create_dir_all(self.paths.profile_vm_dir(&profile.id))?;
        write_json_atomic(&self.paths.profile_config_path(&profile.id), profile)
    }

    pub fn delete_profile(&self, profile_id: &str) -> CoreResult<()> {
        validate_profile_id(profile_id)?;
        let dir = self.paths.profile_dir(profile_id);
        if !dir.exists() {
            return Err(CoreError::ProfileNotFound(profile_id.to_string()));
        }
        fs::remove_dir_all(dir)?;

        let mut global = self.load_global()?;
        if global.active_profile_id.as_deref() == Some(profile_id) {
            global.active_profile_id = self.list_profiles()?.into_iter().next().map(|p| p.id);
            self.save_global(&global)?;
        }
        Ok(())
    }

    pub fn set_active_profile(&self, profile_id: &str) -> CoreResult<()> {
        let _ = self.load_profile(profile_id)?;
        let mut global = self.load_global()?;
        global.active_profile_id = Some(profile_id.to_string());
        self.save_global(&global)
    }

    pub fn ensure_default_profile(&self) -> CoreResult<ProfileConfig> {
        let existing = self.list_profiles()?;
        if let Some(first) = existing.into_iter().next() {
            return Ok(first);
        }
        self.create_profile("default", Some("Default Profile"), None)
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_string_pretty(value)?;
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn profile_crud_and_port_isolation() {
        let tmp = TempDir::new().unwrap();
        let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

        let p1 = store.create_profile("work", Some("Work US"), None).unwrap();
        assert_eq!(p1.proxy_port, DEFAULT_PROXY_START_PORT);
        assert!(store.paths().profile_vm_dir("work").exists());

        let p2 = store.create_profile("personal", None, None).unwrap();
        assert_eq!(p2.proxy_port, DEFAULT_PROXY_START_PORT + 1);

        // Duplicate ID fails
        assert!(matches!(
            store.create_profile("work", None, None),
            Err(CoreError::ProfileAlreadyExists(_))
        ));

        // Port conflict fails
        assert!(matches!(
            store.create_profile("third", None, Some(p1.proxy_port)),
            Err(CoreError::PortConflict(_, _))
        ));

        let global = store.load_global().unwrap();
        assert_eq!(global.active_profile_id.as_deref(), Some("work"));

        store.delete_profile("work").unwrap();
        let global = store.load_global().unwrap();
        assert_eq!(global.active_profile_id.as_deref(), Some("personal"));
    }

    #[test]
    fn redact_secret_masks_middle() {
        assert_eq!(redact_secret("sk-ant-api03-1234567890abcd"), "sk-a****abcd");
        assert_eq!(redact_secret("short"), "****");
        assert_eq!(redact_secret("  "), "<empty>");
    }

    #[test]
    fn profile_generates_unique_valid_device_fingerprints_and_region_presets() {
        let p1 = ProfileConfig::new("us-work", "US Work", 18081).unwrap();
        let p2 = ProfileConfig::new("jp-work", "JP Work", 18082).unwrap();

        assert!(validate_mac_address(&p1.fingerprint.mac_address));
        assert!(validate_mac_address(&p2.fingerprint.mac_address));
        assert_ne!(p1.fingerprint.mac_address, p2.fingerprint.mac_address);
        assert_ne!(p1.fingerprint.machine_id, p2.fingerprint.machine_id);
        assert_ne!(p1.fingerprint.hostname, p2.fingerprint.hostname);
        assert_eq!(p1.fingerprint.machine_id.len(), 32);
        assert!(!p1.fingerprint.user_agent.contains("HeadlessChrome"));

        let mut fp = p2.fingerprint.clone();
        fp.apply_region_preset(Some("JP"), Some("Asia/Tokyo"));
        assert_eq!(fp.timezone, "Asia/Tokyo");
        assert_eq!(fp.locale, "ja_JP.UTF-8");
        assert_eq!(fp.primary_bcp47_lang(), "ja-JP");
        assert_eq!(fp.suggested_upstream_lang(), "Japanese");
        assert!(!is_utc_plus_eight_timezone(&fp.timezone));

        fp.apply_region_preset(Some("SG"), Some("Asia/Singapore"));
        assert!(is_utc_plus_eight_timezone(&fp.timezone));
        assert_eq!(fp.locale, "en_SG.UTF-8");
    }
}
