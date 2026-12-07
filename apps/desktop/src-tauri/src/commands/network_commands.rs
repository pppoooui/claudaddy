#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedSubscriptionCatalog {
    pub has_saved_url: bool,
    pub source_url_preview: Option<String>,
    pub updated_at_ms: Option<i64>,
    pub nodes: Vec<SubscriptionNodeItem>,
}

fn shared_subscription_path(state: &AppState) -> std::path::PathBuf {
    state.store.paths().data_dir().join("shared_subscription_nodes.json")
}

fn redact_subscription_url(url: &str) -> String {
    if let Ok(mut parsed) = reqwest::Url::parse(url) {
        if parsed.query().is_some() {
            let masked: Vec<(String, String)> = parsed
                .query_pairs()
                .map(|(k, v)| {
                    let kl = k.to_ascii_lowercase();
                    if kl.contains("token") || kl.contains("key") || kl.contains("pass") || kl.contains("auth") {
                        (k.into_owned(), "****".to_string())
                    } else {
                        (k.into_owned(), v.into_owned())
                    }
                })
                .collect();
            parsed.query_pairs_mut().clear().extend_pairs(masked);
        }
        parsed.to_string()
    } else {
        url.chars().take(48).collect()
    }
}

fn load_saved_subscription_catalog(state: &AppState) -> SavedSubscriptionCatalog {
    let path = shared_subscription_path(state);
    let mut catalog: SavedSubscriptionCatalog = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let saved_url = keychain::get_secret("_shared", "subscription_url")
        .filter(|s| !s.trim().is_empty());
    catalog.has_saved_url = saved_url.is_some();
    if catalog.source_url_preview.is_none()
        && let Some(u) = saved_url.as_deref()
    {
        catalog.source_url_preview = Some(redact_subscription_url(u));
    }
    catalog
}

fn save_subscription_catalog(
    state: &AppState,
    source_url: Option<&str>,
    nodes: Vec<SubscriptionNodeItem>,
) -> Result<SavedSubscriptionCatalog, String> {
    if let Some(url) = source_url {
        let _ = keychain::set_secret("_shared", "subscription_url", url);
    }
    let existing = load_saved_subscription_catalog(state);
    let preview = source_url
        .map(redact_subscription_url)
        .or(existing.source_url_preview);
    let has_saved_url = source_url.is_some() || existing.has_saved_url;
    let catalog = SavedSubscriptionCatalog {
        has_saved_url,
        source_url_preview: preview,
        updated_at_ms: Some(chrono::Utc::now().timestamp_millis()),
        nodes,
    };
    let path = shared_subscription_path(state);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = serde_json::to_string(&catalog).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("保存订阅缓存失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(catalog)
}

fn parse_user_fetch_proxy(raw: &str) -> Result<reqwest::Proxy, String> {
    let trimmed = raw.trim();
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else if let Some(port_str) = trimmed.strip_prefix(':') {
        format!("http://127.0.0.1:{port_str}")
    } else if trimmed.chars().all(|c| c.is_ascii_digit()) {
        format!("http://127.0.0.1:{trimmed}")
    } else {
        format!("http://{trimmed}")
    };
    reqwest::Proxy::all(&normalized)
        .map_err(|e| format!("自定义拉取代理格式无效（{normalized}）：{e}"))
}

/// Layer 2: Dynamically extract `mixed-port` / `port` / `socks-port` from local
/// Clash Verge Rev / Mihomo / ClashX YAML config files on the host.
fn discover_clash_config_ports() -> Vec<(u16, &'static str)> {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
        return Vec::new();
    };
    let candidates = [
        home.join("Library/Application Support/io.github.clash-verge-rev.clash-verge-rev/clash-verge.yaml"),
        home.join("Library/Application Support/io.github.clash-verge-rev.clash-verge-rev/config.yaml"),
        home.join(".config/mihomo/config.yaml"),
        home.join(".config/clash/config.yaml"),
        home.join(".config/clash-verge/clash-verge.yaml"),
    ];
    let mut found: Vec<(u16, &'static str)> = Vec::new();
    let mut seen_ports = std::collections::HashSet::new();

    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in raw.lines().take(200) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (key, scheme) = if let Some(rest) = trimmed.strip_prefix("mixed-port:") {
                (rest, "http")
            } else if let Some(rest) = trimmed.strip_prefix("port:") {
                (rest, "http")
            } else if let Some(rest) = trimmed.strip_prefix("socks-port:") {
                (rest, "socks5h")
            } else {
                continue;
            };
            let val = key
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['"', '\'']);
            if let Ok(port) = val.parse::<u16>()
                && port > 0
                && seen_ports.insert(port)
            {
                found.push((port, scheme));
            }
        }
    }
    found
}

