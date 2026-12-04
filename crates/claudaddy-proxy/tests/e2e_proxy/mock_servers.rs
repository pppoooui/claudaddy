use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use claudaddy_core::{ProfileConfig, TranslationMode, TranslationProviderKind};
use claudaddy_proxy::SseFrameDecoder;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};

#[derive(Clone, Default)]
pub struct MockAnthropicState {
    pub captured_requests: Arc<Mutex<Vec<CapturedRequest>>>,
    pub next_mode: Arc<Mutex<MockAnthropicResponseMode>>,
}

#[derive(Debug, Clone)]
pub struct CapturedRequest {
    pub path_and_query: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

#[derive(Debug, Clone, Default)]
pub enum MockAnthropicResponseMode {
    #[default]
    StreamingFull,
    NonStreamingJson,
    RateLimited429,
}

pub async fn spawn_mock_anthropic() -> (String, MockAnthropicState) {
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
    record_req(&state, &uri, &headers, body).await;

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
                        json!({ "type": "content_block_stop", "index": 0 }),
                    ),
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
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "`"} })),
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "``"} })),
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "rust\n"} })),
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "fn fix_bug() -> bool {\n    true\n}\n"} })),
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "``"} })),
                    sse("content_block_delta", json!({ "type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "`\n"} })),
                    sse(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 1,
                            "delta": {"type": "text_delta", "text": "Now I will read the test file.\n"}
                        }),
                    ),
                    sse("content_block_stop", json!({ "type": "content_block_stop", "index": 1 })),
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
                    sse("content_block_stop", json!({ "type": "content_block_stop", "index": 2 })),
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

pub fn sse(event: &str, data: Value) -> String {
    format!(
        "event: {event}\ndata: {}\n\n",
        serde_json::to_string(&data).unwrap()
    )
}

#[derive(Clone, Default)]
pub struct MockDeepSeekState {
    pub call_count: Arc<AtomicUsize>,
    pub seen_auth_headers: Arc<Mutex<Vec<String>>>,
    pub seen_models: Arc<Mutex<Vec<String>>>,
    pub fail_all: Arc<Mutex<bool>>,
}

pub async fn spawn_mock_deepseek() -> (String, MockDeepSeekState) {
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
        user_text
            .replace("请帮我修复", "Please help me fix")
            .replace("里面的 bug，并运行", "bug inside, and run")
            .replace("检查文档", "check docs")
            .replace("继续优化性能", "Continue optimizing performance")
    } else {
        user_text
            .replace("I will fix the bug in", "我将修复此处的错误：")
            .replace("Now I will read the test file.", "现在我将读取测试文件。")
            .replace("I checked", "我已检查")
            .replace("Everything looks clean.", "一切看起来都很整洁。")
    };

    let resp = json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": translated },
            "finish_reason": "stop"
        }]
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&resp).unwrap()))
        .unwrap()
}

pub fn make_test_profile(id: &str, upstream: &str, deepseek_base: &str) -> ProfileConfig {
    let mut p = ProfileConfig::new(id, format!("Test {id}"), 0).unwrap();
    p.upstream_base_url = upstream.to_string();
    // Tests targeting local mock Anthropic explicitly opt into direct host mode (`kill_switch = false`).
    p.static_proxy.enabled = false;
    p.static_proxy.kill_switch = false;
    p.translation.provider = TranslationProviderKind::DeepSeek;
    p.translation.base_url = deepseek_base.to_string();
    p.translation.model = "deepseek-chat".to_string();
    p.translation.api_key = Some("sk-deepseek-test-key".to_string());
    p.translation.mode = TranslationMode::ZhOnly;
    p
}

pub async fn collect_sse_blocks(resp: reqwest::Response) -> (String, String, String, String, String) {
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
