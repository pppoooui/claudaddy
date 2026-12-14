use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use bytes::Bytes;
use claudaddy_core::ProfileCache;
use claudaddy_proxy::{SseFrameDecoder, StatusResponse, start_profile_proxy};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};

use crate::mock_servers::{
    collect_sse_blocks, make_test_profile, spawn_mock_anthropic, spawn_mock_deepseek, sse,
};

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

    assert_eq!(thinking, "Let me inspect the Rust source code carefully.");
    assert_eq!(signature, "sig_cryptographic_abc123");
    assert!(text.contains("我将修复此处的错误： `src/main.rs`:"));
    assert!(text.contains("```rust\nfn fix_bug() -> bool {\n    true\n}\n```"));
    assert!(text.contains("现在我将读取测试文件。"));
    assert_eq!(tool_name, "Read");
    assert_eq!(tool_json, r#"{"file_path":"tests/e2e.rs"}"#);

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
    assert!(calls_after_turn1 >= 2);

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

    let calls_after_turn2 = deepseek_state.call_count.load(Ordering::SeqCst);
    assert_eq!(
        calls_after_turn2 - calls_after_turn1,
        1,
        "expected only 1 new translator call on Turn 2 due to per-profile cache + roundtrip restore"
    );

    let captured = anthropic_state.captured_requests.lock().await;
    assert_eq!(captured.len(), 2);
    assert!(
        captured[1]
            .headers
            .iter()
            .any(|(k, v)| k == "authorization" && v == "Bearer sk-ant-oat01-secret-oauth-token")
    );
    let restored_assistant_text = captured[1].body["messages"][1]["content"][1]["text"]
        .as_str()
        .unwrap();
    assert!(restored_assistant_text.contains("I will fix the bug in `src/main.rs`:"));
    assert!(restored_assistant_text.contains("Now I will read the test file."));
    assert_eq!(
        captured[1].body["messages"][1]["content"][0]["signature"],
        "sig_cryptographic_abc123"
    );

    let unauth_status = client
        .get(format!("{}/_claudaddy/status", running.base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_status.status(), StatusCode::UNAUTHORIZED);

    let status: StatusResponse = client
        .get(format!("{}/_claudaddy/status", running.base_url()))
        .bearer_auth(running.control_token())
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

    let _ = gate2_tx.send(());
    while stream.next().await.is_some() {}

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
        client
            .post(format!("{}/v1/messages", running.base_url()))
            .json(&json!({"messages":[{"role":"user","content":"检查文档"}]}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            captured.captured_requests.lock().await[0].body["messages"][0]["content"],
            expected
        );
        running.shutdown().await;
    }
}
