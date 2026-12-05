#[tauri::command]
async fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    let report = state.store.list_profiles_report().map_err(|e| e.to_string())?;
    let profiles_raw = report.profiles;
    let global = state.store.load_global().map_err(|e| e.to_string())?;

    for p in &profiles_raw {
        let _ = state.ensure_proxy_started(&p.id).await;
    }

    let running_ids: Vec<String> = state.proxies.lock().await.keys().cloned().collect();
    let profiles: Vec<ProfileView> = profiles_raw
        .iter()
        .map(|p| state.build_profile_view(p, running_ids.contains(&p.id)))
        .collect();

    let vz_capabilities = state.vm_backend.check_host_capabilities().await.ok();
    let base_image = state.vm_backend.image_manager().inspect_local_status();
    let local_claude_version = tokio::task::spawn_blocking(detect_local_claude_version)
        .await
        .ok()
        .flatten();

    Ok(BootstrapState {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        host_os: std::env::consts::OS.to_string(),
        host_arch: std::env::consts::ARCH.to_string(),
        data_dir: state.store.paths().data_dir().display().to_string(),
        profiles,
        corrupted_profiles: report.corrupted,
        active_profile_id: global.active_profile_id,
        local_claude_version,
        apple_bridge_supported: AppleHostBridge::is_supported_platform(),
        vz_capabilities,
        base_image,
    })
}

