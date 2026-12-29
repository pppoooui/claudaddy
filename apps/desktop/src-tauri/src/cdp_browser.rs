pub(crate) mod protocol;

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use claudaddy_core::DeviceFingerprintConfig;
use claudaddy_vm::CdpTargetTab;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::debug;

use self::protocol::{
    CdpLoopContext, build_init_commands, resolve_omnibox_url, rewrite_ws_url_to_host_port,
    spawn_cdp_event_loop,
};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loading: Option<bool>,
    #[serde(default)]
    pub tabs_changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_target_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MouseInputEvent {
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub button: Option<String>,
    pub click_count: Option<i32>,
    pub delta_x: Option<f64>,
    pub delta_y: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct KeyInputEvent {
    pub kind: String,
    pub key: Option<String>,
    pub code: Option<String>,
    pub text: Option<String>,
    pub windows_virtual_key_code: Option<i32>,
    pub modifiers: Option<i32>,
}

struct ActiveCdpSession {
    cmd_tx: mpsc::Sender<String>,
    next_id: Arc<AtomicU64>,
    pending_calls: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    viewport_w: Arc<AtomicU32>,
    viewport_h: Arc<AtomicU32>,
    screen_w: u32,
    screen_h: u32,
    task: tokio::task::JoinHandle<()>,
}

/// Interactive CDP Screencast bridge connecting the Tauri Desktop UI directly to the
/// VM's native headless Chromium (`127.0.0.1:<cdp_port>` -> zero-leak gateway -> `10.200.0.2:9222`).
#[derive(Clone, Default)]
pub struct CdpBrowserManager {
    sessions: Arc<Mutex<HashMap<String, ActiveCdpSession>>>,
    connect_locks: Arc<Mutex<HashMap<String, Weak<Mutex<()>>>>>,
}

pub fn validate_cdp_target_id(id: &str) -> Result<&str, String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err("无效的浏览器标签页 ID".into());
    }
    Ok(trimmed)
}

/// Chrome extension pages, internal chrome:// pages and error pages cannot be
/// attached to by our external CDP client (Chromium returns HTTP 403) and they
/// must never appear as user tabs in the custom browser toolbar.
fn is_user_visible_tab_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    !(lower.starts_with("chrome-extension://")
        || lower.starts_with("chrome://")
        || lower.starts_with("chrome-error://")
        || lower.starts_with("devtools://")
        || lower.starts_with("edge://"))
}

impl CdpBrowserManager {
    pub fn new() -> Self {
        Self::default()
    }

