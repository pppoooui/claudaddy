use std::collections::HashMap;
use std::net::IpAddr;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

use crate::proxy_spec::{
    GatewayError, GatewayResult, StaticProxySpec, percent_decode_rfc3986, strip_host_brackets,
};
use crate::tunnel::is_blocked_ip;

mod clash;
mod protocols;

pub use clash::extract_clash_proxy_provider_urls;
use clash::parse_clash_yaml_proxies_with_warnings;
use protocols::{
    parse_anytls_uri, parse_hysteria2_uri, parse_ss_uri, parse_trojan_uri, parse_tuic_uri,
    parse_vless_uri, parse_vmess_uri,
};

/// Parsed proxy node suitable for running through the bundled `sing-box` local SOCKS5 bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedProxyNode {
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub raw_uri: String,
    pub outbound: Value,
}

impl ParsedProxyNode {
    /// Human-readable preview that never leaks passwords, UUIDs, or Reality keys.
    pub fn redacted_display(&self) -> String {
        let label = self.name.trim();
        if !label.is_empty() && label != self.server {
            format!("{}://{} ({}:{})", self.protocol, label, self.server, self.port)
        } else {
            format!("{}://{}:{}", self.protocol, self.server, self.port)
        }
    }
}

/// Summary of an imported node from a subscription URL, Clash YAML, or multi-line URI list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionNodeItem {
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub raw_uri: String,
    pub redacted_preview: String,
}

/// Subscription parse result including skipped-node diagnostics (e.g. unsupported SS plugins).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubscriptionParseReport {
    pub nodes: Vec<SubscriptionNodeItem>,
    pub warnings: Vec<String>,
}

/// Returns `true` when `raw` uses a multi-protocol node scheme handled by `sing-box`
/// rather than a direct SOCKS5/HTTP proxy.
pub fn is_singbox_node_spec(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("vless://")
        || lower.starts_with("vmess://")
        || lower.starts_with("trojan://")
        || lower.starts_with("ss://")
        || lower.starts_with("hysteria2://")
        || lower.starts_with("hy2://")
        || lower.starts_with("anytls://")
        || lower.starts_with("tuic://")
        || lower.starts_with("singbox://")
}

/// Validate either a traditional static proxy (`socks5://`, `http://`, `ip:port:user:pass`)
/// OR a multi-protocol node URI (`vless://`, `vmess://`, `trojan://`, `ss://`, `hysteria2://`, `singbox://`),
/// returning a redacted display preview.
pub fn validate_any_proxy_spec(raw: &str) -> GatewayResult<String> {
    let trimmed = raw.trim();
    if is_singbox_node_spec(trimmed) {
        let node = parse_proxy_node(trimmed)?;
        Ok(node.redacted_display())
    } else {
        let spec = StaticProxySpec::parse(trimmed)?;
        Ok(spec.redacted_display())
    }
}

const ALLOWED_SINGBOX_OUTBOUND_TYPES: &[&str] = &[
    "vless",
    "vmess",
    "trojan",
    "shadowsocks",
    "hysteria2",
    "anytls",
    "tuic",
];

const FORBIDDEN_SINGBOX_OUTBOUND_KEYS: &[&str] = &[
    "detour",
    "bind_interface",
    "inet4_bind_address",
    "inet6_bind_address",
    "routing_mark",
    "domain_resolver",
    "domain_strategy",
];

