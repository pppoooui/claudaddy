use std::net::IpAddr;

use serde_json::{Map, Value, json};
use url::Url;

use super::{
    SingBoxEnvelope, SubscriptionNodeItem, SubscriptionParseReport, build_transport_from_params,
    encode_singbox_envelope, normalize_ss_plugin, validate_singbox_outbound,
};
use crate::proxy_spec::{StaticProxySpec, format_host_for_url, strip_host_brackets};
use crate::tunnel::{is_blocked_ip, validate_public_hostname};

/// RFC 3986 percent-encoding for URI userinfo components (username / password).
fn percent_encode_userinfo(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Extract a top-level YAML block (e.g. `proxies:` or `proxy-providers:`) so malformed
/// sibling sections (`rules:`, duplicate keys in `dns:`/`proxy-groups:`) never break node parsing.
fn extract_top_level_yaml_section(yaml_str: &str, section_key: &str) -> Option<String> {
    let clean = yaml_str.trim_start_matches('\u{feff}');
    let mut collecting = false;
    let mut out = Vec::new();
    let header_prefix = format!("{section_key}:");

    for line in clean.lines() {
        let trimmed_start = line.trim_start_matches([' ', '\t']);
        if !collecting {
            if !line.starts_with([' ', '\t']) && line.trim_start().starts_with(&header_prefix) {
                collecting = true;
                out.push(line);
            }
            continue;
        }

        if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
            out.push(line);
            continue;
        }

        // A new non-indented top-level key ends the section (list items `- ...` stay inside)
        if !line.starts_with([' ', '\t']) && !trimmed_start.starts_with('-') {
            break;
        }
        out.push(line);
    }

    if out.is_empty() {
        None
    } else {
        Some(out.join("\n"))
    }
}

/// Fallback per-entry parser for a `proxies:` block when a single malformed node line
/// prevents `serde_yaml` from parsing the entire list at once.
fn parse_proxy_entries_individually(section: &str) -> Vec<serde_yaml::Value> {
    let mut entries = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut top_indent: Option<usize> = None;

    let flush = |buf: &mut Vec<&str>, out: &mut Vec<serde_yaml::Value>| {
        if buf.is_empty() {
            return;
        }
        let snippet = buf.join("\n");
        buf.clear();
        if let Ok(mut seq) = serde_yaml::from_str::<serde_yaml::Value>(&snippet) {
            let _ = seq.apply_merge();
            if let Some(list) = seq.as_sequence() {
                out.extend(list.iter().cloned());
            }
        }
    };

    for line in section.lines().skip(1) {
        let indent = line.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
        let trimmed = &line[indent..];
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let is_list_dash = trimmed.starts_with("- ") || trimmed == "-";
        if is_list_dash {
            let expected = *top_indent.get_or_insert(indent);
            if indent <= expected {
                flush(&mut current, &mut entries);
            }
        }
        if !current.is_empty() || is_list_dash {
            current.push(line);
        }
    }
    flush(&mut current, &mut entries);
    entries
}

fn parse_yaml_proxies_sequence(yaml_str: &str) -> Option<Vec<serde_yaml::Value>> {
    let clean = yaml_str.trim_start_matches('\u{feff}');
    if let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(clean) {
        let _ = doc.apply_merge();
        if let Some(proxies) = doc.get("proxies").and_then(|v| v.as_sequence()) {
            return Some(proxies.clone());
        }
    }

    let section = extract_top_level_yaml_section(clean, "proxies")?;
    if let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(&section) {
        let _ = doc.apply_merge();
        if let Some(proxies) = doc.get("proxies").and_then(|v| v.as_sequence()) {
            return Some(proxies.clone());
        }
    }

    let fallback = parse_proxy_entries_individually(&section);
    (!fallback.is_empty()).then_some(fallback)
}

