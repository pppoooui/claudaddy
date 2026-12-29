// MARK: - Guest Agent Daemon Commands (Graphical Code Workspace & Official OAuth)

fn validate_safe_identifier<'a>(id: &'a str, label: &str) -> Result<&'a str, String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(format!("无效的{label}"));
    }
    Ok(trimmed)
}

async fn require_current_mounts(state: &AppState, profile_id: &str, cwd: Option<&str>) -> Result<(), String> {
    let profile = state.store.load_profile(profile_id).map_err(|e| e.to_string())?;
    let active = state.vm_backend.active_mounts(profile_id).await;
    let Some(active) = active else { return Ok(()); };
    check_mount_request(&active, &profile.vm.resolved_project_mounts(), cwd)
}

fn check_mount_request(
    active: &[claudaddy_core::ResolvedProjectMount],
    configured: &[claudaddy_core::ResolvedProjectMount],
    cwd: Option<&str>,
) -> Result<(), String> {
    if mount_change(active, configured) == Some("restricted") {
        return Err("共享目录权限已变更，请先重启虚拟机".into());
    }
    if let Some(cwd) = cwd
        && configured.iter().any(|m| Path::new(cwd).starts_with(&m.guest_path)
            && !active.iter().any(|old| old.guest_path == m.guest_path))
    {
        return Err("所选目录尚未挂载，请先重启虚拟机或选择已有目录".into());
    }
    Ok(())
}

fn validate_guest_cwd(cwd: &str) -> Result<(), String> {
    if !Path::new(cwd).starts_with("/workspace") || std::path::Path::new(cwd)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("安全拦截：工作目录须位于 /workspace 且不能包含 '..'".into());
    }
    Ok(())
}

#[tauri::command]
async fn vm_agent_status(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    let Some((port, token)) = state.vm_backend.host_agent_endpoint(&profile_id).await else {
        return Ok(serde_json::json!({ "available": false }));
    };
    match vm_agent::get_json(port, &token, "/v1/status", Duration::from_secs(10)).await {
        Ok(mut val) => {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("available".into(), serde_json::Value::Bool(true));
            }
            Ok(val)
        }
        Err(e) => Ok(serde_json::json!({
            "available": false,
            "error": e
        })),
    }
}

#[tauri::command]
async fn vm_agent_install_claude(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    update: Option<bool>,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_ndjson_stream(
        app,
        &state.vm_agent_streams,
        "vm-agent-install-event",
        profile_id,
        port,
        token,
        "/v1/install-claude",
        serde_json::json!({ "update": update.unwrap_or(false) }),
    )
    .await
}

#[tauri::command]
async fn vm_agent_auth_login(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    method: Option<String>,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_ndjson_stream(
        app,
        &state.vm_agent_streams,
        "vm-agent-auth-event",
        profile_id,
        port,
        token,
        "/v1/auth/login",
        serde_json::json!({ "method": method.unwrap_or_else(|| "claudeai".into()) }),
    )
    .await
}

#[tauri::command]
async fn vm_agent_auth_submit_code(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    code: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/auth/code",
        serde_json::json!({ "code": code }),
        Duration::from_secs(6),
    )
    .await
}

#[tauri::command]
async fn vm_agent_auth_cancel(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/auth/cancel",
        serde_json::json!({}),
        Duration::from_secs(5),
    )
    .await
}

#[tauri::command]
async fn vm_agent_auth_logout(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/auth/logout",
        serde_json::json!({}),
        Duration::from_secs(30),
    )
    .await
}

#[tauri::command]
async fn vm_agent_list_sessions(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::get_json(port, &token, "/v1/sessions", Duration::from_secs(6)).await
}

#[tauri::command]
async fn vm_agent_get_session(
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
) -> Result<serde_json::Value, String> {
    let valid_sid = validate_safe_identifier(&session_id, "会话 ID")?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    let path = format!("/v1/sessions/{valid_sid}");
    vm_agent::get_json(port, &token, &path, Duration::from_secs(8)).await
}

