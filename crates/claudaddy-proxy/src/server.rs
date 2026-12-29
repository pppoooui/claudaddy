use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use bytes::Bytes;
use claudaddy_core::{CacheStats, ProfileCache, ProfileConfig, ProfileStore, TranslationMode};
use claudaddy_gateway::{build_upstream_http_client, resolve_egress_route};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, Semaphore, mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use crate::engine::{EngineMetricsSnapshot, TranslationEngine};
use crate::error::{ProxyError, ProxyResult};
use crate::sse::{
    ProxyByteStream, spawn_translating_sse_stream_with_shutdown, transform_non_streaming_response,
};
use crate::translator::{LockedTranslator, OpenAiCompatibleTranslator, Translator};
use crate::upstream::transform_messages_request;

const MAX_TRANSLATION_REQ_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPSTREAM_JSON_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CONCURRENT_BUFFERED_REQUESTS: usize = 16;
const SHUTDOWN_GRACE_PERIOD: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub profile_id: String,
    pub profile_name: String,
    pub mode: TranslationMode,
    pub target_lang: String,
    pub upstream_base_url: String,
    pub static_proxy_enabled: bool,
    pub kill_switch: bool,
    pub cache: CacheStats,
    pub metrics: EngineMetricsSnapshot,
}

#[derive(Debug, Deserialize)]
pub struct SetModeRequest {
    pub mode: TranslationMode,
}

#[derive(Debug, Serialize)]
pub struct SetModeResponse {
    pub ok: bool,
    pub profile_id: String,
    pub mode: TranslationMode,
}

#[derive(Clone)]
pub struct ProxyState {
    profile: Arc<RwLock<ProfileConfig>>,
    engine: Arc<TranslationEngine>,
    upstream_client: Result<reqwest::Client, String>,
    store: Option<ProfileStore>,
    control_token: Arc<String>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    body_buffer_semaphore: Arc<Semaphore>,
}

fn generate_control_token() -> String {
    let mut bytes = [0u8; 32];
    let mut filled = false;
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(&mut bytes).is_ok()
        {
            filled = true;
        }
    }
    if !filled {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let now_nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed) as u128;
        let mut x = now_nanos ^ (pid << 64) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for chunk in bytes.chunks_mut(8) {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            chunk.copy_from_slice(&(x as u64).to_le_bytes());
        }
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn write_control_token_file(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(token.as_bytes())?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, token)
    }
}

