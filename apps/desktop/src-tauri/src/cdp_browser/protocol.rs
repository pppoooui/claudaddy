use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use claudaddy_core::DeviceFingerprintConfig;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tracing::warn;

use super::{VmBrowserFramePayload, VmBrowserMetaPayload};

pub(super) struct CdpLoopContext {
    pub app: AppHandle,
    pub profile_id: String,
    pub current_tab_id: String,
    pub ack_tx: mpsc::UnboundedSender<String>,
    pub ack_rx: mpsc::UnboundedReceiver<String>,
    pub cmd_rx: mpsc::Receiver<String>,
    pub next_id: Arc<AtomicU64>,
    pub pending_calls: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    pub viewport_w: Arc<AtomicU32>,
    pub viewport_h: Arc<AtomicU32>,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_init_commands(
    fingerprint: &DeviceFingerprintConfig,
    hardware_concurrency: u32,
    init_w: u32,
    init_h: u32,
    dpr: f64,
    screen_w: u32,
    screen_h: u32,
    max_px_w: u32,
    max_px_h: u32,
) -> Vec<Value> {
    let primary_lang = fingerprint.primary_bcp47_lang();
    let languages = parse_accept_languages(&fingerprint.accept_language, &primary_lang);
    let chrome_major = extract_chrome_major(&fingerprint.user_agent);
    let init_js = build_fingerprint_init_script(&languages, hardware_concurrency.clamp(1, 32));

    vec![
        json!({"id": 1, "method": "Page.enable", "params": {}}),
        json!({"id": 2, "method": "Network.enable", "params": {}}),
        json!({
            "id": 3,
            "method": "Emulation.setDeviceMetricsOverride",
            "params": {
                "width": init_w,
                "height": init_h,
                "deviceScaleFactor": dpr,
                "mobile": false,
                "screenWidth": screen_w.max(init_w),
                "screenHeight": screen_h.max(init_h)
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
            "method": "Target.setDiscoverTargets",
            "params": { "discover": true }
        }),
        json!({
            "id": 9,
            "method": "Page.startScreencast",
            "params": {
                "format": "jpeg",
                "quality": 90,
                "maxWidth": max_px_w,
                "maxHeight": max_px_h,
                "everyNthFrame": 1
            }
        }),
    ]
}

pub(super) fn spawn_cdp_event_loop(
    mut ws_sink: SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, Message>,
    mut ws_source: SplitStream<WebSocketStream<MaybeTlsStream<TcpStream>>>,
    ctx: CdpLoopContext,
) -> tokio::task::JoinHandle<()> {
    let CdpLoopContext {
        app,
        profile_id: pid,
        current_tab_id,
        ack_tx,
        mut ack_rx,
        mut cmd_rx,
        next_id: ack_id_counter,
        pending_calls: pending_calls_bg,
        viewport_w: vw_bg,
        viewport_h: vh_bg,
    } = ctx;

    tokio::spawn(async move {
        let _writer_guard = AbortOnDrop(tokio::spawn(async move {
            loop {
                let msg = tokio::select! {
                    biased;
                    ack = ack_rx.recv() => match ack {
                        Some(m) => m,
                        None => break,
                    },
                    cmd = cmd_rx.recv() => match cmd {
                        Some(m) => m,
                        None => break,
                    },
                };
                if ws_sink.send(Message::Text(msg.into())).await.is_err() {
                    break;
                }
            }
        }));

        let mut known_target_ids: HashSet<String> = HashSet::from([current_tab_id]);
        let mut discover_settled = false;
        let connected_at = Instant::now();

        while let Some(frame_res) = ws_source.next().await {
            match frame_res {
                Ok(Message::Text(txt)) => {
                    let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    if let Some(resp_id) = v.get("id").and_then(Value::as_u64) {
                        if let Some(tx) = pending_calls_bg.lock().await.remove(&resp_id) {
                            let _ = tx.send(v);
                        }
                        continue;
                    }
                    handle_cdp_event(
                        &app,
                        &pid,
                        &ack_tx,
                        &ack_id_counter,
                        &vw_bg,
                        &vh_bg,
                        &mut known_target_ids,
                        &mut discover_settled,
                        connected_at,
                        &v,
                    );
                }
                Ok(Message::Close(_)) => break,
                Err(e) => {
                    warn!(profile = %pid, error = %e, "CDP WebSocket stream error");
                    break;
                }
                _ => {}
            }
        }

        drop(_writer_guard);
        known_target_ids.clear();
        pending_calls_bg.lock().await.clear();
        let _ = app.emit(
            "vm-browser-meta",
            VmBrowserMetaPayload {
                profile_id: pid,
                url: String::new(),
                connected: false,
                error: Some("CDP 连接已断开".into()),
                loading: Some(false),
                tabs_changed: false,
                new_target_id: None,
            },
        );
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_cdp_event(
    app: &AppHandle,
    pid: &str,
    ack_tx: &mpsc::UnboundedSender<String>,
    ack_id_counter: &Arc<AtomicU64>,
    vw_bg: &Arc<AtomicU32>,
    vh_bg: &Arc<AtomicU32>,
    known_target_ids: &mut HashSet<String>,
    discover_settled: &mut bool,
    connected_at: Instant,
    v: &Value,
) {
    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
    let emit_meta = |url: String, loading: Option<bool>, tabs_changed: bool, new_target_id: Option<String>| {
        let _ = app.emit(
            "vm-browser-meta",
            VmBrowserMetaPayload {
                profile_id: pid.to_string(),
                url,
                connected: true,
                error: None,
                loading,
                tabs_changed,
                new_target_id,
            },
        );
    };

    match method {
        "Page.screencastFrame" => {
            if let Some(params) = v.get("params") {
                let session_id = params.get("sessionId").and_then(Value::as_i64).unwrap_or(0);
                let data = params
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let cid = ack_id_counter.fetch_add(1, Ordering::Relaxed);
                let ack = json!({
                    "id": cid,
                    "method": "Page.screencastFrameAck",
                    "params": { "sessionId": session_id }
                });
                let _ = ack_tx.send(ack.to_string());
                if !data.is_empty() {
                    let _ = app.emit(
                        "vm-browser-frame",
                        VmBrowserFramePayload {
                            profile_id: pid.to_string(),
                            data_base64: data,
                            width: vw_bg.load(Ordering::Relaxed),
                            height: vh_bg.load(Ordering::Relaxed),
                        },
                    );
                }
            }
        }
        "Page.frameStartedLoading" => emit_meta(String::new(), Some(true), false, None),
        "Page.frameStoppedLoading" | "Page.loadEventFired" => {
            emit_meta(String::new(), Some(false), true, None)
        }
        "Page.frameNavigated" => {
            if let Some(url) = v.pointer("/params/frame/url").and_then(Value::as_str)
                && v.pointer("/params/frame/parentId").is_none()
            {
                emit_meta(url.to_string(), None, true, None);
            }
        }
        "Page.navigatedWithinDocument" => {
            if let Some(url) = v.pointer("/params/url").and_then(Value::as_str) {
                emit_meta(url.to_string(), None, true, None);
            }
        }
        "Target.targetCreated" => {
            let ttype = v
                .pointer("/params/targetInfo/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tid = v
                .pointer("/params/targetInfo/targetId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let opener = v
                .pointer("/params/targetInfo/openerId")
                .and_then(Value::as_str);
            if ttype == "page" && !tid.is_empty() {
                if connected_at.elapsed() > Duration::from_millis(800) {
                    *discover_settled = true;
                }
                let is_brand_new = known_target_ids.insert(tid.clone());
                let new_popup = if is_brand_new && (*discover_settled || opener.is_some()) {
                    Some(tid)
                } else {
                    None
                };
                emit_meta(String::new(), None, true, new_popup);
            }
        }
        "Target.targetDestroyed" => {
            if let Some(tid) = v.pointer("/params/targetId").and_then(Value::as_str) {
                known_target_ids.remove(tid);
            }
            emit_meta(String::new(), None, true, None);
        }
        "Target.targetInfoChanged" => {
            emit_meta(String::new(), None, true, None);
        }
        _ => {}
    }
}

/// Chrome Omnibox resolution: direct URLs navigate directly; search phrases query Google.
pub(super) fn resolve_omnibox_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "https://www.google.com".to_string();
    }
    if trimmed.contains("://") || trimmed.starts_with("about:") || trimmed.starts_with("chrome:") {
        return trimmed.to_string();
    }
    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    let looks_like_local = trimmed == "localhost"
        || trimmed.starts_with("localhost:")
        || trimmed.starts_with("localhost/")
        || trimmed.starts_with("127.0.0.1")
        || trimmed.starts_with("10.");
    if !has_whitespace && looks_like_local {
        return format!("http://{trimmed}");
    }
    if !has_whitespace && trimmed.contains('.') {
        return format!("https://{trimmed}");
    }
    let mut encoded = String::with_capacity(trimmed.len() * 2);
    for b in trimmed.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*b as char);
            }
            b' ' => encoded.push('+'),
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    format!("https://www.google.com/search?q={encoded}")
}

pub(crate) fn rewrite_ws_url_to_host_port(ws_url: &str, host_port: u16) -> Result<String, String> {
    let trimmed = ws_url.trim();
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| format!("无效的 CDP WebSocket URL: {e}"))?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err(format!("拒绝非 WebSocket 协议的 CDP 地址: {}", parsed.scheme()));
    }
    let path = parsed.path();
    if !path.starts_with("/devtools/")
        || path.contains("..")
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("拒绝非法 CDP WebSocket 路径（必须位于 /devtools/ 下）".into());
    }
    Ok(format!("ws://127.0.0.1:{host_port}{path}"))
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