#[tauri::command]
async fn vm_agent_delete_session(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let valid_sid = validate_safe_identifier(&session_id, "会话 ID")?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/sessions/delete",
        serde_json::json!({ "session_id": valid_sid }),
        Duration::from_secs(6),
    )
    .await
    .map_err(|err| {
        if err.contains("not found") && err.contains("404") {
            "当前虚拟机 Agent 尚未更新：请重启一次该虚拟机以启用删除会话功能".into()
        } else {
            err
        }
    })
}

#[tauri::command]
async fn vm_agent_list_models(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::get_json(port, &token, "/v1/models", Duration::from_secs(10)).await
}

#[tauri::command]
async fn vm_agent_account_usage(
    state: State<'_, AppState>,
    profile_id: String,
    force: Option<bool>,
) -> Result<serde_json::Value, String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    let path = if force.unwrap_or(false) {
        "/v1/usage?force=1"
    } else {
        "/v1/usage"
    };
    vm_agent::get_json(port, &token, path, Duration::from_secs(10))
        .await
        .map_err(|err| {
            if err.contains("404") || err.contains("not found") {
                "当前虚拟机 Agent 尚未更新：请重启一次该虚拟机以启用账号额度统计".into()
            } else {
                err
            }
        })
}

#[tauri::command]
async fn vm_agent_list_plugins(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::get_json(port, &token, "/v1/plugins", Duration::from_secs(8))
        .await
        .map_err(|err| {
            if err.contains("404") || err.contains("not found") {
                "当前虚拟机 Agent 尚未更新：请重启一次该虚拟机以启用插件与 MCP 管理".into()
            } else {
                err
            }
        })
}

#[tauri::command]
async fn vm_agent_toggle_mcp(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    if enabled { require_current_mounts(&state, &profile_id, None).await?; }
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/plugins/mcp/toggle",
        serde_json::json!({ "name": name, "enabled": enabled }),
        Duration::from_secs(8),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn vm_agent_add_mcp(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
    transport: String,
    command: Option<String>,
    args: Option<String>,
    url: Option<String>,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    require_current_mounts(&state, &profile_id, None).await?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/plugins/mcp/add",
        serde_json::json!({
            "name": name,
            "transport": transport,
            "command": command.unwrap_or_default(),
            "args": args.unwrap_or_default(),
            "url": url.unwrap_or_default(),
        }),
        Duration::from_secs(8),
    )
    .await
}

#[tauri::command]
async fn vm_agent_remove_mcp(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/plugins/mcp/remove",
        serde_json::json!({ "name": name }),
        Duration::from_secs(8),
    )
    .await
}

#[tauri::command]
async fn vm_agent_plugin_cli(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    action: String,
    target: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    require_current_mounts(&state, &profile_id, None).await?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/plugins/cli",
        serde_json::json!({ "action": action, "target": target }),
        Duration::from_secs(65),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn vm_agent_chat_send(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    prompt: String,
    isolated_code: Option<bool>,
    request_id: Option<String>,
    session_id: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    permission_mode: Option<String>,
    effort: Option<String>,
    auto_compact_window: Option<u32>,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    if let Some(ref sid) = session_id {
        validate_safe_identifier(sid, "会话 ID")?;
    }
    if let Some(ref c) = cwd {
        validate_guest_cwd(c)?;
    }
    if isolated_code == Some(true) {
        let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
        if !profile.static_proxy.enabled || !profile.static_proxy.kill_switch {
            return Err("请启用独立代理和断线阻断".into());
        }
    }
    let _ = state.ensure_proxy_started(&profile_id).await?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    require_current_mounts(&state, &profile_id, cwd.as_deref()).await?;
    vm_agent::post_ndjson_stream(
        app,
        &state.vm_agent_streams,
        "vm-agent-chat-event",
        profile_id,
        port,
        token,
        "/v1/chat/stream",
        serde_json::json!({
            "prompt": prompt,
            "request_id": request_id,
            "session_id": session_id,
            "cwd": cwd,
            "model": model.unwrap_or_else(|| "auto".into()),
            "permission_mode": permission_mode.unwrap_or_else(|| "auto".into()),
            "effort": effort.unwrap_or_else(|| "auto".into()),
            "auto_compact_window": auto_compact_window,
        }),
    )
    .await
}

#[tauri::command]
async fn vm_agent_context_usage(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
    cwd: Option<String>,
    model: Option<String>,
    auto_compact_window: Option<u32>,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let sid = validate_safe_identifier(&session_id, "会话 ID")?;
    if let Some(ref c) = cwd {
        validate_guest_cwd(c)?;
    }
    require_current_mounts(&state, &profile_id, cwd.as_deref()).await?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/context",
        serde_json::json!({
            "session_id": sid,
            "cwd": cwd,
            "model": model.unwrap_or_else(|| "auto".into()),
            "auto_compact_window": auto_compact_window,
        }),
        Duration::from_secs(22),
    )
    .await
}