impl ProxyState {
    pub fn new(
        profile: ProfileConfig,
        cache: ProfileCache,
        translator: Arc<dyn Translator>,
        store: Option<ProfileStore>,
    ) -> Self {
        let target_lang = profile.translation.target_lang.clone();
        let engine = Arc::new(TranslationEngine::new(
            translator,
            cache,
            target_lang,
            profile.translation.upstream_lang.clone(),
        ));

        let upstream_client =
            build_upstream_http_client(&profile.static_proxy, Duration::from_secs(30))
                .map_err(|e| e.to_string());

        let (shutdown_tx, _) = watch::channel(false);

        Self {
            profile: Arc::new(RwLock::new(profile)),
            engine,
            upstream_client,
            store,
            control_token: Arc::new(generate_control_token()),
            shutdown_tx: Arc::new(shutdown_tx),
            body_buffer_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_BUFFERED_REQUESTS)),
        }
    }

    pub fn control_token(&self) -> &str {
        &self.control_token
    }

    pub fn verify_control_auth(&self, headers: &HeaderMap) -> bool {
        let Some(auth) = headers
            .get(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        if auth.len() < 7 || !auth[..7].eq_ignore_ascii_case("bearer ") {
            return false;
        }
        let provided = auth[7..].trim();
        constant_time_eq(provided.as_bytes(), self.control_token.as_bytes())
    }

    pub fn shutdown_rx(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn trigger_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn mode(&self) -> TranslationMode {
        self.profile.read().await.translation.mode
    }

    pub async fn set_mode(&self, new_mode: TranslationMode) -> ProxyResult<()> {
        let mut profile = self.profile.write().await;
        if let Some(store) = &self.store {
            store.update_translation_mode(&profile.id, new_mode)?;
        }
        profile.translation.mode = new_mode;
        Ok(())
    }

    pub fn engine(&self) -> &Arc<TranslationEngine> {
        &self.engine
    }
}

pub struct RunningProxy {
    pub profile_id: String,
    pub listen_addr: SocketAddr,
    pub state: ProxyState,
    control_token_path: Option<PathBuf>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl Drop for RunningProxy {
    fn drop(&mut self) {
        self.state.trigger_shutdown();
        if let Some(path) = self.control_token_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl RunningProxy {
    pub fn base_url(&self) -> String {
        format!("http://{}", self.listen_addr)
    }

    pub fn control_token(&self) -> &str {
        self.state.control_token()
    }

    pub async fn set_mode(&self, mode: TranslationMode) -> ProxyResult<()> {
        self.state.set_mode(mode).await
    }

    pub async fn shutdown(mut self) {
        self.state.trigger_shutdown();
        if let Some(path) = self.control_token_path.take() {
            let _ = std::fs::remove_file(path);
        }
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(SHUTDOWN_GRACE_PERIOD, &mut self.join_handle)
            .await
            .is_err()
        {
            warn!(
                profile = %self.profile_id,
                "profile proxy graceful shutdown timed out; aborting remaining connections"
            );
            self.join_handle.abort();
            let _ = (&mut self.join_handle).await;
        }
    }
}

pub fn build_router(state: ProxyState) -> Router {
    Router::new()
        .route("/_claudaddy/health", get(handle_health))
        .route("/_claudaddy/status", get(handle_status))
        .route(
            "/_claudaddy/mode",
            post(handle_set_mode).layer(DefaultBodyLimit::max(4096)),
        )
        .fallback(handle_proxy)
        .with_state(state)
}

/// Start a profile proxy using its configured DeepSeek/OpenAI-compatible translator.
///
/// Strictly enforces fail-closed Kill Switch policy: when the profile's egress route is locked
/// (`!enabled && kill_switch`) or has a missing/invalid proxy spec, installs a `LockedTranslator`
/// instead of falling back to host-direct or failing startup, so upstream requests receive
/// `proxy_kill_switch` and translation calls never leak to the host network.
pub async fn start_profile_proxy(
    profile: ProfileConfig,
    cache: ProfileCache,
    store: Option<ProfileStore>,
) -> ProxyResult<RunningProxy> {
    let translator: Arc<dyn Translator> = match resolve_egress_route(&profile.static_proxy) {
        Ok(_) => match OpenAiCompatibleTranslator::routed(
            profile.translation.clone(),
            &profile.static_proxy,
        ) {
            Ok(t) => Arc::new(t),
            Err(e) => Arc::new(LockedTranslator::new(e.to_string())),
        },
        Err(e) => Arc::new(LockedTranslator::new(e.to_string())),
    };
    start_profile_proxy_with_translator(profile, cache, translator, store).await
}

/// Start a profile proxy with an injected `Translator` (used in tests and custom providers).
pub async fn start_profile_proxy_with_translator(
    profile: ProfileConfig,
    cache: ProfileCache,
    translator: Arc<dyn Translator>,
    store: Option<ProfileStore>,
) -> ProxyResult<RunningProxy> {
    if profile.proxy_bind_host != "127.0.0.1" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "profile proxy requires 127.0.0.1").into());
    }
    let bind_addr = format!("127.0.0.1:{}", profile.proxy_port);
    let listener = TcpListener::bind(&bind_addr).await?;
    let listen_addr = listener.local_addr()?;
    let profile_id = profile.id.clone();

    let token_path = store
        .as_ref()
        .map(|s| s.paths().profile_dir(&profile_id).join("proxy-control.token"));

    let state = ProxyState::new(profile, cache, translator, store);
    if let Some(ref path) = token_path
        && let Err(e) = write_control_token_file(path, state.control_token())
    {
        warn!(profile = %profile_id, error = %e, "failed to write proxy control token file");
    }

    let app = build_router(state.clone());

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let pid_log = profile_id.clone();
    let join_handle = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(e) = server.await {
            warn!(profile = %pid_log, error = %e, "profile proxy server exited with error");
        }
    });

    info!(profile = %profile_id, addr = %listen_addr, "profile proxy started");

    Ok(RunningProxy {
        profile_id,
        listen_addr,
        state,
        control_token_path: token_path,
        shutdown_tx: Some(shutdown_tx),
        join_handle,
    })
}

