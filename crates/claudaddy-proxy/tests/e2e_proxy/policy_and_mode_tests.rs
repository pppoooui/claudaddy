use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use claudaddy_core::{AppPaths, ProfileCache, ProfileStore, TranslationMode};
use claudaddy_proxy::{ProxyManager, start_profile_proxy};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::mock_servers::{
    MockAnthropicResponseMode, collect_sse_blocks, make_test_profile, spawn_mock_anthropic,
    spawn_mock_deepseek,
};

#[tokio::test]
async fn e2e_live_mode_switching_preserves_history_restore_and_never_leaks_secrets_to_disk() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    // Persist clean profile on disk (NO api_key, NO proxy password)
    let mut disk_prof = store.create_profile("mode-switch", Some("Mode"), Some(0)).unwrap();
    disk_prof.proxy_port = 0;
    disk_prof.upstream_base_url = anthropic_url.clone();
    disk_prof.static_proxy.enabled = false;
    disk_prof.static_proxy.kill_switch = false;
    disk_prof.translation.base_url = deepseek_url.clone();
    disk_prof.translation.mode = TranslationMode::ZhOnly;
    store.save_profile(&mut disk_prof).unwrap();

    // Runtime profile overlaid with keychain secrets (simulating Desktop startup)
    let mut runtime_prof = disk_prof.clone();
    runtime_prof.translation.api_key = Some("sk-keychain-secret-do-not-save".into());
    runtime_prof.static_proxy.raw_spec = Some("socks5://user:pass@127.0.0.1:49999".into());

    let cache = ProfileCache::open_in_memory("mode-switch").unwrap();
    let running = start_profile_proxy(runtime_prof, cache, Some(store.clone()))
        .await
        .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Concurrently add a shared directory on disk after proxy started
    store
        .update_profile("mode-switch", |p| {
            p.vm.shared_dirs.push("/tmp/added-after-start".into());
            Ok(())
        })
        .unwrap();

    // 1. Switch live to Bilingual via HTTP endpoint
    let mode_resp = client
        .post(format!("{}/_claudaddy/mode", running.base_url()))
        .json(&json!({ "mode": "bilingual" }))
        .send()
        .await
        .unwrap();
    assert_eq!(mode_resp.status(), StatusCode::OK);

    // Verify Issue #1: disk JSON got updated mode, NEVER wrote keychain secrets, and preserved shared_dirs!
    let raw_json = std::fs::read_to_string(store.paths().profile_config_path("mode-switch")).unwrap();
    assert!(!raw_json.contains("sk-keychain-secret-do-not-save"));
    assert!(!raw_json.contains("49999"));
    let reloaded = store.load_profile("mode-switch").unwrap();
    assert_eq!(reloaded.translation.mode, TranslationMode::Bilingual);
    assert_eq!(reloaded.vm.shared_dirs, vec!["/tmp/added-after-start"]);
    assert!(reloaded.translation.api_key.is_none());

    // Turn 1 in Bilingual mode -> produces bilingual assistant response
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
    assert_eq!(bilingual_text.matches("fn fix_bug() -> bool").count(), 1);

    // 2. Switch live to Off -> zero new DeepSeek calls, pure raw English output,
    //    AND Issue #41: cached assistant history from Turn 1 is STILL restored to original English!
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
            "messages": [
                { "role": "user", "content": "Fix it please" },
                { "role": "assistant", "content": bilingual_text },
                { "role": "user", "content": "请帮我修复 bug" }
            ]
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

    let captured = anthropic_state.captured_requests.lock().await;
    let turn2_assistant = captured.last().unwrap().body["messages"][1]["content"]
        .as_str()
        .unwrap();
    assert!(!turn2_assistant.contains("> 我将修复此处的错误："));
    assert!(turn2_assistant.contains("I will fix the bug in `src/main.rs`:"));
    // New user message remains untranslated in Off mode
    assert_eq!(
        captured.last().unwrap().body["messages"][2]["content"],
        "请帮我修复 bug"
    );

    running.shutdown().await;
}

#[tokio::test]
async fn e2e_network_lock_blocks_default_locked_profile_with_zero_upstream_requests() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, _) = spawn_mock_deepseek().await;

    // Default profile has `enabled = false, kill_switch = true` (LOCKED!)
    let mut locked = make_test_profile("locked-default", &anthropic_url, &deepseek_url);
    locked.static_proxy.enabled = false;
    locked.static_proxy.kill_switch = true;
    locked.translation.mode = TranslationMode::Off;

    let cache = ProfileCache::open_in_memory("locked-default").unwrap();
    let running = start_profile_proxy(locked, cache, None).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let resp = client
        .post(format!("{}/v1/messages", running.base_url()))
        .json(&json!({ "model": "claude-sonnet-4-5", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["type"], "proxy_kill_switch");
    assert_eq!(
        anthropic_state.captured_requests.lock().await.len(),
        0,
        "locked profile must NEVER emit any upstream request"
    );

    running.shutdown().await;
}

#[tokio::test]
async fn e2e_multi_profile_isolation_non_streaming_errors_and_kill_switch() {
    let (anthropic_url, anthropic_state) = spawn_mock_anthropic().await;
    let (deepseek_url, deepseek_state) = spawn_mock_deepseek().await;

    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    let mut pa = store.create_profile("alpha", Some("Alpha"), Some(0)).unwrap();
    pa.proxy_port = 0;
    pa.upstream_base_url = anthropic_url.clone();
    pa.static_proxy.kill_switch = false;
    pa.translation.base_url = deepseek_url.clone();
    pa.translation.api_key = Some("sk-ds-a".into());
    store.save_profile(&mut pa).unwrap();

    let mut pb = store.create_profile("beta", Some("Beta"), Some(0)).unwrap();
    pb.proxy_port = 0;
    pb.upstream_base_url = anthropic_url.clone();
    pb.static_proxy.kill_switch = false;
    pb.translation.base_url = deepseek_url.clone();
    pb.translation.api_key = Some("sk-ds-b".into());
    store.save_profile(&mut pb).unwrap();

    let mut mgr = ProxyManager::new(store.clone());
    let url_a = mgr.start_profile("alpha").await.unwrap();
    let url_b = mgr.start_profile("beta").await.unwrap();
    assert_ne!(url_a, url_b);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();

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
    assert_eq!(
        anthropic_state.captured_requests.lock().await.last().unwrap().body["messages"][0]["content"],
        "Continue optimizing performance"
    );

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

    let before_failure = anthropic_state.captured_requests.lock().await.len();
    *anthropic_state.next_mode.lock().await = MockAnthropicResponseMode::NonStreamingJson;
    *deepseek_state.fail_all.lock().await = true;
    let mut pc = store
        .create_profile("fallback", Some("Fallback"), Some(0))
        .unwrap();
    pc.proxy_port = 0;
    pc.upstream_base_url = anthropic_url.clone();
    pc.static_proxy.kill_switch = false;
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
        .send()
        .await
        .unwrap();
    assert_eq!(count_failure.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        anthropic_state.captured_requests.lock().await.len(),
        before_failure
    );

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
    assert_eq!(
        anthropic_state.captured_requests.lock().await.len(),
        before_ks_calls
    );

    mgr.stop_all().await;
}
