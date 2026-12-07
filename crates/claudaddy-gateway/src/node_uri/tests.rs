use super::*;

#[test]
fn parses_vless_reality_trojan_vmess_ss_hysteria2_uris() {
    let vless = "vless://11111111-2222-3333-4444-555555555555@jp.example.com:443?encryption=none&flow=xtls-rprx-vision&security=reality&sni=www.microsoft.com&fp=chrome&pbk=AbCdEf123456&sid=1a2b&type=tcp#%E6%97%A5%E6%9C%AC%E4%B8%9C%E4%BA%AC";
    let n1 = parse_proxy_node(vless).unwrap();
    assert_eq!(n1.protocol, "vless");
    assert_eq!(n1.name, "日本东京");
    assert_eq!(n1.server, "jp.example.com");
    assert_eq!(n1.port, 443);
    assert_eq!(n1.outbound["tls"]["reality"]["public_key"], "AbCdEf123456");
    assert!(!n1.redacted_display().contains("11111111"));

    let vmess_json = json!({
        "v": "2", "ps": "美西LA", "add": "la.example.com", "port": "443",
        "id": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "aid": "0",
        "net": "ws", "path": "/ws", "host": "la.example.com", "tls": "tls"
    });
    let vmess = format!("vmess://{}", STANDARD.encode(vmess_json.to_string()));
    let n2 = parse_proxy_node(&vmess).unwrap();
    assert_eq!(n2.protocol, "vmess");
    assert_eq!(n2.name, "美西LA");
    assert_eq!(n2.outbound["transport"]["type"], "ws");
    assert_eq!(n2.outbound["transport"]["path"], "/ws");

    let trojan = "trojan://supersecret@us.example.com:8443?sni=us.example.com&type=grpc&serviceName=mygrpc#US-East";
    let n3 = parse_proxy_node(trojan).unwrap();
    assert_eq!(n3.protocol, "trojan");
    assert_eq!(n3.name, "US-East");
    assert_eq!(n3.outbound["transport"]["service_name"], "mygrpc");
    assert!(!n3.redacted_display().contains("supersecret"));

    let ss_ui = URL_SAFE_NO_PAD.encode("aes-256-gcm:mypassword");
    let ss = format!("ss://{ss_ui}@sg.example.com:8388#SG-Node");
    let n4 = parse_proxy_node(&ss).unwrap();
    assert_eq!(n4.protocol, "ss");
    assert_eq!(n4.outbound["method"], "aes-256-gcm");
    assert_eq!(n4.outbound["password"], "mypassword");

    let hy2 = "hysteria2://hy2pass@uk.example.com:443?sni=uk.example.com&obfs=salamander&obfs-password=obfspw#UK-London";
    let n5 = parse_proxy_node(hy2).unwrap();
    assert_eq!(n5.protocol, "hysteria2");
    assert_eq!(n5.outbound["obfs"]["type"], "salamander");
    assert_eq!(n5.outbound["obfs"]["password"], "obfspw");
}

#[test]
fn preserves_plus_and_ampersand_in_uri_credentials_and_fragments() {
    let trojan = "trojan://a+b&c%401@us.example.com:443?sni=us.example.com#US+East&Fast";
    let node = parse_proxy_node(trojan).unwrap();
    assert_eq!(node.outbound["password"], "a+b&c@1");
    assert_eq!(node.name, "US+East&Fast");

    let hy2 = "hysteria2://pass+1&2@uk.example.com:443?obfs=salamander&obfs-password=k+1#UK+1&2";
    let n2 = parse_proxy_node(hy2).unwrap();
    assert_eq!(n2.outbound["password"], "pass+1&2");
    assert_eq!(n2.outbound["obfs"]["password"], "k+1");
    assert_eq!(n2.name, "UK+1&2");
}

#[test]
fn preserves_supported_ss_plugins_and_rejects_unsupported_plugins() {
    let ss_ui = URL_SAFE_NO_PAD.encode("aes-256-gcm:pw+1");
    let ss_obfs = format!(
        "ss://{ss_ui}@sg.example.com:8388/?plugin=simple-obfs%3Bobfs%3Dhttp%3Bobfs-host%3Dwww.bing.com#SG-Obfs"
    );
    let n1 = parse_proxy_node(&ss_obfs).unwrap();
    assert_eq!(n1.outbound["plugin"], "obfs-local");
    assert_eq!(n1.outbound["plugin_opts"], "obfs=http;obfs-host=www.bing.com");

    let ss_v2 = format!(
        "ss://{ss_ui}@sg.example.com:8388/?plugin=v2ray-plugin%3Btls%3Bhost%3Dcdn.example.com%3Bpath%3D%2Fws#SG-V2"
    );
    let n2 = parse_proxy_node(&ss_v2).unwrap();
    assert_eq!(n2.outbound["plugin"], "v2ray-plugin");
    assert_eq!(n2.outbound["plugin_opts"], "tls;host=cdn.example.com;path=/ws");

    let ss_unsupported = format!(
        "ss://{ss_ui}@sg.example.com:8388/?plugin=shadow-tls%3Bhost%3Dexample.com#SG-Unsupported"
    );
    let err = parse_proxy_node(&ss_unsupported).unwrap_err();
    assert!(err.to_string().contains("shadow-tls"));

    // Clash YAML: supported obfs preserved, unsupported shadow-tls skipped with warning
    let clash = r#"
proxies:
  - name: "SS-Obfs"
    type: ss
    server: obfs.example.com
    port: 8388
    cipher: aes-256-gcm
    password: secret
    plugin: obfs
    plugin-opts:
      mode: tls
      host: www.bing.com
  - name: "SS-V2"
    type: ss
    server: v2.example.com
    port: 443
    cipher: chacha20-ietf-poly1305
    password: secret
    plugin: v2ray-plugin
    plugin-opts:
      mode: websocket
      tls: true
      host: cdn.example.com
      path: /ws
  - name: "SS-ShadowTls"
    type: ss
    server: bad.example.com
    port: 443
    cipher: aes-256-gcm
    password: secret
    plugin: shadow-tls
    plugin-opts:
      host: example.com
"#;
    let report = parse_subscription_nodes_with_warnings(clash);
    assert_eq!(report.nodes.len(), 2);
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].contains("shadow-tls"));

    let p1 = parse_proxy_node(&report.nodes[0].raw_uri).unwrap();
    assert_eq!(p1.outbound["plugin"], "obfs-local");
    assert_eq!(p1.outbound["plugin_opts"], "obfs=tls;obfs-host=www.bing.com");

    let p2 = parse_proxy_node(&report.nodes[1].raw_uri).unwrap();
    assert_eq!(p2.outbound["plugin"], "v2ray-plugin");
    assert_eq!(
        p2.outbound["plugin_opts"],
        "mode=websocket;tls;host=cdn.example.com;path=/ws"
    );
}