async fn handle_health(State(state): State<ProxyState>) -> impl IntoResponse {
    axum::Json(HealthResponse {
        ok: state.upstream_client.is_ok(),
    })
}

async fn handle_status(
    State(state): State<ProxyState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if !state.verify_control_auth(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let prof = state.profile.read().await;
    let mode = prof.translation.mode;
    let cache_stats = state.engine.cache().stats().unwrap_or_default();
    axum::Json(StatusResponse {
        profile_id: prof.id.clone(),
        profile_name: prof.name.clone(),
        mode,
        target_lang: prof.translation.target_lang.clone(),
        upstream_base_url: prof.upstream_base_url.clone(),
        static_proxy_enabled: prof.static_proxy.enabled,
        kill_switch: prof.static_proxy.kill_switch,
        cache: cache_stats,
        metrics: state.engine.metrics().snapshot(),
    })
    .into_response()
}

async fn handle_set_mode(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !state.verify_control_auth(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let req: SetModeRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid JSON: {err}")).into_response();
        }
    };
    if let Err(err) = state.set_mode(req.mode).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    let prof_id = state.profile.read().await.id.clone();
    info!(profile = %prof_id, mode = %req.mode, "translation mode switched live");
    axum::Json(SetModeResponse {
        ok: true,
        profile_id: prof_id,
        mode: req.mode,
    })
    .into_response()
}

