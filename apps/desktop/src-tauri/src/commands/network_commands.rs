const MAX_SUBSCRIPTION_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_SUBSCRIPTION_FETCH_ATTEMPTS: usize = 6;
const SUBSCRIPTION_FETCH_PROXY_SCOPE: &str = "__global__";
const SUBSCRIPTION_FETCH_PROXY_FIELD: &str = "subscription_fetch_proxy";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicSubscriptionNodeItem {
    pub node_id: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub redacted_preview: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedSubscriptionCatalog {
    pub has_saved_url: bool,
    pub source_url_preview: Option<String>,
    pub has_saved_fetch_proxy: bool,
    pub fetch_proxy_preview: Option<String>,
    pub updated_at_ms: Option<i64>,
    pub nodes: Vec<PublicSubscriptionNodeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSubscriptionNode {
    #[serde(default)]
    node_id: String,
    name: String,
    protocol: String,
    server: String,
    port: u16,
    raw_uri: String,
    #[serde(default)]
    redacted_preview: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredSubscriptionCatalog {
    #[serde(default)]
    has_saved_url: bool,
    source_url_preview: Option<String>,
    updated_at_ms: Option<i64>,
    #[serde(default)]
    nodes: Vec<StoredSubscriptionNode>,
}

fn compute_subscription_node_id(raw_uri: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(raw_uri.as_bytes());
    hex::encode(&digest[..8])
}

impl StoredSubscriptionNode {
    fn from_gateway_item(item: SubscriptionNodeItem) -> Self {
        let node_id = compute_subscription_node_id(&item.raw_uri);
        let redacted_preview = if item.redacted_preview.trim().is_empty() {
            validate_any_proxy_spec(&item.raw_uri).unwrap_or_else(|_| {
                format!(
                    "{}://{}:{}",
                    item.protocol.to_ascii_lowercase(),
                    item.server,
                    item.port
                )
            })
        } else {
            item.redacted_preview
        };
        Self {
            node_id,
            name: item.name,
            protocol: item.protocol,
            server: item.server,
            port: item.port,
            raw_uri: item.raw_uri,
            redacted_preview,
        }
    }

    fn effective_node_id(&self) -> String {
        if self.node_id.trim().is_empty() {
            compute_subscription_node_id(&self.raw_uri)
        } else {
            self.node_id.clone()
        }
    }

    fn to_public(&self) -> PublicSubscriptionNodeItem {
        let redacted_preview = if self.redacted_preview.trim().is_empty() {
            validate_any_proxy_spec(&self.raw_uri).unwrap_or_else(|_| {
                format!(
                    "{}://{}:{}",
                    self.protocol.to_ascii_lowercase(),
                    self.server,
                    self.port
                )
            })
        } else {
            self.redacted_preview.clone()
        };
        PublicSubscriptionNodeItem {
            node_id: self.effective_node_id(),
            name: self.name.clone(),
            protocol: self.protocol.clone(),
            server: self.server.clone(),
            port: self.port,
            redacted_preview,
        }
    }
}

fn shared_subscription_path(state: &AppState) -> std::path::PathBuf {
    state.store.paths().data_dir().join("shared_subscription_nodes.json")
}

fn looks_like_token_segment(seg: &str) -> bool {
    let trimmed = seg.trim();
    if trimmed.len() >= 16
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '=' | '~'))
    {
        let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
        let has_alpha = trimmed.chars().any(|c| c.is_ascii_alphabetic());
        if (has_digit && has_alpha) || trimmed.len() >= 24 {
            return true;
        }
    }
    false
}

fn redact_subscription_url(url: &str) -> String {
    if let Ok(mut parsed) = reqwest::Url::parse(url) {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("****");
            let _ = parsed.set_password(None);
        }
        if let Some(segments) = parsed.path_segments() {
            let mut prev_sensitive = false;
            let mut rebuilt: Vec<String> = Vec::new();
            let mut changed = false;
            for seg in segments {
                let lower = seg.to_ascii_lowercase();
                let is_secret = looks_like_token_segment(seg)
                    || (prev_sensitive && seg.len() >= 8);
                if is_secret {
                    rebuilt.push("****".to_string());
                    changed = true;
                } else {
                    rebuilt.push(seg.to_string());
                }
                prev_sensitive = matches!(
                    lower.as_str(),
                    "token" | "sub" | "subscribe" | "link" | "key" | "api" | "auth" | "s"
                );
            }
            if changed {
                let new_path = format!("/{}", rebuilt.join("/"));
                parsed.set_path(&new_path);
            }
        }
        if parsed.query().is_some() {
            let masked: Vec<(String, String)> = parsed
                .query_pairs()
                .map(|(k, v)| {
                    let kl = k.to_ascii_lowercase();
                    if kl.contains("token")
                        || kl.contains("key")
                        || kl.contains("pass")
                        || kl.contains("auth")
                        || kl.contains("secret")
                        || kl.contains("sig")
                        || kl.contains("pwd")
                        || kl.contains("uuid")
                        || kl.contains("code")
                        || looks_like_token_segment(&v)
                    {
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
        redact_secret(url)
    }
}

fn normalize_user_fetch_proxy(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        trimmed.to_string()
    } else if let Some(port_str) = trimmed.strip_prefix(':') {
        format!("http://127.0.0.1:{port_str}")
    } else if trimmed.chars().all(|c| c.is_ascii_digit()) {
        format!("http://127.0.0.1:{trimmed}")
    } else {
        format!("http://{trimmed}")
    }
}

fn redact_fetch_proxy(raw: &str) -> String {
    let normalized = normalize_user_fetch_proxy(raw);
    if let Ok(mut parsed) = reqwest::Url::parse(&normalized) {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("****");
            let _ = parsed.set_password(None);
        }
        parsed.to_string()
    } else {
        redact_secret(raw)
    }
}

fn write_private_atomic_json(path: &Path, json: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建订阅缓存目录失败：{e}"))?;
    }
    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("subscription"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp_path)
        .map_err(|e| format!("创建订阅缓存临时文件失败：{e}"))?;
    if let Err(e) = file.write_all(json.as_bytes()).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("写入订阅缓存失败：{e}"));
    }
    drop(file);
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("替换订阅缓存失败：{e}")
    })?;
    Ok(())
}

