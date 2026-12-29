#[tauri::command]
async fn update_vm_settings(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    input: VmSettingsInput,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;

    let validated_fp: Option<DeviceFingerprintConfig> = if let Some(mut fp) = input.fingerprint {
        let tz = fp.timezone.trim().to_string();
        if tz.is_empty()
            || !tz
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+' | '.'))
        {
            return Err("时区格式无效，请使用标准 IANA 时区（如 America/New_York、Asia/Tokyo）".into());
        }
        if is_utc_plus_eight_timezone(&tz) && !input.utc_plus_eight {
            return Err("切换到 UTC+8 时区前请先完成两次确认".into());
        }
        fp.timezone = tz;

        let locale = fp.locale.trim().to_string();
        if locale.is_empty() {
            return Err("POSIX Locale 不能为空（如 en_US.UTF-8）".into());
        }
        fp.locale = locale;

        let accept_lang = fp.accept_language.trim().to_string();
        if accept_lang.is_empty() {
            return Err("Accept-Language 不能为空（如 en-US,en;q=0.9）".into());
        }
        fp.accept_language = accept_lang;

        let hostname = fp.hostname.trim().to_ascii_lowercase();
        if hostname.is_empty()
            || hostname.len() > 63
            || !hostname
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            || hostname.starts_with('-')
            || hostname.ends_with('-')
        {
            return Err("主机名无效：仅支持字母、数字与连字符，且不能以连字符开头或结尾".into());
        }
        fp.hostname = hostname;

        let mac = fp.mac_address.trim().to_ascii_lowercase();
        if !validate_mac_address(&mac) {
            return Err("MAC 地址格式无效（需为 6 组十六进制单播地址，如 02:a1:b2:c3:d4:e5）".into());
        }
        fp.mac_address = mac;

        let mid = fp.machine_id.trim().to_ascii_lowercase();
        if mid.len() != 32 || !mid.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("machine_id 必须为 32 位十六进制字符".into());
        }
        fp.machine_id = mid;

        let ua = fp.user_agent.trim().replace("HeadlessChrome/", "Chrome/");
        if ua.is_empty() {
            return Err("User-Agent 不能为空".into());
        }
        fp.user_agent = ua;

        fp.viewport_width = fp.viewport_width.clamp(800, 3840);
        fp.viewport_height = fp.viewport_height.clamp(600, 2160);
        fp.device_scale_factor = if fp.device_scale_factor.is_finite() {
            fp.device_scale_factor.clamp(1.0, 3.0)
        } else {
            1.0
        };
        Some(fp)
    } else {
        None
    };

    let cpus = input.cpus.clamp(1, 16);
    let memory_mb = input.memory_mb.clamp(1024, 32768);
    let apple_bridge_enabled = input.apple_bridge_enabled;
    let utc_plus_eight = input.utc_plus_eight;

    let profile = state
        .store
        .update_profile(&input.profile_id, |profile| {
            profile.vm.cpus = cpus;
            profile.vm.memory_mb = memory_mb;
            profile.vm.apple_bridge_enabled = apple_bridge_enabled;
            if let Some(ref fp) = validated_fp {
                profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&fp.timezone);
                profile.fingerprint = fp.clone();
            } else {
                profile.vm.utc_plus_eight = utc_plus_eight;
                if utc_plus_eight && !is_utc_plus_eight_timezone(&profile.fingerprint.timezone) {
                    profile.fingerprint.apply_region_preset(Some("SG"), Some("Asia/Singapore"));
                } else if !utc_plus_eight
                    && is_utc_plus_eight_timezone(&profile.fingerprint.timezone)
                {
                    profile.fingerprint.apply_region_preset(Some("US"), Some("America/New_York"));
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;

    let _ = state.apply_vm_changes_immediately(&profile.id).await?;
    let _ = app.emit("profile-updated", &profile.id);
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn regenerate_profile_fingerprint(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    let salt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);

    let profile = state
        .store
        .update_profile(&profile_id, |profile| {
            profile
                .fingerprint
                .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
            profile
                .fingerprint
                .regenerate_hardware_ids(&profile.id, salt);
            Ok(())
        })
        .map_err(|e| e.to_string())?;

    let _ = state.apply_vm_changes_immediately(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn apply_region_fingerprint(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    input: ApplyRegionFingerprintInput,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    let mut translation_changed = false;
    let profile = state
        .store
        .update_profile(&input.profile_id, |profile| {
            profile
                .fingerprint
                .ensure_populated(&profile.id, profile.vm.utc_plus_eight);

            let mut preview = profile.fingerprint.clone();
            preview.apply_region_preset(input.country_code.as_deref(), input.timezone.as_deref());
            if is_utc_plus_eight_timezone(&preview.timezone) && !input.utc_plus_eight_confirmed {
                return Err(std::io::Error::other(
                    "目标地区属于 UTC+8 时区，请先完成两次确认后再套用",
                )
                .into());
            }

            profile.fingerprint = preview;
            profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);

            if input.sync_upstream_lang {
                let next_lang = profile.fingerprint.suggested_upstream_lang().to_string();
                if profile.translation.upstream_lang != next_lang {
                    profile.translation.upstream_lang = next_lang;
                    translation_changed = true;
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;

    if translation_changed {
        state.restart_proxy_if_running(&profile.id).await?;
    }
    let _ = state.apply_vm_changes_immediately(&profile.id).await?;
    let _ = app.emit("profile-updated", &profile.id);
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

async fn start_profile_vm_inner(
    app: AppHandle,
    state: &AppState,
    profile_id: String,
) -> Result<VmStatus, String> {
    let _vm_guard = state.lock_vm(&profile_id).await;
    let _ = state.ensure_proxy_started(&profile_id).await?;

    // If the DMG/app bundle includes the offline VM image and it hasn't been unpacked yet,
    // extract it automatically before starting the VM so first launch works 100% offline.
    {
        let mgr = state.vm_backend.image_manager();
        let cur = mgr.inspect_local_status();
        if !cur.ready && cur.bundled_available {
            let _guard = state.base_image_lock.lock().await;
            let recheck = mgr.inspect_local_status();
            if !recheck.ready {
                let app_clone = app.clone();
                mgr.install_bundled_if_available(move |progress| {
                    let _ = app_clone.emit("image-download-progress", progress);
                })
                .await
                .map_err(|e| e.to_string())?;
            }
        }
    }

    let raw = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let hydrated = state.resolve_runtime_profile(raw).await?;
    check_mounts(&hydrated, state.store.paths().data_dir())?;
    let mounts = build_profile_mounts(&hydrated);

    state
        .vm_backend
        .start(&hydrated, &mounts)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn start_profile_vm(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<VmStatus, String> {
    require_main_or_workspace(&window)?;
    start_profile_vm_inner(app, &state, profile_id).await
}

#[tauri::command]
async fn stop_profile_vm(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let _vm_guard = state.lock_vm(&profile_id).await;
    state.cdp_browser.disconnect(&profile_id).await;
    state.vm_agent_streams.abort_profile(&profile_id).await;
    if let Some(t) = state.vm_console_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    state
        .vm_backend
        .stop(&profile_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn vm_console_attach(
    window: tauri::Window,
    attachment: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<String, String> {
    require_terminal_window(&window)?;
    // Switching views re-attaches to the same serial console. Let an existing
    // session finish saving even if the mount policy has been tightened.
    if state.vm_console_tasks.lock().await.get(&profile_id).is_none_or(|task| task.is_finished()) {
        require_current_mounts(&state, &profile_id, None).await?;
    }
    let (history, mut rx) = state
        .vm_backend
        .subscribe_console(&profile_id)
        .await
        .map_err(|e| e.to_string())?;

    let mut tasks = state.vm_console_tasks.lock().await;
    if let Some(old) = tasks.remove(&profile_id) {
        old.abort();
    }

    let pid = profile_id.clone();
    let handle = tokio::spawn(async move {
        while let Some(chunk) = next_console_output(&mut rx).await {
            let _ = app.emit(
                "vm-console-output",
                VmConsoleOutputPayload {
                    attachment: attachment.clone(),
                    profile_id: pid.clone(),
                    data: chunk,
                },
            );
        }
    });
    tasks.insert(profile_id, handle);
    Ok(history)
}

fn build_chunked_guest_tools_commands(encoded_b64: &str) -> Vec<String> {
    const CHUNK_LEN: usize = 768;
    let mut cmds = Vec::new();
    cmds.push("rm -f /tmp/cd-tools.b64 && : > /tmp/cd-tools.b64\n".to_string());
    for chunk in encoded_b64.as_bytes().chunks(CHUNK_LEN) {
        let part = std::str::from_utf8(chunk).unwrap_or("");
        cmds.push(format!("printf '%s' '{part}' >> /tmp/cd-tools.b64\n"));
    }
    cmds.push(
        "( set -o pipefail; base64 -d /tmp/cd-tools.b64 | bash ); rc=$?; rm -f /tmp/cd-tools.b64; echo 安装退出码=$rc\n"
            .to_string(),
    );
    cmds
}

#[tauri::command]
async fn install_guest_tools(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_terminal_window(&window)?;
    let (history, _) = state
        .vm_backend
        .subscribe_console(&profile_id)
        .await
        .map_err(|e| e.to_string())?;
    let history = history.replace("\x1b[?2004h", "");
    let prompt = history.lines().last().unwrap_or("").trim_end();
    if !prompt.ends_with('#') || !(prompt.contains("root@") || prompt == "#") {
        return Err("请在隔离 VM 中退出 Claude，进入 root shell 后按回车，再点击安装。".into());
    }
    // Chunk Base64 writes into <= 1024-byte lines so Linux canonical TTY MAX_CANON (4096)
    // is never exceeded when streaming install-interactive-tools.sh over serial console.
    use base64::Engine;
    let script = include_bytes!("../../../../../platform/guest-image/install-interactive-tools.sh");
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    for cmd in build_chunked_guest_tools_commands(&encoded) {
        state
            .vm_backend
            .write_console(&profile_id, cmd.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    Ok(())
}

#[tauri::command]
async fn vm_console_write(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    data: String,
) -> Result<(), String> {
    require_terminal_window(&window)?;
    // A failed attach must not leave a blind input channel into the Guest.
    if state.vm_console_tasks.lock().await.get(&profile_id).is_none_or(|task| task.is_finished()) {
        return Err("虚拟机终端未连接，请重新连接或重启虚拟机".into());
    }
    state
        .vm_backend
        .write_console(&profile_id, data.as_bytes())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn install_bundled_base_image(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<BaseImageStatus, String> {
    require_main_or_workspace(&window)?;
    let _guard = state.base_image_lock.lock().await;
    let mgr = state.vm_backend.image_manager();
    let cur = mgr.inspect_local_status();
    if cur.ready && !force.unwrap_or(false) {
        return Ok(cur);
    }
    let app_clone = app.clone();
    match mgr
        .install_bundled_if_available(move |progress| {
            let _ = app_clone.emit("image-download-progress", progress);
        })
        .await
        .map_err(|e| e.to_string())?
    {
        Some(status) => Ok(status),
        None => Err("当前安装包未内嵌离线基础镜像，请使用在线拉取".into()),
    }
}

#[tauri::command]
async fn download_base_image(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    manifest_url: Option<String>,
) -> Result<BaseImageStatus, String> {
    require_main_or_workspace(&window)?;
    let _guard = state.base_image_lock.lock().await;
    let mgr = state.vm_backend.image_manager();
    let custom_url = manifest_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty() && *u != claudaddy_vm::DEFAULT_RELEASE_MANIFEST_URL);

    // Prefer the offline bundled image inside ClauDaddy.app when no custom remote URL is specified.
    if custom_url.is_none() {
        let app_clone = app.clone();
        if let Some(status) = mgr
            .install_bundled_if_available(move |progress| {
                let _ = app_clone.emit("image-download-progress", progress);
            })
            .await
            .map_err(|e| e.to_string())?
        {
            return Ok(status);
        }
    }

    mgr.download_and_verify(manifest_url.as_deref(), |progress| {
        let _ = app.emit("image-download-progress", progress);
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_apple_bridge(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<BridgeExecOutput, String> {
    require_main_or_workspace(&window)?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let authorized: Vec<PathBuf> = profile.vm.shared_dirs.iter().filter(|p| !profile.vm.read_only_dirs.contains(p)).map(PathBuf::from).collect();
    let cwd = authorized
        .first()
        .cloned()
        .ok_or_else(|| "请先至少添加一个授权项目目录再测试 Apple 工具桥接".to_string())?;

    let bridge = AppleHostBridge::new(BridgePolicy {
        enabled: profile.vm.apple_bridge_enabled,
        authorized_dirs: authorized,
        guest_to_host_mounts: profile
            .vm
            .resolved_project_mounts()
            .into_iter()
            .filter(|m| !m.read_only)
            .map(|m| (m.guest_path, PathBuf::from(m.host_path)))
            .collect(),
        timeout_secs: 30,
    });
    bridge
        .execute_whitelisted_tool("apple_swift", &cwd, &["--version".into()])
        .await
        .map_err(|e| e.to_string())
}

async fn next_console_output(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Option<String> {
    use tokio::sync::broadcast::error::RecvError;
    match rx.recv().await {
        Ok(chunk) => Some(chunk),
        Err(RecvError::Lagged(n)) => Some(format!("\r\n[串口积压，已跳过 {n} 段输出]\r\n")),
        Err(RecvError::Closed) => None,
    }
}
