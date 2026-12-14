use serde_json::{Map, Value, json};
use url::Url;

use super::{
    ParsedProxyNode, build_transport_from_params, clean_host, decode_base64_str, is_truthy,
    normalize_ss_plugin, parse_raw_query, pct_decode, query_map, query_str, redact_uri_prefix,
    split_host_port,
};
use crate::proxy_spec::{GatewayError, GatewayResult};

fn url_combined_password(url: &Url) -> String {
    let user = pct_decode(url.username());
    match url.password() {
        Some(pw) => format!("{user}:{}", pct_decode(pw)),
        None => user,
    }
}

fn require_nonzero_port(port: u16, raw: &str) -> GatewayResult<u16> {
    if port == 0 {
        return Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "端口不能为 0".into(),
        ));
    }
    Ok(port)
}

pub(crate) fn parse_vless_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let url = Url::parse(raw)
        .map_err(|e| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), e.to_string()))?;
    let uuid = pct_decode(url.username());
    if uuid.trim().is_empty() {
        return Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "VLESS 链接缺少 UUID".into(),
        ));
    }
    let server = clean_host(&url).ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "VLESS 链接缺少服务器地址".into())
    })?;
    let port = require_nonzero_port(url.port().unwrap_or(443), raw)?;
    let q = query_map(&url);
    let name = url
        .fragment()
        .map(pct_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("vless"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("uuid".into(), json!(uuid));

    if let Some(flow) = query_str(&q, &["flow"]) {
        out.insert("flow".into(), json!(flow));
    }

    let security = query_str(&q, &["security"])
        .unwrap_or("none")
        .to_ascii_lowercase();
    if security == "tls" || security == "reality" {
        let mut tls = Map::new();
        tls.insert("enabled".into(), json!(true));
        if let Some(sni) = query_str(&q, &["sni", "servername", "peer"]) {
            tls.insert("server_name".into(), json!(sni));
        }
        if is_truthy(query_str(&q, &["allowinsecure", "insecure"])) {
            tls.insert("insecure".into(), json!(true));
        }
        if let Some(alpn) = query_str(&q, &["alpn"]) {
            let list: Vec<String> = alpn
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !list.is_empty() {
                tls.insert("alpn".into(), json!(list));
            }
        }
        let fp = query_str(&q, &["fp", "fingerprint"]).or(if security == "reality" {
            Some("chrome")
        } else {
            None
        });
        if let Some(fp_val) = fp {
            tls.insert(
                "utls".into(),
                json!({ "enabled": true, "fingerprint": fp_val }),
            );
        }
        if security == "reality" {
            let pbk = query_str(&q, &["pbk", "public-key", "public_key"]).ok_or_else(|| {
                GatewayError::InvalidProxySpec(
                    redact_uri_prefix(raw),
                    "VLESS Reality 链接缺少 pbk 公钥参数".into(),
                )
            })?;
            let mut reality = Map::new();
            reality.insert("enabled".into(), json!(true));
            reality.insert("public_key".into(), json!(pbk));
            if let Some(sid) = query_str(&q, &["sid", "short-id", "short_id"]) {
                reality.insert("short_id".into(), json!(sid));
            }
            tls.insert("reality".into(), Value::Object(reality));
        }
        out.insert("tls".into(), Value::Object(tls));
    }

    let net = query_str(&q, &["type", "net"]).unwrap_or("tcp");
    if let Some(transport) = build_transport_from_params(
        net,
        query_str(&q, &["path"]),
        query_str(&q, &["host"]),
        query_str(&q, &["servicename", "service_name"]),
    ) {
        out.insert("transport".into(), transport);
    }

    Ok(ParsedProxyNode {
        name,
        protocol: "vless".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_vmess_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let encoded = raw
        .get("vmess://".len()..)
        .ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "无效 vmess://".into())
        })?
        .trim();
    let decoded = decode_base64_str(encoded).ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "VMess Base64 解码失败".into())
    })?;
    let v: Value = serde_json::from_str(&decoded).map_err(|e| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), format!("VMess JSON 解析失败: {e}"))
    })?;

    let str_field = |key: &str| -> Option<String> {
        v.get(key).and_then(|x| match x {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    };

    let server = str_field("add").ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "VMess 缺少 add 服务器地址".into())
    })?;
    let port: u16 = str_field("port")
        .and_then(|s| s.parse().ok())
        .filter(|&p| p > 0)
        .ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "VMess 缺少有效 port 端口".into())
        })?;
    let uuid = str_field("id").ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "VMess 缺少 id UUID".into())
    })?;
    let alter_id: u32 = str_field("aid").and_then(|s| s.parse().ok()).unwrap_or(0);
    let security = str_field("scy").unwrap_or_else(|| "auto".into());
    let name = str_field("ps").unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("vmess"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("uuid".into(), json!(uuid));
    out.insert("security".into(), json!(security));
    out.insert("alter_id".into(), json!(alter_id));

    let tls_flag = str_field("tls").unwrap_or_default().to_ascii_lowercase();
    if tls_flag == "tls" || tls_flag == "1" || tls_flag == "true" {
        let mut tls = Map::new();
        tls.insert("enabled".into(), json!(true));
        if let Some(sni) = str_field("sni").or_else(|| str_field("host")) {
            tls.insert("server_name".into(), json!(sni));
        }
        if let Some(fp) = str_field("fp") {
            tls.insert(
                "utls".into(),
                json!({ "enabled": true, "fingerprint": fp }),
            );
        }
        if let Some(alpn) = str_field("alpn") {
            let list: Vec<String> = alpn
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !list.is_empty() {
                tls.insert("alpn".into(), json!(list));
            }
        }
        out.insert("tls".into(), Value::Object(tls));
    }

    let net = str_field("net").unwrap_or_else(|| "tcp".into());
    let path_v = str_field("path");
    let host_v = str_field("host");
    if let Some(transport) =
        build_transport_from_params(&net, path_v.as_deref(), host_v.as_deref(), path_v.as_deref())
    {
        out.insert("transport".into(), transport);
    }

    Ok(ParsedProxyNode {
        name,
        protocol: "vmess".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_trojan_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let url = Url::parse(raw)
        .map_err(|e| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), e.to_string()))?;
    let password = url_combined_password(&url);
    if password.trim().is_empty() {
        return Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "Trojan 链接缺少密码".into(),
        ));
    }
    let server = clean_host(&url).ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "Trojan 链接缺少服务器地址".into())
    })?;
    let port = require_nonzero_port(url.port().unwrap_or(443), raw)?;
    let q = query_map(&url);
    let name = url
        .fragment()
        .map(pct_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("trojan"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("password".into(), json!(password));

    let mut tls = Map::new();
    tls.insert("enabled".into(), json!(true));
    if let Some(sni) = query_str(&q, &["sni", "peer", "servername"]) {
        tls.insert("server_name".into(), json!(sni));
    }
    if is_truthy(query_str(&q, &["allowinsecure", "insecure"])) {
        tls.insert("insecure".into(), json!(true));
    }
    if let Some(fp) = query_str(&q, &["fp", "fingerprint"]) {
        tls.insert(
            "utls".into(),
            json!({ "enabled": true, "fingerprint": fp }),
        );
    }
    if let Some(alpn) = query_str(&q, &["alpn"]) {
        let list: Vec<String> = alpn
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            tls.insert("alpn".into(), json!(list));
        }
    }
    out.insert("tls".into(), Value::Object(tls));

    let net = query_str(&q, &["type", "net"]).unwrap_or("tcp");
    if let Some(transport) = build_transport_from_params(
        net,
        query_str(&q, &["path"]),
        query_str(&q, &["host"]),
        query_str(&q, &["servicename", "service_name"]),
    ) {
        out.insert("transport".into(), transport);
    }

    Ok(ParsedProxyNode {
        name,
        protocol: "trojan".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_ss_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let rest = raw
        .get("ss://".len()..)
        .ok_or_else(|| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "无效 ss://".into()))?
        .trim();
    let (main_part, fragment) = match rest.split_once('#') {
        Some((m, f)) => (m, Some(pct_decode(f))),
        None => (rest, None),
    };
    let (main_no_query, query_opt) = match main_part.split_once('?') {
        Some((m, q)) => (m.trim_end_matches('/'), Some(q)),
        None => (main_part.trim_end_matches('/'), None),
    };

    let (method, password, server, port) = if let Some((userinfo, hostport)) =
        main_no_query.rsplit_once('@')
    {
        let decoded_ui = if userinfo.contains(':') {
            pct_decode(userinfo)
        } else {
            decode_base64_str(&pct_decode(userinfo)).ok_or_else(|| {
                GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS userinfo 解码失败".into())
            })?
        };
        let (m, p) = decoded_ui.split_once(':').ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS 缺少 method:password".into())
        })?;
        let (h, pt) = split_host_port(hostport).ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS 服务器地址或端口无效".into())
        })?;
        (m.to_string(), p.to_string(), h, pt)
    } else {
        // Legacy full-base64 format: ss://base64(method:password@host:port)
        let decoded = decode_base64_str(main_no_query).ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS Base64 解码失败".into())
        })?;
        let (ui, hp) = decoded.rsplit_once('@').ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS 缺少 @ 分隔符".into())
        })?;
        let (m, p) = ui.split_once(':').ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS 缺少 method:password".into())
        })?;
        let (h, pt) = split_host_port(hp).ok_or_else(|| {
            GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "SS 服务器地址或端口无效".into())
        })?;
        (m.to_string(), p.to_string(), h, pt)
    };

    let name = fragment
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("shadowsocks"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("method".into(), json!(method));
    out.insert("password".into(), json!(password));

    // Preserve SIP002/SIP003 transport plugins instead of silently stripping them;
    // reject unsupported plugins explicitly so users never import broken plain-SS nodes.
    if let Some(q_str) = query_opt {
        let q = parse_raw_query(q_str);
        if let Some(plugin_raw) = query_str(&q, &["plugin"]) {
            let (plugin_name, plugin_opts) = match plugin_raw.split_once(';') {
                Some((n, o)) => (n, Some(o)),
                None => (plugin_raw, None),
            };
            let (canonical, opts) =
                normalize_ss_plugin(plugin_name, plugin_opts, &redact_uri_prefix(raw))?;
            out.insert("plugin".into(), json!(canonical));
            if let Some(opts_val) = opts {
                out.insert("plugin_opts".into(), json!(opts_val));
            }
        }
    }

    Ok(ParsedProxyNode {
        name,
        protocol: "ss".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_hysteria2_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let normalized = if raw.to_ascii_lowercase().starts_with("hy2://") {
        format!("hysteria2://{}", &raw["hy2://".len()..])
    } else {
        raw.to_string()
    };
    let url = Url::parse(&normalized)
        .map_err(|e| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), e.to_string()))?;
    let password = url_combined_password(&url);
    let server = clean_host(&url).ok_or_else(|| {
        GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "Hysteria2 链接缺少服务器地址".into(),
        )
    })?;
    let port = require_nonzero_port(url.port().unwrap_or(443), raw)?;
    let q = query_map(&url);
    let name = url
        .fragment()
        .map(pct_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("hysteria2"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    if !password.is_empty() {
        out.insert("password".into(), json!(password));
    }

    if let Some(obfs_type) = query_str(&q, &["obfs"])
        && obfs_type.eq_ignore_ascii_case("salamander")
    {
        let mut obfs = Map::new();
        obfs.insert("type".into(), json!("salamander"));
        if let Some(opw) = query_str(&q, &["obfs-password", "obfs_password"]) {
            obfs.insert("password".into(), json!(opw));
        }
        out.insert("obfs".into(), Value::Object(obfs));
    }

    let mut tls = Map::new();
    tls.insert("enabled".into(), json!(true));
    if let Some(sni) = query_str(&q, &["sni", "peer"]) {
        tls.insert("server_name".into(), json!(sni));
    }
    if is_truthy(query_str(&q, &["insecure", "allowinsecure"])) {
        tls.insert("insecure".into(), json!(true));
    }
    out.insert("tls".into(), Value::Object(tls));

    Ok(ParsedProxyNode {
        name,
        protocol: "hysteria2".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_anytls_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let url = Url::parse(raw)
        .map_err(|e| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), e.to_string()))?;
    let password = url_combined_password(&url);
    if password.trim().is_empty() {
        return Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "AnyTLS 链接缺少密码".into(),
        ));
    }
    let server = clean_host(&url).ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "AnyTLS 链接缺少服务器地址".into())
    })?;
    let port = require_nonzero_port(url.port().unwrap_or(443), raw)?;
    let q = query_map(&url);
    let name = url
        .fragment()
        .map(pct_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("anytls"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("password".into(), json!(password));

    let mut tls = Map::new();
    tls.insert("enabled".into(), json!(true));
    if let Some(sni) = query_str(&q, &["sni", "servername", "peer"]) {
        tls.insert("server_name".into(), json!(sni));
    }
    if is_truthy(query_str(&q, &["insecure", "allowinsecure", "skip-cert-verify"])) {
        tls.insert("insecure".into(), json!(true));
    }
    if let Some(alpn) = query_str(&q, &["alpn"]) {
        let list: Vec<String> = alpn
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            tls.insert("alpn".into(), json!(list));
        }
    }
    if let Some(fp) = query_str(&q, &["fp", "fingerprint"]) {
        tls.insert("utls".into(), json!({ "enabled": true, "fingerprint": fp }));
    }
    out.insert("tls".into(), Value::Object(tls));

    Ok(ParsedProxyNode {
        name,
        protocol: "anytls".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}

pub(crate) fn parse_tuic_uri(raw: &str) -> GatewayResult<ParsedProxyNode> {
    let url = Url::parse(raw)
        .map_err(|e| GatewayError::InvalidProxySpec(redact_uri_prefix(raw), e.to_string()))?;
    let uuid = pct_decode(url.username());
    if uuid.trim().is_empty() {
        return Err(GatewayError::InvalidProxySpec(
            redact_uri_prefix(raw),
            "TUIC 链接缺少 UUID".into(),
        ));
    }
    let password = url.password().map(pct_decode).unwrap_or_default();
    let server = clean_host(&url).ok_or_else(|| {
        GatewayError::InvalidProxySpec(redact_uri_prefix(raw), "TUIC 链接缺少服务器地址".into())
    })?;
    let port = require_nonzero_port(url.port().unwrap_or(443), raw)?;
    let q = query_map(&url);
    let name = url
        .fragment()
        .map(pct_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));

    let mut out = Map::new();
    out.insert("type".into(), json!("tuic"));
    out.insert("tag".into(), json!("proxy"));
    out.insert("server".into(), json!(server));
    out.insert("server_port".into(), json!(port));
    out.insert("uuid".into(), json!(uuid));
    if !password.is_empty() {
        out.insert("password".into(), json!(password));
    }
    if let Some(cc) = query_str(&q, &["congestion_control", "congestion-controller"]) {
        out.insert("congestion_control".into(), json!(cc));
    }
    if let Some(mode) = query_str(&q, &["udp_relay_mode", "udp-relay-mode"]) {
        out.insert("udp_relay_mode".into(), json!(mode));
    }

    let mut tls = Map::new();
    tls.insert("enabled".into(), json!(true));
    if let Some(sni) = query_str(&q, &["sni", "servername", "peer"]) {
        tls.insert("server_name".into(), json!(sni));
    }
    if is_truthy(query_str(&q, &["insecure", "allowinsecure", "allow_insecure"])) {
        tls.insert("insecure".into(), json!(true));
    }
    if let Some(alpn) = query_str(&q, &["alpn"]) {
        let list: Vec<String> = alpn
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            tls.insert("alpn".into(), json!(list));
        }
    }
    out.insert("tls".into(), Value::Object(tls));

    Ok(ParsedProxyNode {
        name,
        protocol: "tuic".into(),
        server,
        port,
        raw_uri: raw.to_string(),
        outbound: Value::Object(out),
    })
}
