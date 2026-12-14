use std::fmt;
use std::time::Duration;

use claudaddy_core::{StaticProxyConfig, redact_secret};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

#[derive(Debug, Error)]
pub enum GatewayError {
    #[error("invalid static proxy specification '{0}': {1}")]
    InvalidProxySpec(String, String),

    #[error("kill switch blocked direct egress: {0}")]
    KillSwitchBlocked(String),

    #[error("http client build error: {0}")]
    HttpClient(#[from] reqwest::Error),
}

pub type GatewayResult<T> = Result<T, GatewayError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScheme {
    Socks5,
    Http,
    Https,
}

impl fmt::Display for ProxyScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProxyScheme::Socks5 => write!(f, "socks5"),
            ProxyScheme::Http => write!(f, "http"),
            ProxyScheme::Https => write!(f, "https"),
        }
    }
}

/// Unified egress decision shared by both the VM tunnel dialer and the host HTTP proxy client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EgressRoute {
    /// Route strictly through the configured static proxy.
    StaticProxy(StaticProxySpec),
    /// Route through the detected host system proxy (only when `!enabled && !kill_switch`).
    HostSystemProxy(StaticProxySpec),
    /// Route directly through the host network (only when `!enabled && !kill_switch` and no host system proxy).
    HostDirect,
}

/// RFC 3986 percent-decoding that decodes `%XX` hex escapes once while preserving literal `+` and `&`.
pub fn percent_decode_rfc3986(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strip outer `[` `]` around an IPv6 literal so `StaticProxySpec.host` is always stored
/// in canonical unbracketed form (suitable for `TcpStream::connect((host, port))`).
pub(crate) fn strip_host_brackets(host: &str) -> String {
    let trimmed = host.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
        .to_string()
}

/// Bracket an IPv6 literal when formatting URLs or `host:port` authorities.
pub(crate) fn format_host_for_url(host: &str) -> String {
    let clean = strip_host_brackets(host);
    if clean.contains(':') {
        format!("[{clean}]")
    } else {
        clean
    }
}

/// Redact any embedded credentials before placing a raw proxy spec inside an error message/log.
pub(crate) fn redact_raw_proxy_spec(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if let Some((_, host_part)) = rest.rsplit_once('@') {
            return format!("{scheme}://<redacted>@{host_part}");
        }
        // Single-credential schemes (vmess://b64, ss://b64, etc.)
        let lower = scheme.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "vless" | "vmess" | "trojan" | "ss" | "hysteria2" | "hy2" | "anytls" | "tuic" | "singbox"
        ) {
            return format!("{scheme}://<redacted>");
        }
        return trimmed.to_string();
    }
    if let Some((_, host_part)) = trimmed.rsplit_once('@') {
        return format!("<redacted>@{host_part}");
    }
    if let Some(after_bracket) = trimmed.strip_prefix('[')
        && let Some((ipv6_host, tail)) = after_bracket.split_once(']')
    {
        if let Some(after_colon) = tail.strip_prefix(':') {
            let parts: Vec<&str> = after_colon.split(':').collect();
            if parts.len() >= 3 {
                return format!("[{ipv6_host}]:{}:<redacted>", parts[0]);
            }
        }
        return trimmed.to_string();
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() == 4 {
        return format!("{}:{}:<redacted>", parts[0], parts[1]);
    }
    if parts.len() > 2 {
        return "<redacted-proxy-spec>".to_string();
    }
    trimmed.to_string()
}

