use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use claudaddy_core::{
    AppPaths, ProfileCache, ProfileConfig, ProfileStore, TranslationMode, TranslationProviderKind,
};
use claudaddy_proxy::{ProxyManager, SseFrameDecoder, StatusResponse, start_profile_proxy};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};

#[derive(Clone, Default)]
struct MockAnthropicState {
    captured_requests: Arc<Mutex<Vec<CapturedRequest>>>,
    next_mode: Arc<Mutex<MockAnthropicResponseMode>>,
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    path_and_query: String,
    headers: Vec<(String, String)>,
    body: Value,
}

#[derive(Debug, Clone, Default)]
enum MockAnthropicResponseMode {
    #[default]
    StreamingFull,
    NonStreamingJson,
    RateLimited429,
}

async fn spawn_mock_anthropic() -> (String, MockAnthropicState) {
    let state = MockAnthropicState::default();
    let app = Router::new()
        .route("/v1/messages", post(mock_messages_handler))
        .route("/v1/messages/count_tokens", post(mock_count_tokens_handler))
        .route(
            "/v1/models",
            get(|| async { axum::Json(json!({"data": [{"id": "claude-sonnet-4-5"}]})) }),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), state)
}

async fn mock_count_tokens_handler(
    State(state): State<MockAnthropicState>,
    uri: Uri,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> axum::Json<Value> {
    record_req(&state, &uri, &headers, body).await;
    axum::Json(json!({ "input_tokens": 42 }))
}

async fn mock_messages_handler(
    State(state): State<MockAnthropicState>,
    uri: Uri,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    record_req(&state, &uri, &headers, body.clone()).await;

    let mode = state.next_mode.lock().await.clone();
    match mode {
        MockAnthropicResponseMode::RateLimited429 => {
            let err = json!({
                "type": "error",
                "error": { "type": "rate_limit_error", "message": "Rate limit exceeded" }
            });
            Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("content-type", "application/json")
                .header("retry-after", "5")
                .header("request-id", "req_test_429")
                .body(Body::from(serde_json::to_vec(&err).unwrap()))
                .unwrap()
        }
        MockAnthropicResponseMode::NonStreamingJson => {
            let resp = json!({
                "id": "msg_non_stream_1",
                "type": "message",
                "role": "assistant",
                "content": [
                    {
                        "type": "text",
                        "text": "I checked `src/main.rs`.\n```rust\nfn keep_me() { let x = 1; }\n```\nEverything looks clean.\n"
                    },
                    {
                        "type": "tool_use",
                        "id": "toolu_01",
                        "name": "Read",
                        "input": { "file_path": "src/main.rs" }
                    }
                ],
                "stop_reason": "tool_use"
            });
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .header("request-id", "req_non_stream")
                .body(Body::from(serde_json::to_vec(&resp).unwrap()))
                .unwrap()
        }
        MockAnthropicResponseMode::StreamingFull => {
            let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
            tokio::spawn(async move {
                let events = vec![
                    sse(
                        "message_start",
                        json!({
                            "type": "message_start",
                            "message": {"id": "msg_stream_1", "type": "message", "role": "assistant", "content": []}
                        }),
                    ),
                    // Block 0: Extended thinking + cryptographic signature (MUST pass through untouched!)
                    sse(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": 0,
                            "content_block": {"type": "thinking", "thinking": ""}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 0,
                            "delta": {"type": "thinking_delta", "thinking": "Let me inspect the Rust source code carefully."}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 0,
                            "delta": {"type": "signature_delta", "signature": "sig_cryptographic_abc123"}
                        }),
                    ),
                    sse(
                        "content_block_stop",
                        json!({
                            "type": "content_block_stop",
                            "index": 0
                        }),
                    ),
                    // Block 1: Text with prose + adversarially split code fence + trailing prose
                    sse(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": 1,
                            "content_block": {"type": "text", "text": ""}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "I will fix the bug in `src/main.rs`:\n"}
                        }),
                    ),
                    // Split opening fence across 4 tiny chunks!
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "`"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "``"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "rust\n"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "fn fix_bug() -> bool {\n    true\n}\n"}
                        }),
                    ),
                    // Split closing fence across 2 chunks!
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "``"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "`\n"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "Now I will read the test file.\n"}
                        }),
                    ),
                    sse(
                        "content_block_stop",
                        json!({
                            "type": "content_block_stop",
                            "index": 1
                        }),
                    ),
                    // Block 2: tool_use with fragmented input_json_delta (MUST pass through untouched!)
                    sse(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": 2,
                            "content_block": {"type": "tool_use", "id": "toolu_read_1", "name": "Read", "input": {}}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 2,
                            "delta": {"type": "input_json_delta", "partial_json": "{\"file_path\":"}
                        }),
                    ),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 2,
                            "delta": {"type": "input_json_delta", "partial_json": "\"tests/e2e.rs\"}"}
                        }),
                    ),
                    sse(
                        "content_block_stop",
                        json!({
                            "type": "content_block_stop",
                            "index": 2
                        }),
                    ),
                    sse(
                        "message_delta",
                        json!({
                            "type": "message_delta",
                            "delta": {"stop_reason": "tool_use"},
                            "usage": {"output_tokens": 55}
                        }),
                    ),
                    sse("message_stop", json!({"type": "message_stop"})),
                ];

                for ev in events {
                    if tx.send(Ok(Bytes::from(ev))).await.is_err() {
                        return;
                    }
                }
            });

            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream; charset=utf-8")
                .header("request-id", "req_stream_ok")
                .body(Body::from_stream(
                    tokio_stream::wrappers::ReceiverStream::new(rx),
                ))
                .unwrap()
        }
    }
}

