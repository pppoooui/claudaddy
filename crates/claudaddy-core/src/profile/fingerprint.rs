use std::sync::atomic::{AtomicU64, Ordering};

use super::DEFAULT_CHROMIUM_USER_AGENT;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

static ENTROPY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Generate 128 bits of OS random entropy (`/dev/urandom` on Unix, hashed fallback elsewhere).
pub(crate) fn random_entropy_u128() -> u128 {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(&mut bytes).is_ok()
        {
            return u128::from_le_bytes(bytes);
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    let seq = ENTROPY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    u128::from_le_bytes(out)
}

/// Per-profile persistent VM & Chromium device fingerprint configuration.
///
/// Aligns OS timezone, POSIX locale, browser `Accept-Language`, desktop User-Agent (stripped of
/// `HeadlessChrome`), screen viewport/DPR, fixed Virtio NIC MAC address, `/etc/machine-id`, and
/// workstation hostname so every isolated Profile presents one stable, internally consistent machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceFingerprintConfig {
    /// Standard IANA timezone (e.g. `America/New_York`, `Asia/Tokyo`, `Europe/London`).
    /// Left empty when omitted during deserialization so legacy `vm.utc_plus_eight` migration
    /// can detect missing timezone fields before applying the default.
    #[serde(default)]
    pub timezone: String,
    /// POSIX UTF-8 locale (e.g. `en_US.UTF-8`, `ja_JP.UTF-8`, `ko_KR.UTF-8`, `en_GB.UTF-8`).
    #[serde(default)]
    pub locale: String,
    /// Browser `Accept-Language` & `navigator.languages` value (e.g. `en-US,en;q=0.9`).
    #[serde(default)]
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
    /// Sentinel value used by `ProfileConfig` serde default when the entire `fingerprint` object
    /// is absent in legacy configs so `ensure_populated` can honor `vm.utc_plus_eight = true`.
    pub(crate) fn empty_for_deserialize() -> Self {
        Self {
            timezone: String::new(),
            locale: String::new(),
            accept_language: String::new(),
            hostname: String::new(),
            mac_address: String::new(),
            machine_id: String::new(),
            user_agent: default_fp_user_agent(),
            viewport_width: default_fp_viewport_w(),
            viewport_height: default_fp_viewport_h(),
            device_scale_factor: default_fp_dpr(),
        }
    }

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
        if self.timezone == "Etc/GMT-8" {
            // Migrate non-standard Etc/GMT-8 to a realistic IANA UTC+8 timezone
            self.timezone = "Asia/Singapore".to_string();
        } else if !validate_timezone(&self.timezone) {
            self.timezone = if legacy_utc_plus_eight {
                "Asia/Singapore".to_string()
            } else {
                default_fp_timezone()
            };
        }
        if !validate_locale(&self.locale) {
            self.locale = timezone_to_locale_and_accept(&self.timezone).0.to_string();
        }
        if self.accept_language.trim().is_empty()
            || self.accept_language.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            self.accept_language = timezone_to_locale_and_accept(&self.timezone).1.to_string();
        }
        if self.user_agent.trim().is_empty()
            || self.user_agent.contains("HeadlessChrome")
            || self.user_agent.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            self.user_agent = default_fp_user_agent();
        }
        if self.viewport_width < 800 || self.viewport_height < 600 {
            self.viewport_width = default_fp_viewport_w();
            self.viewport_height = default_fp_viewport_h();
        }
        if !(0.5..=3.0).contains(&self.device_scale_factor) {
            self.device_scale_factor = default_fp_dpr();
        }

        // Normalize valid uppercase hex machine_id / MAC to lowercase before validating.
        if self.machine_id.len() == 32 && self.machine_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.machine_id = self.machine_id.to_ascii_lowercase();
        }
        if validate_mac_address(&self.mac_address) {
            self.mac_address = self.mac_address.trim().to_ascii_lowercase();
        }

        let need_mac = !validate_mac_address(&self.mac_address);
        let need_mid = !validate_machine_id(&self.machine_id);
        let need_host = !validate_hostname(&self.hostname);
        if need_mac || need_mid || need_host {
            let fallback = Self::generate_for_profile(profile_id, random_entropy_u128());
            if need_mac {
                self.mac_address = fallback.mac_address;
            }
            if need_mid {
                self.machine_id = fallback.machine_id;
            }
            if need_host {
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
            .filter(|t| validate_timezone(t))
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
    } else if tz.starts_with("Europe/Paris") {
        ("fr_FR.UTF-8", "fr-FR,fr;q=0.9,en-US;q=0.8,en;q=0.7")
    } else if tz.starts_with("Europe/Amsterdam") {
        ("nl_NL.UTF-8", "nl-NL,nl;q=0.9,en-US;q=0.8,en;q=0.7")
    } else if tz.starts_with("America/Toronto") || tz.starts_with("America/Vancouver") {
        ("en_CA.UTF-8", "en-CA,en;q=0.9,en-US;q=0.8")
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

/// Authoritative lowercase IANA UTC+8 timezones and standard aliases shared across backend and UI.
///
/// Note: `Asia/Urumqi` and `Asia/Kashgar` are UTC+6 in IANA tzdb and are intentionally excluded
/// from this UTC+8 list.
pub static UTC_PLUS_EIGHT_TIMEZONES: std::sync::LazyLock<Vec<&'static str>> =
    std::sync::LazyLock::new(|| serde_json::from_str(include_str!("utc_plus_eight.json")).expect("valid UTC+8 timezone list"));

/// Returns true if the given IANA timezone (case-insensitive) is a UTC+8 zone.
pub fn is_utc_plus_eight_timezone(tz: &str) -> bool {
    let lower = tz.trim().to_ascii_lowercase();
    UTC_PLUS_EIGHT_TIMEZONES.binary_search(&lower.as_str()).is_ok()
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

/// Strictly validate an IANA timezone (`^[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+){1,2}$`, max 64 chars, no `..`).
pub fn validate_timezone(tz: &str) -> bool {
    if tz.is_empty() || tz.len() > 64 || tz.contains("..") {
        return false;
    }
    let parts: Vec<&str> = tz.split('/').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
    })
}

/// Strictly validate a POSIX locale (`^[a-z]{2,3}(_[A-Z]{2})?(\.UTF-8)?$`).
pub fn validate_locale(locale: &str) -> bool {
    let base = locale.strip_suffix(".UTF-8").unwrap_or(locale);
    let mut parts = base.split('_');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(region) => {
            parts.next().is_none()
                && region.len() == 2
                && region.bytes().all(|b| b.is_ascii_uppercase())
        }
    }
}

/// Strictly validate an RFC 1123 lowercase hostname (`^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$`).
pub fn validate_hostname(host: &str) -> bool {
    let bytes = host.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) || !is_alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_alnum(b) || b == b'-')
}

/// Strictly validate a 32-character lowercase hexadecimal `/etc/machine-id`.
pub fn validate_machine_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