/// Parsed static residential proxy endpoint supporting:
/// - `socks5://user:pass@host:port` / `socks5h://user:pass@host:port`
/// - `http://user:pass@host:port` / `https://user:pass@host:port` (including default ports 80/443)
/// - `host:port:user:pass` (shorthand, defaults to SOCKS5 with remote DNS `socks5h://`)
/// - `user:pass@host:port` (shorthand, defaults to SOCKS5)
/// - `host:port` (shorthand, defaults to SOCKS5)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticProxySpec {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl StaticProxySpec {
    pub fn parse(raw: &str) -> GatewayResult<Self> {
        let trimmed = raw.trim();
        let redacted = redact_raw_proxy_spec(trimmed);
        if trimmed.is_empty() {
            return Err(GatewayError::InvalidProxySpec(
                redacted,
                "empty proxy string".to_string(),
            ));
        }

        if trimmed.contains("://") {
            return Self::parse_url(trimmed);
        }

        // Shorthand: user:pass@host:port (including user:pass@[ipv6]:port)
        if trimmed.contains('@') {
            return Self::parse_url(&format!("socks5://{trimmed}"));
        }

        // Shorthand with bracketed IPv6: `[ipv6]:port` or `[ipv6]:port:user:pass`
        if let Some(after_bracket) = trimmed.strip_prefix('[')
            && let Some((ipv6_host, tail)) = after_bracket.split_once(']')
        {
            let host = ipv6_host.trim();
            let rest = tail.strip_prefix(':').ok_or_else(|| {
                GatewayError::InvalidProxySpec(redacted.clone(), "missing port after IPv6 host".to_string())
            })?;
            let tail_parts: Vec<&str> = rest.split(':').collect();
            match tail_parts.len() {
                1 => {
                    let port: u16 = tail_parts[0].trim().parse().map_err(|_| {
                        GatewayError::InvalidProxySpec(redacted.clone(), "invalid port".to_string())
                    })?;
                    if host.is_empty() || port == 0 {
                        return Err(GatewayError::InvalidProxySpec(
                            redacted,
                            "host or port invalid".to_string(),
                        ));
                    }
                    return Ok(Self {
                        scheme: ProxyScheme::Socks5,
                        host: host.to_string(),
                        port,
                        username: None,
                        password: None,
                    });
                }
                3 => {
                    let port: u16 = tail_parts[0].trim().parse().map_err(|_| {
                        GatewayError::InvalidProxySpec(redacted.clone(), "invalid port".to_string())
                    })?;
                    let user = tail_parts[1].trim();
                    let pass = tail_parts[2].trim();
                    if host.is_empty() || port == 0 {
                        return Err(GatewayError::InvalidProxySpec(
                            redacted,
                            "host or port invalid".to_string(),
                        ));
                    }
                    return Ok(Self {
                        scheme: ProxyScheme::Socks5,
                        host: host.to_string(),
                        port,
                        username: (!user.is_empty()).then(|| user.to_string()),
                        password: (!pass.is_empty()).then(|| pass.to_string()),
                    });
                }
                _ => {
                    return Err(GatewayError::InvalidProxySpec(
                        redacted,
                        "expected [ipv6]:port or [ipv6]:port:user:pass".to_string(),
                    ));
                }
            }
        }

        // Shorthand: host:port or host:port:user:pass
        let parts: Vec<&str> = trimmed.split(':').collect();
        match parts.len() {
            2 => {
                let host = strip_host_brackets(parts[0]);
                let port: u16 = parts[1].trim().parse().map_err(|_| {
                    GatewayError::InvalidProxySpec(redacted.clone(), "invalid port".to_string())
                })?;
                if host.is_empty() || port == 0 {
                    return Err(GatewayError::InvalidProxySpec(
                        redacted,
                        "host or port invalid".to_string(),
                    ));
                }
                Ok(Self {
                    scheme: ProxyScheme::Socks5,
                    host,
                    port,
                    username: None,
                    password: None,
                })
            }
            4 => {
                let host = strip_host_brackets(parts[0]);
                let port: u16 = parts[1].trim().parse().map_err(|_| {
                    GatewayError::InvalidProxySpec(redacted.clone(), "invalid port".to_string())
                })?;
                let user = parts[2].trim();
                let pass = parts[3].trim();
                if host.is_empty() || port == 0 {
                    return Err(GatewayError::InvalidProxySpec(
                        redacted,
                        "host or port invalid".to_string(),
                    ));
                }
                Ok(Self {
                    scheme: ProxyScheme::Socks5,
                    host,
                    port,
                    username: (!user.is_empty()).then(|| user.to_string()),
                    password: (!pass.is_empty()).then(|| pass.to_string()),
                })
            }
            _ => Err(GatewayError::InvalidProxySpec(
                redacted,
                "expected socks5://..., http://..., host:port, or host:port:user:pass".to_string(),
            )),
        }
    }

    fn parse_url(raw: &str) -> GatewayResult<Self> {
        let redacted = redact_raw_proxy_spec(raw);
        let parsed = Url::parse(raw)
            .map_err(|e| GatewayError::InvalidProxySpec(redacted.clone(), e.to_string()))?;

        let scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" => ProxyScheme::Socks5,
            "http" => ProxyScheme::Http,
            "https" => ProxyScheme::Https,
            other => {
                return Err(GatewayError::InvalidProxySpec(
                    redacted,
                    format!("unsupported proxy scheme '{other}'"),
                ));
            }
        };

        let host = strip_host_brackets(
            parsed
                .host_str()
                .ok_or_else(|| GatewayError::InvalidProxySpec(redacted.clone(), "missing host".into()))?,
        );
        if host.is_empty() {
            return Err(GatewayError::InvalidProxySpec(redacted, "missing host".into()));
        }

        // `url::Url` normalizes default HTTP:80 and HTTPS:443 ports to `port() == None`.
        // Use `port_or_known_default()` for HTTP/HTTPS while keeping explicit ports required for SOCKS5.
        let port = match scheme {
            ProxyScheme::Http | ProxyScheme::Https => parsed.port_or_known_default(),
            ProxyScheme::Socks5 => parsed.port(),
        }
        .ok_or_else(|| {
            GatewayError::InvalidProxySpec(redacted.clone(), "missing explicit port".into())
        })?;

        if port == 0 {
            return Err(GatewayError::InvalidProxySpec(
                redacted,
                "invalid port 0".into(),
            ));
        }

        let username = if parsed.username().is_empty() {
            None
        } else {
            Some(percent_decode_rfc3986(parsed.username()))
        };
        let password = parsed.password().map(percent_decode_rfc3986);

        Ok(Self {
            scheme,
            host,
            port,
            username,
            password,
        })
    }

    /// Build a `reqwest::Proxy` using `socks5h://` for SOCKS5 so DNS resolution happens
    /// remotely at the residential proxy exit node (zero host DNS leak).
    pub fn to_reqwest_proxy(&self) -> GatewayResult<reqwest::Proxy> {
        let scheme = match self.scheme {
            ProxyScheme::Socks5 => "socks5h",
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
        };
        let url_host = format_host_for_url(&self.host);
        let base = format!("{scheme}://{url_host}:{}", self.port);
        let mut proxy = reqwest::Proxy::all(&base)?;
        if let Some(user) = &self.username {
            proxy = proxy.basic_auth(user, self.password.as_deref().unwrap_or(""));
        }
        Ok(proxy)
    }

    pub fn redacted_display(&self) -> String {
        let url_host = format_host_for_url(&self.host);
        match (&self.username, &self.password) {
            (Some(u), Some(p)) => format!(
                "{}://{}:{}@{}:{}",
                self.scheme,
                u,
                redact_secret(p),
                url_host,
                self.port
            ),
            (Some(u), None) => format!("{}://{}@{}:{}", self.scheme, u, url_host, self.port),
            _ => format!("{}://{}:{}", self.scheme, url_host, self.port),
        }
    }
}