/// Strictly validate a `sing-box` outbound JSON object before embedding it in a runtime config
/// or accepting it from a `singbox://` envelope.
pub fn validate_singbox_outbound(
    outbound: &Value,
    expected_server: Option<&str>,
    expected_port: Option<u16>,
) -> GatewayResult<()> {
    let Some(obj) = outbound.as_object() else {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound 必须是 JSON 对象".into(),
        ));
    };

    let Some(otype) = obj.get("type").and_then(Value::as_str) else {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound 缺少 type 字段".into(),
        ));
    };
    if !ALLOWED_SINGBOX_OUTBOUND_TYPES.contains(&otype) {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            format!("不允许的 sing-box outbound 类型 '{otype}'"),
        ));
    }

    for &key in FORBIDDEN_SINGBOX_OUTBOUND_KEYS {
        if obj.contains_key(key) {
            return Err(GatewayError::InvalidProxySpec(
                "singbox://<outbound>".into(),
                format!("sing-box outbound 禁止包含危险路由/绑定字段 '{key}'"),
            ));
        }
    }

    let Some(server_raw) = obj
        .get("server")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound 缺少有效 server 地址".into(),
        ));
    };
    let server = strip_host_brackets(server_raw);
    if server.is_empty()
        || server
            .bytes()
            .any(|b| !b.is_ascii() || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound server 包含非法字符".into(),
        ));
    }

    if let Ok(ip) = server.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(GatewayError::InvalidProxySpec(
                "singbox://<outbound>".into(),
                format!("outbound server 不允许指向私网/回环地址 '{server}'"),
            ));
        }
    } else {
        let lower = server.trim_end_matches('.').to_ascii_lowercase();
        if lower == "localhost"
            || lower.ends_with(".localhost")
            || lower.ends_with(".local")
            || lower.ends_with(".internal")
            || lower.ends_with(".home.arpa")
            || lower.ends_with(".localdomain")
        {
            return Err(GatewayError::InvalidProxySpec(
                "singbox://<outbound>".into(),
                format!("outbound server 不允许指向本地主机名 '{server}'"),
            ));
        }
    }

    let Some(port) = obj
        .get("server_port")
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&p| p > 0)
    else {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound 缺少有效 server_port (1..=65535)".into(),
        ));
    };

    if let Some(exp_server) = expected_server {
        let exp_clean = strip_host_brackets(exp_server);
        if !server.eq_ignore_ascii_case(&exp_clean) {
            return Err(GatewayError::InvalidProxySpec(
                "singbox://<outbound>".into(),
                "outbound server 与节点外壳声明不一致".into(),
            ));
        }
    }

    if let Some(exp_port) = expected_port
        && port != exp_port
    {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<outbound>".into(),
            "outbound server_port 与节点外壳声明不一致".into(),
        ));
    }

    Ok(())
}

fn build_singbox_config_value(
    outbound: &Value,
    listen_port: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Value {
    let mut outbound_cloned = outbound.clone();
    if let Some(obj) = outbound_cloned.as_object_mut() {
        obj.insert("tag".into(), json!("proxy"));
    }

    let mut inbound = Map::new();
    inbound.insert("type".into(), json!("socks"));
    inbound.insert("tag".into(), json!("socks-in"));
    inbound.insert("listen".into(), json!("127.0.0.1"));
    inbound.insert("listen_port".into(), json!(listen_port));
    if let (Some(u), Some(p)) = (username, password)
        && (!u.is_empty() || !p.is_empty())
    {
        inbound.insert(
            "users".into(),
            json!([{ "username": u, "password": p }]),
        );
    }

    json!({
        "log": {
            "level": "warn",
            "timestamp": false
        },
        "dns": {
            "servers": [
                {
                    "type": "local",
                    "tag": "local-dns"
                }
            ]
        },
        "inbounds": [
            Value::Object(inbound)
        ],
        "outbounds": [
            outbound_cloned
        ],
        "route": {
            "final": "proxy",
            "default_domain_resolver": "local-dns",
            "auto_detect_interface": true
        }
    })
}

/// Build a minimal, zero-leak `sing-box` v1.12–1.14 JSON configuration exposing a single
/// loopback-only SOCKS5 listener (`127.0.0.1:<listen_port>`) wired directly to `node.outbound`.
/// Validates `node.outbound` before embedding; fails closed to a `block` outbound if invalid.
pub fn build_singbox_config_json(listen_port: u16, node: &ParsedProxyNode) -> Value {
    if let Err(err) = validate_singbox_outbound(&node.outbound, Some(&node.server), Some(node.port))
    {
        tracing::error!(error = %err, "rejected invalid sing-box outbound; failing closed to block");
        let block = json!({ "type": "block", "tag": "proxy" });
        return build_singbox_config_value(&block, listen_port, None, None);
    }
    build_singbox_config_value(&node.outbound, listen_port, None, None)
}

/// Build a validated `sing-box` JSON configuration string with optional local SOCKS5 authentication
/// (`users: [{"username": username, "password": password}]` when non-empty).
pub fn build_singbox_config_json_with_auth(
    outbound: &Value,
    listen_port: u16,
    username: &str,
    password: &str,
) -> GatewayResult<String> {
    validate_singbox_outbound(outbound, None, None)?;
    let cfg = build_singbox_config_value(outbound, listen_port, Some(username), Some(password));
    serde_json::to_string_pretty(&cfg)
        .map_err(|e| GatewayError::InvalidProxySpec("singbox://<config>".into(), e.to_string()))
}

/// Parse a single multi-protocol proxy node URI into a validated `ParsedProxyNode`.
pub fn parse_proxy_node(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("vless://") {
        parse_vless_uri(trimmed)
    } else if lower.starts_with("vmess://") {
        parse_vmess_uri(trimmed)
    } else if lower.starts_with("trojan://") {
        parse_trojan_uri(trimmed)
    } else if lower.starts_with("ss://") {
        parse_ss_uri(trimmed)
    } else if lower.starts_with("hysteria2://") || lower.starts_with("hy2://") {
        parse_hysteria2_uri(trimmed)
    } else if lower.starts_with("anytls://") {
        parse_anytls_uri(trimmed)
    } else if lower.starts_with("tuic://") {
        parse_tuic_uri(trimmed)
    } else if lower.starts_with("singbox://") {
        parse_singbox_envelope(trimmed)
    } else {
        Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(trimmed),
            "不支持的节点协议（支持 vless://、vmess://、trojan://、ss://、hysteria2://、anytls://、tuic://、socks5://、http://）".into(),
        ))
    }
}