/// 4-layer progressive local proxy discovery (HOST subscription fetching ONLY — never enters any VM):
/// 1. User-specified custom fetch proxy (if provided)
/// 2. macOS system proxy (`scutil --proxy`) & env vars (`ALL_PROXY`/`HTTPS_PROXY`/`HTTP_PROXY`)
/// 3. Dynamically parsed Clash Verge Rev / Mihomo / ClashX YAML ports (`mixed-port`/`port`/`socks-port`)
/// 4. Concurrent fast probe of common loopback proxy ports (`7897`, `7890`, `7891`, `10808`, `10809`, `1080`, `6152`, `6153`, `20171`)
async fn detect_subscription_fetch_proxies(
    custom_proxy: Option<&str>,
) -> Result<Vec<(String, reqwest::Proxy)>, String> {
    let mut routes: Vec<(String, reqwest::Proxy)> = Vec::new();

    // Layer 4 (highest priority when explicitly set by user): custom fetch proxy
    if let Some(raw) = custom_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let p = parse_user_fetch_proxy(raw)?;
        routes.push((format!("自定义代理({raw})"), p));
    }

    // Layer 1: macOS system proxy / env vars
    if let Some(spec) = detect_host_system_proxy()
        && let Ok(p) = spec.to_reqwest_proxy()
    {
        routes.push(("系统代理".into(), p));
    }

    // Layer 2 & 3: Clash config ports + common local proxy ports, probed concurrently (<=160ms)
    let mut candidate_ports: Vec<(u16, &'static str, &'static str)> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for (port, scheme) in discover_clash_config_ports() {
        if seen.insert(port) {
            candidate_ports.push((port, scheme, "Clash配置"));
        }
    }
    let common_ports: &[(u16, &str)] = &[
        (7897, "http"),
        (7890, "http"),
        (10809, "http"),
        (10808, "socks5h"),
        (7891, "socks5h"),
        (1080, "socks5h"),
        (6152, "http"),
        (6153, "socks5h"),
        (20171, "http"),
    ];
    for &(port, scheme) in common_ports {
        if seen.insert(port) {
            candidate_ports.push((port, scheme, "本机端口"));
        }
    }

    let probes = candidate_ports.into_iter().map(|(port, scheme, src)| async move {
        let addr = format!("127.0.0.1:{port}");
        let open = tokio::time::timeout(
            Duration::from_millis(160),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        .is_ok_and(|r| r.is_ok());
        (open, port, scheme, src)
    });
    for (open, port, scheme, src) in futures_util::future::join_all(probes).await {
        if open
            && let Ok(p) = reqwest::Proxy::all(format!("{scheme}://127.0.0.1:{port}"))
        {
            routes.push((format!("{src}:{port}"), p));
        }
    }

    // Keep at most 4 proxy routes so worst-case retries stay snappy
    routes.truncate(4);
    Ok(routes)
}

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

fn body_diagnostic_hint(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "响应为空(0B)".into();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("<html") || lower.contains("<!doctype") || lower.contains("cloudflare") {
        return format!("返回了网页/拦截页({}B)", trimmed.len());
    }
    let snippet: String = trimmed
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(56)
        .collect();
    format!("{}B 开头「{}」", trimmed.len(), snippet)
}