async fn handle_proxy(State(state): State<ProxyState>, req: Request<Body>) -> Response<Body> {
    state
        .engine
        .metrics()
        .requests_total
        .fetch_add(1, Ordering::Relaxed);

    let client = match &state.upstream_client {
        Ok(c) => c.clone(),
        Err(reason) => {
            return anthropic_error_response(
                StatusCode::BAD_GATEWAY,
                "proxy_kill_switch",
                &format!("Claudaddy Kill Switch blocked upstream request: {reason}"),
            );
        }
    };

    let method = req.method().clone();
    let uri = req.uri().clone();
    let req_headers = req.headers().clone();

    // Track auth mode safely without ever reading or logging secret values!
    if req_headers.contains_key("x-api-key") {
        state
            .engine
            .metrics()
            .api_key_requests
            .fetch_add(1, Ordering::Relaxed);
    } else if req_headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.len() >= 7 && v[..7].eq_ignore_ascii_case("bearer "))
    {
        state
            .engine
            .metrics()
            .oauth_requests
            .fetch_add(1, Ordering::Relaxed);
    }

    let upstream_base = state.profile.read().await.upstream_base_url.clone();
    let target_url = build_target_url(&upstream_base, &uri);
    let path = uri.path();
    let is_messages_post = method == Method::POST && path == "/v1/messages";
    let mode = state.mode().await;

    if is_messages_post {
        state
            .engine
            .metrics()
            .messages_requests
            .fetch_add(1, Ordering::Relaxed);
    }

    debug!(
        method = %method,
        path = %path,
        mode = %mode,
        is_messages = is_messages_post,
        "proxying request to upstream"
    );

    let has_message_input =
        is_messages_post || (method == Method::POST && path == "/v1/messages/count_tokens");
    let has_roundtrip_entries = if has_message_input && mode == TranslationMode::Off {
        state
            .engine
            .cache()
            .stats()
            .map(|s| s.roundtrip_entries > 0)
            .unwrap_or(false)
    } else {
        false
    };
    let should_buffer_and_transform =
        has_message_input && (mode != TranslationMode::Off || has_roundtrip_entries);

    let reqwest_method = match reqwest::Method::from_bytes(method.as_str().as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            return anthropic_error_response(
                StatusCode::METHOD_NOT_ALLOWED,
                "invalid_request_error",
                &format!("unsupported HTTP method: {e}"),
            );
        }
    };

    let mut upstream_req = client.request(reqwest_method, &target_url);

    // Forward all client headers faithfully (including x-api-key, authorization Bearer OAuth,
    // anthropic-version, anthropic-beta, x-stainless-*, user-agent, cookies, etc.)
    // skipping hop-by-hop headers, content-length, and accept-encoding (managed by reqwest so
    // gzip/br/deflate/zstd auto-decompression is always consistent with response headers).
    for (name, value) in &req_headers {
        if is_hop_by_hop_or_managed(name) {
            continue;
        }
        upstream_req = upstream_req.header(name, value);
    }

    if should_buffer_and_transform {
        let Ok(_permit) = state.body_buffer_semaphore.acquire().await else {
            return anthropic_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "proxy_shutting_down",
                "Claudaddy proxy is shutting down",
            );
        };
        let body_bytes = match axum::body::to_bytes(req.into_body(), MAX_TRANSLATION_REQ_BODY_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                return anthropic_error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!("failed to read request body: {e}"),
                );
            }
        };
        let outbound_body = match transform_messages_request(&body_bytes, mode, &state.engine).await
        {
            Ok(body) => Bytes::from(body),
            Err(err) => {
                let user_msg = match err {
                    ProxyError::TranslatorMissingKey => {
                        "上行翻译失败：尚未配置翻译 API Key，请在「设置 → 双向流式翻译」填写 DeepSeek Key，或将翻译模式切为「关闭」。消息未发送。".to_string()
                    }
                    ProxyError::PlaceholderMismatch(_) => {
                        "上行翻译失败：译文未完整保留代码块/路径占位符，已阻止发送以保护内容完整性，请重试。消息未发送。".to_string()
                    }
                    ProxyError::TranslatorHttp(detail) => {
                        let snippet: String = detail.chars().take(160).collect();
                        format!("上行翻译请求失败（{snippet}），请检查翻译服务配置或网络后重试。消息未发送。")
                    }
                    other => format!("上行翻译失败（{other}），请检查翻译设置后重试。消息未发送。"),
                };
                return anthropic_error_response(
                    StatusCode::BAD_GATEWAY,
                    "translation_error",
                    &user_msg,
                );
            }
        };
        if !outbound_body.is_empty() {
            upstream_req = upstream_req.body(outbound_body);
        }
    } else if method != Method::GET && method != Method::HEAD {
        let body_stream = req.into_body().into_data_stream();
        upstream_req = upstream_req.body(reqwest::Body::wrap_stream(body_stream));
    }

    let mut shutdown_rx = state.shutdown_rx();
    let upstream_resp = tokio::select! {
        biased;
        _ = wait_for_shutdown(&mut shutdown_rx) => {
            return anthropic_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "proxy_shutting_down",
                "Claudaddy proxy shut down while contacting upstream",
            );
        }
        res = upstream_req.send() => match res {
            Ok(r) => r,
            Err(e) => {
                let prof = state.profile.read().await;
                let err_type = if prof.static_proxy.enabled && prof.static_proxy.kill_switch {
                    "proxy_kill_switch"
                } else {
                    "upstream_connection_error"
                };
                warn!(error = %e, "upstream request failed");
                return anthropic_error_response(
                    StatusCode::BAD_GATEWAY,
                    err_type,
                    &format!("upstream request failed (never fell back to direct): {e}"),
                );
            }
        }
    };

    let status =
        StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let resp_headers = upstream_resp.headers().clone();
    let content_type = resp_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_sse = content_type.contains("text/event-stream");
    let is_json = content_type.contains("application/json");

    if is_sse {
        state
            .engine
            .metrics()
            .streaming_responses
            .fetch_add(1, Ordering::Relaxed);
    }

    // 1. Streaming SSE response on /v1/messages (2xx)
    if is_messages_post && status.is_success() && is_sse {
        let stream = spawn_translating_sse_stream_with_shutdown(
            upstream_resp.bytes_stream(),
            mode,
            Arc::clone(&state.engine),
            state.shutdown_rx(),
        );
        let mut builder = Response::builder().status(status);
        copy_response_headers(&resp_headers, builder.headers_mut().unwrap(), true);
        builder.headers_mut().unwrap().insert(
            HeaderName::from_static("x-accel-buffering"),
            HeaderValue::from_static("no"),
        );
        return builder
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    // 2. Non-streaming JSON response on /v1/messages (2xx) — bounded streaming read (32 MiB cap)
    if is_messages_post && status.is_success() && is_json && mode != TranslationMode::Off {
        let raw_bytes = match read_bounded_upstream_body(
            upstream_resp.bytes_stream(),
            MAX_UPSTREAM_JSON_RESPONSE_BYTES,
            state.shutdown_rx(),
        )
        .await
        {
            Ok(b) => b,
            Err(e) => {
                return anthropic_error_response(
                    StatusCode::BAD_GATEWAY,
                    "upstream_read_error",
                    &format!("failed to read upstream JSON response: {e}"),
                );
            }
        };
        let transformed = transform_non_streaming_response(&raw_bytes, mode, &state.engine).await;
        let mut builder = Response::builder().status(status);
        copy_response_headers(&resp_headers, builder.headers_mut().unwrap(), true);
        return builder
            .body(Body::from(transformed))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    // 3. Transparent passthrough (non-2xx errors, OAuth endpoints, count_tokens, mode=off, etc.)
    // Preserve any Content-Encoding/Content-Length that reqwest did not consume.
    let mut builder = Response::builder().status(status);
    copy_response_headers(&resp_headers, builder.headers_mut().unwrap(), false);
    let passthrough_stream = spawn_cancellable_passthrough_stream(
        upstream_resp.bytes_stream(),
        state.shutdown_rx(),
    );
    builder
        .body(Body::from_stream(passthrough_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn read_bounded_upstream_body<S, E>(
    stream: S,
    max_bytes: usize,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<Vec<u8>, String>
where
    S: futures_util::Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut stream = stream;
    let mut buf = Vec::new();
    loop {
        let next = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut shutdown_rx) => {
                return Err("proxy shut down while reading upstream response".into());
            }
            chunk = stream.next() => chunk,
        };
        let Some(chunk_res) = next else {
            break;
        };
        let chunk = chunk_res.map_err(|e| e.to_string())?;
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "upstream response exceeded maximum allowed size ({max_bytes} bytes)"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn spawn_cancellable_passthrough_stream<S, E>(
    upstream: S,
    mut shutdown_rx: watch::Receiver<bool>,
) -> ProxyByteStream
where
    S: futures_util::Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::spawn(async move {
        let mut upstream = Box::pin(upstream);
        loop {
            let chunk_opt = tokio::select! {
                biased;
                _ = tx.closed() => return,
                _ = wait_for_shutdown(&mut shutdown_rx) => return,
                next = upstream.next() => next,
            };
            let Some(chunk_res) = chunk_opt else {
                break;
            };
            let item = chunk_res.map_err(|e| std::io::Error::other(e.to_string()));
            let sent = tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown_rx) => false,
                res = tx.send(item) => res.is_ok(),
            };
            if !sent {
                return;
            }
        }
    });
    Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx))
}