/// Parse subscription text: supports Clash/Mihomo YAML (`proxies:`), Base64-encoded URI lists,
/// or plain newline-separated node URIs.
pub fn parse_subscription_nodes(raw_content: &str) -> Vec<SubscriptionNodeItem> {
    parse_subscription_nodes_with_warnings(raw_content).nodes
}

/// Parse subscription text and return both valid nodes and human-readable warnings for skipped
/// entries (such as unsupported Shadowsocks plugins).
pub fn parse_subscription_nodes_with_warnings(raw_content: &str) -> SubscriptionParseReport {
    let trimmed = raw_content.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return SubscriptionParseReport::default();
    }

    if trimmed.starts_with('{') && trimmed.contains("\"outbounds\"") {
        let sb_report = parse_singbox_json_subscription(trimmed);
        if !sb_report.nodes.is_empty() {
            return sb_report;
        }
    }

    if trimmed.contains("proxies:") {
        let yaml_report = parse_clash_yaml_proxies_with_warnings(trimmed);
        if !yaml_report.nodes.is_empty() || !yaml_report.warnings.is_empty() {
            return yaml_report;
        }
    }

    let direct = parse_uri_lines_with_warnings(trimmed);
    if !direct.nodes.is_empty() || !direct.warnings.is_empty() {
        return direct;
    }

    if let Some(decoded) = decode_base64_str(trimmed) {
        let dec_trim = decoded.trim_start_matches('\u{feff}').trim();
        if dec_trim.starts_with('{') && dec_trim.contains("\"outbounds\"") {
            let sb_report = parse_singbox_json_subscription(dec_trim);
            if !sb_report.nodes.is_empty() {
                return sb_report;
            }
        }
        if dec_trim.contains("proxies:") {
            let yaml_report = parse_clash_yaml_proxies_with_warnings(dec_trim);
            if !yaml_report.nodes.is_empty() || !yaml_report.warnings.is_empty() {
                return yaml_report;
            }
        }
        return parse_uri_lines_with_warnings(dec_trim);
    }

    SubscriptionParseReport::default()
}