#[tauri::command]
async fn create_profile(
    state: State<'_, AppState>,
    input: CreateProfileInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .create_profile(&input.id, input.name.as_deref(), input.port)
        .map_err(|e| e.to_string())?;

    let configured = (|| -> Result<(), String> {
        if let Some(mode) = input.mode {
            profile.translation.mode = mode;
        }

        if let Some(tz) = input.timezone.as_deref()
            && !tz.trim().is_empty()
        {
            let trimmed_tz = tz.trim();
            if is_utc_plus_eight_timezone(trimmed_tz) && !input.utc_plus_eight_confirmed {
                return Err("UTC+8 时区需完成两次确认后再启用".into());
            }
            profile.fingerprint.apply_region_preset(None, Some(trimmed_tz));
            profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);
        }

        if let Some(key) = input.deepseek_key.as_deref()
            && !key.trim().is_empty()
        {
            match keychain::set_secret(&profile.id, "translator_api_key", key) {
                Ok(acct) => {
                    profile.translation.api_key = None;
                    profile.translation.api_key_ref = Some(acct);
                }
                Err(e) => return Err(format!("系统凭据存储失败：{e}")),
            }
        } else if let Some(src_id) = input.reuse_translation_from.as_deref()
            && !src_id.trim().is_empty()
            && let Ok(src_profile) = state.store.load_profile(src_id.trim())
        {
            let src_hydrated = state.hydrate_profile_secrets(src_profile.clone());
            profile.translation.provider = src_profile.translation.provider;
            profile.translation.base_url = src_profile.translation.base_url;
            profile.translation.model = src_profile.translation.model;
            profile.translation.target_lang = src_profile.translation.target_lang;
            if let Some(src_key) = src_hydrated.translation.effective_api_key() {
                match keychain::set_secret(&profile.id, "translator_api_key", &src_key) {
                    Ok(acct) => {
                        profile.translation.api_key = None;
                        profile.translation.api_key_ref = Some(acct);
                    }
                    Err(e) => return Err(format!("复用翻译凭据失败：{e}")),
                }
            }
        }

        if let Some(raw_proxy) = input.static_proxy_spec.as_deref()
            && !raw_proxy.trim().is_empty()
        {
            validate_any_proxy_spec(raw_proxy).map_err(|e| e.to_string())?;
            profile.static_proxy.enabled = true;
            profile.static_proxy.kill_switch = true;
            match keychain::set_secret(&profile.id, "static_proxy_spec", raw_proxy.trim()) {
                Ok(_) => profile.static_proxy.raw_spec = None,
                Err(e) => return Err(format!("系统凭据存储失败：{e}")),
            }
        }

        state
            .store
            .save_profile(&mut profile)
            .map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(error) = configured {
        keychain::delete_profile_secrets(&profile.id);
        state.store.delete_profile(&profile.id)
            .map_err(|cleanup| format!("{error}；未能清理新建配置：{cleanup}"))?;
        return Err(error);
    }
    let _ = state.store.set_active_profile(&profile.id);
    let _ = state.ensure_proxy_started(&profile.id).await;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn delete_profile(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state.cdp_browser.disconnect(&profile_id).await;
    let _operation = state.lock_proxy(&profile_id).await;
    let old = state.proxies.lock().await.remove(&profile_id);
    if let Some(old) = old {
        old.shutdown().await;
    }
    if let Some(t) = state.vm_console_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    let _ = state.vm_backend.stop(&profile_id).await;
    state.singbox.stop_profile(&profile_id).await;
    keychain::delete_profile_secrets(&profile_id);
    state
        .store
        .delete_profile(&profile_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_active_profile(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    state
        .store
        .set_active_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    let _ = state.ensure_proxy_started(&profile_id).await;
    Ok(())
}

#[tauri::command]
async fn set_translation_mode(
    state: State<'_, AppState>,
    profile_id: String,
    mode: TranslationMode,
) -> Result<TranslationMode, String> {
    let _operation = state.lock_proxy(&profile_id).await;
    let runtime = state.proxies.lock().await.get(&profile_id).map(|proxy| proxy.state.clone());
    if let Some(runtime) = runtime {
        runtime.set_mode(mode).await.map_err(|e| e.to_string())?;
    } else {
        state.store.update_translation_mode(&profile_id, mode).map_err(|e| e.to_string())?;
    }
    Ok(mode)
}

#[tauri::command]
async fn save_translation_settings(
    state: State<'_, AppState>,
    input: TranslationSettingsInput,
) -> Result<ProfileView, String> {
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;

    let upstream_lang = input.upstream_lang.trim().to_string();
    if upstream_lang.is_empty()
        || upstream_lang.chars().count() > 40
        || !upstream_lang
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '(' | ')' | '/'))
    {
        return Err("无效的上行语言名称（仅允许字母、空格、连字符，最长 40 字符）".into());
    }
    profile.translation.upstream_lang = upstream_lang;
    profile.translation.mode = input.mode;
    profile.translation.provider = input.provider;
    profile.translation.base_url = input.base_url.trim().to_string();
    profile.translation.model = input.model.trim().to_string();
    profile.translation.target_lang = input.target_lang.trim().to_string();

    if let Some(new_key) = input.api_key {
        let trimmed = new_key.trim();
        match keychain::set_secret(&profile.id, "translator_api_key", trimmed) {
            Ok(acct) => {
                profile.translation.api_key = None;
                profile.translation.api_key_ref = (!trimmed.is_empty()).then_some(acct);
            }
            Err(e) => return Err(format!("系统凭据存储失败：{e}")),
        }
    } else if let Some(src_id) = input.reuse_from_profile_id.as_deref()
        && !src_id.trim().is_empty()
    {
        let src_profile = state
            .store
            .load_profile(src_id.trim())
            .map_err(|e| e.to_string())?;
        let src_hydrated = state.hydrate_profile_secrets(src_profile.clone());
        let src_key = src_hydrated
            .translation
            .effective_api_key()
            .ok_or_else(|| "所选虚拟机尚未保存翻译 API Key".to_string())?;
        profile.translation.provider = src_profile.translation.provider;
        profile.translation.base_url = src_profile.translation.base_url;
        profile.translation.model = src_profile.translation.model;
        match keychain::set_secret(&profile.id, "translator_api_key", &src_key) {
            Ok(acct) => {
                profile.translation.api_key = None;
                profile.translation.api_key_ref = Some(acct);
            }
            Err(e) => return Err(format!("复用翻译凭据失败：{e}")),
        }
    }

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    state.restart_proxy_if_running(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn apply_translation_to_all_profiles(
    state: State<'_, AppState>,
    source_profile_id: String,
    only_missing: Option<bool>,
) -> Result<usize, String> {
    let src_raw = state
        .store
        .load_profile(&source_profile_id)
        .map_err(|e| e.to_string())?;
    let src_hydrated = state.hydrate_profile_secrets(src_raw.clone());
    let src_key = src_hydrated
        .translation
        .effective_api_key()
        .ok_or_else(|| "当前虚拟机尚未配置翻译 API Key，请先填写并保存".to_string())?;

    let all = state.store.list_profiles().map_err(|e| e.to_string())?;
    let skip_existing = only_missing.unwrap_or(false);
    let mut updated_count = 0usize;

    for mut target in all {
        if target.id == source_profile_id {
            continue;
        }
        if skip_existing {
            let th = state.hydrate_profile_secrets(target.clone());
            if th.translation.effective_api_key().is_some() {
                continue;
            }
        }
        target.translation.provider = src_raw.translation.provider;
        target.translation.base_url = src_raw.translation.base_url.clone();
        target.translation.model = src_raw.translation.model.clone();
        target.translation.target_lang = src_raw.translation.target_lang.clone();
        match keychain::set_secret(&target.id, "translator_api_key", &src_key) {
            Ok(acct) => {
                target.translation.api_key = None;
                target.translation.api_key_ref = Some(acct);
            }
            Err(e) => return Err(format!("同步翻译凭据到 {} 失败：{e}", target.id)),
        }
        state
            .store
            .save_profile(&mut target)
            .map_err(|e| e.to_string())?;
        let _ = state.restart_proxy_if_running(&target.id).await;
        updated_count += 1;
    }
    Ok(updated_count)
}
