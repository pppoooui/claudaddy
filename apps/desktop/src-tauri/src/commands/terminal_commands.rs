// MARK: - Host PTY Commands

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn pty_spawn(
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
fn pty_write(state: State<'_, AppState>, session_id: String, data: String) -> Result<(), String> {
    state.pty.write(&session_id, &data)
}

#[tauri::command]
fn pty_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.pty.resize(&session_id, cols, rows)
}

#[tauri::command]
fn pty_close(state: State<'_, AppState>, session_id: String) {
    state.pty.close(&session_id);
}

#[tauri::command]
async fn open_in_system_terminal(
    state: State<'_, AppState>,
    profile_id: String,
    cwd: Option<String>,
) -> Result<(), String> {
    let proxy_url = state.ensure_proxy_started(&profile_id).await?;
    pty::open_in_system_terminal(cwd.as_deref(), &proxy_url)
}

#[tauri::command]
async fn vm_console_resize(
    state: State<'_, AppState>,
    profile_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port, &token, "/v1/console/resize",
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