fn parse_singbox_json_subscription(raw_json: &str) -> SubscriptionParseReport {
    let mut report = SubscriptionParseReport::default();
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return report;
    };
    let Some(outbounds) = val.get("outbounds").and_then(|v| v.as_array()) else {
        return report;
    };
    for ob in outbounds {
        let Some(obj) = ob.as_object() else {
            continue;
        };
        let Some(otype) = obj.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        let (proto, canonical_type) = match otype.to_ascii_lowercase().as_str() {
            "vless" => ("vless", "vless"),
            "vmess" => ("vmess", "vmess"),
            "trojan" => ("trojan", "trojan"),
            "shadowsocks" | "ss" => ("ss", "shadowsocks"),
            "hysteria2" | "hy2" => ("hysteria2", "hysteria2"),
            "anytls" => ("anytls", "anytls"),
            "tuic" => ("tuic", "tuic"),
            _ => continue,
        };
        let Some(server) = obj
            .get("server")
            .and_then(|v| v.as_str())
            .map(strip_host_brackets)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(port) = obj
            .get("server_port")
            .and_then(|v| v.as_u64())
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p > 0)
        else {
            continue;
        };
        let name = obj
            .get("tag")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(server.as_str())
            .to_string();
        let mut cloned = obj.clone();
        cloned.insert("type".into(), json!(canonical_type));
        cloned.insert("server".into(), json!(server));
        cloned.insert("tag".into(), json!("proxy"));
        let outbound_val = Value::Object(cloned);
        if let Err(err) = validate_singbox_outbound(&outbound_val, Some(&server), Some(port)) {
            report
                .warnings
                .push(format!("节点「{name}」已跳过: {err}"));
            continue;
        }
        let env = SingBoxEnvelope {
            name: name.clone(),
            protocol: proto.to_string(),
            server: server.clone(),
            port,
            outbound: outbound_val,
        };
        if let Some(raw_uri) = encode_singbox_envelope(&env) {
            report.nodes.push(SubscriptionNodeItem {
                redacted_preview: format!("{proto}://{name} ({server}:{port})"),
                name,
                protocol: proto.to_string(),
                server,
                port,
                raw_uri,
            });
        }
    }
    report
}

fn parse_uri_lines_with_warnings(text: &str) -> SubscriptionParseReport {
    let mut report = SubscriptionParseReport::default();
    for line in text.lines() {
        let item = line.trim();
        if item.is_empty() || item.starts_with('#') {
            continue;
        }
        if item.to_ascii_lowercase().starts_with("singbox://") {
            report.warnings.push(
                "已拒绝外部订阅中的原始 singbox:// 信封节点（出于 Kill Switch 安全限制）"
                    .to_string(),
            );
            continue;
        }
        if is_singbox_node_spec(item) {
            match parse_proxy_node(item) {
                Ok(node) => {
                    let preview = node.redacted_display();
                    report.nodes.push(SubscriptionNodeItem {
                        name: node.name,
                        protocol: node.protocol,
                        server: node.server,
                        port: node.port,
                        raw_uri: node.raw_uri,
                        redacted_preview: preview,
                    });
                }
                Err(e) => report.warnings.push(e.to_string()),
            }
        } else if let Ok(spec) = StaticProxySpec::parse(item) {
            let preview = spec.redacted_display();
            report.nodes.push(SubscriptionNodeItem {
                name: format!("{}:{}", spec.host, spec.port),
                protocol: spec.scheme.to_string(),
                server: spec.host,
                port: spec.port,
                raw_uri: item.to_string(),
                redacted_preview: preview,
            });
        }
    }
    report
}

pub(crate) fn decode_base64_str(input: &str) -> Option<String> {
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 8 {
        return None;
    }
    for bytes in [
        STANDARD.decode(&compact),
        STANDARD_NO_PAD.decode(&compact),
        URL_SAFE.decode(&compact),
        URL_SAFE_NO_PAD.decode(&compact),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(s) = String::from_utf8(bytes) {
            return Some(s);
        }
    }
    None
}

/// RFC 3986 percent-decode (preserves literal `+` and `&` instead of form-decoding).
pub(crate) fn pct_decode(s: &str) -> String {
    percent_decode_rfc3986(s)
}

/// Parse URL query parameters using RFC 3986 percent-decoding so literal `+` in values
/// (passwords, Reality keys, SIP003 plugin options) is never silently replaced with space.
pub(crate) fn parse_raw_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(
            pct_decode(k).to_ascii_lowercase(),
            pct_decode(v),
        );
    }
    map
}

pub(crate) fn query_map(url: &Url) -> HashMap<String, String> {
    url.query().map(parse_raw_query).unwrap_or_default()
}

pub(crate) fn query_str<'a>(q: &'a HashMap<String, String>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(v) = q.get(*k) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

