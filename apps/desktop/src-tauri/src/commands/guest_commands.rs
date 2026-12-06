// MARK: - Guest Agent Daemon Commands (Graphical Code Workspace & Official OAuth)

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
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    update: Option<bool>,
) -> Result<(), String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_ndjson_stream(
        app,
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
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    method: Option<String>,
) -> Result<(), String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_ndjson_stream(
        app,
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
    state: State<'_, AppState>,
    profile_id: String,
    code: String,
) -> Result<serde_json::Value, String> {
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
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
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
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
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
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    let path = format!("/v1/sessions/{session_id}");
    vm_agent::get_json(port, &token, &path, Duration::from_secs(8)).await
}

#[tauri::command]
async fn vm_agent_delete_session(
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
) -> Result<serde_json::Value, String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/sessions/delete",
        serde_json::json!({ "session_id": session_id }),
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
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
    enabled: bool,
) -> Result<serde_json::Value, String> {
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
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
    transport: String,
    command: Option<String>,
    args: Option<String>,
    url: Option<String>,
) -> Result<serde_json::Value, String> {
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
    state: State<'_, AppState>,
    profile_id: String,
    name: String,
) -> Result<serde_json::Value, String> {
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
    state: State<'_, AppState>,
    profile_id: String,
    action: String,
    target: String,
) -> Result<serde_json::Value, String> {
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
) -> Result<(), String> {
    if isolated_code == Some(true) {
        let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
        if !profile.static_proxy.enabled || !profile.static_proxy.kill_switch {
            return Err("请启用独立代理和断线阻断".into());
        }
    }
    let _ = state.ensure_proxy_started(&profile_id).await?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    if let Some(active) = state.vm_backend.active_mounts(&profile_id).await {
        let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
        let configured = profile.vm.resolved_project_mounts();
        // Resumed sessions resolve cwd from their transcript inside the guest.
        let stale_mount_in_use = active.iter().any(|mount| {
            !configured.contains(mount) && (session_id.is_some() || cwd.is_none()
                || cwd.as_deref().is_some_and(|path| std::path::Path::new(path).starts_with(&mount.guest_path)))
        });
        if stale_mount_in_use {
            return Err("所选工作目录的挂载待确认，请重启虚拟机使共享目录变更生效".into());
        }
    }
    vm_agent::post_ndjson_stream(
        app,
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
        }),
    )
    .await
}

#[tauri::command]
async fn vm_agent_chat_abort(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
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
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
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
            cdp_port,
            fp,
            profile.vm.cpus,
            target_id,
            initial_url,
            vp_override,
        )
        .await
}

#[tauri::command]
async fn vm_browser_disconnect(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    state.cdp_browser.disconnect(&profile_id).await;
    Ok(())
}

#[tauri::command]
async fn vm_browser_list_tabs(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Vec<CdpTargetTab>, String> {
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
    CdpBrowserManager::list_tabs(cdp_port).await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn vm_browser_new_tab(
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
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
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
        CdpBrowserManager::list_tabs(cdp_port)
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
        CdpBrowserManager::create_tab(cdp_port, "about:blank")
            .await?
            .id
    };
    state
        .cdp_browser
        .connect(
            app,
            profile_id,
            cdp_port,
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
    state: State<'_, AppState>,
    profile_id: String,
    target_id: String,
) -> Result<(), String> {
    let cdp_port = state.resolve_cdp_port(&profile_id).await?;
    CdpBrowserManager::close_tab(cdp_port, &target_id).await
}

#[tauri::command]
async fn vm_browser_navigate(
    state: State<'_, AppState>,
    profile_id: String,
    url: String,
) -> Result<(), String> {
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
async fn vm_browser_language(state: State<'_, AppState>, profile_id: String, language: String) -> Result<(), String> {
    let profile = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
    let header = browser_accept_language(Some(&language), &profile.fingerprint.accept_language);
    state.cdp_browser.send_cdp(&profile_id, "Network.setExtraHTTPHeaders",
        serde_json::json!({ "headers": { "Accept-Language": header } })).await?;
    state.cdp_browser.reload(&profile_id).await
}

#[tauri::command]
async fn vm_browser_reload(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.reload(&profile_id).await
}

#[tauri::command]
async fn vm_browser_stop(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.stop_loading(&profile_id).await
}

#[tauri::command]
async fn vm_browser_resize(
    state: State<'_, AppState>,
    profile_id: String,
    width: u32,
    height: u32,
    device_scale_factor: Option<f64>,
) -> Result<(), String> {
    state
        .cdp_browser
        .resize_viewport(&profile_id, width, height, device_scale_factor.unwrap_or(1.0))
        .await
}

#[tauri::command]
async fn vm_browser_eval(
    state: State<'_, AppState>,
    profile_id: String,
    expression: String,
) -> Result<Option<String>, String> {
    state.cdp_browser.eval_string(&profile_id, &expression).await
}

#[tauri::command]
async fn vm_browser_history(
    state: State<'_, AppState>,
    profile_id: String,
    delta: i32,
) -> Result<(), String> {
    state.cdp_browser.history_delta(&profile_id, delta).await
}

#[tauri::command]
async fn vm_browser_mouse(
    state: State<'_, AppState>,
    profile_id: String,
    event: MouseInputEvent,
) -> Result<(), String> {
    state.cdp_browser.mouse_event(&profile_id, event).await
}

#[tauri::command]
async fn vm_browser_key(
    state: State<'_, AppState>,
    profile_id: String,
    event: KeyInputEvent,
) -> Result<(), String> {
    state.cdp_browser.key_event(&profile_id, event).await
}
