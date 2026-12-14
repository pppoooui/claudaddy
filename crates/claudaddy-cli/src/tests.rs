use super::*;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn create_profile_with_invalid_proxy_leaves_no_artifacts_and_allows_retry() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    let bad = handle_profile(
        store.clone(),
        ProfileCommands::Create {
            id: "work".into(),
            name: Some("Work".into()),
            port: None,
            mode: None,
            deepseek_key: None,
            translator_base_url: None,
            translator_model: None,
            target_lang: None,
            proxy: Some("not-a-valid-proxy".into()),
            allow_direct: false,
            upstream_base_url: None,
        },
    )
    .await;
    assert!(bad.is_err());
    assert!(store.list_profiles().unwrap().is_empty());
    assert!(store.load_global().unwrap().active_profile_id.is_none());

    // Immediate retry with the same ID succeeds!
    handle_profile(
        store.clone(),
        ProfileCommands::Create {
            id: "work".into(),
            name: Some("Work".into()),
            port: None,
            mode: None,
            deepseek_key: None,
            translator_base_url: None,
            translator_model: None,
            target_lang: None,
            proxy: Some("http://127.0.0.1:8080".into()),
            allow_direct: false,
            upstream_base_url: None,
        },
    )
    .await
    .unwrap();
    let created = store.load_profile("work").unwrap();
    assert!(created.static_proxy.enabled);
    assert!(created.static_proxy.kill_switch);
}

#[test]
fn omitted_profile_uses_active_profile_while_explicit_default_loads_default() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    let p_def = store.create_profile("default", None, Some(18081)).unwrap();
    let p_us = store.create_profile("us-work", None, Some(18099)).unwrap();
    store.set_active_profile(&p_us.id).unwrap();

    // Omitted profile -> resolves active profile (`us-work`)
    let resolved_omitted = resolve_target_profile(&store, None, true).unwrap();
    assert_eq!(resolved_omitted.id, "us-work");
    assert_eq!(resolved_omitted.proxy_port, 18099);

    // Explicit `default` -> resolves `default`
    let resolved_explicit = resolve_target_profile(&store, Some("default"), true).unwrap();
    assert_eq!(resolved_explicit.id, p_def.id);
    assert_eq!(resolved_explicit.proxy_port, 18081);
}

#[tokio::test]
async fn proxy_check_returns_error_on_invalid_or_failed_egress_and_ok_on_valid_probe() {
    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));

    // Enabled proxy with missing address -> must return Err (non-zero exit)
    let mut bad = store.create_profile("bad", None, Some(18081)).unwrap();
    bad.static_proxy.enabled = true;
    bad.static_proxy.raw_spec = None;
    bad.static_proxy.kill_switch = true;
    store.save_profile(&mut bad).unwrap();
    assert!(run_proxy_check(&store, Some("bad"), None).await.is_err());

    // Valid direct profile hitting local mock probe endpoint -> returns Ok
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf).await;
            let body = r#"{"success":true,"ip":"198.51.100.9","country":"Japan","country_code":"JP","timezone":{"id":"Asia/Tokyo"}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });

    let mut good = store.create_profile("good", None, Some(18082)).unwrap();
    good.static_proxy.enabled = false;
    good.static_proxy.kill_switch = false;
    good.translation.mode = TranslationMode::Off;
    store.save_profile(&mut good).unwrap();

    run_proxy_check(
        &store,
        Some("good"),
        Some(&format!("http://127.0.0.1:{port}/")),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn cli_redacts_non_http_proxy_uris_validates_translator_url_and_clears_keychain_refs() {
    // Non-standard / sing-box URI formats (vless, trojan, ss) must be redacted instead of printed raw
    let vless = "vless://11111111-2222-3333-4444-555555555555@example.com:443?security=reality#node";
    let redacted = redact_proxy_spec_for_display(vless);
    assert!(!redacted.contains("11111111-2222-3333-4444-555555555555"));
    assert!(redacted.contains("****"));

    let tmp = TempDir::new().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(tmp.path()));
    let mut prof = store.create_profile("sync-test", None, Some(18111)).unwrap();
    prof.static_proxy.spec_ref = Some("keychain:profile:sync-test:static_proxy_spec".into());
    prof.translation.api_key_ref = Some("keychain:profile:sync-test:translator_api_key".into());
    store.save_profile(&mut prof).unwrap();

    // Invalid translator base URL must be rejected without modifying the profile
    let bad = handle_profile(
        store.clone(),
        ProfileCommands::Translator {
            id: "sync-test".into(),
            api_key: None,
            base_url: Some("ftp://evil.example.com".into()),
            model: None,
            target_lang: None,
        },
    )
    .await;
    assert!(bad.is_err());

    // Valid set-proxy clears spec_ref so stale desktop Keychain entries cannot shadow CLI update
    handle_profile(
        store.clone(),
        ProfileCommands::SetProxy {
            id: "sync-test".into(),
            spec: "http://127.0.0.1:8080".into(),
            kill_switch: true,
        },
    )
    .await
    .unwrap();
    let after_proxy = store.load_profile("sync-test").unwrap();
    assert!(after_proxy.static_proxy.spec_ref.is_none());

    // Updating translator api_key clears api_key_ref
    handle_profile(
        store.clone(),
        ProfileCommands::Translator {
            id: "sync-test".into(),
            api_key: Some("sk-new-cli-key-12345".into()),
            base_url: Some("https://api.example.com/v1".into()),
            model: None,
            target_lang: None,
        },
    )
    .await
    .unwrap();
    let after_tr = store.load_profile("sync-test").unwrap();
    assert!(after_tr.translation.api_key_ref.is_none());
    assert_eq!(after_tr.translation.base_url, "https://api.example.com/v1");
}
