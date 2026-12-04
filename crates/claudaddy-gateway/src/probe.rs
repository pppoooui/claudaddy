use std::net::IpAddr;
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

fn failed_probe(latency_ms: u64, error: String) -> ProxyProbeResult {
    ProxyProbeResult {
        ok: false,
        latency_ms,
        exit_ip: None,
        country: None,
        country_code: None,
        timezone: None,
        error: Some(error),
    }
}

/// Pure local probe that checks static proxy reachability, exit IP, country, and IANA timezone.
/// Never sends any telemetry or account info anywhere.
///
/// Requires HTTP 2xx, `success != Some(false)`, AND a valid parseable IP address in `ip`.
pub async fn probe_static_proxy(
    cfg: &StaticProxyConfig,
    probe_url: Option<&str>,
    timeout: Duration,
) -> ProxyProbeResult {
    let start = Instant::now();
    let client = match build_upstream_http_client(cfg, timeout) {
        Ok(c) => c,
        Err(e) => return failed_probe(start.elapsed().as_millis() as u64, e.to_string()),
    };

    let url = probe_url.unwrap_or(DEFAULT_IP_PROBE_URL);
    match client.get(url).timeout(timeout).send().await {
        Ok(resp) => {
            let status = resp.status();
            let latency_ms = start.elapsed().as_millis() as u64;
            if !status.is_success() {
                return failed_probe(latency_ms, format!("probe endpoint returned HTTP {status}"));
            }
            match resp.json::<IpWhoIsResp>().await {
                Ok(parsed) => {
                    if parsed.success == Some(false) {
                        return failed_probe(
                            latency_ms,
                            parsed.message.unwrap_or_else(|| "ip lookup failed".into()),
                        );
                    }
                    let validated_ip = parsed
                        .ip
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && s.parse::<IpAddr>().is_ok())
                        .map(str::to_string);
                    let Some(exit_ip) = validated_ip else {
                        return failed_probe(
                            latency_ms,
                            "probe endpoint returned missing or invalid exit IP".into(),
                        );
                    };
                    ProxyProbeResult {
                        ok: true,
                        latency_ms,
                        exit_ip: Some(exit_ip),
                        country: parsed.country.filter(|s| !s.trim().is_empty()),
                        country_code: parsed.country_code.filter(|s| !s.trim().is_empty()),
                        timezone: parsed
                            .timezone
                            .and_then(|t| t.id)
                            .filter(|s| !s.trim().is_empty()),
                        error: None,
                    }
                }
                Err(e) => failed_probe(latency_ms, format!("failed to decode probe response: {e}")),
            }
        }
        Err(e) => failed_probe(start.elapsed().as_millis() as u64, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_probe_server(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut req = [0u8; 1024];
                let _ = s.read(&mut req).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://127.0.0.1:{port}/")
    }

    #[tokio::test]
    async fn probe_rejects_empty_missing_invalid_ip_and_locked_network() {
        let direct_cfg = StaticProxyConfig {
            enabled: false,
            kill_switch: false,
            ..Default::default()
        };

        let url_empty = spawn_mock_probe_server("{}").await;
        let r1 = probe_static_proxy(&direct_cfg, Some(&url_empty), Duration::from_secs(3)).await;
        assert!(!r1.ok);
        assert!(r1.exit_ip.is_none());

        let url_bad_ip = spawn_mock_probe_server(r#"{"success":true,"ip":"not-an-ip"}"#).await;
        let r2 = probe_static_proxy(&direct_cfg, Some(&url_bad_ip), Duration::from_secs(3)).await;
        assert!(!r2.ok);

        let url_valid = spawn_mock_probe_server(
            r#"{"success":true,"ip":"203.0.113.42","country":"United States","country_code":"US","timezone":{"id":"America/New_York"}}"#,
        )
        .await;
        let r3 = probe_static_proxy(&direct_cfg, Some(&url_valid), Duration::from_secs(3)).await;
        assert!(r3.ok);
        assert_eq!(r3.exit_ip.as_deref(), Some("203.0.113.42"));
        assert_eq!(r3.country_code.as_deref(), Some("US"));

        // Locked config (!enabled && kill_switch) must fail without hitting upstream
        let locked_cfg = StaticProxyConfig::default();
        let r4 = probe_static_proxy(&locked_cfg, Some(&url_valid), Duration::from_secs(3)).await;
        assert!(!r4.ok);
    }
}