#[tauri::command]
async fn vm_agent_chat_abort(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    require_main_or_workspace(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/chat/abort",
        serde_json::json!({}),
        Duration::from_secs(5),
    )
    .await
}

// MARK: - Interactive CDP Screencast VM Browser Commands

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn vm_browser_connect(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    target_id: Option<String>,
    initial_url: Option<String>,
    page_language: Option<String>,
    viewport_width: Option<u32>,
    viewport_height: Option<u32>,
    device_scale_factor: Option<f64>,
) -> Result<CdpTargetTab, String> {
    require_main_or_workspace(&window)?;
    let valid_target_id = match target_id {
        Some(ref tid) => Some(validate_safe_identifier(tid, "浏览器标签页 ID")?.to_string()),
        None => None,
    };
    let (cdp_port, cdp_token) = state.resolve_cdp_endpoint(&profile_id).await?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let mut fp = profile.fingerprint.clone();
    fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    fp.accept_language = browser_accept_language(page_language.as_deref(), &fp.accept_language).to_owned();
    let vp_override = match (viewport_width, viewport_height) {
        (Some(w), Some(h)) if w >= 640 && h >= 420 => {
            Some((w, h, device_scale_factor.unwrap_or(1.0)))
        }
        _ => None,
    };
    state
        .cdp_browser
        .connect(
            app,
            profile_id,
            cdp_port, &cdp_token,
            fp,
            profile.vm.cpus,
            valid_target_id,
            initial_url,
            vp_override,
        )
        .await
}

#[tauri::command]
async fn vm_browser_disconnect(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.disconnect(&profile_id).await;
    Ok(())
}