pub(crate) fn is_truthy(val: Option<&str>) -> bool {
    matches!(
        val.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

pub(crate) fn clean_host(url: &Url) -> Option<String> {
    let h = url.host_str()?.trim();
    let stripped = h
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(h);
    (!stripped.is_empty()).then(|| stripped.to_string())
}

pub(crate) fn redact_uri_prefix(raw: &str) -> String {
    let scheme = raw.split("://").next().unwrap_or("node");
    format!("{scheme}://<redacted>")
}

pub(crate) fn normalize_ss_plugin(
    plugin_name: &str,
    plugin_opts: Option<&str>,
    context_label: &str,
) -> GatewayResult<(String, Option<String>)> {
    let canonical = match plugin_name.trim().to_ascii_lowercase().as_str() {
        "obfs-local" | "simple-obfs" | "obfs" => "obfs-local",
        "v2ray-plugin" => "v2ray-plugin",
        other => {
            return Err(GatewayError::InvalidProxySpec(
                context_label.to_string(),
                format!(
                    "不支持的 Shadowsocks 传输插件 '{other}'（当前仅支持 obfs-local / simple-obfs / v2ray-plugin）"
                ),
            ));
        }
    };
    let clean_opts = plugin_opts
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok((canonical.to_string(), clean_opts))
}

pub(crate) fn build_transport_from_params(
    net: &str,
    path: Option<&str>,
    host: Option<&str>,
    service_name: Option<&str>,
) -> Option<Value> {
    match net.to_ascii_lowercase().as_str() {
        "ws" | "websocket" => {
            let mut t = Map::new();
            t.insert("type".into(), json!("ws"));
            if let Some(p) = path {
                t.insert("path".into(), json!(p));
            }
            if let Some(h) = host {
                t.insert("headers".into(), json!({ "Host": h }));
            }
            Some(Value::Object(t))
        }
        "grpc" => {
            let mut t = Map::new();
            t.insert("type".into(), json!("grpc"));
            if let Some(sn) = service_name.or(path) {
                t.insert("service_name".into(), json!(sn.trim_start_matches('/')));
            }
            Some(Value::Object(t))
        }
        "http" | "h2" => {
            let mut t = Map::new();
            t.insert("type".into(), json!("http"));
            if let Some(p) = path {
                t.insert("path".into(), json!(p));
            }
            if let Some(h) = host {
                let hosts: Vec<String> = h
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !hosts.is_empty() {
                    t.insert("host".into(), json!(hosts));
                }
            }
            Some(Value::Object(t))
        }
        "httpupgrade" => {
            let mut t = Map::new();
            t.insert("type".into(), json!("httpupgrade"));
            if let Some(p) = path {
                t.insert("path".into(), json!(p));
            }
            if let Some(h) = host {
                t.insert("host".into(), json!(h));
            }
            Some(Value::Object(t))
        }
        _ => None,
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SingBoxEnvelope {
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub outbound: Value,
}

pub(crate) fn encode_singbox_envelope(node: &SingBoxEnvelope) -> Option<String> {
    let bytes = serde_json::to_vec(node).ok()?;
    Some(format!("singbox://{}", URL_SAFE_NO_PAD.encode(bytes)))
}

fn parse_singbox_envelope(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let payload = raw.get("singbox://".len()..).ok_or_else(|| {
        GatewayError::InvalidProxySpec("singbox://<invalid>".into(), "格式错误".into())
    })?;
    let decoded = decode_base64_str(payload).ok_or_else(|| {
        GatewayError::InvalidProxySpec("singbox://<invalid>".into(), "Base64 解码失败".into())
    })?;
    let env: SingBoxEnvelope = serde_json::from_str(&decoded).map_err(|e| {
        GatewayError::InvalidProxySpec("singbox://<invalid>".into(), e.to_string())
    })?;
    if env.server.trim().is_empty() || env.port == 0 {
        return Err(GatewayError::InvalidProxySpec(
            "singbox://<invalid>".into(),
            "singbox 信封缺少有效 server 或 port".into(),
        ));
    }
    validate_singbox_outbound(&env.outbound, Some(&env.server), Some(env.port))?;
    Ok(ParsedProxyNode {
        name: env.name,
        protocol: env.protocol,
        server: strip_host_brackets(&env.server),
        port: env.port,
        raw_uri: raw.to_string(),
        outbound: env.outbound,
    })
}

pub(crate) fn split_host_port(hp: &str) -> Option<(String, u16)> {
    let trimmed = hp.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port: u16 = after.strip_prefix(':')?.parse().ok()?;
        return (!host.is_empty() && port > 0).then(|| (host.to_string(), port));
    }
    let (host, port_s) = trimmed.rsplit_once(':')?;
    let port: u16 = port_s.parse().ok()?;
    (!host.is_empty() && port > 0).then(|| (host.to_string(), port))
}

#[cfg(test)]
mod tests;
