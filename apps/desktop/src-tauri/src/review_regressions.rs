use super::*;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn mount_paths_and_pending_restart_track_the_actual_boot() {
    let dir = tempdir().unwrap();
    let mut profile = ProfileConfig::new("mount-test", "mounts", 0).unwrap();
    for parent in ["first", "second"] {
        let project = dir.path().join(parent).join("repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("marker"), parent).unwrap();
        profile.vm.shared_dirs.push(project.display().to_string());
    }
    let configured = profile.vm.resolved_project_mounts();
    let specs = build_profile_mounts(&profile);
    assert_ne!(specs[0].guest_tag, specs[1].guest_tag);
    for ((mount, spec), marker) in configured.iter().zip(specs).zip(["first", "second"]) {
        assert_eq!(mount.guest_path, format!("/workspace/{}", spec.guest_tag));
        assert_eq!(spec.guest_mount_point, mount.guest_path);
        assert_eq!(
            std::fs::read_to_string(spec.host_path.join("marker")).unwrap(),
            marker
        );
    }
    assert!(mounts_pending_restart(Some(&configured[..1]), &configured));
    assert!(mounts_pending_restart(Some(&configured), &configured[..1]));
    assert!(!mounts_pending_restart(Some(&configured), &configured));
    assert!(!mounts_pending_restart(None, &configured));
}

#[test]
fn mount_changes_block_only_unsafe_requests() {
    let mut p = ProfileConfig::new("mount-policy", "test", 0).unwrap();
    p.vm.shared_dirs = vec!["/tmp/repo".into(), "/tmp/repo2".into()];
    let mut all = p.vm.resolved_project_mounts();
    let old = all[..1].to_vec();
    assert_eq!(mount_change(&old, &all), Some("added"));
    for cwd in [None, Some("/workspace/repo/sub"), Some("/workspace/repo22")] {
        assert!(check_mount_request(&old, &all, cwd).is_ok());
    }
    assert!(check_mount_request(&old, &all, Some("/workspace/repo2/sub")).is_err());
    assert!(check_mount_request(&all, &old, None).is_err());
    all[0].read_only = true;
    assert!(check_mount_request(&old, &all, None).is_err());
    assert_eq!(mount_change(&all[..1], &old), Some("writable"));
}

#[test]
fn probe_merges_into_latest_existing_profile() {
    let dir = tempdir().unwrap();
    let store = ProfileStore::new(AppPaths::from_dir(dir.path()));
    let profile = store.create_profile("probe-test", None, None).unwrap();
    let tested = profile.static_proxy;
    let result = ProxyProbeResult {
        ok: true,
        exit_ip: Some("192.0.2.1".into()),
        country_code: Some("SG".into()),
        timezone: Some("Asia/Singapore".into()),
        latency_ms: 5,
        country: None,
        isp: None,
        org: None,
        is_isp: None,
        error: None,
    };
    let save = || {
        store.update_profile(&profile.id, |p| {
            let current = p.static_proxy.clone();
            merge_probe_result(&mut p.static_proxy, &current, &tested, &result)
        })
    };
    store
        .update_profile(&profile.id, |p| {
            p.name = "edited".into();
            Ok(())
        })
        .unwrap();
    let saved = save().unwrap();
    assert_eq!(saved.name, "edited");
    assert_eq!(saved.static_proxy.last_exit_ip, result.exit_ip);
    assert_eq!(saved.static_proxy.last_country_code, result.country_code);
    assert_eq!(saved.static_proxy.last_timezone, result.timezone);
    store
        .update_profile(&profile.id, |p| {
            p.static_proxy.expected_country = Some("DE".into());
            p.static_proxy.last_exit_ip = None;
            Ok(())
        })
        .unwrap();
    assert!(save().is_err());
    assert!(
        store
            .load_profile(&profile.id)
            .unwrap()
            .static_proxy
            .last_exit_ip
            .is_none()
    );
    store.delete_profile(&profile.id).unwrap();
    assert!(save().is_err());
    assert!(!store.paths().profile_dir(&profile.id).exists());
}

#[tokio::test]
async fn serial_forwards_after_lag_until_closed() {
    let (tx, mut rx) = tokio::sync::broadcast::channel(2);
    for n in 0..10 {
        tx.send(n.to_string()).unwrap();
    }
    assert!(
        next_console_output(&mut rx)
            .await
            .unwrap()
            .contains("已跳过 8")
    );
    assert_eq!(next_console_output(&mut rx).await.as_deref(), Some("8"));
    tx.send("final".into()).unwrap();
    drop(tx);
    assert_eq!(next_console_output(&mut rx).await.as_deref(), Some("9"));
    assert_eq!(next_console_output(&mut rx).await.as_deref(), Some("final"));
    assert!(next_console_output(&mut rx).await.is_none());
}

#[tokio::test]
async fn draining_proxy_allows_other_profile_to_start() {
    let dir = tempdir().unwrap();
    let state = Arc::new(AppState::with_paths(AppPaths::from_dir(dir.path())));
    for id in ["regression-a", "regression-b"] {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        state.store.create_profile(id, None, Some(port)).unwrap();
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        let a = state.ensure_proxy_started("regression-a").await.unwrap();
        let token = state
            .proxies
            .lock()
            .await
            .get("regression-a")
            .unwrap()
            .control_token()
            .to_string();
        let mut stream = tokio::net::TcpStream::connect(a.trim_start_matches("http://")).await.unwrap();
        let req = format!(
            "POST /_claudaddy/mode HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut interim = [0; 12];
        stream.read_exact(&mut interim).await.unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100");
        let restart_state = state.clone();
        let restart = tokio::spawn(async move { restart_state.restart_proxy_if_running("regression-a").await });
        while state.proxies.lock().await.contains_key("regression-a") { tokio::task::yield_now().await; }
        state.ensure_proxy_started("regression-b").await.unwrap();
        assert!(state.proxies.lock().await.contains_key("regression-b"));
        assert!(!restart.is_finished());
        drop(stream);
        restart.await.unwrap().unwrap();
        assert!(state.proxies.lock().await.contains_key("regression-a"));
    }).await.expect("other profile blocked during graceful shutdown");
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires a local Debian base image and signed VZ helper"]
async fn live_guest_reads_each_same_named_directory() {
    let tmp = tempfile::Builder::new()
        .prefix("cdvm")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = AppPaths::from_dir(tmp.path());
    std::os::unix::fs::symlink(
        AppPaths::resolve().data_dir().join("images"),
        tmp.path().join("images"),
    )
    .unwrap();
    let helper = std::env::var_os("CLAUDADDY_TEST_VZ_HELPER").expect("set path to signed helper");
    let backend = MacVzBackend::new(paths, Some(PathBuf::from(helper)));
    let mut profile = ProfileConfig::new("mounts", "mounts", 0).unwrap();
    profile.vm.chromium_cdp_port = 0;
    for label in ["first", "second"] {
        let host = tmp.path().join(label).join("repo");
        std::fs::create_dir_all(&host).unwrap();
        std::fs::write(host.join("marker"), label).unwrap();
        profile.vm.shared_dirs.push(host.display().to_string());
    }
    // Match the persistent alias allocation used by ProfileStore before each boot.
    profile.vm.sync_project_mounts();
    profile.vm.read_only_dirs.push(profile.vm.shared_dirs[1].clone());
    let mounts = build_profile_mounts(&profile);
    backend.start(&profile, &mounts).await.unwrap();
    let (mut history, mut rx) = backend.subscribe_console(&profile.id).await.unwrap();
    let verified = tokio::time::timeout(Duration::from_secs(90), async {
        while !history.contains("root@") && !history.contains("~#") {
            history.push_str(&rx.recv().await.unwrap());
        }
        let command = format!(
            "\nprintf '\\nMOUNT_PAIR=%s,%s\\n' \"$(cat {}/marker)\" \"$(cat {}/marker)\"\n",
            mounts[0].guest_mount_point, mounts[1].guest_mount_point
        );
        backend
            .write_console(&profile.id, command.as_bytes())
            .await
            .unwrap();
        while !history.contains("MOUNT_PAIR=first,second") {
            history.push_str(&rx.recv().await.unwrap());
        }
    })
    .await;
    let test_cmd = format!(
        "\nif touch {}/must_not_write 2>/dev/null; then echo UNEXPECTED_WRITE; else echo READ_ONLY_$((5+2)); fi\n",
        mounts[1].guest_mount_point
    );
    backend.write_console(&profile.id, test_cmd.as_bytes()).await.unwrap();
    let read_only = tokio::time::timeout(Duration::from_secs(12), async {
        while !history.contains("READ_ONLY_7") {
            history.push_str(&rx.recv().await.unwrap());
        }
    }).await.is_ok();
    let (port, token) = backend.host_agent_endpoint(&profile.id).await.unwrap();
    let missing = "/workspace/added-after-boot";
    let response = vm_agent::post_json(
        port,
        &token,
        "/v1/chat/stream",
        serde_json::json!({"prompt": "cwd regression", "cwd": missing}),
        Duration::from_secs(8),
    )
    .await;
    backend.stop(&profile.id).await.unwrap();
    assert!(read_only, "write to read-only VM mount unexpectedly succeeded");
    assert!(
        verified.is_ok(),
        "VM did not return both markers: {history}"
    );
    let error = response.expect_err("guest should reject missing cwd");
    assert!(
        error.contains("HTTP 400") && error.contains(missing),
        "{error}"
    );
    profile.vm.shared_dirs.remove(0);
    profile.vm.sync_project_mounts();
    profile.vm.cli_privacy.disable_nonessential_traffic = true;
    let next = build_profile_mounts(&profile);
    assert_eq!(mounts[1].guest_mount_point, next[0].guest_mount_point);
    backend.start(&profile, &next).await.unwrap();
    let (mut output, mut rx) = backend.subscribe_console(&profile.id).await.unwrap();
    let (cdp_port, cdp_key) = backend.cdp_endpoint(&profile.id).await.unwrap();
    let base_url = format!("http://127.0.0.1:{cdp_port}");
    let unauthorized = reqwest::Client::builder().no_proxy().build().unwrap()
        .get(format!("{base_url}/json/version")).send().await.unwrap();
    assert_eq!(unauthorized.status(), 403);
    let restarted = tokio::time::timeout(Duration::from_secs(90), async {
        while !output.contains("root@") && !output.contains("~#") {
            output.push_str(&rx.recv().await.unwrap());
        }
        let command = format!(
            "\ntest ! -e {}/marker && test \"$(cat {}/marker)\" = second && echo REVOKED_$((5+4))\n",
            mounts[0].guest_mount_point, next[0].guest_mount_point
        );
        backend.write_console(&profile.id, command.as_bytes()).await.unwrap();
        backend.write_console(&profile.id, b"\n. /etc/profile.d/claudaddy.sh && test \"$DISABLE_BUG_COMMAND:$CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC\" = 1:1 && echo FLAGS_$((6+4))\n").await.unwrap();
        backend.write_console(&profile.id, b"\nfor i in {1..15}; do node -e 'process.exit(require(\"/root/.claude/settings.json\").env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC===\"1\"?0:1)' 2>/dev/null && { echo MERGED_$((8+4)); break; }; sleep 1; done\n").await.unwrap();
        // Run the generated launcher offline. Replace npx with a failing stub so
        // a regression cannot download a package while testing a legacy image.
        backend.write_console(&profile.id, br#"
node -e '
const {spawnSync} = require("child_process");
const servers = require("/run/claudaddy-config/mcp.json").mcpServers;
for (const name of ["chrome-devtools", "playwright"]) {
  const {command, args} = servers[name];
  const script = args[1].replace("exec npx", "exit 97 #");
  const result = spawnSync(command, ["-c", script, args[2], args[3], "--help"], {timeout: 10000});
  console.log("MCP"+8+" "+name+" "+result.status);
  const bins = name === "playwright" ? ["mcp-server-playwright", "playwright-mcp"] : ["chrome-devtools-mcp"];
  const present = bins.some(bin => ["/usr/local/bin/", "/usr/bin/"].some(dir => require("fs").existsSync(dir+bin)));
  if (result.status !== (present ? 0 : 97)) process.exit(1);
}
console.log("OFFLINE"+15);
'
echo INSPECT_$((6+8))
"#).await.unwrap();
        while !["REVOKED_9","FLAGS_10","MERGED_12","INSPECT_14"].iter().all(|m| output.contains(m)) {
            output.push_str(&rx.recv().await.unwrap());
        }
    }).await;
    for name in ["chrome-devtools", "playwright"] {
        let local = output.contains(&format!("MCP8 {name} 0"));
        eprintln!("Guest MCP {name} offline --help: {local}");
    }
    let cdp_ready = tokio::time::timeout(Duration::from_secs(25), async {
        while !probe_chromium_cdp(&base_url, &cdp_key).await.available {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }).await.is_ok();
    let ws_ready = tokio::time::timeout(Duration::from_secs(10), async {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use futures_util::{SinkExt, StreamExt};
        let tab = CdpBrowserManager::create_tab(cdp_port, &cdp_key, "about:blank").await.ok()?;
        let url = cdp_browser::protocol::rewrite_ws_url_to_host_port(tab.ws_debugger_url.as_deref()?, cdp_port).ok()?;
        let mut request = url.into_client_request().ok()?;
        request.headers_mut().insert("x-claudaddy-cdp", cdp_key.parse().ok()?);
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.ok()?;
        ws.send(tokio_tungstenite::tungstenite::Message::text(r#"{"id":1,"method":"Browser.getVersion"}"#)).await.ok()?;
        let reply = ws.next().await?.ok()?;
        reply.to_text().ok()?.contains("product").then_some(())
    }).await;
    backend.stop(&profile.id).await.unwrap();
    assert!(matches!(ws_ready, Ok(Some(()))), "authenticated CDP WebSocket failed");
    assert!(output.contains("OFFLINE15"), "Guest MCP launcher check failed");
    assert!(cdp_ready, "authenticated Chromium was unavailable");
    assert!(restarted.is_ok(), "reboot checks: revoked={} flags={} merged={}", output.contains("REVOKED_9"),output.contains("FLAGS_10"),output.contains("MERGED_12"));
}

#[test]
fn stage_attachment_and_bytes_reject_symlink_and_unauthorized_host_dir() {
    let data_tmp = tempdir().unwrap();
    let project_tmp = tempdir().unwrap();
    let outside_tmp = tempdir().unwrap();
    let state = AppState::with_paths(AppPaths::from_dir(data_tmp.path()));
    let profile = state.store.create_profile("attach-sec", None, None).unwrap();

    let authorized_dir = project_tmp.path().join("repo");
    std::fs::create_dir_all(&authorized_dir).unwrap();
    let unauthorized_dir = project_tmp.path().join("other");
    std::fs::create_dir_all(&unauthorized_dir).unwrap();

    let src_file = outside_tmp.path().join("note.txt");
    std::fs::write(&src_file, b"hello attachment").unwrap();

    // Register only authorized_dir in profile.vm.shared_dirs
    let canon_auth = std::fs::canonicalize(&authorized_dir).unwrap();
    state
        .store
        .update_profile(&profile.id, |p| {
            p.vm.shared_dirs.push(canon_auth.display().to_string());
            Ok(())
        })
        .unwrap();

    // Unauthorized host_dir must be rejected for both commands
    assert!(
        stage_attachment_impl(
            &state,
            &profile.id,
            &unauthorized_dir.display().to_string(),
            &src_file.display().to_string(),
        )
        .is_err()
    );
    assert!(
        stage_attachment_bytes_impl(
            &state,
            &profile.id,
            &unauthorized_dir.display().to_string(),
            "paste.png",
            b"png-data",
        )
        .is_err()
    );

    // Symlinked .claudaddy-attachments -> outside_tmp must be rejected for both commands
    #[cfg(unix)]
    {
        let symlink_attach = authorized_dir.join(".claudaddy-attachments");
        std::os::unix::fs::symlink(outside_tmp.path(), &symlink_attach).unwrap();

        let err1 = stage_attachment_impl(
            &state,
            &profile.id,
            &authorized_dir.display().to_string(),
            &src_file.display().to_string(),
        )
        .unwrap_err();
        assert!(err1.contains("符号链接"), "unexpected err: {err1}");

        let err2 = stage_attachment_bytes_impl(
            &state,
            &profile.id,
            &authorized_dir.display().to_string(),
            "paste.png",
            b"png-data",
        )
        .unwrap_err();
        assert!(err2.contains("符号链接"), "unexpected err: {err2}");

        // Verify nothing was written into outside_tmp
        let entries: Vec<_> = std::fs::read_dir(outside_tmp.path())
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1, "outside_tmp must not receive staged files");

        std::fs::remove_file(&symlink_attach).unwrap();
    }

    // Valid authorized dir with real .claudaddy-attachments succeeds
    let staged1 = stage_attachment_impl(
        &state,
        &profile.id,
        &authorized_dir.display().to_string(),
        &src_file.display().to_string(),
    )
    .unwrap();
    assert_eq!(std::fs::read(&staged1).unwrap(), b"hello attachment");

    let staged2 = stage_attachment_bytes_impl(
        &state,
        &profile.id,
        &authorized_dir.display().to_string(),
        "paste.png",
        b"png-data",
    )
    .unwrap();
    assert_eq!(std::fs::read(&staged2).unwrap(), b"png-data");
}

#[test]
fn project_dir_validation_blocks_dangerous_roots_and_data_dir() {
    let data_tmp = tempdir().unwrap();
    let project_tmp = tempdir().unwrap();
    let data_dir = data_tmp.path().join("claudaddy-data");
    let data_child = data_dir.join("profiles");
    std::fs::create_dir_all(&data_child).unwrap();
    let ok_project = project_tmp.path().join("my-project");
    std::fs::create_dir_all(&ok_project).unwrap();

    assert!(validate_project_dir_path("/", &data_dir).is_err());
    assert!(validate_project_dir_path("/etc", &data_dir).is_err());
    assert!(validate_project_dir_path("/var", &data_dir).is_err());
    assert!(validate_project_dir_path("/usr", &data_dir).is_err());
    #[cfg(target_os = "macos")]
    {
        assert!(validate_project_dir_path("/System", &data_dir).is_err());
        assert!(validate_project_dir_path("/Library", &data_dir).is_err());
        assert!(validate_project_dir_path("/Volumes", &data_dir).is_err());
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        assert!(validate_project_dir_path(&home.display().to_string(), &data_dir).is_err());
        let lib = home.join("Library");
        if lib.is_dir() {
            assert!(validate_project_dir_path(&lib.display().to_string(), &data_dir).is_err());
        }
    }
    // Exact data_dir, descendant of data_dir, and ancestor of data_dir must all be rejected
    assert!(validate_project_dir_path(&data_dir.display().to_string(), &data_dir).is_err());
    assert!(validate_project_dir_path(&data_child.display().to_string(), &data_dir).is_err());
    assert!(validate_project_dir_path(&data_tmp.path().display().to_string(), &data_dir).is_err());

    // Normal sibling project directory is allowed
    assert!(validate_project_dir_path(&ok_project.display().to_string(), &data_dir).is_ok());
}

#[test]
fn guest_cwd_and_identifiers_block_path_traversal() {
    assert!(validate_guest_cwd("/workspace/repo").is_ok());
    assert!(validate_guest_cwd("/workspace/valid/../revoked").is_err());
    assert!(validate_guest_cwd("../escape").is_err());

    assert_eq!(validate_safe_identifier("sess_123-abc.0", "会话 ID").unwrap(), "sess_123-abc.0");
    assert!(validate_safe_identifier("", "会话 ID").is_err());
    assert!(validate_safe_identifier("../admin", "会话 ID").is_err());
    assert!(validate_safe_identifier("a/b", "会话 ID").is_err());
    assert!(validate_safe_identifier("id?foo=bar", "会话 ID").is_err());
    assert!(validate_safe_identifier(&"a".repeat(129), "会话 ID").is_err());
}

#[test]
fn subscription_ssrf_redaction_and_opaque_node_catalog_are_enforced() {
    assert!(validate_subscription_https_url("https://sub.example.com/api/v1/sub").is_ok());
    assert!(validate_subscription_https_url("http://sub.example.com/sub").is_err());
    assert!(validate_subscription_https_url("https://127.0.0.1/sub").is_err());
    assert!(validate_subscription_https_url("https://localhost/sub").is_err());
    assert!(validate_subscription_https_url("https://169.254.169.254/latest").is_err());
    assert!(validate_subscription_https_url("https://[::1]/sub").is_err());

    let redacted = redact_subscription_url(
        "https://alice:s3cr3t@sub.example.com/subscribe/a1b2c3d4e5f6g7h8i9j0?token=topsecret999&flag=clash",
    );
    assert!(!redacted.contains("alice"));
    assert!(!redacted.contains("s3cr3t"));
    assert!(!redacted.contains("a1b2c3d4e5f6g7h8i9j0"));
    assert!(!redacted.contains("topsecret999"));
    assert!(redacted.contains("flag=clash"));

    let raw_uri = "vless://550e8400-e29b-41d4-a716-446655440000@edge.example.com:443?security=tls#Node1";
    let nid = compute_subscription_node_id(raw_uri);
    assert_eq!(nid.len(), 16);
    assert!(nid.chars().all(|c| c.is_ascii_hexdigit()));

    let stored = StoredSubscriptionNode::from_gateway_item(SubscriptionNodeItem {
        name: "Node1".into(),
        protocol: "vless".into(),
        server: "edge.example.com".into(),
        port: 443,
        raw_uri: raw_uri.into(),
        redacted_preview: "vless://Node1 (edge.example.com:443)".into(),
    });
    let pub_item = stored.to_public();
    let pub_json = serde_json::to_string(&pub_item).unwrap();
    assert!(!pub_json.contains("550e8400-e29b-41d4-a716-446655440000"));
    assert!(pub_json.contains(&nid));

    // Verify atomic 0o600 file creation
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("shared_subscription_nodes.json");
    write_private_atomic_json(&cat_path, r#"{"nodes":[]}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cat_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn chunked_guest_tools_commands_stay_under_tty_canon_limit_and_roundtrip() {
    use base64::Engine;
    let script = include_bytes!("../../../../platform/guest-image/install-interactive-tools.sh");
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    let cmds = build_chunked_guest_tools_commands(&encoded);
    assert!(cmds.len() > 3);
    for cmd in &cmds {
        assert!(
            cmd.len() <= 1024,
            "serial command line {} bytes exceeds 1024-byte safe limit",
            cmd.len()
        );
    }
    let mut reconstructed = String::new();
    for cmd in &cmds {
        if let Some(rest) = cmd.strip_prefix("printf '%s' '")
            && let Some(part) = rest.strip_suffix("' >> /tmp/cd-tools.b64\n")
        {
            reconstructed.push_str(part);
        }
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(reconstructed)
        .unwrap();
    assert_eq!(decoded, script);
}

#[test]
fn terminal_and_mount_modes_reject_aliases_and_revoke_access() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("app");
    std::fs::create_dir(&project).unwrap();
    let link = root.join("alias");
    std::os::unix::fs::symlink(&project,&link).unwrap();
    assert!(validate_project_dir_path(link.to_str().unwrap(), &data).is_err());
    let dir = project.display().to_string();
    let mut p = ProfileConfig::new("privacy","privacy",0).unwrap();
    assert!(terminal_cwd(&p, Some(dir.clone()), &data).is_err());
    p.vm.shared_dirs.push(dir.clone());
    assert!(terminal_cwd(&p, Some(dir.clone()), &data).is_ok());
    let boot = p.vm.resolved_project_mounts();
    p.vm.read_only_dirs.push(dir.clone());
    assert!(build_profile_mounts(&p)[0].read_only);
    assert!(terminal_cwd(&p,Some(dir.clone()), &data).is_err());
    assert!(mounts_pending_restart(Some(&boot),&p.vm.resolved_project_mounts()));
    p.vm.shared_dirs.clear();
    assert!(build_profile_mounts(&p).is_empty());
    assert!(terminal_cwd(&p,Some(dir),&data).is_err());
    assert!(validate_guest_cwd("/root").is_err());
}

#[tokio::test]
async fn diagnostics_export_and_clear_stay_within_app_logs() {
    use std::fs;
    let tmp = tempdir().unwrap();
    let state = AppState::with_paths(AppPaths::from_dir(tmp.path()));
    let profile = state.store.list_profiles().unwrap().remove(0);
    let vm = state.store.paths().profile_vm_dir(&profile.id);
    fs::create_dir_all(&vm).unwrap();
    let logs = diagnostics::logs_dir(tmp.path());
    fs::create_dir_all(&logs).unwrap();
    let local = logs.join("frontend-errors.log");
    let old = vm.join("vm.log");
    fs::write(&local, "accessToken=secret123 /Users/testuser/file").unwrap();
    fs::write(&old, "private@example.com").unwrap();
    fs::File::open(&old).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 86400)).unwrap();
    fs::write(vm.join("keep.json"), "{}").unwrap();
    assert_eq!(diagnostics::clean_logs(&state,true).unwrap(),0);
    let dest = tmp.path().join("result.tar.gz");
    let export = diagnostics::export_local_diagnostics_bundle(&state, Some(dest.display().to_string()),false).await.unwrap();
    assert!(!export.included_files.iter().any(|p|p.contains("mac-crash")));
    let data = std::process::Command::new("/usr/bin/tar").arg("-xOzf").arg(dest).output().unwrap();
    assert!(data.status.success());
    let text = String::from_utf8_lossy(&data.stdout);
    assert!(text.contains("[EMAIL]") && text.contains("/Users/[USER]/file"));
    assert!(!text.contains("secret123") && !text.contains("fingerprint_"));
    assert!(state.store.set_log_retention_days(0).is_err());
    state.store.set_log_retention_days(7).unwrap();
    assert_eq!(diagnostics::clean_logs(&state,true).unwrap(),1);
    assert!(!old.exists() && local.exists());
    assert_eq!(diagnostics::clean_logs(&state,false).unwrap(),1);
    assert!(!local.exists() && vm.join("keep.json").exists());
}