fn load_stored_subscription_catalog(state: &AppState) -> StoredSubscriptionCatalog {
    let path = shared_subscription_path(state);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn load_saved_subscription_catalog(state: &AppState) -> SavedSubscriptionCatalog {
    let stored = load_stored_subscription_catalog(state);
    let saved_url = keychain::get_secret("_shared", "subscription_url")
        .filter(|s| !s.trim().is_empty());
    let source_url_preview = stored
        .source_url_preview
        .or_else(|| saved_url.as_deref().map(redact_subscription_url));
    let saved_fetch_proxy = keychain::get_secret(
        SUBSCRIPTION_FETCH_PROXY_SCOPE,
        SUBSCRIPTION_FETCH_PROXY_FIELD,
    )
    .filter(|s| !s.trim().is_empty());
    let fetch_proxy_preview = saved_fetch_proxy.as_deref().map(redact_fetch_proxy);

    SavedSubscriptionCatalog {
        has_saved_url: saved_url.is_some(),
        source_url_preview,
        has_saved_fetch_proxy: saved_fetch_proxy.is_some(),
        fetch_proxy_preview,
        updated_at_ms: stored.updated_at_ms,
        nodes: stored.nodes.iter().map(StoredSubscriptionNode::to_public).collect(),
    }
}

fn resolve_subscription_node_uri(state: &AppState, node_id: &str) -> Result<String, String> {
    let wanted = node_id.trim();
    if wanted.is_empty() {
        return Err("无效的订阅节点 ID".into());
    }
    let stored = load_stored_subscription_catalog(state);
    stored
        .nodes
        .iter()
        .find(|n| n.effective_node_id() == wanted)
        .map(|n| n.raw_uri.clone())
        .ok_or_else(|| "未在本地订阅目录中找到所选节点，请重新拉取订阅后再试".to_string())
}

fn save_subscription_catalog(
    state: &AppState,
    source_url: Option<&str>,
    nodes: Vec<SubscriptionNodeItem>,
) -> Result<SavedSubscriptionCatalog, String> {
    if let Some(url) = source_url {
        keychain::set_secret("_shared", "subscription_url", url)
            .map_err(|e| format!("保存订阅链接到系统钥匙串失败：{e}"))?;
    }
    let existing = load_stored_subscription_catalog(state);
    let existing_has_url = keychain::get_secret("_shared", "subscription_url")
        .filter(|s| !s.trim().is_empty())
        .is_some();
    let preview = source_url
        .map(redact_subscription_url)
        .or(existing.source_url_preview);
    let has_saved_url = source_url.is_some() || existing_has_url;
    let stored_nodes: Vec<StoredSubscriptionNode> = nodes
        .into_iter()
        .map(StoredSubscriptionNode::from_gateway_item)
        .collect();
    let stored = StoredSubscriptionCatalog {
        has_saved_url,
        source_url_preview: preview.clone(),
        updated_at_ms: Some(chrono::Utc::now().timestamp_millis()),
        nodes: stored_nodes,
    };
    let path = shared_subscription_path(state);
    let json = serde_json::to_string(&stored).map_err(|e| e.to_string())?;
    write_private_atomic_json(&path, &json)?;

    let saved_fetch_proxy = keychain::get_secret(
        SUBSCRIPTION_FETCH_PROXY_SCOPE,
        SUBSCRIPTION_FETCH_PROXY_FIELD,
    )
    .filter(|s| !s.trim().is_empty());
    Ok(SavedSubscriptionCatalog {
        has_saved_url: stored.has_saved_url,
        source_url_preview: stored.source_url_preview,
        has_saved_fetch_proxy: saved_fetch_proxy.is_some(),
        fetch_proxy_preview: saved_fetch_proxy.as_deref().map(redact_fetch_proxy),
        updated_at_ms: stored.updated_at_ms,
        nodes: stored.nodes.iter().map(StoredSubscriptionNode::to_public).collect(),
    })
}

fn parse_user_fetch_proxy(raw: &str) -> Result<reqwest::Proxy, String> {
    let normalized = normalize_user_fetch_proxy(raw);
    let preview = redact_fetch_proxy(raw);
    reqwest::Proxy::all(&normalized)
        .map_err(|e| format!("自定义拉取代理格式无效（{preview}）：{e}"))
}

fn validate_subscription_https_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|e| format!("订阅链接格式无效：{e}"))?;
    if parsed.scheme() != "https" {
        return Err("出于安全策略，订阅链接仅允许使用 HTTPS（https://）".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "订阅链接缺少主机名".to_string())?;
    let clean_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("安全拦截：订阅链接禁止指向回环、内网或保留 IP 地址".into());
        }
    } else if !validate_public_hostname(clean_host) {
        return Err("安全拦截：订阅链接主机名不合法或指向本机/内网域".into());
    }
    Ok(parsed)
}

