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
    require_terminal_window(&window)?;
    let profile = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    let cwd = terminal_cwd(&profile, cwd, state.store.paths().data_dir())?;
    if reuse == Some(true)
        && let Some(history) = state.pty.attach(&session_id, attachment.as_deref())?
    {
        return Ok(history);
    }
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    let history = state.pty.spawn(
        app,
        pty::PtySpawnOptions {
            privacy: profile.vm.cli_privacy,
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
    require_terminal_window(&window)?;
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
    require_terminal_window(&window)?;
    state.pty.resize(&session_id, cols, rows)
}

#[tauri::command]
fn pty_close(
    window: tauri::Window,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    require_terminal_window(&window)?;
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
    let profile = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    let validated_cwd = terminal_cwd(&profile, cwd, state.store.paths().data_dir())?;
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    pty::open_in_system_terminal(
        validated_cwd.as_deref(),
        &proxy_url,
        &profile.vm.cli_privacy,
    )
}

#[tauri::command]
async fn vm_console_resize(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    require_terminal_window(&window)?;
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

fn terminal_cwd(
    profile: &ProfileConfig,
    cwd: Option<String>,
    data_dir: &Path,
) -> Result<Option<String>, String> {
    let Some(raw) = cwd.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    if !Path::new(&raw).is_absolute() || raw.chars().any(char::is_control) {
        return Err("无效的终端工作目录".into());
    }
    let dir = std::fs::canonicalize(raw).map_err(|e| e.to_string())?;
    if !dir.is_dir()
        || is_sensitive_source_path(&dir, data_dir)
        || !profile.vm.shared_dirs.iter().any(|root| {
            dir.starts_with(root)
                && !profile.vm.read_only_dirs.contains(root)
                && validate_project_dir_path(root, data_dir).as_ref() == Ok(root)
        })
    {
        return Err("请选择已授权读写的项目目录".into());
    }
    Ok(Some(dir.display().to_string()))
}
