use serde_json::{Map, Value, json};

use super::{
    SingBoxEnvelope, SubscriptionNodeItem, SubscriptionParseReport, build_transport_from_params,
    encode_singbox_envelope, normalize_ss_plugin,
};
use crate::proxy_spec::StaticProxySpec;

pub(crate) fn parse_clash_yaml_proxies_with_warnings(yaml_str: &str) -> SubscriptionParseReport {
    let mut report = SubscriptionParseReport::default();
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(yaml_str) else {
        return report;
    };
    let Some(proxies) = doc.get("proxies").and_then(|v| v.as_sequence()) else {
        return report;
    };
    for entry in proxies {
        match clash_entry_to_node(entry) {
            Ok(Some(item)) => report.nodes.push(item),
            Ok(None) => {}
            Err(reason) => report.warnings.push(reason),
        }
    }
    report
}

fn yaml_str<'a>(m: &'a serde_yaml::Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = m.get(*k).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t);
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
            {
                return Some(p);
            }
            if let Some(s) = v.as_str()
                && let Ok(p) = s.trim().parse::<u16>()
            {
                return Some(p);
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
            if let Some(s) = v.as_str() {
                return matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
            }
        }
    }
    false
}

fn clash_transport(entry: &serde_yaml::Value) -> Option<Value> {
    let net = yaml_str(entry, &["network"])
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    match net.as_str() {
        "ws" => {
            let ws_opts = entry.get("ws-opts");
            let path = ws_opts.and_then(|o| yaml_str(o, &["path"]));
            let host = ws_opts
                .and_then(|o| o.get("headers"))
                .and_then(|h| yaml_str(h, &["Host", "host"]));
            build_transport_from_params("ws", path, host, None)
        }
        "grpc" => {
            let sn = entry
                .get("grpc-opts")
                .and_then(|o| yaml_str(o, &["grpc-service-name", "service-name"]));
            build_transport_from_params("grpc", None, None, sn)
        }
        "h2" | "http" => {
            let opts = entry.get("h2-opts").or_else(|| entry.get("http-opts"));
            let path = opts.and_then(|o| yaml_str(o, &["path"]));
            let host = opts.and_then(|o| o.get("host")).and_then(|h| {
                h.as_str().or_else(|| {
                    h.as_sequence()
                        .and_then(|seq| seq.first())
                        .and_then(|x| x.as_str())
                })
            });
            build_transport_from_params("http", path, host, None)
        }
        _ => None,
    }
}