/// Detect an active local/host system proxy (from `ALL_PROXY`/`HTTPS_PROXY`/`HTTP_PROXY`
/// environment variables or macOS `scutil --proxy`), cached for 3s to avoid spawning `scutil`
/// on every TCP burst. Used when the user explicitly confirms host-network direct mode.
pub fn detect_host_system_proxy() -> Option<StaticProxySpec> {
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    type SystemProxyCache = Option<(Instant, Option<StaticProxySpec>)>;
    static CACHE: OnceLock<Mutex<SystemProxyCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((cached_at, ref cached_spec)) = *guard
        && cached_at.elapsed() < Duration::from_secs(3)
    {
        return cached_spec.clone();
    }

    let mut detected = None;
    for var in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
            && let Ok(spec) = StaticProxySpec::parse(&val)
        {
            detected = Some(spec);
            break;
        }
    }

    #[cfg(target_os = "macos")]
    if detected.is_none()
        && let Ok(out) = std::process::Command::new("scutil").arg("--proxy").output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        detected = parse_scutil_proxy_output(&text);
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), detected.clone()));
    }
    detected
}

/// Parse `scutil --proxy` output into a `StaticProxySpec` (prefers SOCKS, then HTTPS, then HTTP).
pub fn parse_scutil_proxy_output(text: &str) -> Option<StaticProxySpec> {
    let mut kv = std::collections::HashMap::<String, String>::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            kv.insert(k.trim().to_string(), v.trim().to_string());
        }
    }

    let try_kind = |enable_key: &str, host_key: &str, port_key: &str, scheme: ProxyScheme| {
        if kv.get(enable_key).map(String::as_str) != Some("1") {
            return None;
        }
        let host = strip_host_brackets(kv.get(host_key)?);
        let port: u16 = kv.get(port_key)?.trim().parse().ok()?;
        if host.is_empty() || port == 0 {
            return None;
        }
        Some(StaticProxySpec {
            scheme,
            host,
            port,
            username: None,
            password: None,
        })
    };

    try_kind("SOCKSEnable", "SOCKSProxy", "SOCKSPort", ProxyScheme::Socks5)
        .or_else(|| try_kind("HTTPSEnable", "HTTPSProxy", "HTTPSPort", ProxyScheme::Http))
        .or_else(|| try_kind("HTTPEnable", "HTTPProxy", "HTTPPort", ProxyScheme::Http))
}

