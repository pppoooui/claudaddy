#[tauri::command]
async fn check_for_updates(
    manifest_url: Option<String>,
) -> Result<crate::updater::UpdateCheckResult, String> {
    crate::updater::check_for_updates(manifest_url).await
}

#[tauri::command]
async fn install_signed_update(
    app: tauri::AppHandle,
    manifest_url: Option<String>,
) -> Result<crate::updater::UpdateInstallResult, String> {
    crate::updater::install_signed_update(&app, manifest_url).await
}

#[tauri::command]
async fn relaunch_app(app: tauri::AppHandle) -> Result<(), String> {
    app.restart();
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
    state: State<'_, AppState>,
    dest_path: Option<String>,
) -> Result<crate::diagnostics::DiagnosticsExportResult, String> {
    crate::diagnostics::export_local_diagnostics_bundle(&state, dest_path).await
}

#[tauri::command]
async fn reveal_in_finder(path: String) -> Result<(), String> {
    let target = std::path::PathBuf::from(&path);
    if !target.exists() {
        return Err("目标路径不存在".into());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