#[test]
fn parses_clash_yaml_and_base64_subscriptions() {
    let clash = r#"
proxies:
  - name: "日本-东京-01"
    type: vless
    server: jp1.example.com
    port: 443
    uuid: 11111111-2222-3333-4444-555555555555
    tls: true
    servername: www.microsoft.com
    flow: xtls-rprx-vision
    reality-opts:
      public-key: PubKeyXYZ
      short-id: 99aa
  - name: "美国-纽约-02"
    type: trojan
    server: ny1.example.com
    port: 443
    password: secret-password
    sni: ny1.example.com
"#;
    let nodes = parse_subscription_nodes(clash);
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].name, "日本-东京-01");
    assert_eq!(nodes[1].name, "美国-纽约-02");
    let parsed = parse_proxy_node(&nodes[0].raw_uri).unwrap();
    assert_eq!(parsed.outbound["type"], "vless");
    assert_eq!(parsed.outbound["tls"]["reality"]["public_key"], "PubKeyXYZ");

    let sub_plain =
        "trojan://pw1@a.example.com:443#NodeA\nss://YWVzLTI1Ni1nY206cHcy@b.example.com:8388#NodeB\n";
    let sub_b64 = STANDARD.encode(sub_plain);
    let sub_nodes = parse_subscription_nodes(&sub_b64);
    assert_eq!(sub_nodes.len(), 2);
    assert_eq!(sub_nodes[0].name, "NodeA");
    assert_eq!(sub_nodes[1].name, "NodeB");
}

#[test]
fn handles_clash_verge_duplicate_keys_numeric_fields_anytls_hy2_and_providers() {
    let broken_siblings = "\u{feff}dns:\n  enable: true\n  enable: true\nproxies:\n  - name: \"JP-AnyTLS\"\n    type: anytls\n    server: jp.example.com\n    port: 443\n    password: 12345678\n    sni: jp.example.com\n    alpn:\n      - h2\n  - name: \"US-Hy2\"\n    type: hy2\n    server: us.example.com\n    ports: \"20000-20010\"\n    password: 99887766\n    sni: us.example.com\n  - name: \"SG-TUIC\"\n    type: tuic\n    server: sg.example.com\n    port: 8443\n    uuid: 11111111-2222-3333-4444-555555555555\n    password: 42\n    congestion-controller: bbr\n";
    let nodes = parse_subscription_nodes(broken_siblings);
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[0].protocol, "anytls");
    assert_eq!(nodes[1].protocol, "hysteria2");
    assert_eq!(nodes[1].port, 20000);
    assert_eq!(nodes[2].protocol, "tuic");
    let anytls = parse_proxy_node(&nodes[0].raw_uri).unwrap();
    assert_eq!(anytls.outbound["password"], "12345678");
    assert_eq!(anytls.outbound["tls"]["alpn"][0], "h2");

    let provider_yaml = "proxy-providers:\n  airport:\n    type: http\n    url: \"https://sub.example.com/clash.yaml\"\n";
    let urls = extract_clash_proxy_provider_urls(provider_yaml);
    assert_eq!(urls, vec!["https://sub.example.com/clash.yaml"]);

    // Plain/Base64 anytls:// and tuic:// URIs + sing-box JSON
    let uri_list = "anytls://pw123@23.148.204.157:443?sni=us.example.com&alpn=h2#US-AnyTLS\ntuic://11111111-2222-3333-4444-555555555555:pw456@sg.example.com:8443?sni=sg.example.com&congestion_control=bbr#SG-TUIC\n";
    let b64_uris = STANDARD.encode(uri_list);
    let parsed_uris = parse_subscription_nodes(&b64_uris);
    assert_eq!(parsed_uris.len(), 2);
    assert_eq!(parsed_uris[0].protocol, "anytls");
    assert_eq!(parsed_uris[1].protocol, "tuic");

    let sb_json = r#"{"outbounds":[{"type":"anytls","tag":"JP-JSON","server":"64.204.67.129","server_port":443,"password":"p"}]}"#;
    let parsed_sb = parse_subscription_nodes(sb_json);
    assert_eq!(parsed_sb.len(), 1);
    assert_eq!(parsed_sb[0].name, "JP-JSON");

    let cfg = build_singbox_config_json(10808, &anytls);
    assert_eq!(cfg["route"]["auto_detect_interface"], json!(true));
    assert_eq!(cfg["route"]["default_domain_resolver"], json!("local-dns"));
}
