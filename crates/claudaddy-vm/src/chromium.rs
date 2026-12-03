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

/// Generate the Claude Code MCP JSON configuration to drop inside the VM (`~/.claude.json`),
/// automatically wiring VM Chromium (Playwright / Chrome DevTools MCP) and optional macOS
/// Apple Xcode/Simulator Host Bridge MCP.
pub fn build_guest_mcp_config(cdp_url: &str, enable_apple_bridge: bool) -> Value {
    let mut servers = serde_json::Map::new();
    servers.insert(
        "chrome-devtools".to_string(),
        json!({
            "command": "npx",
            "args": ["-y", "chrome-devtools-mcp@latest", "--browserUrl", cdp_url]
        }),
    );
    servers.insert(
        "playwright".to_string(),
        json!({
            "command": "npx",
            "args": ["-y", "@playwright/mcp@latest", "--cdp-endpoint", cdp_url]
        }),
    );

    if enable_apple_bridge {
        servers.insert(
            "claudaddy-apple-bridge".to_string(),
            json!({
                "command": "/usr/local/bin/claudaddy-vsock-mcp-proxy",
                "args": ["--port", "5050"]
            }),
        );
    }

    json!({ "mcpServers": servers })
}

/// Probe a VM Chromium CDP endpoint (`http://127.0.0.1:<cdp_port>`) without touching external internet.
pub async fn probe_chromium_cdp(cdp_base_url: &str) -> ChromiumStatus {
    let base = cdp_base_url.trim_end_matches('/');
    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return ChromiumStatus {
                available: false,
                cdp_endpoint: base.to_string(),
                browser_version: None,
                tabs: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let version_url = format!("{base}/json/version");
    let version = match client.get(&version_url).send().await {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v.get("Browser").and_then(Value::as_str).map(str::to_string)),
        Ok(resp) => {
            return ChromiumStatus {
                available: false,
                cdp_endpoint: base.to_string(),
                browser_version: None,
                tabs: Vec::new(),
                error: Some(format!("CDP returned HTTP {}", resp.status())),
            };
        }
        Err(e) => {
            return ChromiumStatus {
                available: false,
                cdp_endpoint: base.to_string(),
                browser_version: None,
                tabs: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let list_url = format!("{base}/json/list");
    let tabs = match client.get(&list_url).send().await {
        Ok(resp) if resp.status().is_success() => {
            resp.json::<Vec<CdpTargetTab>>().await.unwrap_or_default()
        }
        _ => Vec::new(),
    };

    ChromiumStatus {
        available: true,
        cdp_endpoint: base.to_string(),
        browser_version: version,
        tabs,
        error: None,
    }
}