/// Extract remote `https://` subscription URLs from Clash `proxy-providers:`,
/// strictly rejecting non-HTTPS schemes and private/loopback/local hosts (anti-SSRF).
pub fn extract_clash_proxy_provider_urls(yaml_str: &str) -> Vec<String> {
    let clean = yaml_str.trim_start_matches('\u{feff}');
    if !clean.contains("proxy-providers:") {
        return Vec::new();
    }

    let doc_opt = serde_yaml::from_str::<serde_yaml::Value>(clean)
        .ok()
        .or_else(|| {
            extract_top_level_yaml_section(clean, "proxy-providers")
                .and_then(|sec| serde_yaml::from_str::<serde_yaml::Value>(&sec).ok())
        });

    let Some(mut doc) = doc_opt else {
        return Vec::new();
    };
    let _ = doc.apply_merge();
    let Some(providers) = doc.get("proxy-providers").and_then(|v| v.as_mapping()) else {
        return Vec::new();
    };

    let mut urls = Vec::new();
    for (_, cfg) in providers {
        let Some(url) = yaml_string(cfg, &["url"]) else {
            continue;
        };
        let Ok(parsed) = Url::parse(&url) else {
            continue;
        };
        if !parsed.scheme().eq_ignore_ascii_case("https") {
            continue;
        }
        let Some(host_raw) = parsed.host_str() else {
            continue;
        };
        let host = strip_host_brackets(host_raw);
        let host_allowed = match host.parse::<IpAddr>() {
            Ok(ip) => !is_blocked_ip(ip),
            Err(_) => validate_public_hostname(&host),
        };
        if !host_allowed {
            continue;
        }
        if !urls.contains(&url) {
            urls.push(url);
            if urls.len() >= 6 {
                break;
            }
        }
    }
    urls
}

pub(crate) fn parse_clash_yaml_proxies_with_warnings(yaml_str: &str) -> SubscriptionParseReport {
    let mut report = SubscriptionParseReport::default();
    let Some(proxies) = parse_yaml_proxies_sequence(yaml_str) else {
        return report;
    };
    for entry in &proxies {
        match clash_entry_to_node(entry) {
            Ok(Some(item)) => report.nodes.push(item),
            Ok(None) => {}
            Err(reason) => report.warnings.push(reason),
        }
    }
    report
}

/// Read a YAML scalar field as a trimmed String, tolerating unquoted numbers (such as numeric
/// passwords, node names, or Reality short-ids like `short-id: 12345678`).
fn yaml_string(m: &serde_yaml::Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = m.get(*k) {
            let owned = match v {
                serde_yaml::Value::String(s) => s.trim().to_string(),
                serde_yaml::Value::Number(n) => n.to_string(),
                serde_yaml::Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            if !owned.is_empty() {
                return Some(owned);
            }
        }
    }
    None
}

