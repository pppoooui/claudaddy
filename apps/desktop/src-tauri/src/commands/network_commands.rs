async fn fetch_subscription_once(
    url: &str,
    user_agent: &str,
    proxy: Option<reqwest::Proxy>,
) -> Result<String, String> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(18))
        .user_agent(user_agent)
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(p) = proxy {
        builder = builder.proxy(p);
    }
    let client = builder.build().map_err(|e| e.without_url().to_string())?;
    let resp = client
        .get(url)
        .header(reqwest::header::ACCEPT, "*/*")
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text()
        .await
        .map_err(|e| format!("读取订阅内容失败：{}", e.without_url()))
}

/// Clash Verge-compatible subscription fetcher:
/// - Tries standard Clash Verge / Mihomo User-Agents (`clash-verge/v2.2.3`, `clash.meta`, `ClashforWindows/0.20.39`).
/// - On ANY direct network/TLS/HTTP failure OR unparseable/empty body (e.g. Cloudflare/GFW block page),
///   automatically retries through the host system proxy (`detect_host_system_proxy`).
async fn fetch_and_parse_subscription_url(
    url: &str,
    allow_providers: bool,
) -> Result<(Vec<SubscriptionNodeItem>, Vec<String>), String> {
    let user_agents = ["clash-verge/v2.2.3", "clash.meta", "ClashforWindows/0.20.39"];
    let sys_proxy = detect_host_system_proxy().and_then(|spec| spec.to_reqwest_proxy().ok());
    let mut errors: Vec<String> = Vec::new();
    let mut all_warnings: Vec<String> = Vec::new();

    for ua in user_agents {
        let mut attempts: Vec<(&str, Option<reqwest::Proxy>)> = vec![("直连", None)];
        if let Some(proxy) = sys_proxy.clone() {
            attempts.push(("系统代理", Some(proxy)));
        }
        for (route_label, proxy) in attempts {
            match fetch_subscription_once(url, ua, proxy).await {
                Ok(body) => {
                    let report = parse_subscription_nodes_with_warnings(&body);
                    if !report.nodes.is_empty() {
                        return Ok((report.nodes, report.warnings));
                    }
                    all_warnings.extend(report.warnings);

                    if allow_providers {
                        let provider_urls = extract_clash_proxy_provider_urls(&body);
                        if !provider_urls.is_empty() {
                            let mut merged = Vec::new();
                            let mut merged_warnings = Vec::new();
                            for p_url in provider_urls.into_iter().take(4) {
                                if let Ok((p_nodes, p_warns)) =
                                    Box::pin(fetch_and_parse_subscription_url(&p_url, false)).await
                                {
                                    merged.extend(p_nodes);
                                    merged_warnings.extend(p_warns);
                                }
                            }
                            if !merged.is_empty() {
                                return Ok((merged, merged_warnings));
                            }
                        }
                    }

                    errors.push(format!("{ua}({route_label}) 返回内容未包含可解析节点"));
                }
                Err(err) => {
                    errors.push(format!("{ua}({route_label}): {err}"));
                }
            }
        }
    }

    if !all_warnings.is_empty() {
        return Err(format!(
            "订阅已获取但节点被跳过：{}",
            all_warnings.into_iter().take(3).collect::<Vec<_>>().join("；")
        ));
    }
    let summary = errors.into_iter().take(3).collect::<Vec<_>>().join("；");
    Err(format!(
        "订阅拉取或解析失败（{}）{}",
        summary,
        if sys_proxy.is_none() {
            "；如机场域名需代理访问，请先开启系统代理或直接粘贴 Clash YAML / 节点内容"
        } else {
            ""
        }
    ))
}

#[tauri::command]
async fn parse_proxy_subscription(
    content_or_url: String,
) -> Result<Vec<SubscriptionNodeItem>, String> {
    let trimmed = content_or_url.trim();
    if trimmed.is_empty() {
        return Err("请粘贴订阅链接、Clash YAML 配置或多条节点链接".into());
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let (nodes, _warnings) = fetch_and_parse_subscription_url(trimmed, true).await?;
        return Ok(nodes);
    }

    let report = parse_subscription_nodes_with_warnings(trimmed);
    if report.nodes.is_empty() {
        if !report.warnings.is_empty() {
            return Err(format!(
                "未能解析出可用节点：{}",
                report.warnings.into_iter().take(3).collect::<Vec<_>>().join("；")
            ));
        }
        return Err("未能解析出可用节点（支持 Clash YAML proxies、Base64 订阅，或 vless/vmess/trojan/ss/hysteria2/anytls/tuic 链接）".into());
    }
    Ok(report.nodes)
}

