// MARK: - Host PTY Commands

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn pty_spawn(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    auto_launch_claude: bool,
    reuse: Option<bool>,
    attachment: Option<String>,
) -> Result<String, String> {
    require_not_guest_display(&window)?;
    if reuse == Some(true)
        && let Some(history) = state.pty.attach(&session_id, attachment.as_deref())?
    {
        return Ok(history);
    }
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    let history = state.pty.spawn(
        app,
        pty::PtySpawnOptions {
            session_id,
            cwd,
            reuse: reuse.unwrap_or(false),
            attachment,
            proxy_url: proxy_url.clone(),
            cols,
            rows,
            auto_launch_claude,
        },
    )?;
    Ok(if reuse.is_some() { history } else { proxy_url })
}

#[tauri::command]
fn pty_write(
    window: tauri::Window,
    state: State<'_, AppState>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    require_not_guest_display(&window)?;
    state.pty.write(&session_id, &data)
}

#[tauri::command]
fn pty_resize(
    window: tauri::Window,
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    require_not_guest_display(&window)?;
    state.pty.resize(&session_id, cols, rows)
}

#[tauri::command]
fn pty_close(
    window: tauri::Window,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    require_not_guest_display(&window)?;
    state.pty.close(&session_id);
    Ok(())
}

#[tauri::command]
async fn open_in_system_terminal(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    cwd: Option<String>,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let validated_cwd = if let Some(raw_dir) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        if raw_dir.chars().any(char::is_control) {
            return Err("工作目录包含非法控制字符，已拒绝打开系统终端".into());
        }
        let canon = std::fs::canonicalize(raw_dir)
            .map_err(|_| "所选工作目录不存在或无法访问".to_string())?;
        if !canon.is_dir() {
            return Err("所选工作目录不是有效文件夹".into());
        }
        let profile = state
            .store
            .load_profile(&profile_id)
            .map_err(|e| e.to_string())?;
        let data_canon = std::fs::canonicalize(state.store.paths().data_dir())
            .unwrap_or_else(|_| state.store.paths().data_dir().to_path_buf());
        let in_authorized_mount = profile.vm.shared_dirs.iter().any(|shared| {
            std::fs::canonicalize(shared)
                .map(|root| canon == root || canon.starts_with(&root))
                .unwrap_or(false)
        });
        let in_data_dir = canon == data_canon || canon.starts_with(&data_canon);
        if !in_authorized_mount && !in_data_dir {
            return Err("安全拦截：仅允许在当前配置已授权的共享目录中打开系统终端".into());
        }
        Some(canon.to_string_lossy().to_string())
    } else {
        None
    };

    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    pty::open_in_system_terminal(validated_cwd.as_deref(), &proxy_url)
}

#[tauri::command]
async fn vm_console_resize(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    require_not_guest_display(&window)?;
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/console/resize",
        serde_json::json!({ "cols": cols, "rows": rows }),
        Duration::from_secs(4),
    )
    .await
    .map_err(|err| {
        if err.ends_with("(HTTP 404)") {
            "当前访客 Agent 尚未支持尺寸同步，请重启此虚拟机以加载新版 Agent".to_owned()
        } else {
            err
        }
    })?;
    Ok(())
}