fn build_target_url(upstream_base: &str, uri: &Uri) -> String {
    let base = upstream_base.trim_end_matches('/');
    let pq = uri.path_and_query().map(|x| x.as_str()).unwrap_or("/");
    if pq.starts_with('/') {
        format!("{base}{pq}")
    } else {
        format!("{base}/{pq}")
    }
}

fn is_hop_by_hop_or_managed(name: &HeaderName) -> bool {
    let s = name.as_str();
    matches!(
        s,
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "accept-encoding"
    )
}

fn copy_response_headers(src: &HeaderMap, dst: &mut HeaderMap, strip_encoding_and_length: bool) {
    for (name, value) in src {
        let s = name.as_str();
        if matches!(
            s,
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailers"
                | "transfer-encoding"
                | "upgrade"
        ) {
            continue;
        }
        if strip_encoding_and_length && matches!(s, "content-length" | "content-encoding") {
            continue;
        }
        dst.append(name.clone(), value.clone());
    }
}

fn anthropic_error_response(status: StatusCode, err_type: &str, message: &str) -> Response<Body> {
    let payload = serde_json::json!({
        "type": "error",
        "error": {
            "type": err_type,
            "message": message
        }
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(bytes))
        .unwrap()
}

/// Helper to surface a typed Kill Switch error before even spawning a server if needed.
/// Delegates directly to `resolve_egress_route` so validation always matches runtime routing.
pub fn validate_profile_proxy_config(profile: &ProfileConfig) -> ProxyResult<()> {
    resolve_egress_route(&profile.static_proxy)?;
    Ok(())
}
