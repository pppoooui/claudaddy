use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use claudaddy_core::DeviceFingerprintConfig;
use claudaddy_vm::CdpTargetTab;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1440;
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 900;

#[derive(Debug, Clone, Serialize)]
pub struct VmBrowserFramePayload {
    pub profile_id: String,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct VmBrowserMetaPayload {
    pub profile_id: String,
    pub url: String,
    pub connected: bool,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MouseInputEvent {
    pub kind: String, // "mousePressed" | "mouseReleased" | "mouseMoved" | "mouseWheel"
    pub x: f64,
    pub y: f64,
    pub button: Option<String>,
    pub click_count: Option<i32>,
    pub delta_x: Option<f64>,
    pub delta_y: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct KeyInputEvent {
    pub kind: String, // "rawKeyDown" | "keyUp" | "char" | "insertText"
    pub key: Option<String>,
    pub code: Option<String>,
    pub text: Option<String>,
    pub windows_virtual_key_code: Option<i32>,
    pub modifiers: Option<i32>,
}

struct ActiveCdpSession {
    cmd_tx: mpsc::Sender<String>,
    next_id: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

/// Interactive CDP Screencast bridge connecting the Tauri Desktop UI directly to the
/// VM's native headless Chromium (`127.0.0.1:<cdp_port>` -> zero-leak gateway -> `10.200.0.2:9222`).
///
/// Shares the exact same Chromium instance, cookies, and static residential IP as Claude Code's
/// Playwright / Chrome DevTools MCP, with zero X11/desktop bloat inside the VM.
#[derive(Clone, Default)]
pub struct CdpBrowserManager {
    sessions: Arc<Mutex<HashMap<String, ActiveCdpSession>>>,
}

impl CdpBrowserManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn list_tabs(cdp_port: u16) -> Result<Vec<CdpTargetTab>, String> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
            .send()
            .await
            .map_err(|e| format!("无法连接 VM Chromium CDP (127.0.0.1:{cdp_port}): {e}"))?;
        let tabs: Vec<CdpTargetTab> = resp.json().await.map_err(|e| e.to_string())?;
        Ok(tabs
            .into_iter()
            .filter(|t| t.target_type == "page")
            .collect())
    }

    pub async fn create_tab(cdp_port: u16, url: &str) -> Result<CdpTargetTab, String> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()
            .map_err(|e| e.to_string())?;
        let endpoint = format!("http://127.0.0.1:{cdp_port}/json/new?{url}");
        let resp = client
            .put(&endpoint)
            .send()
            .await
            .map_err(|e| format!("创建标签页失败: {e}"))?;
        if resp.status().is_success() {
            return resp.json::<CdpTargetTab>().await.map_err(|e| e.to_string());
        }
        // Older Chromium accepts GET /json/new
        let resp2 = client
            .get(&endpoint)
            .send()
            .await
            .map_err(|e| format!("创建标签页失败: {e}"))?;
        resp2.json::<CdpTargetTab>().await.map_err(|e| e.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn connect(
        &self,
        app: AppHandle,
        profile_id: String,
        cdp_port: u16,
        fingerprint: DeviceFingerprintConfig,
        hardware_concurrency: u32,
        target_id: Option<String>,
        initial_url: Option<String>,
    ) -> Result<CdpTargetTab, String> {
        self.disconnect(&profile_id).await;

        let mut tabs = Self::list_tabs(cdp_port).await?;
        let chosen = if let Some(tid) = target_id {
            tabs.iter().find(|t| t.id == tid).cloned()
        } else {
            tabs.first().cloned()
        };

        let mut pending_nav_url = initial_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let tab = match chosen {
            Some(t) => t,
            None => {
                // Always open about:blank first so CDP fingerprint overrides are active BEFORE navigating.
                if pending_nav_url.is_none() {
                    pending_nav_url = Some("https://claude.ai".to_string());
                }
                let created = Self::create_tab(cdp_port, "about:blank").await?;
                tabs.push(created.clone());
                created
            }
        };

        // Rewrite host/port of webSocketDebuggerUrl to our host-forwarded loopback port
        let ws_url = rewrite_ws_url_to_host_port(
            tab.ws_debugger_url
                .as_deref()
                .ok_or_else(|| "Chromium target missing webSocketDebuggerUrl".to_string())?,
            cdp_port,
        );

        let (ws_stream, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .map_err(|e| format!("CDP WebSocket 连接失败 ({ws_url}): {e}"))?;

        let (mut ws_sink, mut ws_source) = ws_stream.split();
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<String>(128);
        let next_id = Arc::new(AtomicU64::new(20));

        let viewport_w = if fingerprint.viewport_width == 0 {
            DEFAULT_VIEWPORT_WIDTH
        } else {
            fingerprint.viewport_width.clamp(800, 3840)
        };
        let viewport_h = if fingerprint.viewport_height == 0 {
            DEFAULT_VIEWPORT_HEIGHT
        } else {
            fingerprint.viewport_height.clamp(600, 2160)
        };
        let dpr = if fingerprint.device_scale_factor.is_finite()
            && (1.0..=3.0).contains(&fingerprint.device_scale_factor)
        {
            fingerprint.device_scale_factor
        } else {
            1.0
        };
        let primary_lang = fingerprint.primary_bcp47_lang();
        let languages = parse_accept_languages(&fingerprint.accept_language, &primary_lang);
        let chrome_major = extract_chrome_major(&fingerprint.user_agent);
        let init_js = build_fingerprint_init_script(&languages, hardware_concurrency.clamp(1, 32));

        // Apply per-profile timezone, locale, UA/Client Hints, viewport, and stealth overrides BEFORE navigation
        let init_cmds = [
            json!({"id": 1, "method": "Page.enable", "params": {}}),
            json!({"id": 2, "method": "Network.enable", "params": {}}),
            json!({
                "id": 3,
                "method": "Emulation.setDeviceMetricsOverride",
                "params": {
                    "width": viewport_w,
                    "height": viewport_h,
                    "deviceScaleFactor": dpr,
                    "mobile": false,
                    "screenWidth": viewport_w,
                    "screenHeight": viewport_h
                }
            }),
            json!({
                "id": 4,
                "method": "Emulation.setTimezoneOverride",
                "params": { "timezoneId": fingerprint.timezone }
            }),
            json!({
                "id": 5,
                "method": "Emulation.setLocaleOverride",
                "params": { "locale": primary_lang }
            }),
            json!({
                "id": 6,
                "method": "Network.setUserAgentOverride",
                "params": {
                    "userAgent": fingerprint.user_agent,
                    "acceptLanguage": fingerprint.accept_language,
                    "platform": "Linux x86_64",
                    "userAgentMetadata": {
                        "brands": [
                            { "brand": "Chromium", "version": chrome_major },
                            { "brand": "Google Chrome", "version": chrome_major },
                            { "brand": "Not/A)Brand", "version": "24" }
                        ],
                        "fullVersion": format!("{chrome_major}.0.0.0"),
                        "platform": "Linux",
                        "platformVersion": "6.1.0",
                        "architecture": "x86",
                        "model": "",
                        "mobile": false,
                        "bitness": "64"
                    }
                }
            }),
            json!({
                "id": 7,
                "method": "Page.addScriptToEvaluateOnNewDocument",
                "params": { "source": init_js }
            }),
            json!({
                "id": 8,
                "method": "Page.startScreencast",
                "params": {
                    "format": "jpeg",
                    "quality": 75,
                    "maxWidth": viewport_w,
                    "maxHeight": viewport_h,
                    "everyNthFrame": 1
                }
            }),
        ];

        for c in init_cmds {
            let _ = cmd_tx.send(c.to_string()).await;
        }
        if let Some(url) = pending_nav_url
            && (tab.url == "about:blank" || tab.url.is_empty())
        {
            let _ = cmd_tx
                .send(
                    json!({
                        "id": 9,
                        "method": "Page.navigate",
                        "params": { "url": url }
                    })
                    .to_string(),
                )
                .await;
        }

        let ack_tx = cmd_tx.clone();
        let pid = profile_id.clone();
        let ack_id_counter = Arc::clone(&next_id);
        let init_tab_url = tab.url.clone();

        let _ = app.emit(
            "vm-browser-meta",
            VmBrowserMetaPayload {
                profile_id: pid.clone(),
                url: init_tab_url,
                connected: true,
                error: None,
            },
        );

        let task = tokio::spawn(async move {
            let writer = tokio::spawn(async move {
                while let Some(msg) = cmd_rx.recv().await {
                    if ws_sink.send(Message::Text(msg.into())).await.is_err() {
                        break;
                    }
                }
            });

            while let Some(frame_res) = ws_source.next().await {
                match frame_res {
                    Ok(Message::Text(txt)) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                            let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                            match method {
                                "Page.screencastFrame" => {
                                    if let Some(params) = v.get("params") {
                                        let session_id = params
                                            .get("sessionId")
                                            .and_then(Value::as_i64)
                                            .unwrap_or(0);
                                        let data = params
                                            .get("data")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();

                                        // Immediately ACK so Chromium keeps streaming next frame!
                                        let cid = ack_id_counter.fetch_add(1, Ordering::Relaxed);
                                        let ack = json!({
                                            "id": cid,
                                            "method": "Page.screencastFrameAck",
                                            "params": { "sessionId": session_id }
                                        });
                                        let _ = ack_tx.try_send(ack.to_string());

                                        if !data.is_empty() {
                                            let _ = app.emit(
                                                "vm-browser-frame",
                                                VmBrowserFramePayload {
                                                    profile_id: pid.clone(),
                                                    data_base64: data,
                                                    width: viewport_w,
                                                    height: viewport_h,
                                                },
                                            );
                                        }
                                    }
                                }
                                "Page.frameNavigated" => {
                                    if let Some(url) = v
                                        .pointer("/params/frame/url")
                                        .and_then(Value::as_str)
                                        && v.pointer("/params/frame/parentId").is_none()
                                    {
                                        let _ = app.emit(
                                            "vm-browser-meta",
                                            VmBrowserMetaPayload {
                                                profile_id: pid.clone(),
                                                url: url.to_string(),
                                                connected: true,
                                                error: None,
                                            },
                                        );
                                    }
                                }
                                "Page.navigatedWithinDocument" => {
                                    if let Some(url) =
                                        v.pointer("/params/url").and_then(Value::as_str)
                                    {
                                        let _ = app.emit(
                                            "vm-browser-meta",
                                            VmBrowserMetaPayload {
                                                profile_id: pid.clone(),
                                                url: url.to_string(),
                                                connected: true,
                                                error: None,
                                            },
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Err(e) => {
                        warn!(profile = %pid, error = %e, "CDP WebSocket stream error");
                        break;
                    }
                    _ => {}
                }
            }

            writer.abort();
            let _ = app.emit(
                "vm-browser-meta",
                VmBrowserMetaPayload {
                    profile_id: pid,
                    url: String::new(),
                    connected: false,
                    error: Some("CDP 连接已断开".into()),
                },
            );
        });

        let mut guard = self.sessions.lock().await;
        guard.insert(
            profile_id,
            ActiveCdpSession {
                cmd_tx,
                next_id,
                task,
            },
        );
        Ok(tab)
    }

    pub async fn send_cdp(&self, profile_id: &str, method: &str, params: Value) -> Result<(), String> {
        let (tx, id) = {
            let guard = self.sessions.lock().await;
            let sess = guard
                .get(profile_id)
                .ok_or_else(|| "VM 浏览器未连接".to_string())?;
            (
                sess.cmd_tx.clone(),
                sess.next_id.fetch_add(1, Ordering::Relaxed),
            )
        };
        let payload = json!({ "id": id, "method": method, "params": params });
        debug!(profile = %profile_id, method, "sending CDP command");
        tx.send(payload.to_string())
            .await
            .map_err(|e| format!("发送 CDP 命令失败: {e}"))
    }

    pub async fn navigate(&self, profile_id: &str, raw_url: &str) -> Result<(), String> {
        let trimmed = raw_url.trim();
        let url = if trimmed.contains("://") || trimmed.starts_with("about:") {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        };
        self.send_cdp(profile_id, "Page.navigate", json!({ "url": url }))
            .await
    }

    pub async fn reload(&self, profile_id: &str) -> Result<(), String> {
        self.send_cdp(profile_id, "Page.reload", json!({})).await
    }

    pub async fn history_delta(&self, profile_id: &str, delta: i32) -> Result<(), String> {
        let js = format!("window.history.go({delta})");
        self.send_cdp(profile_id, "Runtime.evaluate", json!({ "expression": js }))
            .await
    }

    pub async fn mouse_event(&self, profile_id: &str, ev: MouseInputEvent) -> Result<(), String> {
        let mut params = json!({
            "type": ev.kind,
            "x": ev.x,
            "y": ev.y,
        });
        if let Some(btn) = ev.button {
            params["button"] = json!(btn);
        }
        if let Some(cc) = ev.click_count {
            params["clickCount"] = json!(cc);
        }
        if let Some(dx) = ev.delta_x {
            params["deltaX"] = json!(dx);
        }
        if let Some(dy) = ev.delta_y {
            params["deltaY"] = json!(dy);
        }
        self.send_cdp(profile_id, "Input.dispatchMouseEvent", params)
            .await
    }

    pub async fn key_event(&self, profile_id: &str, ev: KeyInputEvent) -> Result<(), String> {
        if ev.kind == "insertText" {
            let text = ev.text.unwrap_or_default();
            return self
                .send_cdp(profile_id, "Input.insertText", json!({ "text": text }))
                .await;
        }
        let mut params = json!({ "type": ev.kind });
        if let Some(k) = ev.key {
            params["key"] = json!(k);
        }
        if let Some(c) = ev.code {
            params["code"] = json!(c);
        }
        if let Some(t) = ev.text {
            params["text"] = json!(t);
        }
        if let Some(vk) = ev.windows_virtual_key_code {
            params["windowsVirtualKeyCode"] = json!(vk);
            params["nativeVirtualKeyCode"] = json!(vk);
        }
        if let Some(m) = ev.modifiers {
            params["modifiers"] = json!(m);
        }
        self.send_cdp(profile_id, "Input.dispatchKeyEvent", params)
            .await
    }

    pub async fn disconnect(&self, profile_id: &str) {
        let mut guard = self.sessions.lock().await;
        if let Some(sess) = guard.remove(profile_id) {
            sess.task.abort();
        }
    }

    pub async fn disconnect_all(&self) {
        let mut guard = self.sessions.lock().await;
        for (_, sess) in guard.drain() {
            sess.task.abort();
        }
    }
}

fn rewrite_ws_url_to_host_port(ws_url: &str, host_port: u16) -> String {
    if let Some(idx) = ws_url.find("/devtools/") {
        return format!("ws://127.0.0.1:{host_port}{}", &ws_url[idx..]);
    }
    ws_url.to_string()
}

fn parse_accept_languages(accept_lang: &str, fallback_primary: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in accept_lang.split(',') {
        let lang = part.split(';').next().unwrap_or("").trim();
        if !lang.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(lang)) {
            out.push(lang.to_string());
        }
    }
    if out.is_empty() {
        out.push(fallback_primary.to_string());
    }
    out
}

fn extract_chrome_major(ua: &str) -> String {
    if let Some(idx) = ua.find("Chrome/") {
        let rest = &ua[idx + "Chrome/".len()..];
        let major: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !major.is_empty() {
            return major;
        }
    }
    "156".to_string()
}

fn build_fingerprint_init_script(languages: &[String], hardware_concurrency: u32) -> String {
    let langs_json = serde_json::to_string(languages).unwrap_or_else(|_| r#"["en-US","en"]"#.into());
    let primary_json = serde_json::to_string(
        languages.first().map(String::as_str).unwrap_or("en-US"),
    )
    .unwrap_or_else(|_| r#""en-US""#.into());
    format!(
        r#"(() => {{
  try {{
    const langs = Object.freeze({langs_json});
    Object.defineProperty(Navigator.prototype, 'webdriver', {{ get: () => false, configurable: true }});
    Object.defineProperty(Navigator.prototype, 'languages', {{ get: () => langs, configurable: true }});
    Object.defineProperty(Navigator.prototype, 'language', {{ get: () => {primary_json}, configurable: true }});
    Object.defineProperty(Navigator.prototype, 'hardwareConcurrency', {{ get: () => {hardware_concurrency}, configurable: true }});
  }} catch (_e) {{}}
}})();"#
    )
}
