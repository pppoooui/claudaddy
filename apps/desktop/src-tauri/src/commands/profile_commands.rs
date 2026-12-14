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
    window: tauri::Window,
    state: State<'_, AppState>,
    input: CreateProfileInput,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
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
                Ok(acct) => {
                    profile.static_proxy.raw_spec = None;
                    profile.static_proxy.spec_ref = Some(acct);
                }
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
        let _ = keychain::delete_profile_secrets(&profile.id);
        state
            .store
            .delete_profile(&profile.id)
            .map_err(|cleanup| format!("{error}；未能清理新建配置：{cleanup}"))?;
        return Err(error);
    }
    let _ = state.store.set_active_profile(&profile.id);
    let _ = state.ensure_proxy_started(&profile.id).await;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn delete_profile(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    let _vm_guard = state.lock_vm(&profile_id).await;
    let _proxy_guard = state.lock_proxy(&profile_id).await;
    state.cdp_browser.disconnect(&profile_id).await;
    state.vm_agent_streams.abort_profile(&profile_id).await;
    if let Some(t) = state.vm_console_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    if let Some(t) = state.guest_display_tasks.lock().await.remove(&profile_id) {
        t.abort();
    }
    let old = state.proxies.lock().await.remove(&profile_id);
    if let Some(old) = old {
        old.shutdown().await;
    }
    let _ = state.vm_backend.stop(&profile_id).await;
    let _ = std::fs::remove_file(
        state
            .store
            .paths()
            .profile_vm_dir(&profile_id)
            .join("official-display"),
    );
    state.singbox.stop_profile(&profile_id).await;
    if let Err(err) = keychain::delete_profile_secrets(&profile_id) {
        tracing::warn!(profile_id = %profile_id, error = %err, "keychain cleanup warning on profile delete");
    }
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
    let runtime = state
        .proxies
        .lock()
        .await
        .get(&profile_id)
        .map(|proxy| proxy.state.clone());
    if let Some(runtime) = runtime {
        runtime.set_mode(mode).await.map_err(|e| e.to_string())?;
    } else {
        state
            .store
            .update_translation_mode(&profile_id, mode)
            .map_err(|e| e.to_string())?;
    }
    Ok(mode)
}

