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
    #[serde(default)]
    pub isp: Option<String>,
    #[serde(default)]
    pub org: Option<String>,
    /// `Some(true)` = residential / consumer ISP IP, `Some(false)` = datacenter / hosting / server IP,
    /// `None` = unknown.
    #[serde(default)]
    pub is_isp: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsResp {
    success: Option<bool>,
    ip: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    timezone: Option<IpWhoIsTz>,
    connection: Option<IpWhoIsConnection>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsTz {
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsConnection {
    isp: Option<String>,
    org: Option<String>,
    domain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpApiHostingResp {
    status: Option<String>,
    isp: Option<String>,
    org: Option<String>,
    hosting: Option<bool>,
    proxy: Option<bool>,
    mobile: Option<bool>,
}

const HOSTING_KEYWORDS: &[&str] = &[
    "amazon",
    "aws",
    "google cloud",
    "google llc",
    "microsoft",
    "azure",
    "digitalocean",
    "vultr",
    "choopa",
    "linode",
    "akamai",
    "hetzner",
    "ovh",
    "cloudflare",
    "alibaba",
    "aliyun",
    "tencent",
    "oracle",
    "racknerd",
    "colocrossing",
    "clouvider",
    "dmit",
    "xtom",
    "it7",
    "bandwagon",
    "hosting",
    "datacenter",
    "data center",
    "cloud ",
    " cloud",
    "vps",
    "dedicated",
    "server",
    "zenlayer",
    "leaseweb",
    "m247",
    "quadranet",
    "psychz",
    "sharktech",
    "contabo",
    "kamatera",
    "upcloud",
    "scaleway",
    "datacamp",
    "cdn77",
    "gcore",
    "g-core",
    "fastly",
    "frantech",
    "buyvm",
    "spartan",
    "multacom",
    "dedipath",
    "serverius",
    "tzulo",
    "velia",
    "hostinger",
    "hostwinds",
    "bluehost",
    "godaddy",
    "ionos",
    "rackspace",
    "softlayer",
    "ibm cloud",
    "packet",
    "equinix",
    "cogent",
    "hurricane electric",
    "he.net",
    "proxy",
    "vpn",
    "cdn",
];

fn looks_like_hosting_provider(isp: Option<&str>, org: Option<&str>, domain: Option<&str>) -> bool {
    let combined = format!(
        " {} {} {} ",
        isp.unwrap_or("").to_ascii_lowercase(),
        org.unwrap_or("").to_ascii_lowercase(),
        domain.unwrap_or("").to_ascii_lowercase()
    );
    HOSTING_KEYWORDS.iter().any(|kw| combined.contains(kw))
}

fn failed_probe(latency_ms: u64, error: String) -> ProxyProbeResult {
    ProxyProbeResult {
        ok: false,
        latency_ms,
        exit_ip: None,
        country: None,
        country_code: None,
        timezone: None,
        isp: None,
        org: None,
        is_isp: None,
        error: Some(error),
    }
}

/// Pure local probe that checks static proxy reachability, exit IP, country, IANA timezone,
/// and ISP vs hosting/server classification.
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

    let custom_probe = probe_url.is_some();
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

                    let mut isp = parsed
                        .connection
                        .as_ref()
                        .and_then(|c| c.isp.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let mut org = parsed
                        .connection
                        .as_ref()
                        .and_then(|c| c.org.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let domain = parsed
                        .connection
                        .as_ref()
                        .and_then(|c| c.domain.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());

                    let mut is_isp: Option<bool> = None;

                    // Authoritative hosting/proxy check via ip-api.com (non-fatal, skipped on custom unit-test probe URLs)
                    if !custom_probe {
                        let ip_api_url = format!(
                            "http://ip-api.com/json/{exit_ip}?fields=status,isp,org,hosting,proxy,mobile"
                        );
                        if let Ok(r) = client
                            .get(&ip_api_url)
                            .timeout(Duration::from_secs(4))
                            .send()
                            .await
                            && r.status().is_success()
                            && let Ok(meta) = r.json::<IpApiHostingResp>().await
                            && meta.status.as_deref() == Some("success")
                        {
                            if isp.is_none() {
                                isp = meta.isp.filter(|s| !s.trim().is_empty());
                            }
                            if org.is_none() {
                                org = meta.org.filter(|s| !s.trim().is_empty());
                            }
                            if meta.hosting == Some(true)
                                || meta.proxy == Some(true)
                                || looks_like_hosting_provider(
                                    isp.as_deref(),
                                    org.as_deref(),
                                    domain,
                                )
                            {
                                is_isp = Some(false);
                            } else if meta.hosting == Some(false) || meta.mobile == Some(true) {
                                is_isp = Some(true);
                            }
                        }
                    }

                    // Fallback heuristic from ipwho.is connection metadata
                    if is_isp.is_none() && (isp.is_some() || org.is_some() || domain.is_some()) {
                        is_isp = Some(!looks_like_hosting_provider(
                            isp.as_deref(),
                            org.as_deref(),
                            domain,
                        ));
                    }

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
                        isp,
                        org,
                        is_isp,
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
            r#"{"success":true,"ip":"203.0.113.42","country":"United States","country_code":"US","timezone":{"id":"America/New_York"},"connection":{"isp":"Comcast Cable Communications","org":"Comcast"}}"#,
        )
        .await;
        let r3 = probe_static_proxy(&direct_cfg, Some(&url_valid), Duration::from_secs(3)).await;
        assert!(r3.ok);
        assert_eq!(r3.exit_ip.as_deref(), Some("203.0.113.42"));
        assert_eq!(r3.country_code.as_deref(), Some("US"));
        assert_eq!(r3.is_isp, Some(true));

        let url_hosting = spawn_mock_probe_server(
            r#"{"success":true,"ip":"23.148.204.157","country":"United States","country_code":"US","timezone":{"id":"America/Los_Angeles"},"connection":{"isp":"DigitalOcean, LLC","org":"DigitalOcean Cloud"}}"#,
        )
        .await;
        let r_host = probe_static_proxy(&direct_cfg, Some(&url_hosting), Duration::from_secs(3)).await;
        assert!(r_host.ok);
        assert_eq!(r_host.is_isp, Some(false));

        // Locked config (!enabled && kill_switch) must fail without hitting upstream
        let locked_cfg = StaticProxyConfig::default();
        let r4 = probe_static_proxy(&locked_cfg, Some(&url_valid), Duration::from_secs(3)).await;
        assert!(!r4.ok);
    }
}