fn build_clash_ss_plugin_opts(canonical_plugin: &str, opts: &serde_yaml::Value) -> Option<String> {
    let map = opts.as_mapping()?;
    let mut parts = Vec::new();
    match canonical_plugin {
        "obfs-local" => {
            if let Some(mode) = yaml_str(opts, &["mode"]) {
                parts.push(format!("obfs={mode}"));
            }
            if let Some(host) = yaml_str(opts, &["host"]) {
                parts.push(format!("obfs-host={host}"));
            }
        }
        "v2ray-plugin" => {
            if let Some(mode) = yaml_str(opts, &["mode"]) {
                parts.push(format!("mode={mode}"));
            }
            if yaml_bool(opts, &["tls"]) {
                parts.push("tls".to_string());
            }
            if let Some(host) = yaml_str(opts, &["host"]) {
                parts.push(format!("host={host}"));
            }
            if let Some(path) = yaml_str(opts, &["path"]) {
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
                if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                    parts.push(format!("{ks}={vs}"));
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(";"))
}

fn clash_entry_to_node(entry: &serde_yaml::Value) -> Result<Option<SubscriptionNodeItem>, String> {
    let Some(ptype) = yaml_str(entry, &["type"]).map(|s| s.to_ascii_lowercase()) else {
        return Ok(None);
    };
    let Some(server) = yaml_str(entry, &["server"]).map(str::to_string) else {
        return Ok(None);
    };
    let Some(port) = yaml_u16(entry, &["port"]) else {
        return Ok(None);
    };
    let name = yaml_str(entry, &["name"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("{server}:{port}"));

    if ptype == "socks5" || ptype == "http" {
        let user = yaml_str(entry, &["username"]);
        let pass = yaml_str(entry, &["password"]);
        let raw_uri = match (user, pass) {
            (Some(u), Some(p)) => format!("{ptype}://{u}:{p}@{server}:{port}"),
            (Some(u), None) => format!("{ptype}://{u}@{server}:{port}"),
            _ => format!("{ptype}://{server}:{port}"),
        };
        let preview = StaticProxySpec::parse(&raw_uri)
            .map(|s| s.redacted_display())
            .unwrap_or_else(|_| format!("{ptype}://{server}:{port}"));
        return Ok(Some(SubscriptionNodeItem {
            name,
            protocol: ptype,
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
            let Some(uuid) = yaml_str(entry, &["uuid"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("vless"));
            out.insert("uuid".into(), json!(uuid));
            if let Some(flow) = yaml_str(entry, &["flow"]) {
                out.insert("flow".into(), json!(flow));
            }
            if yaml_bool(entry, &["tls"]) || entry.get("reality-opts").is_some() {
                let mut tls = Map::new();
                tls.insert("enabled".into(), json!(true));
                if let Some(sni) = yaml_str(entry, &["servername", "sni"]) {
                    tls.insert("server_name".into(), json!(sni));
                }
                if yaml_bool(entry, &["skip-cert-verify"]) {
                    tls.insert("insecure".into(), json!(true));
                }
                let fp = yaml_str(entry, &["client-fingerprint"])
                    .or_else(|| entry.get("reality-opts").map(|_| "chrome"));
                if let Some(fp_val) = fp {
                    tls.insert(
                        "utls".into(),
                        json!({ "enabled": true, "fingerprint": fp_val }),
                    );
                }
                if let Some(ro) = entry.get("reality-opts")
                    && let Some(pbk) = yaml_str(ro, &["public-key"])
                {
                    let mut reality = Map::new();
                    reality.insert("enabled".into(), json!(true));
                    reality.insert("public_key".into(), json!(pbk));
                    if let Some(sid) = yaml_str(ro, &["short-id"]) {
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
            let Some(uuid) = yaml_str(entry, &["uuid"]) else {
                return Ok(None);
            };
            let alter_id = yaml_u16(entry, &["alterId", "alter-id"]).unwrap_or(0);
            let cipher = yaml_str(entry, &["cipher"]).unwrap_or("auto");
            out.insert("type".into(), json!("vmess"));
            out.insert("uuid".into(), json!(uuid));
            out.insert("alter_id".into(), json!(alter_id));
            out.insert("security".into(), json!(cipher));
            if yaml_bool(entry, &["tls"]) {
                let mut tls = Map::new();
                tls.insert("enabled".into(), json!(true));
                if let Some(sni) = yaml_str(entry, &["servername", "sni"]) {
                    tls.insert("server_name".into(), json!(sni));
                }
                if yaml_bool(entry, &["skip-cert-verify"]) {
                    tls.insert("insecure".into(), json!(true));
                }
                if let Some(fp) = yaml_str(entry, &["client-fingerprint"]) {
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
            let Some(password) = yaml_str(entry, &["password"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("trojan"));
            out.insert("password".into(), json!(password));
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_str(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            if let Some(fp) = yaml_str(entry, &["client-fingerprint"]) {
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
            let Some(method) = yaml_str(entry, &["cipher", "method"]) else {
                return Ok(None);
            };
            let Some(password) = yaml_str(entry, &["password"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("shadowsocks"));
            out.insert("method".into(), json!(method));
            out.insert("password".into(), json!(password));

            if let Some(plugin_raw) = yaml_str(entry, &["plugin"]) {
                let (canonical, _) = normalize_ss_plugin(plugin_raw, None, &name)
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
        "hysteria2" => {
            let Some(password) = yaml_str(entry, &["password", "auth"]) else {
                return Ok(None);
            };
            out.insert("type".into(), json!("hysteria2"));
            out.insert("password".into(), json!(password));
            if let Some(obfs) = yaml_str(entry, &["obfs"])
                && obfs.eq_ignore_ascii_case("salamander")
            {
                let mut o = Map::new();
                o.insert("type".into(), json!("salamander"));
                if let Some(pw) = yaml_str(entry, &["obfs-password"]) {
                    o.insert("password".into(), json!(pw));
                }
                out.insert("obfs".into(), Value::Object(o));
            }
            let mut tls = Map::new();
            tls.insert("enabled".into(), json!(true));
            if let Some(sni) = yaml_str(entry, &["sni", "servername"]) {
                tls.insert("server_name".into(), json!(sni));
            }
            if yaml_bool(entry, &["skip-cert-verify"]) {
                tls.insert("insecure".into(), json!(true));
            }
            out.insert("tls".into(), Value::Object(tls));
            "hysteria2"
        }
        _ => return Ok(None),
    };

    let env = SingBoxEnvelope {
        name: name.clone(),
        protocol: protocol_label.to_string(),
        server: server.clone(),
        port,
        outbound: Value::Object(out),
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