#[tauri::command]
async fn save_translation_settings(
    window: tauri::Window,
    state: State<'_, AppState>,
    input: TranslationSettingsInput,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    let upstream_lang = input.upstream_lang.trim().to_string();
    if upstream_lang.is_empty()
        || upstream_lang.chars().count() > 40
        || !upstream_lang
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '(' | ')' | '/'))
    {
        return Err("无效的上行语言名称（仅允许字母、空格、连字符，最长 40 字符）".into());
    }

    let mut provider = input.provider;
    let mut base_url = input.base_url.trim().to_string();
    let mut model = input.model.trim().to_string();
    let target_lang = input.target_lang.trim().to_string();

    let key_update: Option<String> = if let Some(new_key) = input.api_key {
        Some(new_key.trim().to_string())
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
        provider = src_profile.translation.provider;
        base_url = src_profile.translation.base_url;
        model = src_profile.translation.model;
        Some(src_key)
    } else {
        None
    };

    let prev_kc_key = if key_update.is_some() {
        keychain::get_secret(&input.profile_id, "translator_api_key")
    } else {
        None
    };
    let next_api_key_ref: Option<Option<String>> = if let Some(ref val) = key_update {
        let acct = keychain::set_secret(&input.profile_id, "translator_api_key", val)
            .map_err(|e| format!("系统凭据存储失败：{e}"))?;
        Some((!val.is_empty()).then_some(acct))
    } else {
        None
    };

    let saved = state.store.update_profile(&input.profile_id, |profile| {
        profile.translation.upstream_lang = upstream_lang.clone();
        profile.translation.mode = input.mode;
        profile.translation.provider = provider;
        profile.translation.base_url = base_url.clone();
        profile.translation.model = model.clone();
        profile.translation.target_lang = target_lang.clone();
        if let Some(ref acct_opt) = next_api_key_ref {
            profile.translation.api_key = None;
            profile.translation.api_key_ref = acct_opt.clone();
        }
        Ok(())
    });

    let profile = match saved {
        Ok(p) => p,
        Err(err) => {
            if key_update.is_some() {
                let _ = keychain::set_secret(
                    &input.profile_id,
                    "translator_api_key",
                    prev_kc_key.as_deref().unwrap_or(""),
                );
            }
            return Err(err.to_string());
        }
    };

    state.restart_proxy_if_running(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn apply_translation_to_all_profiles(
    window: tauri::Window,
    state: State<'_, AppState>,
    source_profile_id: String,
    only_missing: Option<bool>,
) -> Result<ApplyTranslationAllResult, String> {
    require_main_or_workspace(&window)?;
    let src_raw = state
        .store
        .load_profile(&source_profile_id)
        .map_err(|e| e.to_string())?;
    let src_hydrated = state.hydrate_profile_secrets(src_raw.clone());
    let src_key = src_hydrated
        .translation
        .effective_api_key()
        .ok_or_else(|| "当前虚拟机尚未配置翻译 API Key，请先填写并保存".to_string())?;

    // Collect ONLY target IDs so concurrent edits to other fields are preserved
    // and concurrently deleted profiles are never resurrected.
    let target_ids: Vec<String> = state
        .store
        .list_profiles()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|p| p.id != source_profile_id)
        .map(|p| p.id)
        .collect();

    let skip_existing = only_missing.unwrap_or(false);
    let mut saved_count = 0usize;
    let mut hot_applied_count = 0usize;
    let mut pending_start_count = 0usize;
    let mut failed_profiles: Vec<String> = Vec::new();

    for target_id in target_ids {
        let current_snapshot = match state.store.load_profile(&target_id) {
            Ok(p) => p,
            Err(_) => {
                // Concurrently deleted; skip without resurrecting
                continue;
            }
        };
        if skip_existing {
            let hydrated = state.hydrate_profile_secrets(current_snapshot);
            if hydrated.translation.effective_api_key().is_some() {
                continue;
            }
        }

        let prev_kc = keychain::get_secret(&target_id, "translator_api_key");
        let acct = match keychain::set_secret(&target_id, "translator_api_key", &src_key) {
            Ok(acct) => acct,
            Err(e) => {
                failed_profiles.push(format!("{target_id}: 凭据写入失败 ({e})"));
                continue;
            }
        };

        let update_res = state.store.update_profile(&target_id, |target| {
            target.translation.provider = src_raw.translation.provider;
            target.translation.base_url = src_raw.translation.base_url.clone();
            target.translation.model = src_raw.translation.model.clone();
            target.translation.target_lang = src_raw.translation.target_lang.clone();
            target.translation.api_key = None;
            target.translation.api_key_ref = Some(acct.clone());
            Ok(())
        });

        match update_res {
            Ok(_) => {
                saved_count += 1;
            }
            Err(claudaddy_core::CoreError::ProfileNotFound(_)) => {
                // Profile was deleted concurrently: clean up the Keychain write and skip
                let _ = keychain::set_secret(&target_id, "translator_api_key", "");
                continue;
            }
            Err(err) => {
                let _ = keychain::set_secret(
                    &target_id,
                    "translator_api_key",
                    prev_kc.as_deref().unwrap_or(""),
                );
                failed_profiles.push(format!("{target_id}: 配置保存失败 ({err})"));
                continue;
            }
        }

        let _proxy_guard = state.lock_proxy(&target_id).await;
        let was_running = state.proxies.lock().await.contains_key(&target_id);
        if !was_running {
            pending_start_count += 1;
        } else {
            match state.restart_proxy_locked(&target_id).await {
                Ok(()) => hot_applied_count += 1,
                Err(err) => failed_profiles.push(format!("{target_id}: 代理热重启失败 ({err})")),
            }
        }
    }

    Ok(ApplyTranslationAllResult {
        updated_count: saved_count,
        saved_count,
        hot_applied_count,
        pending_start_count,
        failed_profiles,
    })
}
