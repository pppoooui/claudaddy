use std::time::{Duration, Instant};

use claudaddy_core::StaticProxyConfig;
use serde::{Deserialize, Serialize};

use crate::proxy_spec::build_upstream_http_client;

pub const DEFAULT_IP_PROBE_URL: &str = "https://ipwho.is/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyProbeResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub timezone: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsResp {
    success: Option<bool>,
    ip: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    timezone: Option<IpWhoIsTz>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsTz {
    id: Option<String>,
}

/// Pure local probe that checks static proxy reachability, exit IP, country, and IANA timezone.
/// Never sends any telemetry or account info anywhere.
pub async fn probe_static_proxy(
    cfg: &StaticProxyConfig,
    probe_url: Option<&str>,
    timeout: Duration,
) -> ProxyProbeResult {
    let start = Instant::now();
    let client = match build_upstream_http_client(cfg, timeout) {
        Ok(c) => c,
        Err(e) => {
            return ProxyProbeResult {
                ok: false,
                latency_ms: start.elapsed().as_millis() as u64,
                exit_ip: None,
                country: None,
                country_code: None,
                timezone: None,
                error: Some(e.to_string()),
            };
        }
    };

    let url = probe_url.unwrap_or(DEFAULT_IP_PROBE_URL);
    match client.get(url).timeout(timeout).send().await {
        Ok(resp) => {
            let status = resp.status();
            let latency_ms = start.elapsed().as_millis() as u64;
            if !status.is_success() {
                return ProxyProbeResult {
                    ok: false,
                    latency_ms,
                    exit_ip: None,
                    country: None,
                    country_code: None,
                    timezone: None,
                    error: Some(format!("probe endpoint returned HTTP {status}")),
                };
            }
            match resp.json::<IpWhoIsResp>().await {
                Ok(parsed) => {
                    if parsed.success == Some(false) {
                        return ProxyProbeResult {
                            ok: false,
                            latency_ms,
                            exit_ip: parsed.ip,
                            country: None,
                            country_code: None,
                            timezone: None,
                            error: parsed.message.or_else(|| Some("ip lookup failed".into())),
                        };
                    }
                    ProxyProbeResult {
                        ok: true,
                        latency_ms,
                        exit_ip: parsed.ip,
                        country: parsed.country,
                        country_code: parsed.country_code,
                        timezone: parsed.timezone.and_then(|t| t.id),
                        error: None,
                    }
                }
                Err(e) => ProxyProbeResult {
                    ok: false,
                    latency_ms,
                    exit_ip: None,
                    country: None,
                    country_code: None,
                    timezone: None,
                    error: Some(format!("failed to decode probe response: {e}")),
                },
            }
        }
        Err(e) => ProxyProbeResult {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            exit_ip: None,
            country: None,
            country_code: None,
            timezone: None,
            error: Some(e.to_string()),
        },
    }
}
