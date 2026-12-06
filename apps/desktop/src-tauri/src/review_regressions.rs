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
        let mut stream = tokio::net::TcpStream::connect(a.trim_start_matches("http://")).await.unwrap();
        stream.write_all(b"POST /_claudaddy/mode HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n").await.unwrap();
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
    assert!(
        verified.is_ok(),
        "VM did not return both markers: {history}"
    );
    let error = response.expect_err("guest should reject missing cwd");
    assert!(
        error.contains("HTTP 400") && error.contains(missing),
        "{error}"
    );
}
