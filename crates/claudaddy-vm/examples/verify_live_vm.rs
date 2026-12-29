use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine as _;
use claudaddy_core::{
    AppPaths, DEFAULT_CHROMIUM_USER_AGENT, DeviceFingerprintConfig, ProfileConfig,
    StaticProxyConfig,
};
use claudaddy_vm::{MacVzBackend, MountSpec, VmBackend, probe_chromium_cdp};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// End-to-end live verification using the exact production `MacVzBackend`:
/// 1. Clones golden Debian arm64 disk via APFS CoW into an ephemeral Japanese-region profile.
/// 2. Boots VM via signed `claudaddy-vz-helper` (with fixed VZMACAddress) + Rust `RunningUnixGateway`.
/// 3. Verifies live Virtio serial console (`subscribe_console` + `write_console`),
///    VirtioFS workspace mount, custom hostname, custom MAC address on eth0, custom /etc/machine-id,
///    Asia/Tokyo timezone, ja_JP.UTF-8 locale (zero setlocale warnings), Node 22, official `claude`,
///    Chromium, ZeroLeakGateway DNS lock, AND non-destructive `/root/.claude.json` preservation!
/// 4. Connects from macOS host to VM Chromium CDP over `127.0.0.1:<host_port>` -> `10.200.0.2:9222`,
///    verifies real JS device fingerprint (`!HeadlessChrome`, `webdriver === false`, `Asia/Tokyo`,
///    `ja-JP`), navigates a live page, captures a real PNG screenshot, and verifies bytes.
/// 5. Cleanly powers off and deletes the ephemeral test profile directory.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = AppPaths::resolve();
    let helper = PathBuf::from("platform/macos-vz-helper/.build/release/claudaddy-vz-helper");
    assert!(helper.exists(), "missing {}", helper.display());

    let profile_id = format!("live-e2e-{}", std::process::id());
    let mut profile = ProfileConfig::new(profile_id.clone(), "Live E2E Fingerprint Check", 18199)?;
    profile.static_proxy = StaticProxyConfig {
        enabled: false,
        raw_spec: None,
        kill_switch: false,
        last_country_code: Some("JP".into()),
        last_timezone: Some("Asia/Tokyo".into()),
        ..Default::default()
    };
    profile.vm.cpus = 2;
    profile.vm.memory_mb = 2048;
    profile.vm.chromium_cdp_port = 0; // auto-bind clean host port
    profile.fingerprint = DeviceFingerprintConfig {
        timezone: "Asia/Tokyo".into(),
        locale: "ja_JP.UTF-8".into(),
        accept_language: "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7".into(),
        hostname: "tok-dev-991a".into(),
        mac_address: "02:44:55:66:77:88".into(),
        machine_id: "a1b2c3d4e5f60718293a4b5c6d7e8f90".into(),
        user_agent: DEFAULT_CHROMIUM_USER_AGENT.into(),
        viewport_width: 1512,
        viewport_height: 982,
        device_scale_factor: 1.0,
    };

    let workspace_tmp = tempfile::tempdir()?;
    for (parent, marker) in [("first", "CLAUDADDY_1_1_1_VIRTIOFS_OK"), ("second", "SECOND_PROJECT_CONFIRMED")] {
        let dir = workspace_tmp.path().join(parent).join("demo-proj");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("hello_from_host.txt"), format!("{marker}\n"))?;
        profile.vm.shared_dirs.push(dir.display().to_string());
    }
    profile.vm.apple_bridge_enabled = true;
    let backend = MacVzBackend::new(paths.clone(), Some(helper));
    let mounts: Vec<_> = profile.vm.sync_project_mounts().into_iter().map(|m| MountSpec {
        host_path: PathBuf::from(m.host_path),
        guest_tag: m.guest_name,
        guest_mount_point: m.guest_path,
        read_only: true,
    }).collect();

    println!("[Verify] Booting production MacVzBackend for profile '{profile_id}'...");
    let status = backend.start(&profile, &mounts).await?;
    println!("[Verify] Started VM: {status:#?}");
    let host_cdp_port = status
        .chromium_cdp_port
        .expect("MacVzBackend must expose host_cdp_port");

    let (history, mut rx) = backend.subscribe_console(&profile_id).await?;
    let mut transcript = history;
    let boot_start = Instant::now();
    let mut shell_ready = false;

    while boot_start.elapsed() < Duration::from_secs(60) {
        if let Ok(Ok(chunk)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            transcript.push_str(&chunk);
            if transcript.contains("root@") || transcript.contains("~#") || transcript.contains(":/workspace") {
                shell_ready = true;
                break;
            }
        }
    }
    if !shell_ready {
        backend.write_console(&profile_id, b"\n").await?;
        let nudge_start = Instant::now();
        while nudge_start.elapsed() < Duration::from_secs(10) {
            if let Ok(Ok(chunk)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                transcript.push_str(&chunk);
                if transcript.contains("root@") || transcript.contains('#') {
                    shell_ready = true;
                    break;
                }
            }
        }
    }
    assert!(
        shell_ready,
        "VM serial console never reached interactive root shell!\nTranscript:\n{transcript}"
    );
    println!(
        "[Verify] Interactive root shell ready in {:.2}s!",
        boot_start.elapsed().as_secs_f32()
    );

    // 1. Verify OS/hardware fingerprint + VirtioFS + tools + non-destructive /root/.claude.json merge
    let verify_cmd = concat!(
        "echo __VERIFY_\"\"BEGIN__;",
        "cat /workspace/demo-proj*/hello_from_host.txt;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"apple_swift","arguments":{"working_dir":"/workspace/demo-proj","args":["--version"]}}}' | timeout 12 python3 /run/claudaddy-config/claudaddy-vsock-mcp-proxy | python3 -c 'import json,sys; r=json.load(sys.stdin)["result"]; assert not r["isError"] and "Swift" in r["content"][0]["text"]; print("BRIDGE_" + "VERIFIED")';"#,
        "echo NODE=$(node -v);",
        "echo CLAUDE_BUNDLED=$(test -d /usr/local/lib/node_modules/@anthropic-ai/claude-code && echo YES || echo NO);",
        "echo CLAUDE_LAUNCHER=$(test -x /usr/local/bin/claudaddy-claude && echo OK || echo MISSING);",
        "echo CHROMIUM=$(chromium --version);",
        "echo HOSTNAME=$(hostname);",
        "echo MACHINE_ID=$(cat /etc/machine-id);",
        "echo MAC=$(ip link show eth0 | awk '/link\\/ether/ {print $2}');",
        "echo TZ=$(cat /etc/timezone 2>/dev/null || date +%Z);",
        "echo LANG_VAL=$LANG;",
        "echo LOCALE_ERR=$(locale >/dev/null 2>&1 && echo OK || echo WARN);",
        "echo DNS=$(cat /etc/resolv.conf | tr '\\n' ' ');",
        "echo ENV_BASE=$ANTHROPIC_BASE_URL;",
        "printf '{\"oauthAccount\":{\"accountUuid\":\"keep-me-123\"},\"hasCompletedOnboarding\":true}\\n' > /root/.claude.json;",
        "/usr/local/sbin/claudaddy-guest-boot.sh >/dev/null 2>&1;",
        "echo CLAUDE_JSON=$(node -e 'const j=JSON.parse(require(\"fs\").readFileSync(\"/root/.claude.json\",\"utf8\")); console.log(j.oauthAccount?.accountUuid + \"|\" + Boolean(j.mcpServers?.[\"chrome-devtools\"]) + \"|\" + Boolean(j.mcpServers?.playwright))');",
        "echo __VERIFY_\"\"END__\n"
    );
    backend.write_console(&profile_id, verify_cmd.as_bytes()).await?;

    let cmd_start = Instant::now();
    let mut cmd_out = String::new();
    while cmd_start.elapsed() < Duration::from_secs(25) {
        if let Ok(Ok(chunk)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            cmd_out.push_str(&chunk);
            if cmd_out.contains("__VERIFY_END__") {
                break;
            }
        }
    }
    println!("[Verify] Guest console output:\n{cmd_out}");
    assert!(
        cmd_out.contains("CLAUDADDY_1_1_1_VIRTIOFS_OK"),
        "VirtioFS mount verification failed"
    );
    assert!(cmd_out.contains("SECOND_PROJECT_CONFIRMED"), "second mount missing");
    assert!(cmd_out.contains("BRIDGE_VERIFIED"), "guest MCP round trip failed");
    assert!(cmd_out.contains("NODE=v22."), "Node 22 missing in VM");
    assert!(
        cmd_out.contains("CLAUDE_BUNDLED=NO"),
        "Claude Code should not be pre-bundled in the golden image"
    );
    assert!(
        cmd_out.contains("CLAUDE_LAUNCHER=OK"),
        "/usr/local/bin/claudaddy-claude launcher missing in VM"
    );
    assert!(cmd_out.contains("CHROMIUM=Chromium"), "Chromium missing in VM");
    assert!(
        cmd_out.contains("HOSTNAME=tok-dev-991a"),
        "Per-profile hostname not applied in VM"
    );
    assert!(
        cmd_out.contains("MACHINE_ID=a1b2c3d4e5f60718293a4b5c6d7e8f90"),
        "Per-profile /etc/machine-id not applied in VM"
    );
    assert!(
        cmd_out.contains("MAC=02:44:55:66:77:88"),
        "Per-profile VZMACAddress not applied to eth0"
    );
    assert!(
        cmd_out.contains("TZ=Asia/Tokyo"),
        "Per-profile Asia/Tokyo timezone not applied"
    );
    assert!(
        cmd_out.contains("LANG_VAL=ja_JP.UTF-8"),
        "Per-profile ja_JP.UTF-8 locale not exported"
    );
    assert!(
        cmd_out.contains("LOCALE_ERR=OK"),
        "ja_JP.UTF-8 locale triggered setlocale warning"
    );
    assert!(
        cmd_out.contains("10.200.0.1"),
        "ZeroLeakGateway DNS lock missing in VM"
    );
    assert!(
        cmd_out.contains("CLAUDE_JSON=keep-me-123|true|true"),
        "Non-destructive /root/.claude.json merge failed!"
    );

    // 2. Probe Host -> Guest Chromium CDP via HTTP
    let (_, cdp_token) = backend.cdp_endpoint(&profile_id).await.unwrap();
    let cdp_base = format!("http://127.0.0.1:{host_cdp_port}");
    let mut cdp_status = None;
    for _ in 0..25 {
        let probe = probe_chromium_cdp(&cdp_base, &cdp_token).await;
        if probe.available {
            cdp_status = Some(probe);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let cdp_status = cdp_status.expect("Host -> Guest Chromium CDP not reachable!");
    println!("[Verify] LIVE Host -> Guest CDP status: {cdp_status:#?}");

    // 2b. Verify Host -> Guest Agent Daemon (port 9223) with strict Bearer auth
    let (agent_port, agent_token) = backend
        .host_agent_endpoint(&profile_id)
        .await
        .expect("MacVzBackend must expose host_agent_endpoint");
    let http = reqwest::Client::builder().no_proxy().build()?;
    let unauth = http
        .get(format!("http://127.0.0.1:{agent_port}/v1/status"))
        .send()
        .await?;
    assert_eq!(
        unauth.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "Agent daemon must reject unauthenticated requests!"
    );
    let agent_st: Value = http
        .get(format!("http://127.0.0.1:{agent_port}/v1/status"))
        .bearer_auth(&agent_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    println!("[Verify] LIVE Host -> Guest Agent Daemon /v1/status: {agent_st:#}");
    http.post(format!("http://127.0.0.1:{agent_port}/v1/console/resize"))
        .bearer_auth(&agent_token)
        .json(&json!({ "cols": 113, "rows": 37 }))
        .send().await?.error_for_status()?;
    backend.write_console(&profile_id, b"printf 'SIZE=%s\\n' \"$(stty size)\"\n").await?;
    let mut size_output = String::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !size_output.contains("SIZE=37 113") {
            size_output.push_str(&rx.recv().await?);
        }
        Ok::<_, tokio::sync::broadcast::error::RecvError>(())
    }).await??;
    println!("[Verify] Guest serial terminal size confirmed at 113 columns and 37 rows.");
    let shared_claude_present = paths.shared_claude_dir().join("bin/claude").exists();
    assert_eq!(
        agent_st["claude_installed"].as_bool(),
        Some(shared_claude_present),
        "claude_installed must match shared-claude VirtioFS store presence"
    );
    if shared_claude_present {
        assert!(
            agent_st["claude_version"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()),
            "Shared Claude Code must return a valid version string inside the VM"
        );
    }
    assert!(
        agent_st["projects"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|p| p["name"] == "demo-proj")),
        "Agent daemon must list VirtioFS mounted workspace folder 'demo-proj'"
    );

    // 3. Open real CDP WebSocket session, verify native JS fingerprint & capture PNG screenshot!
    let tabs: Vec<Value> = http
        .get(format!("{cdp_base}/json/list")).header("x-claudaddy-cdp", &cdp_token)
        .send()
        .await?
        .json()
        .await?;
    let ws_raw = tabs
        .iter()
        .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        .and_then(|t| t.get("webSocketDebuggerUrl").and_then(|v| v.as_str()))
        .expect("No page target in VM Chromium /json/list");

    let ws_path = ws_raw
        .find("/devtools/")
        .map(|i| &ws_raw[i..])
        .expect("invalid ws path");
    let ws_url = format!("ws://127.0.0.1:{host_cdp_port}{ws_path}");
    println!("[Verify] Connecting CDP WebSocket: {ws_url}");

    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = ws_url.into_client_request().map_err(|e| e.to_string())?;
        request.headers_mut().insert("x-claudaddy-cdp", cdp_token.parse().map_err(|_| "无效的 CDP 授权")?);
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await?;
    ws.send(Message::Text(
        json!({"id": 1, "method": "Page.enable"}).to_string().into(),
    ))
    .await?;
    ws.send(Message::Text(
        json!({
            "id": 2,
            "method": "Page.navigate",
            "params": {
                "url": "data:text/html;charset=utf-8,%3Ctitle%3EClauDaddy%201.1.2%20FP%3C/title%3E%3Ch1%20style='font-family:sans-serif;color:%232563eb'%3EClauDaddy%201.1.2%20Tokyo%20Fingerprint%20OK%3C/h1%3E"
            }
        })
        .to_string()
        .into(),
    ))
    .await?;

    tokio::time::sleep(Duration::from_millis(800)).await;
    ws.send(Message::Text(
        json!({
            "id": 3,
            "method": "Runtime.evaluate",
            "params": {
                "expression": "JSON.stringify({ ua: navigator.userAgent, webdriver: navigator.webdriver, tz: Intl.DateTimeFormat().resolvedOptions().timeZone, lang: navigator.language, langs: navigator.languages })",
                "returnByValue": true
            }
        })
        .to_string()
        .into(),
    ))
    .await?;
    ws.send(Message::Text(
        json!({
            "id": 4,
            "method": "Page.captureScreenshot",
            "params": { "format": "png" }
        })
        .to_string()
        .into(),
    ))
    .await?;

    let mut fp_json: Option<Value> = None;
    let mut png_bytes = Vec::new();
    let ws_start = Instant::now();
    while ws_start.elapsed() < Duration::from_secs(15) && (fp_json.is_none() || png_bytes.is_empty()) {
        if let Ok(Some(Ok(Message::Text(txt)))) =
            tokio::time::timeout(Duration::from_secs(2), ws.next()).await
            && let Ok(val) = serde_json::from_str::<Value>(&txt)
        {
            match val.get("id").and_then(|v| v.as_u64()) {
                Some(3) => {
                    if let Some(s) = val.pointer("/result/result/value").and_then(|v| v.as_str()) {
                        fp_json = serde_json::from_str::<Value>(s).ok();
                    }
                }
                Some(4) => {
                    if let Some(b64) = val.pointer("/result/data").and_then(|v| v.as_str()) {
                        png_bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
                    }
                }
                _ => {}
            }
        }
    }

    let fp = fp_json.expect("Runtime.evaluate fingerprint check did not return JSON");
    println!("[Verify] LIVE Chromium JS Fingerprint: {fp:#}");
    let ua = fp["ua"].as_str().unwrap_or("");
    assert!(
        !ua.contains("HeadlessChrome") && ua.contains("Chrome/156."),
        "Expected clean desktop UA without HeadlessChrome, got: {ua}"
    );
    assert_eq!(
        fp["webdriver"].as_bool(),
        Some(false),
        "Expected navigator.webdriver === false"
    );
    assert_eq!(
        fp["tz"].as_str(),
        Some("Asia/Tokyo"),
        "Expected Intl timezone === Asia/Tokyo"
    );
    assert_eq!(
        fp["lang"].as_str(),
        Some("ja-JP"),
        "Expected navigator.language === ja-JP"
    );
    assert_eq!(
        fp["langs"],
        json!(["ja-JP", "ja", "en-US", "en"]),
        "Expected clean BCP-47 navigator.languages without q-weights"
    );

    assert!(
        png_bytes.len() > 2000 && png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "Expected valid rendered PNG screenshot from VM Chromium, got {} bytes",
        png_bytes.len()
    );
    println!(
        "[Verify] LIVE CDP WebSocket screenshot + fingerprint succeeded! Valid PNG ({} bytes) rendered inside isolated Debian arm64 VM!",
        png_bytes.len()
    );

    let _ = ws.close(None).await;
    backend.stop(&profile_id).await?;
    let _ = fs::remove_dir_all(paths.profile_dir(&profile_id));
    println!("[Verify] ALL LIVE PRODUCTION VM + DEVICE FINGERPRINT CHECKS PASSED 100%!");
    Ok(())
}