fn yaml_u16(m: &serde_yaml::Value, keys: &[&str]) -> Option<u16> {
    for k in keys {
        if let Some(v) = m.get(*k) {
            if let Some(n) = v.as_u64()
                && let Ok(p) = u16::try_from(n)
                && p > 0
            {
                return Some(p);
            }
            if let Some(s) = v.as_str() {
                let first = s
                    .trim()
                    .split([',', '-', '/', ' '])
                    .next()
                    .unwrap_or("")
                    .trim();
                if let Ok(p) = first.parse::<u16>()
                    && p > 0
                {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn yaml_bool(m: &serde_yaml::Value, keys: &[&str]) -> bool {
    for k in keys {
        if let Some(v) = m.get(*k) {
            if let Some(b) = v.as_bool() {
                return b;
            }
            if let Some(n) = v.as_u64() {
                return n != 0;
            }
            if let Some(s) = v.as_str() {
                return matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
            }
        }
    }
    false
}

fn yaml_str_list(m: &serde_yaml::Value, keys: &[&str]) -> Option<Vec<String>> {
    for k in keys {
        if let Some(v) = m.get(*k) {
            if let Some(seq) = v.as_sequence() {
                let list: Vec<String> = seq
                    .iter()
                    .filter_map(|item| match item {
                        serde_yaml::Value::String(s) if !s.trim().is_empty() => {
                            Some(s.trim().to_string())
                        }
                        serde_yaml::Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect();
                if !list.is_empty() {
                    return Some(list);
                }
            } else if let Some(s) = v.as_str() {
                let list: Vec<String> = s
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect();
                if !list.is_empty() {
                    return Some(list);
                }
            }
        }
    }
    None
}

fn insert_alpn_if_present(tls: &mut Map<String, Value>, entry: &serde_yaml::Value) {
    if let Some(alpn) = yaml_str_list(entry, &["alpn"]) {
        tls.insert("alpn".into(), json!(alpn));
    }
}

fn clash_transport(entry: &serde_yaml::Value) -> Option<Value> {
    let net = yaml_string(entry, &["network"])
        .unwrap_or_else(|| "tcp".into())
        .to_ascii_lowercase();
    match net.as_str() {
        "ws" => {
            let ws_opts = entry.get("ws-opts");
            let path = ws_opts.and_then(|o| yaml_string(o, &["path"]));
            let host = ws_opts
                .and_then(|o| o.get("headers"))
                .and_then(|h| yaml_string(h, &["Host", "host"]));
            let mut transport = build_transport_from_params(
                "ws",
                path.as_deref(),
                host.as_deref(),
                None,
            )?;
            if let (Some(ws), Some(obj)) = (ws_opts, transport.as_object_mut()) {
                if let Some(ed) = yaml_u16(ws, &["max-early-data"]) {
                    obj.insert("max_early_data".into(), json!(ed));
                }
                if let Some(edh) = yaml_string(ws, &["early-data-header-name"]) {
                    obj.insert("early_data_header_name".into(), json!(edh));
                }
            }
            Some(transport)
        }
        "grpc" => {
            let sn = entry
                .get("grpc-opts")
                .and_then(|o| yaml_string(o, &["grpc-service-name", "service-name"]));
            build_transport_from_params("grpc", None, None, sn.as_deref())
        }
        "h2" | "http" => {
            let opts = entry.get("h2-opts").or_else(|| entry.get("http-opts"));
            let path = opts.and_then(|o| {
                yaml_string(o, &["path"]).or_else(|| {
                    o.get("path")
                        .and_then(|p| p.as_sequence())
                        .and_then(|seq| seq.first())
                        .and_then(|x| x.as_str())
                        .map(|s| s.trim().to_string())
                })
            });
            let host = opts.and_then(|o| {
                yaml_string(o, &["host"]).or_else(|| {
                    o.get("host")
                        .and_then(|h| h.as_sequence())
                        .and_then(|seq| seq.first())
                        .and_then(|x| x.as_str())
                        .map(|s| s.trim().to_string())
                })
            });
            build_transport_from_params("http", path.as_deref(), host.as_deref(), None)
        }
        _ => None,
    }
}

fn build_clash_ss_plugin_opts(canonical_plugin: &str, opts: &serde_yaml::Value) -> Option<String> {
    let map = opts.as_mapping()?;
    let mut parts = Vec::new();
    match canonical_plugin {
        "obfs-local" => {
            if let Some(mode) = yaml_string(opts, &["mode"]) {
                parts.push(format!("obfs={mode}"));
            }
            if let Some(host) = yaml_string(opts, &["host"]) {
                parts.push(format!("obfs-host={host}"));
            }
        }
        "v2ray-plugin" => {
            if let Some(mode) = yaml_string(opts, &["mode"]) {
                parts.push(format!("mode={mode}"));
            }
            if yaml_bool(opts, &["tls"]) {
                parts.push("tls".to_string());
            }
            if let Some(host) = yaml_string(opts, &["host"]) {
                parts.push(format!("host={host}"));
            }
            if let Some(path) = yaml_string(opts, &["path"]) {
                parts.push(format!("path={path}"));
            }
            if yaml_bool(opts, &["mux"]) {
                parts.push("mux=1".to_string());
            }
            if yaml_bool(opts, &["skip-cert-verify"]) {
                parts.push("insecure".to_string());
            }
        }
        _ => {
            for (k, v) in map {
                if let Some(ks) = k.as_str() {
                    let vs = match v {
                        serde_yaml::Value::String(s) => s.clone(),
                        serde_yaml::Value::Number(n) => n.to_string(),
                        serde_yaml::Value::Bool(b) => b.to_string(),
                        _ => continue,
                    };
                    parts.push(format!("{ks}={vs}"));
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(";"))
}

fn clash_entry_to_node(entry: &serde_yaml::Value) -> Result<Option<SubscriptionNodeItem>, String> {
    let Some(ptype) = yaml_string(entry, &["type"]).map(|s| s.to_ascii_lowercase()) else {
        return Ok(None);
    };
    let Some(server_raw) = yaml_string(entry, &["server"]) else {
        return Ok(None);
    };
    let server = strip_host_brackets(&server_raw);
    if server.is_empty() {
        return Ok(None);
    }
    let Some(port) = yaml_u16(entry, &["port", "ports"]) else {
        return Ok(None);
    };
    let name = yaml_string(entry, &["name"]).unwrap_or_else(|| format!("{server}:{port}"));

    if ptype == "socks5" || ptype == "http" {
        let scheme = if ptype == "http" && yaml_bool(entry, &["tls"]) {
            "https"
        } else {
            ptype.as_str()
        };
        let user = yaml_string(entry, &["username"]);
        let pass = yaml_string(entry, &["password"]);
        let url_host = format_host_for_url(&server);
        let raw_uri = match (user.as_deref(), pass.as_deref()) {
            (Some(u), Some(p)) => format!(
                "{scheme}://{}:{}@{url_host}:{port}",
                percent_encode_userinfo(u),
                percent_encode_userinfo(p)
            ),
            (Some(u), None) => format!("{scheme}://{}@{url_host}:{port}", percent_encode_userinfo(u)),
            _ => format!("{scheme}://{url_host}:{port}"),
        };
        let preview = StaticProxySpec::parse(&raw_uri)
            .map(|s| s.redacted_display())
            .unwrap_or_else(|_| format!("{scheme}://{url_host}:{port}"));
        return Ok(Some(SubscriptionNodeItem {
            name,
            protocol: scheme.to_string(),
            server,
            port,
            raw_uri,
            redacted_preview: preview,
        }));
    }

    let mut out = Map::new();
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));

    let protocol_label: &str = match ptype.as_str() {
        "vless" => {
            let Some(uuid) = yaml_string(entry, &["uuid"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("vless"));
            out.insert("uuid".into(), json!(uuid));
            if let Some(flow) = yaml_string(entry, &["flow"]) {
                out.insert("flow".into(), json!(flow));
            }
            if let Some(pe) = yaml_string(entry, &["packet-encoding"]) {
                out.insert("packet_encoding".into(), json!(pe));
            }
            if yaml_bool(entry, &["tls"]) || entry.get("reality-opts").is_some() {
                let mut tls = Map::new();
                tls.insert("enabled".into(), json!(true));
                if let Some(sni) = yaml_string(entry, &["servername", "sni"]) {
                    tls.insert("server_name".into(), json!(sni));
                }
                if yaml_bool(entry, &["skip-cert-verify"]) {
                    tls.insert("insecure".into(), json!(true));
                }
                insert_alpn_if_present(&mut tls, entry);
                let fp = yaml_string(entry, &["client-fingerprint"])
                    .or_else(|| entry.get("reality-opts").map(|_| "chrome".to_string()));
                if let Some(fp_val) = fp {
                    tls.insert(
                        "utls".into(),
                        json!({ "enabled": true, "fingerprint": fp_val }),
                    );
                }
                if let Some(ro) = entry.get("reality-opts")
                    && let Some(pbk) = yaml_string(ro, &["public-key"])
                {
                    let mut reality = Map::new();
                    reality.insert("enabled".into(), json!(true));
                    reality.insert("public_key".into(), json!(pbk));
                    if let Some(sid) = yaml_string(ro, &["short-id"]) {
                        reality.insert("short_id".into(), json!(sid));
                    }
                    tls.insert("reality".into(), Value::Object(reality));
                }
                out.insert("tls".into(), Value::Object(tls));
            }
            if let Some(t) = clash_transport(entry) {
                out.insert("transport".into(), t);
            }
            "vless"
        }
        "vmess" => {
            let Some(uuid) = yaml_string(entry, &["uuid"]) else {
                return Ok(None);
            };
            let alter_id = yaml_u16(entry, &["alterId", "alter-id"]).unwrap_or(0);
            let cipher = yaml_string(entry, &["cipher"]).unwrap_or_else(|| "auto".into());
            out.insert("type".into(), json!("vmess"));
            out.insert("uuid".into(), json!(uuid));
            out.insert("alter_id".into(), json!(alter_id));
            out.insert("security".into(), json!(cipher));
            if yaml_bool(entry, &["tls"]) {
                let mut tls = Map::new();
                tls.insert("enabled".into(), json!(true));
                if let Some(sni) = yaml_string(entry, &["servername", "sni"]) {
                    tls.insert("server_name".into(), json!(sni));
                }
                if yaml_bool(entry, &["skip-cert-verify"]) {
                    tls.insert("insecure".into(), json!(true));
                }
                insert_alpn_if_present(&mut tls, entry);
                if let Some(fp) = yaml_string(entry, &["client-fingerprint"]) {
                    tls.insert(
                        "utls".into(),
                        json!({ "enabled": true, "fingerprint": fp }),
                    );
                }
                out.insert("tls".into(), Value::Object(tls));
            }
            if let Some(t) = clash_transport(entry) {
                out.insert("transport".into(), t);
            }
            "vmess"
        }
        "trojan" => {
            let Some(password) = yaml_string(entry, &["password"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("trojan"));
            out.insert("password".into(), json!(password));
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_string(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            insert_alpn_if_present(&mut tls, entry);
            if let Some(fp) = yaml_string(entry, &["client-fingerprint"]) {
                tls.insert(
                    "utls".into(),
                    json!({ "enabled": true, "fingerprint": fp }),
                );
            }
            out.insert("tls".into(), Value::Object(tls));
            if let Some(t) = clash_transport(entry) {
                out.insert("transport".into(), t);
            }
            "trojan"
        }
        "ss" | "shadowsocks" => {
            let Some(method) = yaml_string(entry, &["cipher", "method"]) else {
                return Ok(None);
            };
            let Some(password) = yaml_string(entry, &["password"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("shadowsocks"));
            out.insert("method".into(), json!(method));
            out.insert("password".into(), json!(password));

            if let Some(plugin_raw) = yaml_string(entry, &["plugin"]) {
                let (canonical, _) = normalize_ss_plugin(&plugin_raw, None, &name)
                    .map_err(|e| format!("节点「{name}」已跳过: {e}"))?;
                out.insert("plugin".into(), json!(canonical));
                if let Some(opts_val) = entry
                    .get("plugin-opts")
                    .and_then(|o| build_clash_ss_plugin_opts(&canonical, o))
                {
                    out.insert("plugin_opts".into(), json!(opts_val));
                }
            }
            "ss"
        }
        "hysteria2" | "hy2" => {
            let Some(password) = yaml_string(entry, &["password", "auth"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("hysteria2"));
            out.insert("password".into(), json!(password));
            if let Some(obfs) = yaml_string(entry, &["obfs"])
                && obfs.eq_ignore_ascii_case("salamander")
            {
                let mut o = Map::new();
                o.insert("type".into(), json!("salamander"));
                if let Some(pw) = yaml_string(entry, &["obfs-password"]) {
                    o.insert("password".into(), json!(pw));
                }
                out.insert("obfs".into(), Value::Object(o));
            }
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_string(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            insert_alpn_if_present(&mut tls, entry);
            out.insert("tls".into(), Value::Object(tls));
            "hysteria2"
        }
        "anytls" => {
            let Some(password) = yaml_string(entry, &["password"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("anytls"));
            out.insert("password".into(), json!(password));
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_string(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            insert_alpn_if_present(&mut tls, entry);
            if let Some(fp) = yaml_string(entry, &["client-fingerprint"]) {
                tls.insert(
                    "utls".into(),
                    json!({ "enabled": true, "fingerprint": fp }),
                );
            }
            out.insert("tls".into(), Value::Object(tls));
            "anytls"
        }
        "tuic" => {
            let Some(uuid) = yaml_string(entry, &["uuid"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("tuic"));
            out.insert("uuid".into(), json!(uuid));
            if let Some(password) = yaml_string(entry, &["password"]) {
                out.insert("password".into(), json!(password));
            }
            if let Some(cc) = yaml_string(entry, &["congestion-controller"]) {
                out.insert("congestion_control".into(), json!(cc));
            }
            if let Some(mode) = yaml_string(entry, &["udp-relay-mode"]) {
                out.insert("udp_relay_mode".into(), json!(mode));
            }
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_string(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            insert_alpn_if_present(&mut tls, entry);
            out.insert("tls".into(), Value::Object(tls));
            "tuic"
        }
        _ => return Ok(None),
    };

    let outbound_val = Value::Object(out);
    if let Err(e) = validate_singbox_outbound(&outbound_val, Some(&server), Some(port)) {
        return Err(format!("节点「{name}」已跳过: {e}"));
    }

    let env = SingBoxEnvelope {
        name: name.clone(),
        protocol: protocol_label.to_string(),
        server: server.clone(),
        port,
        outbound: outbound_val,
    };
    let Some(raw_uri) = encode_singbox_envelope(&env) else {
        return Ok(None);
    };
    let redacted_preview = format!("{protocol_label}://{name} ({server}:{port})");
    Ok(Some(SubscriptionNodeItem {
        name,
        protocol: protocol_label.to_string(),
        server,
        port,
        raw_uri,
        redacted_preview,
    }))
}