#[tauri::command]
async fn save_static_proxy_settings(
    state: State<'_, AppState>,
    input: StaticProxySettingsInput,
) -> Result<ProfileView, String> {
    if !input.enabled && !input.kill_switch && !input.direct_confirmed {
        return Err("切换到「本机网络直连」前请先完成两次确认".into());
    }

    let _operation = state.lock_proxy(&input.profile_id).await;
    let mut profile = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;

    if (!input.enabled || !input.kill_switch)
        && state.store.paths().profile_vm_dir(&profile.id).join("official-display").exists()
        && state.vm_backend.host_agent_endpoint(&profile.id).await.is_some() {
        return Err("此 VM 已使用官方桌面，请先停止 VM 再关闭代理或断线阻断".into());
    }
    profile.static_proxy.enabled = input.enabled;
    profile.static_proxy.kill_switch = input.kill_switch;

    if let Some(raw) = input.raw_spec {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            validate_any_proxy_spec(trimmed).map_err(|e| e.to_string())?;
        }
        match keychain::set_secret(&profile.id, "static_proxy_spec", trimmed) {
            Ok(_) => profile.static_proxy.raw_spec = None,
            Err(e) => return Err(format!("系统凭据存储失败：{e}")),
        }
        // Clear stale exit telemetry whenever the proxy node/spec changes
        profile.static_proxy.last_exit_ip = None;
        profile.static_proxy.last_country_code = None;
        profile.static_proxy.last_timezone = None;
        profile.static_proxy.last_ip_isp = None;
        profile.static_proxy.last_ip_is_isp = None;
    }

    // Start/validate sing-box bridge BEFORE updating running proxies so bad nodes fail fast with a clear error
    let effective_profile = state.resolve_runtime_profile(profile.clone()).await?;

    state
        .store
        .save_profile(&mut profile)
        .map_err(|e| e.to_string())?;
    state
        .vm_backend
        .update_static_proxy(&profile.id, effective_profile.static_proxy)
        .await;
    state.restart_proxy_locked(&profile.id).await?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn probe_profile_proxy(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProxyProbeResult, String> {
    let (tested, effective) = {
        let _operation = state.lock_proxy(&profile_id).await;
        let raw = state.store.load_profile(&profile_id).map_err(|e| e.to_string())?;
        let tested = state.hydrate_profile_secrets(raw).static_proxy;
        let vm_dir = state.store.paths().profile_vm_dir(&profile_id);
        let effective = state.singbox.ensure_effective_proxy(&profile_id, &vm_dir, &tested).await?;
        (tested, effective)
    };
    let res = probe_static_proxy(&effective, None, Duration::from_secs(12)).await;

    if res.ok {
        let _operation = state.lock_proxy(&profile_id).await;
        state.store.update_profile(&profile_id, |raw| {
            let current = state.hydrate_profile_secrets(raw.clone()).static_proxy;
            merge_probe_result(&mut raw.static_proxy, &current, &tested, &res)
        }).map_err(|e| e.to_string())?;
    }
    Ok(res)
}

fn merge_probe_result(
    stored: &mut claudaddy_core::StaticProxyConfig,
    current: &claudaddy_core::StaticProxyConfig,
    tested: &claudaddy_core::StaticProxyConfig,
    result: &ProxyProbeResult,
) -> Result<(), claudaddy_core::CoreError> {
    if current.enabled != tested.enabled || current.kill_switch != tested.kill_switch
        || current.raw_spec != tested.raw_spec || current.expected_country != tested.expected_country
    {
        return Err(std::io::Error::other("测速期间代理配置已更改，请重新测速").into());
    }
    stored.last_exit_ip = result.exit_ip.clone();
    stored.last_country_code = result.country_code.clone();
    stored.last_timezone = result.timezone.clone();
    stored.last_ip_isp = result.isp.clone().or_else(|| result.org.clone());
    stored.last_ip_is_isp = result.is_isp;
    Ok(())
}

#[tauri::command]
async fn add_project_dir(
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    let path = PathBuf::from(dir_path);
    if !path.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", path.display()));
    }
    let canonical = std::fs::canonicalize(&path)
        .unwrap_or(path)
        .display()
        .to_string();

    let profile = state
        .store
        .update_profile(&profile_id, |p| {
            if !p.vm.shared_dirs.contains(&canonical) {
                p.vm.shared_dirs.push(canonical);
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn remove_project_dir(
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    let profile = state
        .store
        .update_profile(&profile_id, |p| {
            p.vm.shared_dirs.retain(|dir| dir != &dir_path);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn start_proxy(state: State<'_, AppState>, profile_id: String) -> Result<String, String> {
    state.ensure_proxy_started(&profile_id).await
}

#[tauri::command]
async fn stop_proxy(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    let _operation = state.lock_proxy(&profile_id).await;
    let old = state.proxies.lock().await.remove(&profile_id);
    if let Some(old) = old {
        old.shutdown().await;
    }
    Ok(())
}

#[tauri::command]
async fn get_profile_runtime_status(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<ProfileRuntimeStatus, String> {
    let profile = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;

    let (proxy_running, proxy_url, mode, cache, metrics) = {
        let running = state
            .proxies
            .lock()
            .await
            .get(&profile_id)
            .map(|p| (p.base_url(), p.state.clone()));
        if let Some((url, proxy)) = running {
            let mode = proxy.mode().await;
            let cache = proxy.engine().cache().stats().unwrap_or_default();
            let metrics = proxy.engine().metrics().snapshot();
            (true, url, mode, cache, metrics)
        } else {
            let cache = ProfileCache::open(
                &profile.id,
                &state.store.paths().profile_cache_path(&profile.id),
            )
            .ok()
            .and_then(|c| c.stats().ok())
            .unwrap_or_default();
            (
                false,
                profile.local_base_url(),
                profile.translation.mode,
                cache,
                EngineMetricsSnapshot::default(),
            )
        }
    };

    let mut vm = state
        .vm_backend
        .status(&profile_id)
        .await
        .map_err(|e| e.to_string())?;

    let agent_ep = state.vm_backend.host_agent_endpoint(&profile_id).await;
    let cdp_fut = async {
        if let Some(cdp_port) = vm.chromium_cdp_port {
            probe_chromium_cdp(&format!("http://127.0.0.1:{cdp_port}")).await
        } else {
            ChromiumStatus {
                available: false,
                cdp_endpoint: "待启动隔离 VM".into(),
                browser_version: None,
                tabs: Vec::new(),
                error: Some("VM 未运行".into()),
            }
        }
    };
    let metrics_fut = async {
        if let Some((agent_port, token)) = agent_ep {
            vm_agent::get_json(agent_port, &token, "/v1/metrics", Duration::from_secs(2))
                .await
                .ok()
        } else {
            None
        }
    };
    let (chromium, metrics_val) = tokio::join!(cdp_fut, metrics_fut);

    if let Some(m) = metrics_val {
        if let Some(cpu) = m.get("cpu_percent").and_then(|v| v.as_f64()) {
            vm.cpu_percent = Some(cpu as f32);
        }
        if let Some(used) = m.get("memory_used_mb").and_then(|v| v.as_u64()) {
            vm.memory_used_mb = Some(used);
        }
        if let Some(total) = m.get("memory_total_mb").and_then(|v| v.as_u64())
            && total > 0
        {
            vm.memory_limit_mb = Some(total);
        }
        if let Some(vcpus) = m.get("vcpu_count").and_then(|v| v.as_u64())
            && vcpus > 0
        {
            vm.vcpu_count = Some(vcpus as u32);
        }
    }
    if vm.memory_limit_mb.is_none() {
        vm.memory_limit_mb = Some(profile.vm.memory_mb);
    }
    if vm.vcpu_count.is_none() {
        vm.vcpu_count = Some(profile.vm.cpus);
    }

    let guest_mcp_preview =
        build_guest_mcp_config("http://127.0.0.1:9222", profile.vm.apple_bridge_enabled);

    let active = state.vm_backend.active_mounts(&profile_id).await;
    let mounts_pending_restart = mounts_pending_restart(active.as_deref(), &profile.vm.resolved_project_mounts());
    Ok(ProfileRuntimeStatus {
        mounts_pending_restart,
        profile_id,
        proxy_running,
        proxy_url,
        mode,
        cache,
        metrics,
        vm,
        chromium,
        guest_mcp_preview,
    })
}

fn mounts_pending_restart(
    active: Option<&[claudaddy_core::ResolvedProjectMount]>,
    configured: &[claudaddy_core::ResolvedProjectMount],
) -> bool {
    active.is_some_and(|mounted| mounted != configured)
}
