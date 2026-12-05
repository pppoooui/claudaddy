use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use bytes::Bytes;
use claudaddy_core::{CacheStats, ProfileCache, ProfileConfig, ProfileStore, TranslationMode};
use claudaddy_gateway::{GatewayError, StaticProxySpec, build_upstream_http_client};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, oneshot};
use tracing::{debug, info, warn};

use crate::engine::{EngineMetricsSnapshot, TranslationEngine};
use crate::error::{ProxyError, ProxyResult};
use crate::sse::{spawn_translating_sse_stream, transform_non_streaming_response};
use crate::translator::{OpenAiCompatibleTranslator, Translator};
use crate::upstream::transform_messages_request;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub profile_id: String,
    pub profile_name: String,
    pub mode: TranslationMode,
    pub upstream_base_url: String,
    pub static_proxy_enabled: bool,
    pub static_proxy_redacted: Option<String>,
    pub kill_switch: bool,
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
}

impl ProxyState {
    pub fn new(
        profile: ProfileConfig,
        cache: ProfileCache,
        translator: Arc<dyn Translator>,
        store: Option<ProfileStore>,
    ) -> Self {
        let target_lang = profile.translation.target_lang.clone();
        let engine = Arc::new(TranslationEngine::new(translator, cache, target_lang, profile.translation.upstream_lang.clone()));

        let upstream_client =
            build_upstream_http_client(&profile.static_proxy, Duration::from_secs(30))
                .map_err(|e| e.to_string());

        Self {
            profile: Arc::new(RwLock::new(profile)),
            engine,
            upstream_client,
            store,
        }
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
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl RunningProxy {
    pub fn base_url(&self) -> String {
        format!("http://{}", self.listen_addr)
    }

    pub async fn set_mode(&self, mode: TranslationMode) -> ProxyResult<()> {
        self.state.set_mode(mode).await
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.join_handle.await;
    }
}

pub fn build_router(state: ProxyState) -> Router {
    Router::new()
        .route("/_claudaddy/health", get(handle_health))
        .route("/_claudaddy/status", get(handle_status))
        .route("/_claudaddy/mode", post(handle_set_mode))
        .fallback(handle_proxy)
        .with_state(state)
}

/// Start a profile proxy using its configured DeepSeek/OpenAI-compatible translator.
pub async fn start_profile_proxy(
    profile: ProfileConfig,
    cache: ProfileCache,
    store: Option<ProfileStore>,
) -> ProxyResult<RunningProxy> {
    // Route translation traffic through the static proxy only when a proxy
    // spec is actually configured. A locked profile (enabled + kill switch but
    // no address yet) must still start so requests can receive the typed
    // `proxy_kill_switch` error instead of failing proxy startup.
    let has_proxy_spec = profile
        .static_proxy
        .raw_spec
        .as_deref()
        .is_some_and(|spec| !spec.trim().is_empty());
    let translator = if profile.static_proxy.enabled && has_proxy_spec {
        Arc::new(OpenAiCompatibleTranslator::routed(
            profile.translation.clone(),
            &profile.static_proxy,
        )?)
    } else {
        Arc::new(OpenAiCompatibleTranslator::new(
            profile.translation.clone(),
        )?)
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
    let bind_addr = format!("{}:{}", profile.proxy_bind_host, profile.proxy_port);
    let listener = TcpListener::bind(&bind_addr).await?;
    let listen_addr = listener.local_addr()?;
    let profile_id = profile.id.clone();

    let state = ProxyState::new(profile, cache, translator, store);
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
        shutdown_tx: Some(shutdown_tx),
        join_handle,
    })
}

async fn handle_health(State(state): State<ProxyState>) -> impl IntoResponse {
    let prof = state.profile.read().await;
    let mode = prof.translation.mode;
    let redacted = prof
        .static_proxy
        .raw_spec
        .as_deref()
        .and_then(|s| StaticProxySpec::parse(s).ok())
        .map(|p| p.redacted_display());
    axum::Json(HealthResponse {
        ok: state.upstream_client.is_ok(),
        profile_id: prof.id.clone(),
        profile_name: prof.name.clone(),
        mode,
        upstream_base_url: prof.upstream_base_url.clone(),
        static_proxy_enabled: prof.static_proxy.enabled,
        static_proxy_redacted: redacted,
        kill_switch: prof.static_proxy.kill_switch,
    })
}

async fn handle_status(State(state): State<ProxyState>) -> impl IntoResponse {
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
}

async fn handle_set_mode(
    State(state): State<ProxyState>,
    axum::Json(req): axum::Json<SetModeRequest>,
) -> impl IntoResponse {
    if let Err(err) = state.set_mode(req.mode).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    let prof_id = state.profile.read().await.id.clone();
    info!(profile = %prof_id, mode = %req.mode, "translation mode switched live");
    axum::Json(SetModeResponse {
        ok: true,
        profile_id: prof_id,
        mode: req.mode,
    }).into_response()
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

    let body_bytes = match axum::body::to_bytes(req.into_body(), 64 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return anthropic_error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &format!("failed to read request body: {e}"),
            );
        }
    };

    let has_message_input =
        is_messages_post || (method == Method::POST && path == "/v1/messages/count_tokens");
    let outbound_body = if has_message_input {
        match transform_messages_request(&body_bytes, mode, &state.engine).await {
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
        }
    } else {
        body_bytes
    };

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
    // skipping only hop-by-hop headers and content-length.
    for (name, value) in &req_headers {
        if is_hop_by_hop_or_managed(name) {
            continue;
        }
        if is_messages_post && mode != TranslationMode::Off && name == http::header::ACCEPT_ENCODING
        {
            continue;
        }
        upstream_req = upstream_req.header(name, value);
    }

    if !outbound_body.is_empty() {
        upstream_req = upstream_req.body(outbound_body);
    }

    let upstream_resp = match upstream_req.send().await {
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
        let stream = spawn_translating_sse_stream(
            upstream_resp.bytes_stream(),
            mode,
            Arc::clone(&state.engine),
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

    // 2. Non-streaming JSON response on /v1/messages (2xx)
    if is_messages_post && status.is_success() && is_json && mode != TranslationMode::Off {
        let raw_bytes = match upstream_resp.bytes().await {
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
    let mut builder = Response::builder().status(status);
    copy_response_headers(&resp_headers, builder.headers_mut().unwrap(), true);
    let passthrough_stream = futures_util::StreamExt::map(upstream_resp.bytes_stream(), |res| {
        res.map_err(|e| std::io::Error::other(e.to_string()))
    });
    builder
        .body(Body::from_stream(passthrough_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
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
pub fn validate_profile_proxy_config(profile: &ProfileConfig) -> ProxyResult<()> {
    if profile.static_proxy.enabled {
        let raw = profile
            .static_proxy
            .raw_spec
            .as_deref()
            .unwrap_or("")
            .trim();
        if raw.is_empty() && profile.static_proxy.kill_switch {
            return Err(ProxyError::Gateway(GatewayError::KillSwitchBlocked(
                "static proxy enabled with kill_switch=true, but proxy spec is empty".into(),
            )));
        }
        if !raw.is_empty() {
            StaticProxySpec::parse(raw)?;
        }
    }
    Ok(())
}