async fn record_req(state: &MockAnthropicState, uri: &Uri, headers: &HeaderMap, body: Value) {
    let hdrs = headers
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_lowercase(),
                v.to_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    state.captured_requests.lock().await.push(CapturedRequest {
        path_and_query: uri
            .path_and_query()
            .map(|x| x.as_str())
            .unwrap_or("/")
            .to_string(),
        headers: hdrs,
        body,
    });
}

fn sse(event: &str, data: Value) -> String {
    format!(
        "event: {event}\ndata: {}\n\n",
        serde_json::to_string(&data).unwrap()
    )
}

#[derive(Clone, Default)]
struct MockDeepSeekState {
    call_count: Arc<AtomicUsize>,
    seen_auth_headers: Arc<Mutex<Vec<String>>>,
    seen_models: Arc<Mutex<Vec<String>>>,
    fail_all: Arc<Mutex<bool>>,
}

/// Real local HTTP mock of DeepSeek's OpenAI-compatible `/v1/chat/completions` endpoint.
async fn spawn_mock_deepseek() -> (String, MockDeepSeekState) {
    let state = MockDeepSeekState::default();
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_deepseek_handler))
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/v1"), state)
}

async fn mock_deepseek_handler(
    State(state): State<MockDeepSeekState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<Value>,
) -> Response<Body> {
    state.call_count.fetch_add(1, Ordering::SeqCst);

    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        state.seen_auth_headers.lock().await.push(auth.to_string());
    }
    if let Some(model) = req.get("model").and_then(Value::as_str) {
        state.seen_models.lock().await.push(model.to_string());
    }

    if *state.fail_all.lock().await {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::from("deepseek simulated outage"))
            .unwrap();
    }

    let sys = req["messages"][0]["content"].as_str().unwrap_or("");
    let user_text = req["messages"][1]["content"].as_str().unwrap_or("");

    let translated = if sys.contains("idiomatic Japanese") {
        user_text.replace("检查文档", "文書を確認")
    } else if sys.contains("idiomatic Korean") {
        user_text.replace("检查文档", "문서 확인")
    } else if sys.contains("idiomatic English") {
        // Deterministic zh -> en keeping [[CD_n]] placeholders verbatim!
        user_text
            .replace("请帮我修复", "Please help me fix")
            .replace("里面的 bug，并运行", "bug inside, and run")
            .replace("检查文档", "check docs")
            .replace("继续优化性能", "Continue optimizing performance")
    } else {
        // Deterministic en -> zh keeping [[CD_n]] placeholders verbatim!
        user_text
            .replace("I will fix the bug in", "我将修复此处的错误：")
            .replace("Now I will read the test file.", "现在我将读取测试文件。")
            .replace("I checked", "我已检查")
            .replace("Everything looks clean.", "一切看起来都很整洁。")
    };

    let resp = json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "choices": [
            {
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": translated
                },
                "finish_reason": "stop"
            }
        ]
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&resp).unwrap()))
        .unwrap()
}