#[tauri::command]
async fn vm_browser_list_tabs(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Vec<CdpTargetTab>, String> {
    let (cdp_port, cdp_token) = state.resolve_cdp_endpoint(&profile_id).await?;
    CdpBrowserManager::list_tabs(cdp_port, &cdp_token).await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn vm_browser_new_tab(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    url: Option<String>,
    page_language: Option<String>,
    viewport_width: Option<u32>,
    viewport_height: Option<u32>,
    device_scale_factor: Option<f64>,
    reuse_blank: Option<bool>,
) -> Result<CdpTargetTab, String> {
    require_main_or_workspace(&window)?;
    let (cdp_port, cdp_token) = state.resolve_cdp_endpoint(&profile_id).await?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let mut fp = profile.fingerprint.clone();
    fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    fp.accept_language = browser_accept_language(page_language.as_deref(), &fp.accept_language).to_owned();
    let target_url = url.as_deref().unwrap_or("https://www.google.com").to_string();
    let vp_override = match (viewport_width, viewport_height) {
        (Some(w), Some(h)) if w >= 640 && h >= 420 => {
            Some((w, h, device_scale_factor.unwrap_or(1.0)))
        }
        _ => None,
    };

    // Reuse an existing untouched about:blank tab when requested so blank tabs don't pile up
    let existing_blank_id = if reuse_blank.unwrap_or(false) {
        CdpBrowserManager::list_tabs(cdp_port, &cdp_token)
            .await
            .ok()
            .and_then(|tabs| {
                tabs.into_iter()
                    .find(|t| t.url == "about:blank" || t.url.is_empty())
                    .map(|t| t.id)
            })
    } else {
        None
    };

    let tab_id = if let Some(id) = existing_blank_id {
        id
    } else {
        // Create about:blank first so CDP fingerprint overrides are applied before navigating to target_url.
        CdpBrowserManager::create_tab(cdp_port, &cdp_token, "about:blank")
            .await?
            .id
    };
    state
        .cdp_browser
        .connect(
            app,
            profile_id,
            cdp_port, &cdp_token,
            fp,
            profile.vm.cpus,
            Some(tab_id),
            Some(target_url),
            vp_override,
        )
        .await
}

#[tauri::command]
async fn vm_browser_close_tab(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    target_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let valid_tid = validate_safe_identifier(&target_id, "浏览器标签页 ID")?;
    let (cdp_port, cdp_token) = state.resolve_cdp_endpoint(&profile_id).await?;
    CdpBrowserManager::close_tab(cdp_port, &cdp_token, valid_tid).await
}

#[tauri::command]
async fn vm_browser_navigate(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    url: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.navigate(&profile_id, &url).await
}

fn browser_accept_language<'a>(choice: Option<&str>, node: &'a str) -> &'a str {
    match choice {
        Some("zh") => "zh-CN,zh;q=0.9,en;q=0.6",
        Some("en") => "en-US,en;q=0.9",
        _ => node,
    }
}

#[tauri::command]
async fn vm_browser_language(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    language: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let header = browser_accept_language(Some(&language), &profile.fingerprint.accept_language);
    state
        .cdp_browser
        .send_cdp(
            &profile_id,
            "Network.setExtraHTTPHeaders",
            serde_json::json!({ "headers": { "Accept-Language": header } }),
        )
        .await?;
    state.cdp_browser.reload(&profile_id).await
}

#[tauri::command]
async fn vm_browser_reload(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.reload(&profile_id).await
}

#[tauri::command]
async fn vm_browser_stop(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.stop_loading(&profile_id).await
}

#[tauri::command]
async fn vm_browser_resize(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    width: u32,
    height: u32,
    device_scale_factor: Option<f64>,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state
        .cdp_browser
        .resize_viewport(&profile_id, width, height, device_scale_factor.unwrap_or(1.0))
        .await
}

#[tauri::command]
async fn vm_browser_action(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    action: BrowserAction,
) -> Result<Option<String>, String> {
    require_main_or_workspace(&window)?;
    let expression = match action {
        BrowserAction::Zoom { zoom_pct } => {
            let pct = zoom_pct.clamp(50, 200);
            format!(
                "(() => {{ document.documentElement.style.zoom = '{pct}%'; return '{pct}'; }})()"
            )
        }
        BrowserAction::CopySelection => {
            "(() => { const s = window.getSelection(); return s ? s.toString() : ''; })()"
                .to_string()
        }
        BrowserAction::InspectPoint { x, y } => {
            if !x.is_finite() || !y.is_finite() {
                return Err("无效的页面坐标".into());
            }
            let cx = x.clamp(0.0, 10000.0);
            let cy = y.clamp(0.0, 10000.0);
            format!(
                "(() => {{ const el = document.elementFromPoint({cx}, {cy}); const a = el && el.closest ? el.closest('a[href]') : null; const s = window.getSelection(); return JSON.stringify({{ href: a ? a.href : null, sel: s ? s.toString() : '' }}); }})()"
            )
        }
    };
    state.cdp_browser.eval_string(&profile_id, &expression).await
}

#[tauri::command]
async fn vm_browser_history(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    delta: i32,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.history_delta(&profile_id, delta).await
}

#[tauri::command]
async fn vm_browser_mouse(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    event: MouseInputEvent,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.mouse_event(&profile_id, event).await
}

#[tauri::command]
async fn vm_browser_key(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    event: KeyInputEvent,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    state.cdp_browser.key_event(&profile_id, event).await
}