/// Single authoritative network-lock / egress policy resolver shared by both the VM L2/L3
/// gateway tunnel dialer and the host Claude upstream HTTP client.
///
/// Policy matrix for `(enabled, kill_switch)`:
/// - `(false, true)`  -> **LOCKED**: always fail-closed (`KillSwitchBlocked`).
/// - `(false, false)` -> Host network mode (uses active host system proxy if present, else direct).
/// - `(true,  true)`  -> Strict static proxy; missing or invalid spec fails closed (`KillSwitchBlocked`).
/// - `(true,  false)` -> Static proxy required when configured; missing/invalid spec returns error so
///   both paths behave consistently without silently bypassing the proxy toggle.
pub fn resolve_egress_route(cfg: &StaticProxyConfig) -> GatewayResult<EgressRoute> {
    resolve_egress_route_with_sys_proxy(cfg, detect_host_system_proxy)
}

pub(crate) fn resolve_egress_route_with_sys_proxy<F>(
    cfg: &StaticProxyConfig,
    detect_sys: F,
) -> GatewayResult<EgressRoute>
where
    F: FnOnce() -> Option<StaticProxySpec>,
{
    if !cfg.enabled {
        if cfg.kill_switch {
            return Err(GatewayError::KillSwitchBlocked(
                "network locked: static proxy is disabled while kill_switch=true".to_string(),
            ));
        }
        return Ok(match detect_sys() {
            Some(sys_proxy) => EgressRoute::HostSystemProxy(sys_proxy),
            None => EgressRoute::HostDirect,
        });
    }

    let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
    if raw.is_empty() {
        return Err(if cfg.kill_switch {
            GatewayError::KillSwitchBlocked(
                "static proxy enabled with kill_switch=true, but no proxy address configured"
                    .to_string(),
            )
        } else {
            GatewayError::InvalidProxySpec(
                String::new(),
                "static proxy enabled but proxy address is empty".to_string(),
            )
        });
    }

    let spec = StaticProxySpec::parse(raw).map_err(|e| {
        if cfg.kill_switch {
            GatewayError::KillSwitchBlocked(e.to_string())
        } else {
            e
        }
    })?;
    Ok(EgressRoute::StaticProxy(spec))
}

