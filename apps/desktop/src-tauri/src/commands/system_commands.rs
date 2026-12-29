#[tauri::command]
async fn check_for_updates(
    manifest_url: Option<String>,
) -> Result<crate::updater::UpdateCheckResult, String> {
    crate::updater::check_for_updates(manifest_url).await
}

#[tauri::command]
async fn install_signed_update(
    window: tauri::Window,
    app: tauri::AppHandle,
    manifest_url: Option<String>,
) -> Result<crate::updater::UpdateInstallResult, String> {
    require_main_or_workspace(&window)?;
    crate::updater::install_signed_update(&app, manifest_url).await
}

#[tauri::command]
async fn relaunch_app(
    window: tauri::Window,
    app: tauri::AppHandle,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    cleanup_all_runtime(&app);
    app.restart();
}

#[tauri::command]
async fn open_external_url(window: tauri::Window, url: String) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|e| format!("外部链接格式无效：{e}"))?;
    if parsed.scheme() != "https" {
        return Err("仅允许打开 HTTPS 外部链接".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("拒绝包含内嵌凭据的外部链接".into());
    }
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| "外部链接缺少主机名".to_string())?;
    if host != "github.com" && !host.ends_with(".github.com") {
        return Err("仅允许打开 github.com 官方页面链接".into());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("--")
            .arg(parsed.as_str())
            .spawn()
            .map_err(|e| format!("打开外部链接失败：{e}"))?;
    }
    Ok(())
}

#[tauri::command]
async fn record_frontend_crash(
    state: State<'_, AppState>,
    kind: String,
    message: String,
    stack: Option<String>,
) -> Result<(), String> {
    crate::diagnostics::append_frontend_crash(
        state.store.paths().data_dir(),
        &kind,
        &message,
        stack.as_deref(),
    )
}

#[tauri::command]
async fn get_diagnostics_overview(
    state: State<'_, AppState>,
) -> Result<crate::diagnostics::DiagnosticsOverview, String> {
    Ok(crate::diagnostics::build_diagnostics_overview(
        state.store.paths().data_dir(),
    ))
}

#[tauri::command]
async fn export_diagnostics_bundle(
    window: tauri::Window,
    state: State<'_, AppState>,
    dest_path: Option<String>,
    include_macos_crash_reports: Option<bool>,
) -> Result<crate::diagnostics::DiagnosticsExportResult, String> {
    require_main_or_workspace(&window)?;
    crate::diagnostics::export_local_diagnostics_bundle(&state, dest_path, include_macos_crash_reports.unwrap_or(false)).await
}

#[tauri::command]
async fn reveal_in_finder(
    window: tauri::Window,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let target = std::path::PathBuf::from(&path);
    if !target.exists() {
        return Err("目标路径不存在".into());
    }
    let canon_target =
        std::fs::canonicalize(&target).map_err(|_| "目标路径无效或不可访问".to_string())?;

    let mut allowed_roots = Vec::new();
    let data_dir = state.store.paths().data_dir();
    allowed_roots.push(std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf()));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let home_canon = std::fs::canonicalize(&home).unwrap_or(home);
        for sub in ["Desktop", "Downloads", "Documents"] {
            let p = home_canon.join(sub);
            allowed_roots.push(std::fs::canonicalize(&p).unwrap_or(p));
        }
    }

    let allowed = allowed_roots
        .iter()
        .any(|root| canon_target == *root || canon_target.starts_with(root));
    if !allowed {
        return Err("安全拦截：仅允许在访达中打开应用数据目录或用户桌面/下载/文稿目录内的文件".into());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&canon_target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