/// Clash Verge-compatible subscription fetcher:
/// - Tries standard Clash Verge / Mihomo User-Agents (`clash-verge/v2.2.3`, `clash.meta`, `mihomo/1.19.0`, `ClashforWindows/0.20.39`).
/// - Automatically handles gzip/brotli/deflate and 4-layer host proxy discovery (custom / system / Clash YAML / common ports).
/// - For V2Board URLs lacking `flag=`, also tries `&flag=clash` when the bare URL yields no nodes.
async fn fetch_and_parse_subscription_url(
    url: &str,
    allow_providers: bool,
    custom_proxy: Option<&str>,
) -> Result<(Vec<SubscriptionNodeItem>, Vec<String>), String> {
    let clean_url: String = url.chars().filter(|c| !c.is_whitespace()).collect();
    let mut candidate_urls = vec![clean_url.clone()];
    if clean_url.contains("/subscribe")
        && !clean_url.to_ascii_lowercase().contains("flag=")
    {
        let sep = if clean_url.contains('?') { '&' } else { '?' };
        candidate_urls.push(format!("{clean_url}{sep}flag=clash"));
    }

    let user_agents = ["clash-verge/v2.2.3", "clash.meta", "mihomo/1.19.0", "ClashforWindows/0.20.39"];
    let proxy_routes = detect_subscription_fetch_proxies(custom_proxy).await?;
    let has_custom = custom_proxy.map(str::trim).is_some_and(|s| !s.is_empty());
    let mut errors: Vec<String> = Vec::new();
    let mut all_warnings: Vec<String> = Vec::new();

    for target_url in &candidate_urls {
        for ua in user_agents {
            let mut attempts: Vec<(String, Option<reqwest::Proxy>)> = Vec::new();
            if has_custom {
                for (label, proxy) in &proxy_routes {
                    attempts.push((label.clone(), Some(proxy.clone())));
                }
                attempts.push(("直连".into(), None));
            } else {
                attempts.push(("直连".into(), None));
                for (label, proxy) in &proxy_routes {
                    attempts.push((label.clone(), Some(proxy.clone())));
                }
            }
            for (route_label, proxy) in attempts {
                match fetch_subscription_once(target_url, ua, proxy).await {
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
                                        Box::pin(fetch_and_parse_subscription_url(&p_url, false, custom_proxy)).await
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

                        errors.push(format!(
                            "{ua}({route_label}) 无有效节点({})",
                            body_diagnostic_hint(&body)
                        ));
                    }
                    Err(err) => {
                        errors.push(format!("{ua}({route_label}): {err}"));
                    }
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
        if proxy_routes.is_empty() {
            "；未检测到本机代理，可在下方填写自定义拉取代理（如 http://127.0.0.1:10809）或直接粘贴 Clash YAML"
        } else {
            ""
        }
    ))
}

#[tauri::command]
async fn get_saved_subscription(
    state: State<'_, AppState>,
) -> Result<SavedSubscriptionCatalog, String> {
    Ok(load_saved_subscription_catalog(&state))
}

#[tauri::command]
async fn clear_saved_subscription(
    state: State<'_, AppState>,
) -> Result<SavedSubscriptionCatalog, String> {
    let _ = keychain::set_secret("_shared", "subscription_url", "");
    let path = shared_subscription_path(&state);
    let _ = std::fs::remove_file(&path);
    Ok(SavedSubscriptionCatalog::default())
}

#[tauri::command]
async fn parse_proxy_subscription(
    state: State<'_, AppState>,
    content_or_url: Option<String>,
    use_saved_url: Option<bool>,
    fetch_proxy: Option<String>,
) -> Result<SavedSubscriptionCatalog, String> {
    let raw_input = if use_saved_url.unwrap_or(false) {
        keychain::get_secret("_shared", "subscription_url")
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "尚未保存订阅链接，请先粘贴一次订阅 URL".to_string())?
    } else {
        content_or_url.unwrap_or_default()
    };

    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err("请粘贴订阅链接、Clash YAML 配置或多条节点链接".into());
    }

    let compact_single_line: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let is_url = (compact_single_line.starts_with("http://")
        || compact_single_line.starts_with("https://"))
        && !trimmed.contains("proxies:")
        && !trimmed.contains("://\n");

    if is_url {
        let (nodes, _warnings) = fetch_and_parse_subscription_url(
            &compact_single_line,
            true,
            fetch_proxy.as_deref(),
        )
        .await?;
        return save_subscription_catalog(&state, Some(&compact_single_line), nodes);
    }

    let report = parse_subscription_nodes_with_warnings(trimmed);
    if report.nodes.is_empty() {
        if !report.warnings.is_empty() {
            return Err(format!(
                "未能解析出可用节点：{}",
                report.warnings.into_iter().take(3).collect::<Vec<_>>().join("；")
            ));
        }
        return Err("未能解析出可用节点（支持 Clash YAML proxies、Base64 订阅、sing-box JSON，或 vless/vmess/trojan/ss/hysteria2/anytls/tuic 链接）".into());
    }
    save_subscription_catalog(&state, None, report.nodes)
}

#[tauri::command]
async fn save_static_proxy_settings(
    app: AppHandle,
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
    let mode_changed = profile.static_proxy.enabled != input.enabled
        || profile.static_proxy.kill_switch != input.kill_switch;
    profile.static_proxy.enabled = input.enabled;
    profile.static_proxy.kill_switch = input.kill_switch;

    let mut telemetry_invalidated = mode_changed;
    if let Some(raw) = input.raw_spec {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            validate_any_proxy_spec(trimmed).map_err(|e| e.to_string())?;
        }
        match keychain::set_secret(&profile.id, "static_proxy_spec", trimmed) {
            Ok(_) => profile.static_proxy.raw_spec = None,
            Err(e) => return Err(format!("系统凭据存储失败：{e}")),
        }
        telemetry_invalidated = true;
    }
    if telemetry_invalidated {
        // Clear stale exit telemetry whenever proxy mode or node changes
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
    let _ = app.emit("profile-updated", &profile.id);
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn probe_profile_proxy(
    app: AppHandle,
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
        state
            .vm_backend
            .update_exit_ip(&profile_id, res.exit_ip.clone())
            .await;
        let _ = app.emit("profile-updated", &profile_id);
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
    if vm.state == VmState::Running {
        vm.exit_ip = profile.static_proxy.last_exit_ip.clone();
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