/// Build an HTTP client for upstream Claude API traffic, strictly enforcing the unified
/// static proxy routing and Kill Switch fail-closed policy.
pub fn build_upstream_http_client(
    cfg: &StaticProxyConfig,
    connect_timeout: Duration,
) -> GatewayResult<reqwest::Client> {
    let route = resolve_egress_route(cfg)?;
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .tcp_keepalive(Duration::from_secs(30));

    match route {
        EgressRoute::StaticProxy(spec) => {
            builder = builder.proxy(spec.to_reqwest_proxy()?);
        }
        EgressRoute::HostSystemProxy(sys_proxy) => {
            let proxy = sys_proxy
                .to_reqwest_proxy()?
                .no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,[::1]"));
            builder = builder.proxy(proxy);
        }
        EgressRoute::HostDirect => {
            builder = builder.no_proxy();
        }
    }

    Ok(builder.build()?)
}

/// Build an HTTP client strictly for host-direct translation API calls (e.g. DeepSeek).
/// Always calls `.no_proxy()` so translation traffic NEVER consumes static residential IP bandwidth.
pub fn build_direct_translator_client(timeout: Duration) -> GatewayResult<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_proxy_formats_and_default_ports_and_percent_credentials() {
        let p1 = StaticProxySpec::parse("203.0.113.10:1080:alice:secret1234").unwrap();
        assert_eq!(p1.scheme, ProxyScheme::Socks5);
        assert_eq!(p1.host, "203.0.113.10");
        assert_eq!(p1.port, 1080);
        assert_eq!(p1.username.as_deref(), Some("alice"));
        assert_eq!(p1.password.as_deref(), Some("secret1234"));
        assert_eq!(
            p1.redacted_display(),
            "socks5://alice:secr****1234@203.0.113.10:1080"
        );

        let p2 = StaticProxySpec::parse("http://bob%40corp:p%40ss+1%262@proxy.example.com:80").unwrap();
        assert_eq!(p2.scheme, ProxyScheme::Http);
        assert_eq!(p2.port, 80);
        assert_eq!(p2.username.as_deref(), Some("bob@corp"));
        assert_eq!(p2.password.as_deref(), Some("p@ss+1&2"));

        let p_https = StaticProxySpec::parse("https://proxy.example.com:443").unwrap();
        assert_eq!(p_https.scheme, ProxyScheme::Https);
        assert_eq!(p_https.port, 443);

        // SOCKS5 without explicit port must still fail
        assert!(StaticProxySpec::parse("socks5://proxy.example.com").is_err());
        // Port 0 must fail
        assert!(StaticProxySpec::parse("http://proxy.example.com:0").is_err());

        let p3 = StaticProxySpec::parse("127.0.0.1:10808").unwrap();
        assert_eq!(p3.scheme, ProxyScheme::Socks5);
        assert_eq!(p3.port, 10808);
        assert!(p3.username.is_none());
    }

    #[test]
    fn resolve_egress_route_covers_all_four_enabled_kill_switch_combinations() {
        // 1. (!enabled, kill_switch=true) -> LOCKED
        let locked = StaticProxyConfig::default();
        assert!(!locked.enabled && locked.kill_switch);
        assert!(matches!(
            resolve_egress_route_with_sys_proxy(&locked, || None),
            Err(GatewayError::KillSwitchBlocked(_))
        ));
        assert!(matches!(
            build_upstream_http_client(&locked, Duration::from_secs(5)),
            Err(GatewayError::KillSwitchBlocked(_))
        ));

        // 2. (!enabled, kill_switch=false) -> HostDirect or HostSystemProxy
        let direct = StaticProxyConfig {
            enabled: false,
            kill_switch: false,
            ..Default::default()
        };
        assert_eq!(
            resolve_egress_route_with_sys_proxy(&direct, || None).unwrap(),
            EgressRoute::HostDirect
        );
        let sys = StaticProxySpec::parse("socks5://127.0.0.1:7891").unwrap();
        assert_eq!(
            resolve_egress_route_with_sys_proxy(&direct, || Some(sys.clone())).unwrap(),
            EgressRoute::HostSystemProxy(sys)
        );

        // 3. (enabled, kill_switch=true) -> StaticProxy or KillSwitchBlocked when empty
        let enabled_empty_locked = StaticProxyConfig {
            enabled: true,
            raw_spec: None,
            kill_switch: true,
            ..Default::default()
        };
        assert!(matches!(
            resolve_egress_route_with_sys_proxy(&enabled_empty_locked, || None),
            Err(GatewayError::KillSwitchBlocked(_))
        ));
        let enabled_valid = StaticProxyConfig {
            enabled: true,
            raw_spec: Some("http://127.0.0.1:8080".into()),
            kill_switch: true,
            ..Default::default()
        };
        assert!(matches!(
            resolve_egress_route_with_sys_proxy(&enabled_valid, || None),
            Ok(EgressRoute::StaticProxy(_))
        ));

        // 4. (enabled, kill_switch=false) -> StaticProxy when valid, InvalidProxySpec when empty
        let enabled_empty_unlocked = StaticProxyConfig {
            enabled: true,
            raw_spec: None,
            kill_switch: false,
            ..Default::default()
        };
        assert!(matches!(
            resolve_egress_route_with_sys_proxy(&enabled_empty_unlocked, || None),
            Err(GatewayError::InvalidProxySpec(_, _))
        ));
    }

    #[test]
    fn parses_macos_scutil_proxy_output() {
        let disabled = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 0\n}\n";
        assert!(parse_scutil_proxy_output(disabled).is_none());

        let clash_http = "<dictionary> {\n  HTTPEnable : 1\n  HTTPPort : 7890\n  HTTPProxy : 127.0.0.1\n  HTTPSEnable : 1\n  HTTPSPort : 7890\n  HTTPSProxy : 127.0.0.1\n  SOCKSEnable : 0\n}\n";
        let p = parse_scutil_proxy_output(clash_http).unwrap();
        assert_eq!(p.scheme, ProxyScheme::Http);
        assert_eq!(p.host, "127.0.0.1");
        assert_eq!(p.port, 7890);

        let clash_socks = "<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : 7890\n  HTTPSProxy : 127.0.0.1\n  SOCKSEnable : 1\n  SOCKSPort : 7891\n  SOCKSProxy : 127.0.0.1\n}\n";
        let s = parse_scutil_proxy_output(clash_socks).unwrap();
        assert_eq!(s.scheme, ProxyScheme::Socks5);
        assert_eq!(s.port, 7891);
    }

    #[test]
    fn ipv6_proxy_spec_roundtrips_and_invalid_proxy_spec_redacts_credentials() {
        let p = StaticProxySpec::parse("socks5://alice:supersecret@[2001:db8::1]:1080").unwrap();
        assert_eq!(p.host, "2001:db8::1");
        assert_eq!(p.port, 1080);
        assert!(p.to_reqwest_proxy().is_ok());
        assert_eq!(
            p.redacted_display(),
            "socks5://alice:supe****cret@[2001:db8::1]:1080"
        );

        let shorthand = StaticProxySpec::parse("[::1]:1080:bob:topsecret").unwrap();
        assert_eq!(shorthand.host, "::1");
        assert_eq!(shorthand.port, 1080);
        assert_eq!(shorthand.username.as_deref(), Some("bob"));
        assert_eq!(shorthand.password.as_deref(), Some("topsecret"));
        assert!(shorthand.to_reqwest_proxy().is_ok());

        // Error messages MUST redact credentials
        let err1 = StaticProxySpec::parse("ftp://alice:MySuperSecret99@proxy.example.com:21")
            .unwrap_err()
            .to_string();
        assert!(!err1.contains("MySuperSecret99"), "leaked password: {err1}");

        let err2 = StaticProxySpec::parse("proxy.example.com:badport:alice:MySuperSecret99")
            .unwrap_err()
            .to_string();
        assert!(!err2.contains("MySuperSecret99"), "leaked password: {err2}");
    }
}
