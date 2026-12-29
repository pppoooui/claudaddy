use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdpTargetTab {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(rename = "type")]
    pub target_type: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    pub ws_debugger_url: Option<String>,
    #[serde(rename = "devtoolsFrontendUrl")]
    pub devtools_frontend_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChromiumStatus {
    pub available: bool,
    pub cdp_endpoint: String,
    pub browser_version: Option<String>,
    pub tabs: Vec<CdpTargetTab>,
    pub error: Option<String>,
}

// The command is delivered in guest-config/mcp.json on every boot, including
// old images. All variable arguments stay outside the shell program.
const MCP_LAUNCH: &str = r#"pkg=$1; shift
for dir in /usr/local/bin /usr/bin; do
    if [ -x "$dir/$0" ]; then exec "$dir/$0" "$@"; fi
done
# Some older base images ship @playwright/mcp under its other bin name.
if [ "$0" = mcp-server-playwright ]; then
    for dir in /usr/local/bin /usr/bin; do
        if [ -x "$dir/playwright-mcp" ]; then exec "$dir/playwright-mcp" "$@"; fi
    done
fi
exec npx -y "$pkg" "$@""#;

/// Generate the Claude Code MCP JSON configuration to drop inside the VM (`~/.claude.json`),
/// automatically wiring VM Chromium (Playwright / Chrome DevTools MCP) and optional macOS
/// Apple Xcode/Simulator Host Bridge MCP.
pub fn build_guest_mcp_config(cdp_url: &str, enable_apple_bridge: bool) -> Value {
    let mut servers = serde_json::Map::new();
    servers.insert(
        "chrome-devtools".to_string(),
        json!({
            "command": "/bin/sh",
            "args": ["-c", MCP_LAUNCH, "chrome-devtools-mcp", "chrome-devtools-mcp@0.1.0", "--browserUrl", cdp_url]
        }),
    );
    servers.insert(
        "playwright".to_string(),
        json!({
            "command": "/bin/sh",
            "args": ["-c", MCP_LAUNCH, "mcp-server-playwright", "@playwright/mcp@0.0.28", "--cdp-endpoint", cdp_url]
        }),
    );

    if enable_apple_bridge {
        servers.insert(
            "claudaddy-apple-bridge".to_string(),
            json!({
                "command": "python3",
                "args": ["/run/claudaddy-config/claudaddy-vsock-mcp-proxy", "--port", "5050"]
            }),
        );
    }

    json!({ "mcpServers": servers })
}

fn unavailable_cdp(base: &str, err: String) -> ChromiumStatus {
    ChromiumStatus {
        available: false,
        cdp_endpoint: base.to_string(),
        browser_version: None,
        tabs: Vec::new(),
        error: Some(err),
    }
}

/// Probe a VM Chromium CDP endpoint (`http://127.0.0.1:<cdp_port>`) without touching external internet.
///
/// Strictly validates that `/json/version` returns a real CDP JSON object with a non-empty
/// `Browser` field and `/json/list` returns a valid JSON array (empty array `[]` is allowed).
pub async fn probe_chromium_cdp(cdp_base_url: &str, token: &str) -> ChromiumStatus {
    let base = cdp_base_url.trim_end_matches('/');
    let client = match reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(e) => return unavailable_cdp(base, e.to_string()),
    };

    let version_url = format!("{base}/json/version");
    let version = match client
        .get(&version_url)
        .header("Connection", "close")
        .header("x-claudaddy-cdp", token)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
            Ok(val) => {
                let browser = val
                    .get("Browser")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                match browser {
                    Some(b) => b,
                    None => {
                        return unavailable_cdp(
                            base,
                            "CDP /json/version missing valid Browser field".into(),
                        );
                    }
                }
            }
            Err(e) => {
                return unavailable_cdp(base, format!("CDP /json/version invalid JSON: {e}"));
            }
        },
        Ok(resp) => {
            return unavailable_cdp(base, format!("CDP returned HTTP {}", resp.status()));
        }
        Err(e) => return unavailable_cdp(base, e.to_string()),
    };

    let list_url = format!("{base}/json/list");
    let tabs = match client
        .get(&list_url)
        .header("Connection", "close")
        .header("x-claudaddy-cdp", token)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<Vec<CdpTargetTab>>().await {
            Ok(list) => list,
            Err(e) => {
                return unavailable_cdp(base, format!("CDP /json/list invalid JSON: {e}"));
            }
        },
        Ok(resp) => {
            return unavailable_cdp(
                base,
                format!("CDP /json/list returned HTTP {}", resp.status()),
            );
        }
        Err(e) => return unavailable_cdp(base, format!("CDP /json/list error: {e}")),
    };

    ChromiumStatus {
        available: true,
        cdp_endpoint: base.to_string(),
        browser_version: Some(version),
        tabs,
        error: None,
    }
}

#[test]
fn managed_mcp_prefers_local_binaries_and_pins_fallback() {
    let config = build_guest_mcp_config("http://localhost:9222", false);
    for (name, bin, pkg) in [
        (
            "playwright",
            "mcp-server-playwright",
            "@playwright/mcp@0.0.28",
        ),
        (
            "chrome-devtools",
            "chrome-devtools-mcp",
            "chrome-devtools-mcp@0.1.0",
        ),
    ] {
        let args = &config["mcpServers"][name]["args"];
        assert_eq!(args[2], bin);
        assert_eq!(args[3], pkg);
        let script = args[1]
            .as_str()
            .unwrap()
            .replace("/usr/local/bin /usr/bin", "/bin")
            .replace("$dir/playwright-mcp", "$dir/echo");
        for (cmd, expected) in [
            ("echo", "endpoint"),
            ("mcp-server-playwright", "endpoint"),
            ("absent", "-y pinned endpoint"),
        ] {
            let result = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    &script.replace("exec npx", "exec /bin/echo"),
                    cmd,
                    "pinned",
                    "endpoint",
                ])
                .output()
                .unwrap();
            assert!(result.status.success());
            assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), expected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_cdp(version_body: &'static str, list_body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let mut req = [0u8; 1024];
                let n = s.read(&mut req).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&req[..n]);
                let body = if head.contains("/json/list") {
                    list_body
                } else {
                    version_body
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn cdp_probe_rejects_invalid_http_responses_and_accepts_valid_empty_tabs() {
        let bad_non_json = spawn_mock_cdp("hello world", "not json").await;
        let st1 = probe_chromium_cdp(&bad_non_json, "test").await;
        assert!(!st1.available);

        let bad_empty_obj = spawn_mock_cdp("{}", "[]").await;
        let st2 = probe_chromium_cdp(&bad_empty_obj, "test").await;
        assert!(!st2.available);

        let bad_list = spawn_mock_cdp(r#"{"Browser":"Chrome/156.0"}"#, "not-array").await;
        let st3 = probe_chromium_cdp(&bad_list, "test").await;
        assert!(!st3.available);

        let valid_empty_tabs = spawn_mock_cdp(r#"{"Browser":"Chrome/156.0"}"#, "[]").await;
        let st4 = probe_chromium_cdp(&valid_empty_tabs, "test").await;
        assert!(st4.available);
        assert_eq!(st4.browser_version.as_deref(), Some("Chrome/156.0"));
        assert!(st4.tabs.is_empty());
    }
}