async fn ensure_subscription_dns_public(url: &reqwest::Url) -> Result<(), String> {
    let host = url
        .host_str()
        .ok_or_else(|| "订阅链接缺少主机名".to_string())?;
    let clean_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("安全拦截：订阅目标 IP 属于回环或内网地址".into());
        }
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("订阅域名解析失败：{e}"))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if is_blocked_ip(addr.ip()) {
            return Err("安全拦截：订阅域名解析到回环或内网地址，已阻止请求".into());
        }
    }
    if !saw_any {
        return Err("订阅域名未解析到有效公网地址".into());
    }
    Ok(())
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

    if let Some(raw) = custom_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let p = parse_user_fetch_proxy(raw)?;
        routes.push((format!("自定义代理({})", redact_fetch_proxy(raw)), p));
    }

    if let Some(spec) = detect_host_system_proxy()
        && let Ok(p) = spec.to_reqwest_proxy()
    {
        routes.push(("系统代理".into(), p));
    }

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

    routes.truncate(2);
    Ok(routes)
}

async fn fetch_subscription_once(
    url: &str,
    user_agent: &str,
    proxy: Option<reqwest::Proxy>,
) -> Result<String, String> {
    use futures_util::StreamExt;

    let parsed = validate_subscription_https_url(url)?;
    ensure_subscription_dns_public(&parsed).await?;

    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("订阅重定向次数过多");
        }
        match validate_subscription_https_url(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    });

    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(18))
        .user_agent(user_agent)
        .redirect(redirect_policy);
    if let Some(p) = proxy {
        builder = builder.proxy(p);
    }
    let client = builder.build().map_err(|e| e.without_url().to_string())?;
    let resp = client
        .get(parsed.as_str())
        .header(reqwest::header::ACCEPT, "*/*")
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;

    if resp.url().as_str() != parsed.as_str() {
        validate_subscription_https_url(resp.url().as_str())?;
        ensure_subscription_dns_public(resp.url()).await?;
    }

    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    if let Some(cl) = resp.content_length()
        && cl > MAX_SUBSCRIPTION_BODY_BYTES as u64
    {
        return Err(format!(
            "订阅响应体超过 8 MiB 上限（声明 {cl} 字节），已拒绝读取"
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("读取订阅内容失败：{}", e.without_url()))?;
        if buf.len().saturating_add(bytes.len()) > MAX_SUBSCRIPTION_BODY_BYTES {
            return Err("订阅响应体超过 8 MiB 上限，已中止读取".into());
        }
        buf.extend_from_slice(&bytes);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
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
    format!("内容无法识别为订阅格式({}B)", trimmed.len())
}

/// Clash Verge-compatible subscription fetcher with strict SSRF protection,
/// 8 MiB streaming body cap, and tight total request attempt budget (<= 6).
async fn fetch_and_parse_subscription_url_budgeted(
    url: &str,
    allow_providers: bool,
    custom_proxy: Option<&str>,
    remaining_attempts: &mut usize,
) -> Result<(Vec<SubscriptionNodeItem>, Vec<String>), String> {
    let clean_url: String = url.chars().filter(|c| !c.is_whitespace()).collect();
    validate_subscription_https_url(&clean_url)?;

    let mut candidate_urls = vec![clean_url.clone()];
    if clean_url.contains("/subscribe")
        && !clean_url.to_ascii_lowercase().contains("flag=")
    {
        let sep = if clean_url.contains('?') { '&' } else { '?' };
        candidate_urls.push(format!("{clean_url}{sep}flag=clash"));
    }

    let user_agents = ["clash-verge/v2.2.3", "mihomo/1.19.0"];
    let proxy_routes = detect_subscription_fetch_proxies(custom_proxy).await?;
    let has_custom = custom_proxy.map(str::trim).is_some_and(|s| !s.is_empty());
    let mut errors: Vec<String> = Vec::new();
    let mut all_warnings: Vec<String> = Vec::new();

    let mut routes: Vec<(String, Option<reqwest::Proxy>)> = Vec::new();
    if has_custom {
        for (label, proxy) in &proxy_routes {
            routes.push((label.clone(), Some(proxy.clone())));
        }
        routes.push(("直连".into(), None));
    } else {
        routes.push(("直连".into(), None));
        for (label, proxy) in &proxy_routes {
            routes.push((label.clone(), Some(proxy.clone())));
        }
    }

    'outer: for target_url in &candidate_urls {
        for ua in user_agents {
            for (route_label, proxy) in &routes {
                if *remaining_attempts == 0 {
                    break 'outer;
                }
                *remaining_attempts -= 1;

                match fetch_subscription_once(target_url, ua, proxy.clone()).await {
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
                                for p_url in provider_urls.into_iter().take(2) {
                                    if *remaining_attempts == 0 {
                                        break;
                                    }
                                    if validate_subscription_https_url(&p_url).is_err() {
                                        continue;
                                    }
                                    if let Ok((p_nodes, p_warns)) = Box::pin(
                                        fetch_and_parse_subscription_url_budgeted(
                                            &p_url,
                                            false,
                                            custom_proxy,
                                            remaining_attempts,
                                        ),
                                    )
                                    .await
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

async fn fetch_and_parse_subscription_url(
    url: &str,
    allow_providers: bool,
    custom_proxy: Option<&str>,
) -> Result<(Vec<SubscriptionNodeItem>, Vec<String>), String> {
    let mut budget = MAX_SUBSCRIPTION_FETCH_ATTEMPTS;
    fetch_and_parse_subscription_url_budgeted(url, allow_providers, custom_proxy, &mut budget).await
}

#[tauri::command]
async fn get_saved_subscription(
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<SavedSubscriptionCatalog, String> {
    require_main_or_workspace(&window)?;
    Ok(load_saved_subscription_catalog(&state))
}

#[tauri::command]
async fn clear_saved_subscription(
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<SavedSubscriptionCatalog, String> {
    require_main_or_workspace(&window)?;
    keychain::delete_secret("_shared", "subscription_url")
        .map_err(|e| format!("清除订阅链接失败：{e}"))?;
    let path = shared_subscription_path(&state);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除订阅缓存失败：{e}"))?;
    }
    Ok(load_saved_subscription_catalog(&state))
}

#[tauri::command]
async fn clear_subscription_fetch_proxy(window: tauri::Window) -> Result<(), String> {
    require_main_or_workspace(&window)?;
    keychain::delete_secret(
        SUBSCRIPTION_FETCH_PROXY_SCOPE,
        SUBSCRIPTION_FETCH_PROXY_FIELD,
    )
    .map_err(|e| format!("清除已存拉取代理失败：{e}"))
}

#[tauri::command]
async fn parse_proxy_subscription(
    window: tauri::Window,
    state: State<'_, AppState>,
    content_or_url: Option<String>,
    use_saved_url: Option<bool>,
    fetch_proxy: Option<String>,
    use_saved_fetch_proxy: Option<bool>,
) -> Result<SavedSubscriptionCatalog, String> {
    require_main_or_workspace(&window)?;

    let effective_fetch_proxy = if let Some(raw_proxy) = fetch_proxy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parse_user_fetch_proxy(raw_proxy)?;
        keychain::set_secret(
            SUBSCRIPTION_FETCH_PROXY_SCOPE,
            SUBSCRIPTION_FETCH_PROXY_FIELD,
            raw_proxy,
        )
        .map_err(|e| format!("保存拉取代理到系统钥匙串失败：{e}"))?;
        Some(raw_proxy.to_string())
    } else if use_saved_fetch_proxy == Some(true) {
        keychain::try_get_secret(
            SUBSCRIPTION_FETCH_PROXY_SCOPE,
            SUBSCRIPTION_FETCH_PROXY_FIELD,
        )
        .map_err(|e| format!("读取已存拉取代理失败：{e}"))?
    } else {
        None
    };

    let raw_input = if use_saved_url.unwrap_or(false) {
        keychain::try_get_secret("_shared", "subscription_url")
            .map_err(|e| format!("读取已保存订阅链接失败：{e}"))?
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
        validate_subscription_https_url(&compact_single_line)?;
        let (nodes, _warnings) = fetch_and_parse_subscription_url(
            &compact_single_line,
            true,
            effective_fetch_proxy.as_deref(),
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
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    input: StaticProxySettingsInput,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    if !input.enabled && !input.kill_switch && !input.direct_confirmed {
        return Err("切换到「本机网络直连」前请先完成两次确认".into());
    }

    let _operation = state.lock_proxy(&input.profile_id).await;
    let current = state
        .store
        .load_profile(&input.profile_id)
        .map_err(|e| e.to_string())?;

    if (!input.enabled || !input.kill_switch)
        && state
            .store
            .paths()
            .profile_vm_dir(&current.id)
            .join("official-display")
            .exists()
        && state.vm_backend.host_agent_endpoint(&current.id).await.is_some()
    {
        return Err("此 VM 已使用官方桌面，请先停止 VM 再关闭代理或断线阻断".into());
    }

    // Resolve incoming proxy spec from either opaque subscription_node_id or explicit raw_spec
    let incoming_spec: Option<String> = if let Some(node_id) = input
        .subscription_node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let resolved = resolve_subscription_node_uri(&state, node_id)?;
        validate_any_proxy_spec(&resolved).map_err(|e| e.to_string())?;
        Some(resolved)
    } else if let Some(raw) = input.raw_spec {
        let trimmed = raw.trim().to_string();
        if !trimmed.is_empty() {
            validate_any_proxy_spec(&trimmed).map_err(|e| e.to_string())?;
        }
        Some(trimmed)
    } else {
        None
    };

    // Build candidate StaticProxyConfig and verify sing-box bridge BEFORE touching Keychain
    // or profile.json so a failed node switch NEVER loses the previous working connection or credentials.
    let hydrated_current = state.hydrate_profile_secrets(current.clone());
    let mut candidate_cfg = hydrated_current.static_proxy.clone();
    candidate_cfg.enabled = input.enabled;
    candidate_cfg.kill_switch = input.kill_switch;
    if let Some(ref spec) = incoming_spec {
        candidate_cfg.raw_spec = if spec.is_empty() {
            None
        } else {
            Some(spec.clone())
        };
    }

    let vm_dir = state.store.paths().profile_vm_dir(&current.id);
    let candidate_sb = state
        .singbox
        .prepare_candidate_proxy(&current.id, &vm_dir, &candidate_cfg)
        .await?;
    let effective_static_proxy = candidate_sb.effective_config().clone();
    let new_uses_singbox = candidate_cfg.enabled
        && candidate_cfg
            .raw_spec
            .as_deref()
            .is_some_and(|s| is_singbox_node_spec(s.trim()));

    let prev_kc_spec = if incoming_spec.is_some() {
        keychain::get_secret(&current.id, "static_proxy_spec")
    } else {
        None
    };
    let next_spec_ref: Option<Option<String>> = if let Some(ref spec) = incoming_spec {
        let acct = keychain::set_secret(&current.id, "static_proxy_spec", spec)
            .map_err(|e| format!("系统凭据存储失败：{e}"))?;
        Some((!spec.is_empty()).then_some(acct))
    } else {
        None
    };

    let mode_changed = current.static_proxy.enabled != input.enabled
        || current.static_proxy.kill_switch != input.kill_switch;
    let telemetry_invalidated = mode_changed || incoming_spec.is_some();

    let saved = state.store.update_profile(&input.profile_id, |profile| {
        profile.static_proxy.enabled = input.enabled;
        profile.static_proxy.kill_switch = input.kill_switch;
        if let Some(ref spec_ref_opt) = next_spec_ref {
            profile.static_proxy.raw_spec = None;
            profile.static_proxy.spec_ref = spec_ref_opt.clone();
        }
        if telemetry_invalidated {
            profile.static_proxy.last_exit_ip = None;
            profile.static_proxy.last_country_code = None;
            profile.static_proxy.last_timezone = None;
            profile.static_proxy.last_ip_isp = None;
            profile.static_proxy.last_ip_is_isp = None;
        }
        Ok(())
    });

    let profile = match saved {
        Ok(p) => p,
        Err(err) => {
            if incoming_spec.is_some() {
                let _ = keychain::set_secret(
                    &current.id,
                    "static_proxy_spec",
                    prev_kc_spec.as_deref().unwrap_or(""),
                );
            }
            return Err(err.to_string());
        }
    };

    state
        .singbox
        .commit_candidate_proxy(&profile.id, candidate_sb, new_uses_singbox)
        .await;
    state
        .vm_backend
        .update_static_proxy(&profile.id, effective_static_proxy)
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

fn validate_project_dir_path(dir_path: &str, data_dir: &Path) -> Result<String, String> {
    let path = PathBuf::from(dir_path);
    if !path.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", path.display()));
    }
    let canon = std::fs::canonicalize(&path)
        .map_err(|e| format!("无法规范化项目目录路径: {e}"))?;

    // Reject filesystem root
    if canon.parent().is_none() {
        return Err("安全拦截：禁止将系统根目录挂载到隔离虚拟机".into());
    }

    // Reject dangerous exact roots
    let blocked_exact = [
        Path::new("/"),
        Path::new("/private"),
        Path::new("/var"),
        Path::new("/private/var"),
        Path::new("/Volumes"),
    ];
    if blocked_exact.iter().any(|p| canon == *p) {
        return Err("安全拦截：禁止挂载系统关键目录或卷根路径".into());
    }

    // Reject system directories and their descendants
    let blocked_prefixes = [
        Path::new("/System"),
        Path::new("/Library"),
        Path::new("/Applications"),
        Path::new("/usr"),
        Path::new("/bin"),
        Path::new("/sbin"),
        Path::new("/etc"),
        Path::new("/private/etc"),
        Path::new("/var/root"),
        Path::new("/private/var/root"),
        Path::new("/var/db"),
        Path::new("/private/var/db"),
        Path::new("/var/log"),
        Path::new("/private/var/log"),
        Path::new("/var/run"),
        Path::new("/private/var/run"),
        Path::new("/var/audit"),
        Path::new("/private/var/audit"),
        Path::new("/var/vm"),
        Path::new("/private/var/vm"),
    ];
    if blocked_prefixes
        .iter()
        .any(|p| canon == *p || canon.starts_with(p))
    {
        return Err("安全拦截：禁止将系统目录挂载到隔离虚拟机".into());
    }

    // Reject $HOME itself and sensitive user credential/library directories
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let home_canon = std::fs::canonicalize(&home).unwrap_or(home);
        if canon == home_canon {
            return Err("安全拦截：禁止将整个用户主目录 ($HOME) 挂载到隔离虚拟机，请选择具体项目文件夹".into());
        }
        for rel in [".ssh", ".gnupg", ".aws", ".kube", "Library"] {
            let blocked = home_canon.join(rel);
            let blocked_canon = std::fs::canonicalize(&blocked).unwrap_or(blocked);
            if canon == blocked_canon || canon.starts_with(&blocked_canon) {
                return Err(format!("安全拦截：禁止将敏感目录 (~/{rel}) 挂载到隔离虚拟机"));
            }
        }
    }

    // Reject any ancestor or descendant of Claudaddy's own data_dir
    let data_canon = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if canon == data_canon || canon.starts_with(&data_canon) || data_canon.starts_with(&canon) {
        return Err("安全拦截：禁止挂载 Claudaddy 应用数据目录或其上下级目录".into());
    }

    Ok(canon.display().to_string())
}

#[tauri::command]
async fn add_project_dir(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    let canonical = validate_project_dir_path(&dir_path, state.store.paths().data_dir())?;

    let profile = state
        .store
        .update_profile(&profile_id, |p| {
            if !p.vm.shared_dirs.contains(&canonical) {
                p.vm.shared_dirs.push(canonical.clone());
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn remove_project_dir(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
    dir_path: String,
) -> Result<ProfileView, String> {
    require_main_or_workspace(&window)?;
    let target_canon = std::fs::canonicalize(&dir_path).ok();
    let profile = state
        .store
        .update_profile(&profile_id, |p| {
            p.vm.shared_dirs.retain(|dir| {
                if dir == &dir_path {
                    return false;
                }
                if let Some(ref tc) = target_canon
                    && let Ok(dc) = std::fs::canonicalize(dir)
                    && dc == *tc
                {
                    return false;
                }
                true
            });
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let running = state.proxies.lock().await.contains_key(&profile.id);
    Ok(state.build_profile_view(&profile, running))
}

#[tauri::command]
async fn start_proxy(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<String, String> {
    require_main_or_workspace(&window)?;
    state.ensure_proxy_started(&profile_id).await
}

#[tauri::command]
async fn stop_proxy(
    window: tauri::Window,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    require_main_or_workspace(&window)?;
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
