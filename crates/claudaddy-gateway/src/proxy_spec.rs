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

/// Parsed static residential proxy endpoint supporting:
/// - `socks5://user:pass@host:port` / `socks5h://user:pass@host:port`
/// - `http://user:pass@host:port` / `https://user:pass@host:port`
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
        if trimmed.is_empty() {
            return Err(GatewayError::InvalidProxySpec(
                raw.to_string(),
                "empty proxy string".to_string(),
            ));
        }

        if trimmed.contains("://") {
            return Self::parse_url(trimmed);
        }

        // Shorthand: user:pass@host:port
        if trimmed.contains('@') {
            return Self::parse_url(&format!("socks5://{trimmed}"));
        }

        // Shorthand: host:port or host:port:user:pass
        let parts: Vec<&str> = trimmed.split(':').collect();
        match parts.len() {
            2 => {
                let host = parts[0].trim();
                let port: u16 = parts[1].trim().parse().map_err(|_| {
                    GatewayError::InvalidProxySpec(raw.to_string(), "invalid port".to_string())
                })?;
                if host.is_empty() || port == 0 {
                    return Err(GatewayError::InvalidProxySpec(
                        raw.to_string(),
                        "host or port invalid".to_string(),
                    ));
                }
                Ok(Self {
                    scheme: ProxyScheme::Socks5,
                    host: host.to_string(),
                    port,
                    username: None,
                    password: None,
                })
            }
            4 => {
                let host = parts[0].trim();
                let port: u16 = parts[1].trim().parse().map_err(|_| {
                    GatewayError::InvalidProxySpec(raw.to_string(), "invalid port".to_string())
                })?;
                let user = parts[2].trim();
                let pass = parts[3].trim();
                if host.is_empty() || port == 0 {
                    return Err(GatewayError::InvalidProxySpec(
                        raw.to_string(),
                        "host or port invalid".to_string(),
                    ));
                }
                Ok(Self {
                    scheme: ProxyScheme::Socks5,
                    host: host.to_string(),
                    port,
                    username: (!user.is_empty()).then(|| user.to_string()),
                    password: (!pass.is_empty()).then(|| pass.to_string()),
                })
            }
            _ => Err(GatewayError::InvalidProxySpec(
                raw.to_string(),
                "expected socks5://..., http://..., host:port, or host:port:user:pass".to_string(),
            )),
        }
    }

    fn parse_url(raw: &str) -> GatewayResult<Self> {
        let parsed = Url::parse(raw)
            .map_err(|e| GatewayError::InvalidProxySpec(raw.to_string(), e.to_string()))?;

        let scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" => ProxyScheme::Socks5,
            "http" => ProxyScheme::Http,
            "https" => ProxyScheme::Https,
            other => {
                return Err(GatewayError::InvalidProxySpec(
                    raw.to_string(),
                    format!("unsupported proxy scheme '{other}'"),
                ));
            }
        };

        let host = parsed
            .host_str()
            .ok_or_else(|| GatewayError::InvalidProxySpec(raw.to_string(), "missing host".into()))?
            .to_string();

        let port = parsed.port().ok_or_else(|| {
            GatewayError::InvalidProxySpec(raw.to_string(), "missing explicit port".into())
        })?;

        let username = if parsed.username().is_empty() {
            None
        } else {
            Some(parsed.username().to_string())
        };
        let password = parsed.password().map(|p| p.to_string());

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
        let base = format!("{scheme}://{}:{}", self.host, self.port);
        let mut proxy = reqwest::Proxy::all(&base)?;
        if let Some(user) = &self.username {
            proxy = proxy.basic_auth(user, self.password.as_deref().unwrap_or(""));
        }
        Ok(proxy)
    }

    pub fn redacted_display(&self) -> String {
        match (&self.username, &self.password) {
            (Some(u), Some(p)) => format!(
                "{}://{}:{}@{}:{}",
                self.scheme,
                u,
                redact_secret(p),
                self.host,
                self.port
            ),
            (Some(u), None) => format!("{}://{}@{}:{}", self.scheme, u, self.host, self.port),
            _ => format!("{}://{}:{}", self.scheme, self.host, self.port),
        }
    }
}

/// Build an HTTP client for upstream Claude API traffic, strictly enforcing static proxy
/// routing and Kill Switch fail-closed semantics.
pub fn build_upstream_http_client(
    cfg: &StaticProxyConfig,
    connect_timeout: Duration,
) -> GatewayResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .tcp_keepalive(Duration::from_secs(30));

    if cfg.enabled {
        let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
        if raw.is_empty() {
            if cfg.kill_switch {
                return Err(GatewayError::KillSwitchBlocked(
                    "static proxy enabled with kill_switch=true, but no proxy address configured"
                        .to_string(),
                ));
            }
        } else {
            let spec = StaticProxySpec::parse(raw).map_err(|e| {
                if cfg.kill_switch {
                    GatewayError::KillSwitchBlocked(e.to_string())
                } else {
                    e
                }
            })?;
            builder = builder.proxy(spec.to_reqwest_proxy()?);
        }
    } else {
        // Explicit direct mode when static proxy is not enabled (Phase 1 local standalone).
        builder = builder.no_proxy();
    }

    Ok(builder.build()?)
}

/// Build an HTTP client strictly for host-direct translation API calls (e.g. DeepSeek).
/// Always calls `.no_proxy()` so translation traffic NEVER consumes static residential IP bandwidth.
pub fn build_direct_translator_client(timeout: Duration) -> GatewayResult<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_proxy_formats() {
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

        let p2 = StaticProxySpec::parse("http://bob:pass@proxy.example.com:8080").unwrap();
        assert_eq!(p2.scheme, ProxyScheme::Http);
        assert_eq!(p2.host, "proxy.example.com");
        assert_eq!(p2.port, 8080);

        let p3 = StaticProxySpec::parse("127.0.0.1:10808").unwrap();
        assert_eq!(p3.scheme, ProxyScheme::Socks5);
        assert_eq!(p3.port, 10808);
        assert!(p3.username.is_none());
    }

    #[test]
    fn kill_switch_blocks_enabled_empty_proxy() {
        let cfg = StaticProxyConfig {
            enabled: true,
            raw_spec: None,
            kill_switch: true,
            ..Default::default()
        };
        let res = build_upstream_http_client(&cfg, Duration::from_secs(5));
        assert!(matches!(res, Err(GatewayError::KillSwitchBlocked(_))));
    }
}