    async fn lock_profile(&self, profile_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.connect_locks.lock().await;
            locks.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = locks.get(profile_id).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(Mutex::new(()));
                locks.insert(profile_id.to_owned(), Arc::downgrade(&fresh));
                fresh
            }
        };
        lock.lock_owned().await
    }

    pub async fn list_tabs(cdp_port: u16, cdp_token: &str) -> Result<Vec<CdpTargetTab>, String> {
        let client = reqwest::Client::builder().pool_max_idle_per_host(0)
            .no_proxy().redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
            .header("Connection", "close").header("x-claudaddy-cdp", cdp_token)
            .send()
            .await
            .map_err(|e| format!("无法连接 VM Chromium CDP (127.0.0.1:{cdp_port}): {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("读取标签页列表失败 (HTTP {})", resp.status().as_u16()));
        }
        let tabs: Vec<CdpTargetTab> = resp.json().await.map_err(|e| e.to_string())?;
        Ok(tabs
            .into_iter()
            .filter(|t| t.target_type == "page" && is_user_visible_tab_url(&t.url))
            .collect())
    }

    pub async fn create_tab(cdp_port: u16, cdp_token: &str, url: &str) -> Result<CdpTargetTab, String> {
        let client = reqwest::Client::builder().pool_max_idle_per_host(0)
            .no_proxy().redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .build()
            .map_err(|e| e.to_string())?;
        let endpoint = format!("http://127.0.0.1:{cdp_port}/json/new?{url}");
        let resp = client
            .put(&endpoint)
            .header("Connection", "close").header("x-claudaddy-cdp", cdp_token)
            .send()
            .await
            .map_err(|e| format!("创建标签页失败: {e}"))?;
        if resp.status().is_success() {
            return resp.json::<CdpTargetTab>().await.map_err(|e| e.to_string());
        }
        let resp2 = client
            .get(&endpoint)
            .header("Connection", "close").header("x-claudaddy-cdp", cdp_token)
            .send()
            .await
            .map_err(|e| format!("创建标签页失败: {e}"))?;
        if !resp2.status().is_success() {
            return Err(format!("创建标签页失败 (HTTP {})", resp2.status().as_u16()));
        }
        resp2.json::<CdpTargetTab>().await.map_err(|e| e.to_string())
    }

    pub async fn close_tab(cdp_port: u16, cdp_token: &str, target_id: &str) -> Result<(), String> {
        let valid_id = validate_cdp_target_id(target_id)?;
        let client = reqwest::Client::builder().pool_max_idle_per_host(0)
            .no_proxy().redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?;
        let endpoint = format!("http://127.0.0.1:{cdp_port}/json/close/{valid_id}");
        let resp = client
            .get(&endpoint)
            .header("Connection", "close").header("x-claudaddy-cdp", cdp_token)
            .send()
            .await
            .map_err(|e| format!("关闭标签页失败（无法连接 VM 浏览器）: {e}"))?;
        let status = resp.status();
        if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(format!(
            "关闭标签页失败 (HTTP {}): {}",
            status.as_u16(),
            body.trim()
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn connect(
        &self,
        app: AppHandle,
        profile_id: String,
        cdp_port: u16, cdp_token: &str,
        fingerprint: DeviceFingerprintConfig,
        hardware_concurrency: u32,
        target_id: Option<String>,
        initial_url: Option<String>,
        viewport_override: Option<(u32, u32, f64)>,
    ) -> Result<CdpTargetTab, String> {
        let _conn_guard = self.lock_profile(&profile_id).await;
        if let Some(ref tid) = target_id {
            validate_cdp_target_id(tid)?;
        }
        self.disconnect_unlocked(&profile_id).await;

        let mut tabs = Self::list_tabs(cdp_port, cdp_token).await?;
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
                if pending_nav_url.is_none() {
                    pending_nav_url = Some("https://claude.ai".to_string());
                }
                let created = Self::create_tab(cdp_port, cdp_token, "about:blank").await?;
                tabs.push(created.clone());
                created
            }
        };

        let ws_url = rewrite_ws_url_to_host_port(
            tab.ws_debugger_url
                .as_deref()
                .ok_or_else(|| "Chromium target missing webSocketDebuggerUrl".to_string())?,
            cdp_port,
        )?;

        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = ws_url.as_str().into_client_request().map_err(|e| e.to_string())?;
        request.headers_mut().insert("x-claudaddy-cdp", cdp_token.parse().map_err(|_| "无效的 CDP 授权")?);
        let (ws_stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| format!("CDP WebSocket 连接失败 ({ws_url}): {e}"))?;

        let (ws_sink, ws_source) = ws_stream.split();
        let (cmd_tx, cmd_rx) = mpsc::channel::<String>(256);
        let (ack_tx, ack_rx) = mpsc::unbounded_channel::<String>();
        let next_id = Arc::new(AtomicU64::new(20));
        let pending_calls: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let screen_w = if fingerprint.viewport_width == 0 {
            DEFAULT_VIEWPORT_WIDTH
        } else {
            fingerprint.viewport_width.clamp(800, 3840)
        };
        let screen_h = if fingerprint.viewport_height == 0 {
            DEFAULT_VIEWPORT_HEIGHT
        } else {
            fingerprint.viewport_height.clamp(600, 2160)
        };
        let (init_w, init_h, dpr) = if let Some((ow, oh, odpr)) = viewport_override {
            (
                ow.clamp(640, 2560),
                oh.clamp(420, 1600),
                if odpr.is_finite() {
                    odpr.clamp(1.0, 2.0)
                } else {
                    1.0
                },
            )
        } else {
            let fp_dpr = if fingerprint.device_scale_factor.is_finite()
                && (1.0..=3.0).contains(&fingerprint.device_scale_factor)
            {
                fingerprint.device_scale_factor
            } else {
                1.0
            };
            (screen_w, screen_h, fp_dpr)
        };

        let viewport_w_atomic = Arc::new(AtomicU32::new(init_w));
        let viewport_h_atomic = Arc::new(AtomicU32::new(init_h));
        let max_px_w = ((init_w as f64) * dpr).round().clamp(640.0, 2400.0) as u32;
        let max_px_h = ((init_h as f64) * dpr).round().clamp(420.0, 1600.0) as u32;

        for c in build_init_commands(
            &fingerprint,
            hardware_concurrency,
            init_w,
            init_h,
            dpr,
            screen_w,
            screen_h,
            max_px_w,
            max_px_h,
        ) {
            let _ = cmd_tx.send(c.to_string()).await;
        }
        if let Some(url) = pending_nav_url
            && (tab.url == "about:blank" || tab.url.is_empty())
        {
            let resolved = resolve_omnibox_url(&url);
            let _ = cmd_tx
                .send(
                    json!({
                        "id": 10,
                        "method": "Page.navigate",
                        "params": { "url": resolved }
                    })
                    .to_string(),
                )
                .await;
        }

        let _ = app.emit(
            "vm-browser-meta",
            VmBrowserMetaPayload {
                profile_id: profile_id.clone(),
                url: tab.url.clone(),
                connected: true,
                error: None,
                loading: None,
                tabs_changed: true,
                new_target_id: None,
            },
        );

        let task = spawn_cdp_event_loop(
            ws_sink,
            ws_source,
            CdpLoopContext {
                app,
                profile_id: profile_id.clone(),
                current_tab_id: tab.id.clone(),
                ack_tx,
                ack_rx,
                cmd_rx,
                next_id: Arc::clone(&next_id),
                pending_calls: Arc::clone(&pending_calls),
                viewport_w: Arc::clone(&viewport_w_atomic),
                viewport_h: Arc::clone(&viewport_h_atomic),
            },
        );

        let mut guard = self.sessions.lock().await;
        if let Some(replaced) = guard.insert(
            profile_id,
            ActiveCdpSession {
                cmd_tx,
                next_id,
                pending_calls,
                viewport_w: viewport_w_atomic,
                viewport_h: viewport_h_atomic,
                screen_w,
                screen_h,
                task,
            },
        ) {
            replaced.task.abort();
        }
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
        if !method.starts_with("Input.") {
            debug!(profile = %profile_id, method, "sending CDP command");
        }
        tx.send(payload.to_string())
            .await
            .map_err(|e| format!("发送 CDP 命令失败: {e}"))
    }

    pub async fn call_cdp(
        &self,
        profile_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let (tx, id, pending) = {
            let guard = self.sessions.lock().await;
            let sess = guard
                .get(profile_id)
                .ok_or_else(|| "VM 浏览器未连接".to_string())?;
            (
                sess.cmd_tx.clone(),
                sess.next_id.fetch_add(1, Ordering::Relaxed),
                Arc::clone(&sess.pending_calls),
            )
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        pending.lock().await.insert(id, resp_tx);

        let payload = json!({ "id": id, "method": method, "params": params });
        if let Err(e) = tx.send(payload.to_string()).await {
            pending.lock().await.remove(&id);
            return Err(format!("发送 CDP 命令失败: {e}"));
        }

        match tokio::time::timeout(Duration::from_secs(3), resp_rx).await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(_)) => Err("CDP 响应通道已关闭".into()),
            Err(_) => {
                pending.lock().await.remove(&id);
                Err("CDP 命令响应超时".into())
            }
        }
    }

    pub async fn resize_viewport(
        &self,
        profile_id: &str,
        width: u32,
        height: u32,
        dpr: f64,
    ) -> Result<(), String> {
        let w = width.clamp(640, 2560);
        let h = height.clamp(420, 1600);
        let scale = if dpr.is_finite() { dpr.clamp(1.0, 2.0) } else { 1.0 };
        let (screen_w, screen_h) = {
            let guard = self.sessions.lock().await;
            let sess = guard
                .get(profile_id)
                .ok_or_else(|| "VM 浏览器未连接".to_string())?;
            sess.viewport_w.store(w, Ordering::Relaxed);
            sess.viewport_h.store(h, Ordering::Relaxed);
            (sess.screen_w.max(w), sess.screen_h.max(h))
        };

        let max_px_w = ((w as f64) * scale).round().clamp(640.0, 2400.0) as u32;
        let max_px_h = ((h as f64) * scale).round().clamp(420.0, 1600.0) as u32;

        self.send_cdp(
            profile_id,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": w,
                "height": h,
                "deviceScaleFactor": scale,
                "mobile": false,
                "screenWidth": screen_w,
                "screenHeight": screen_h
            }),
        )
        .await?;

        self.send_cdp(profile_id, "Page.stopScreencast", json!({}))
            .await?;
        self.send_cdp(
            profile_id,
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 90,
                "maxWidth": max_px_w,
                "maxHeight": max_px_h,
                "everyNthFrame": 1
            }),
        )
        .await
    }

    pub async fn eval_string(
        &self,
        profile_id: &str,
        expression: &str,
    ) -> Result<Option<String>, String> {
        let resp = self
            .call_cdp(
                profile_id,
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true
                }),
            )
            .await?;
        let val = resp.pointer("/result/result/value");
        Ok(match val {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) | None => None,
            Some(other) => Some(other.to_string()),
        })
    }

    pub async fn navigate(&self, profile_id: &str, raw_url: &str) -> Result<(), String> {
        let url = resolve_omnibox_url(raw_url);
        self.send_cdp(profile_id, "Page.navigate", json!({ "url": url }))
            .await
    }

    pub async fn reload(&self, profile_id: &str) -> Result<(), String> {
        self.send_cdp(profile_id, "Page.reload", json!({})).await
    }

    pub async fn stop_loading(&self, profile_id: &str) -> Result<(), String> {
        self.send_cdp(profile_id, "Page.stopLoading", json!({}))
            .await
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

    async fn disconnect_unlocked(&self, profile_id: &str) {
        let mut guard = self.sessions.lock().await;
        if let Some(sess) = guard.remove(profile_id) {
            sess.task.abort();
        }
    }

    pub async fn disconnect(&self, profile_id: &str) {
        let _conn_guard = self.lock_profile(profile_id).await;
        self.disconnect_unlocked(profile_id).await;
    }

    pub async fn disconnect_all(&self) {
        let mut guard = self.sessions.lock().await;
        for (_, sess) in guard.drain() {
            sess.task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_status_once(status_line: &'static str, body: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        port
    }

    #[tokio::test]
    async fn close_tab_reports_http_and_transport_errors_and_accepts_200_or_404() {
        let p200 = serve_status_once("200 OK", "Target is closing").await;
        assert!(CdpBrowserManager::close_tab(p200, "test", "t1").await.is_ok());

        let p404 = serve_status_once("404 Not Found", "No such target id").await;
        assert!(CdpBrowserManager::close_tab(p404, "test", "t1").await.is_ok());

        let p500 = serve_status_once("500 Internal Server Error", "boom").await;
        let err = CdpBrowserManager::close_tab(p500, "test", "t1").await.unwrap_err();
        assert!(err.contains("500"), "expected HTTP 500 error, got: {err}");

        // Closed port must fail rather than returning Ok(())
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);
        assert!(CdpBrowserManager::close_tab(dead_port, "test", "t1").await.is_err());

        // Path traversal in target_id must be rejected before connecting
        assert!(CdpBrowserManager::close_tab(dead_port, "test", "../version").await.is_err());
        assert!(CdpBrowserManager::close_tab(dead_port, "test", "a/b").await.is_err());
    }

    #[test]
    fn rewrite_ws_url_rejects_non_devtools_ssrf_urls() {
        assert_eq!(
            rewrite_ws_url_to_host_port("ws://10.200.0.2:9222/devtools/page/ABC_123", 19222).unwrap(),
            "ws://127.0.0.1:19222/devtools/page/ABC_123"
        );
        assert!(rewrite_ws_url_to_host_port("ws://127.0.0.1:8080/admin", 19222).is_err());
        assert!(rewrite_ws_url_to_host_port("wss://evil.example/socket", 19222).is_err());
        assert!(rewrite_ws_url_to_host_port("http://127.0.0.1:9222/devtools/page/1", 19222).is_err());
        assert!(rewrite_ws_url_to_host_port("ws://10.200.0.2:9222/devtools/../secret", 19222).is_err());
    }
}

#[test]
fn input_events_are_never_traced() {
    let source = include_str!("cdp_browser.rs").split("fn input_events_are_never_traced").next().unwrap();
    assert!(source.contains("if !method.starts_with(\"Input.\")"));
    for line in source.lines().filter(|l| ["debug!(", "info!(", "warn!(", "trace!(", "println!("].iter().any(|m| l.contains(m))) {
        assert!(!["params", "insertText", "dispatchKeyEvent", "ev.", "payload"].iter().any(|field| line.contains(field)));
    }
}