fn make_test_profile(id: &str, upstream: &str, deepseek_base: &str) -> ProfileConfig {
    let mut p = ProfileConfig::new(id, format!("Test {id}"), 0).unwrap();
    p.upstream_base_url = upstream.to_string();
    p.translation.provider = TranslationProviderKind::DeepSeek;
    p.translation.base_url = deepseek_base.to_string();
    p.translation.model = "deepseek-chat".to_string();
    p.translation.api_key = Some("sk-deepseek-test-key".to_string());
    p.translation.mode = TranslationMode::ZhOnly;
    p
}

async fn collect_sse_blocks(resp: reqwest::Response) -> (String, String, String, String, String) {
    let mut stream = resp.bytes_stream();
    let mut decoder = SseFrameDecoder::new();
    let mut thinking = String::new();
    let mut signature = String::new();
    let mut text = String::new();
    let mut tool_json = String::new();
    let mut tool_name = String::new();

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.unwrap();
        for frame in decoder.push(&bytes) {
            if let Some(data) = frame.data
                && let Ok(v) = serde_json::from_str::<Value>(&data)
            {
                match v["type"].as_str().unwrap_or("") {
                    "content_block_start" => {
                        if v["content_block"]["type"] == "tool_use" {
                            tool_name = v["content_block"]["name"]
                                .as_str()
                                .unwrap_or("")
                                .to_string();
                        }
                    }
                    "content_block_delta" => match v["delta"]["type"].as_str().unwrap_or("") {
                        "thinking_delta" => {
                            thinking.push_str(v["delta"]["thinking"].as_str().unwrap_or(""));
                        }
                        "signature_delta" => {
                            signature.push_str(v["delta"]["signature"].as_str().unwrap_or(""));
                        }
                        "text_delta" => {
                            text.push_str(v["delta"]["text"].as_str().unwrap_or(""));
                        }
                        "input_json_delta" => {
                            tool_json.push_str(v["delta"]["partial_json"].as_str().unwrap_or(""));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }

    (thinking, signature, text, tool_name, tool_json)
}

#[tokio::test]
async fn e2e_api_key_streaming_protects_spans_codeblocks_thinking_and_tool_use() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let profile = make_test_profile("dev-apikey", &anthropic_url, &deepseek_url);
    let cache = ProfileCache::open_in_memory("dev-apikey").unwrap();
    let running = start_profile_proxy(profile, cache, None).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let user_text = concat!(
        "<system-reminder>\n不要翻译系统标签里的中文\n</system-reminder>\n",
        "请帮我修复 @src/main.rs 里面的 bug，并运行 `cargo test --workspace` 检查文档 https://docs.anthropic.com/en/api\n",
        "```rust\n",
        "// 保留中文注释\n",
        "fn user_code() {}\n",
        "```\n"
    );

    let payload = json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 1024,
        "stream": true,
        "system": "You are Claude Code. Never translate this system prompt.",
        "messages": [
            {
                "role": "user",
                "content": [
                    { "type": "tool_result", "tool_use_id": "t0", "content": "编译错误：未翻译的 tool_result" },
                    { "type": "text", "text": user_text }
                ]
            }
        ]
    });

    let resp = client
        .post(format!("{}/v1/messages?beta=true", running.base_url()))
        .header("x-api-key", "sk-ant-api03-test-key")
        .header("anthropic-version", "2023-06-01")
        .header("anthropic-beta", "claude-code-20250219")
        .json(&payload)
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers().get("request-id").unwrap(), "req_stream_ok");

    let (thinking, signature, text, tool_name, tool_json) = collect_sse_blocks(resp).await;

    // 1. Verify upstream received exact API Key headers, query params, and protected spans
    let captured = anthropic_state.captured_requests.lock().await;
    assert_eq!(captured.len(), 1);
    let req0 = &captured[0];
    assert_eq!(req0.path_and_query, "/v1/messages?beta=true");
    assert!(
        req0.headers
            .iter()
            .any(|(k, v)| k == "x-api-key" && v == "sk-ant-api03-test-key")
    );
    assert!(
        req0.headers
            .iter()
            .any(|(k, v)| k == "anthropic-beta" && v == "claude-code-20250219")
    );
    assert_eq!(
        req0.body["system"],
        "You are Claude Code. Never translate this system prompt."
    );
    assert_eq!(
        req0.body["messages"][0]["content"][0]["content"],
        "编译错误：未翻译的 tool_result"
    );

    let sent_user = req0.body["messages"][0]["content"][1]["text"]
        .as_str()
        .unwrap();
    assert!(sent_user.contains("Please help me fix"));
    assert!(sent_user.contains("<system-reminder>\n不要翻译系统标签里的中文\n</system-reminder>"));
    assert!(sent_user.contains("@src/main.rs"));
    assert!(sent_user.contains("`cargo test --workspace`"));
    assert!(sent_user.contains("https://docs.anthropic.com/en/api"));
    assert!(sent_user.contains("```rust\n// 保留中文注释\nfn user_code() {}\n```"));

    // 2. Verify downstream SSE preserved thinking+signature, code block, and tool_use verbatim,
    //    while translating prose into Chinese!
    assert_eq!(thinking, "Let me inspect the Rust source code carefully.");
    assert_eq!(signature, "sig_cryptographic_abc123");
    assert!(text.contains("我将修复此处的错误： `src/main.rs`:"));
    assert!(text.contains("```rust\nfn fix_bug() -> bool {\n    true\n}\n```"));
    assert!(text.contains("现在我将读取测试文件。"));
    assert_eq!(tool_name, "Read");
    assert_eq!(tool_json, r#"{"file_path":"tests/e2e.rs"}"#);

    // 3. Verify DeepSeek client sent expected Bearer key and default model
    let seen_auth = deepseek_state.seen_auth_headers.lock().await;
    assert!(seen_auth.iter().all(|h| h == "Bearer sk-deepseek-test-key"));
    let seen_models = deepseek_state.seen_models.lock().await;
    assert!(seen_models.iter().all(|m| m == "deepseek-chat"));

    running.shutdown().await;
}

#[tokio::test]
async fn e2e_oauth_multiturn_cache_and_lossless_assistant_roundtrip() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let profile = make_test_profile("pro-oauth", &anthropic_url, &deepseek_url);
    let cache = ProfileCache::open_in_memory("pro-oauth").unwrap();
    let running = start_profile_proxy(profile, cache, None).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Turn 1 with Claude Pro/Max OAuth Bearer token
    let turn1_body = json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 512,
        "stream": true,
        "messages": [
            { "role": "user", "content": "请帮我修复 `src/main.rs` 里面的 bug，并运行 `cargo test`" }
        ]
    });

    let resp1 = client
        .post(format!("{}/v1/messages", running.base_url()))
        .header("authorization", "Bearer sk-ant-oat01-secret-oauth-token")
        .header("anthropic-beta", "oauth-2025-04-20")
        .json(&turn1_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);

    let (_, _, turn1_emitted_zh, _, _) = collect_sse_blocks(resp1).await;
    assert!(turn1_emitted_zh.contains("我将修复此处的错误："));
    let calls_after_turn1 = deepseek_state.call_count.load(Ordering::SeqCst);
    assert!(calls_after_turn1 >= 2); // 1 upstream + 2 prose segments downstream

    // Turn 2: Claude Code sends Turn 1 Chinese user prompt + Turn 1 Chinese assistant reply + Turn 2 new prompt!
    let turn2_body = json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 512,
        "stream": true,
        "messages": [
            { "role": "user", "content": "请帮我修复 `src/main.rs` 里面的 bug，并运行 `cargo test`" },
            {
                "role": "assistant",
                "content": [
                    { "type": "thinking", "thinking": "Let me inspect the Rust source code carefully.", "signature": "sig_cryptographic_abc123" },
                    { "type": "text", "text": turn1_emitted_zh },
                    { "type": "tool_use", "id": "toolu_read_1", "name": "Read", "input": {"file_path": "tests/e2e.rs"} }
                ]
            },
            { "role": "user", "content": "继续优化性能" }
        ]
    });

    let resp2 = client
        .post(format!("{}/v1/messages", running.base_url()))
        .header("authorization", "Bearer sk-ant-oat01-secret-oauth-token")
        .header("anthropic-beta", "oauth-2025-04-20")
        .json(&turn2_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let _ = collect_sse_blocks(resp2).await;

    // Only ONE new upstream DeepSeek call should have happened in Turn 2 ("继续优化性能");
    // Turn 1 user prompt hit cache, Turn 1 assistant restored verbatim, and Turn 2 downstream SSE prose hit cache!
    let calls_after_turn2 = deepseek_state.call_count.load(Ordering::SeqCst);
    assert_eq!(
        calls_after_turn2 - calls_after_turn1,
        1,
        "expected only 1 new translator call on Turn 2 due to per-profile cache + roundtrip restore"
    );

    let captured = anthropic_state.captured_requests.lock().await;
    assert_eq!(captured.len(), 2);
    // OAuth Authorization header forwarded faithfully
    assert!(
        captured[1]
            .headers
            .iter()
            .any(|(k, v)| k == "authorization" && v == "Bearer sk-ant-oat01-secret-oauth-token")
    );
    // Assistant text block restored back to exact original English!
    let restored_assistant_text = captured[1].body["messages"][1]["content"][1]["text"]
        .as_str()
        .unwrap();
    assert!(restored_assistant_text.contains("I will fix the bug in `src/main.rs`:"));
    assert!(restored_assistant_text.contains("Now I will read the test file."));
    // Thinking block and signature untouched!
    assert_eq!(
        captured[1].body["messages"][1]["content"][0]["signature"],
        "sig_cryptographic_abc123"
    );

    // Check live status metrics
    let status: StatusResponse = client
        .get(format!("{}/_claudaddy/status", running.base_url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status.metrics.oauth_requests, 2);
    assert!(status.metrics.cache_hits >= 3);
    assert_eq!(status.metrics.roundtrip_restores, 1);

    running.shutdown().await;
}

#[tokio::test]
async fn e2e_live_mode_switching_bilingual_and_off() {
    let (anthropic_url, _anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let profile = make_test_profile("mode-switch", &anthropic_url, &deepseek_url);
    let cache = ProfileCache::open_in_memory("mode-switch").unwrap();
    let running = start_profile_proxy(profile, cache, None).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Switch live to Bilingual
    let mode_resp = client
        .post(format!("{}/_claudaddy/mode", running.base_url()))
        .json(&json!({ "mode": "bilingual" }))
        .send()
        .await
        .unwrap();
    assert_eq!(mode_resp.status(), StatusCode::OK);

    let resp = client
        .post(format!("{}/v1/messages", running.base_url()))
        .header("x-api-key", "sk-ant-test")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": true,
            "messages": [{ "role": "user", "content": "Fix it please" }]
        }))
        .send()
        .await
        .unwrap();
    let (_, _, bilingual_text, _, _) = collect_sse_blocks(resp).await;
    assert!(bilingual_text.contains("I will fix the bug in `src/main.rs`:"));
    assert!(bilingual_text.contains("> 我将修复此处的错误： `src/main.rs`:"));
    // Code block MUST appear exactly once (NOT duplicated in bilingual mode!)
    assert_eq!(bilingual_text.matches("fn fix_bug() -> bool").count(), 1);

    // 2. Switch live to Off -> zero new DeepSeek calls, pure raw English passthrough!
    let calls_before_off = deepseek_state.call_count.load(Ordering::SeqCst);
    client
        .post(format!("{}/_claudaddy/mode", running.base_url()))
        .json(&json!({ "mode": "off" }))
        .send()
        .await
        .unwrap();

    let resp_off = client
        .post(format!("{}/v1/messages", running.base_url()))
        .header("x-api-key", "sk-ant-test")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": true,
            "messages": [{ "role": "user", "content": "请帮我修复 bug" }]
        }))
        .send()
        .await
        .unwrap();
    let (_, _, raw_text, _, _) = collect_sse_blocks(resp_off).await;
    assert!(raw_text.contains("I will fix the bug in `src/main.rs`:"));
    assert!(!raw_text.contains("我将修复"));
    assert_eq!(
        deepseek_state.call_count.load(Ordering::SeqCst),
        calls_before_off
    );

    running.shutdown().await;
}

#[tokio::test]
async fn e2e_multi_profile_isolation_non_streaming_errors_and_kill_switch() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    let mut pa = store
        .create_profile("alpha", Some("Alpha"), Some(0))
        .unwrap();
    pa.proxy_port = 0;
    pa.upstream_base_url = anthropic_url.clone();
    pa.translation.base_url = deepseek_url.clone();
    pa.translation.api_key = Some("sk-ds-a".into());
    store.save_profile(&mut pa).unwrap();

    let mut pb = store.create_profile("beta", Some("Beta"), Some(0)).unwrap();
    pb.proxy_port = 0;
    pb.upstream_base_url = anthropic_url.clone();
    pb.translation.base_url = deepseek_url.clone();
    pb.translation.api_key = Some("sk-ds-b".into());
    store.save_profile(&mut pb).unwrap();

    let mut mgr = ProxyManager::new(store.clone());
    let url_a = mgr.start_profile("alpha").await.unwrap();
    let url_b = mgr.start_profile("beta").await.unwrap();
    assert_ne!(url_a, url_b);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Test non-streaming JSON on Profile A
    *anthropic_state.next_mode.lock().await = MockAnthropicResponseMode::NonStreamingJson;
    let resp_a: Value = client
        .post(format!("{url_a}/v1/messages"))
        .header("x-api-key", "sk-a")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": false,
            "messages": [{ "role": "user", "content": "继续优化性能" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let text_a = resp_a["content"][0]["text"].as_str().unwrap();
    assert!(text_a.contains("我已检查 `src/main.rs`"));
    assert!(text_a.contains("```rust\nfn keep_me() { let x = 1; }\n```"));
    assert_eq!(resp_a["content"][1]["type"], "tool_use");
    assert_eq!(resp_a["content"][1]["input"]["file_path"], "src/main.rs");

    let calls_after_a = deepseek_state.call_count.load(Ordering::SeqCst);

    // Same request on Profile B MUST NOT hit Profile A's cache (strict isolation!)
    let _resp_b: Value = client
        .post(format!("{url_b}/v1/messages"))
        .header("x-api-key", "sk-b")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": false,
            "messages": [{ "role": "user", "content": "继续优化性能" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        deepseek_state.call_count.load(Ordering::SeqCst) > calls_after_a,
        "Profile B must have its own isolated SQLite cache"
    );

    // Token counting receives the translated input too.
    let ct: Value = client
        .post(format!("{url_a}/v1/messages/count_tokens"))
        .header("x-api-key", "sk-a")
        .json(&json!({ "model": "claude-sonnet-4-5", "messages": [{"role":"user","content":"继续优化性能"}] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ct["input_tokens"], 42);
    assert_eq!(anthropic_state.captured_requests.lock().await.last().unwrap().body["messages"][0]["content"], "Continue optimizing performance");

    // Test upstream 429 error + headers preserved verbatim
    *anthropic_state.next_mode.lock().await = MockAnthropicResponseMode::RateLimited429;
    let err_resp = client
        .post(format!("{url_a}/v1/messages"))
        .header("x-api-key", "sk-a")
        .json(&json!({ "model": "claude-sonnet-4-5", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(err_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(err_resp.headers().get("retry-after").unwrap(), "5");
    assert_eq!(
        err_resp.headers().get("request-id").unwrap(),
        "req_test_429"
    );

    // A translator outage must leave the upstream request count unchanged.
    let before_failure = anthropic_state.captured_requests.lock().await.len();
    *anthropic_state.next_mode.lock().await = MockAnthropicResponseMode::NonStreamingJson;
    *deepseek_state.fail_all.lock().await = true;
    let mut pc = store
        .create_profile("fallback", Some("Fallback"), Some(0))
        .unwrap();
    pc.proxy_port = 0;
    pc.upstream_base_url = anthropic_url.clone();
    pc.translation.base_url = deepseek_url.clone();
    pc.translation.api_key = Some("sk-ds-c".into());
    store.save_profile(&mut pc).unwrap();
    let url_c = mgr.start_profile("fallback").await.unwrap();

    let fallback_resp: Value = client
        .post(format!("{url_c}/v1/messages"))
        .header("x-api-key", "sk-c")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": false,
            "messages": [{ "role": "user", "content": "继续优化性能" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fallback_resp["error"]["type"], "translation_error");
    assert_eq!(
        anthropic_state.captured_requests.lock().await.len(),
        before_failure
    );

    let count_failure = client
        .post(format!("{url_c}/v1/messages/count_tokens"))
        .json(&json!({"messages":[{"role":"user","content":"检查文档"}]}))
        .send().await.unwrap();
    assert_eq!(count_failure.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(anthropic_state.captured_requests.lock().await.len(), before_failure);

    // Test Kill Switch: static proxy enabled with kill_switch=true and empty/broken proxy MUST fail closed (502)
    let mut ks = store
        .create_profile("killswitch", Some("KS"), Some(0))
        .unwrap();
    ks.proxy_port = 0;
    ks.upstream_base_url = anthropic_url.clone();
    ks.static_proxy.enabled = true;
    ks.static_proxy.raw_spec = None;
    ks.static_proxy.kill_switch = true;
    store.save_profile(&mut ks).unwrap();
    let url_ks = mgr.start_profile("killswitch").await.unwrap();

    let before_ks_calls = anthropic_state.captured_requests.lock().await.len();
    let ks_resp = client
        .post(format!("{url_ks}/v1/messages"))
        .timeout(Duration::from_secs(5))
        .header("x-api-key", "sk-ks")
        .json(&json!({ "model": "claude-sonnet-4-5", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(ks_resp.status(), StatusCode::BAD_GATEWAY);
    let ks_body: Value = ks_resp.json().await.unwrap();
    assert_eq!(ks_body["error"]["type"], "proxy_kill_switch");
    // Guaranteed zero direct fallback!
    assert_eq!(
        anthropic_state.captured_requests.lock().await.len(),
        before_ks_calls
    );

    mgr.stop_all().await;
}

/// Proves mathematically that code block lines and `tool_use` deltas stream through
/// at zero latency BEFORE the upstream SSE stream closes or emits the closing fence.
#[tokio::test]
async fn e2e_zero_latency_codeblock_and_tool_use_passthrough_while_stream_open() {
    let (gate1_tx, gate1_rx) = tokio::sync::oneshot::channel::<()>();
    let (gate2_tx, gate2_rx) = tokio::sync::oneshot::channel::<()>();
    let gate1 = Arc::new(Mutex::new(Some(gate1_rx)));
    let gate2 = Arc::new(Mutex::new(Some(gate2_rx)));

    let app = Router::new().route(
        "/v1/messages",
        post(move || {
            let gate1 = Arc::clone(&gate1);
            let gate2 = Arc::clone(&gate2);
            async move {
                let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(32);
                tokio::spawn(async move {
                    let _ = tx.send(Ok(Bytes::from(sse("message_start", json!({
                        "type": "message_start",
                        "message": {"id": "msg_rt", "type": "message", "role": "assistant", "content": []}
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("content_block_start", json!({
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {"type": "text", "text": ""}
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("content_block_delta", json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "text_delta", "text": "```rust\nfn streaming_now() {}\n"}
                    }))))).await;

                    // Pause upstream BEFORE sending closing ```! Client MUST already receive fn streaming_now()!
                    if let Some(rx1) = gate1.lock().await.take() {
                        let _ = rx1.await;
                    }

                    let _ = tx.send(Ok(Bytes::from(sse("content_block_delta", json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "text_delta", "text": "```\n"}
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("content_block_stop", json!({
                        "type": "content_block_stop",
                        "index": 0
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("content_block_start", json!({
                        "type": "content_block_start",
                        "index": 1,
                        "content_block": {"type": "tool_use", "id": "t_rt", "name": "Bash", "input": {}}
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("content_block_delta", json!({
                        "type": "content_block_delta",
                        "index": 1,
                        "delta": {"type": "input_json_delta", "partial_json": "{\"command\":\"cargo test\"}"}
                    }))))).await;

                    // Pause upstream BEFORE closing tool_use or message_stop!
                    if let Some(rx2) = gate2.lock().await.take() {
                        let _ = rx2.await;
                    }

                    let _ = tx.send(Ok(Bytes::from(sse("content_block_stop", json!({
                        "type": "content_block_stop",
                        "index": 1
                    }))))).await;
                    let _ = tx.send(Ok(Bytes::from(sse("message_stop", json!({"type": "message_stop"}))))).await;
                });

                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)))
                    .unwrap()
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;
    let profile = make_test_profile("realtime", &upstream_url, &deepseek_url);
    let cache = ProfileCache::open_in_memory("realtime").unwrap();
    let running = start_profile_proxy(profile, cache, None).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let resp = client
        .post(format!("{}/v1/messages", running.base_url()))
        .header("x-api-key", "sk-rt")
        .json(&json!({
            "model": "claude-sonnet-4-5",
            "stream": true,
            "messages": [{ "role": "user", "content": "Show code" }]
        }))
        .send()
        .await
        .unwrap();

    let mut stream = resp.bytes_stream();
    let mut decoder = SseFrameDecoder::new();
    let mut saw_code_live = false;
    let mut saw_tool_live = false;

    // 1. Wait up to 1s for code line to arrive WHILE gate1 is STILL BLOCKED!
    let mut received_text = String::new();
    tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(chunk) = stream.next().await {
            for f in decoder.push(&chunk.unwrap()) {
                if let Some(d) = f.data
                    && let Ok(v) = serde_json::from_str::<Value>(&d)
                    && v["delta"]["type"] == "text_delta"
                {
                    received_text.push_str(v["delta"]["text"].as_str().unwrap_or(""));
                    if received_text.contains("fn streaming_now() {}") {
                        saw_code_live = true;
                        return;
                    }
                }
            }
        }
    })
    .await
    .expect("timed out waiting for zero-latency code block delta while upstream paused");
    assert!(saw_code_live);

    // Release gate1 -> now wait up to 1s for tool_use delta WHILE gate2 is STILL BLOCKED!
    let _ = gate1_tx.send(());
    tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(chunk) = stream.next().await {
            for f in decoder.push(&chunk.unwrap()) {
                if let Some(d) = f.data
                    && let Ok(v) = serde_json::from_str::<Value>(&d)
                    && v["delta"]["type"] == "input_json_delta"
                    && v["delta"]["partial_json"]
                        .as_str()
                        .unwrap_or("")
                        .contains("cargo test")
                {
                    saw_tool_live = true;
                    return;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for zero-latency tool_use delta while upstream paused");
    assert!(saw_tool_live);

    // Release gate2 and drain stream
    let _ = gate2_tx.send(());
    while stream.next().await.is_some() {}

    // Pure code block + tool_use + pure English user prompt -> ZERO DeepSeek API calls!
    assert_eq!(deepseek_state.call_count.load(Ordering::SeqCst), 0);

    running.shutdown().await;
}

#[tokio::test]
async fn sends_profile_language_to_upstream() {
    for (lang, expected) in [("Japanese", "文書を確認"), ("Korean", "문서 확인")] {
        let (upstream, captured) = spawn_mock_anthropic().await;
        let (translator, _) = spawn_mock_deepseek().await;
        let mut profile = make_test_profile("language", &upstream, &translator);
        profile.translation.upstream_lang = lang.into();
        let cache = ProfileCache::open_in_memory("language").unwrap();
        let running = start_profile_proxy(profile, cache, None).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        client.post(format!("{}/v1/messages", running.base_url()))
            .json(&json!({"messages":[{"role":"user","content":"检查文档"}]}))
            .send().await.unwrap().error_for_status().unwrap();
        assert_eq!(captured.captured_requests.lock().await[0].body["messages"][0]["content"], expected);
        running.shutdown().await;
    }
}
