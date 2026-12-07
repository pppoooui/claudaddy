use std::collections::HashMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudaddy_core::StaticProxyConfig;
use claudaddy_gateway::{build_singbox_config_json, is_singbox_node_spec, parse_proxy_node};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{info, warn};

struct RunningSingBox {
    raw_spec: String,
    listen_port: u16,
    config_path: PathBuf,
    child: Child,
}

/// Manages lightweight per-VM `sing-box` loopback SOCKS5 bridges (`127.0.0.1:<port>`)
/// so every isolated VM can independently bind its own `vless://`, `vmess://`, `trojan://`,
/// `ss://`, `hysteria2://`, or imported Clash YAML node while reusing our zero-leak `smoltcp`
/// gateway and Kill Switch untouched.
#[derive(Clone, Default)]
pub struct SingBoxManager {
    instances: Arc<Mutex<HashMap<String, RunningSingBox>>>,
}

impl SingBoxManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn resolve_binary() -> Option<PathBuf> {
        if let Ok(env_path) = std::env::var("CLAUDADDY_SINGBOX_BIN") {
            let p = PathBuf::from(env_path.trim());
            if p.exists() {
                return Some(p);
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            for name in [
                "sing-box",
                "sing-box-aarch64-apple-darwin",
                "sing-box-x86_64-apple-darwin",
            ] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
            // Also check dev workspace binaries directory relative to target/{debug,release}
            for ancestor in dir.ancestors().take(5) {
                for name in [
                    "binaries/sing-box-aarch64-apple-darwin",
                    "apps/desktop/src-tauri/binaries/sing-box-aarch64-apple-darwin",
                ] {
                    let candidate = ancestor.join(name);
                    if candidate.exists() {
                        return Some(candidate);
                    }
                }
            }
        }
        for path in [
            "/opt/homebrew/bin/sing-box",
            "/usr/local/bin/sing-box",
        ] {
            let p = PathBuf::from(path);
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    /// Resolve a `StaticProxyConfig` into an effective proxy config usable by both
    /// `RunningUnixGateway` and `reqwest`:
    /// - Traditional `socks5://` / `http://` / `ip:port:user:pass`: stops any stale bridge and returns as-is.
    /// - Multi-protocol node URI (`vless://`, `vmess://`, `trojan://`, `ss://`, `hysteria2://`, `singbox://`):
    ///   ensures a loopback `sing-box` SOCKS5 bridge is running for `profile_id` and returns
    ///   `socks5://127.0.0.1:<ephemeral_port>`.
    pub async fn ensure_effective_proxy(
        &self,
        profile_id: &str,
        profile_vm_dir: &Path,
        cfg: &StaticProxyConfig,
    ) -> Result<StaticProxyConfig, String> {
        let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
        if !cfg.enabled || !is_singbox_node_spec(raw) {
            self.stop_profile(profile_id).await;
            return Ok(cfg.clone());
        }

        let node = parse_proxy_node(raw).map_err(|e| e.to_string())?;

        // Fast-path: reuse already running healthy bridge if the node spec hasn't changed
        {
            let mut guard = self.instances.lock().await;
            if let Some(existing) = guard.get_mut(profile_id)
                && existing.raw_spec == raw
                && matches!(existing.child.try_wait(), Ok(None))
            {
                let mut effective = cfg.clone();
                effective.raw_spec = Some(format!("socks5://127.0.0.1:{}", existing.listen_port));
                return Ok(effective);
            }
        }

        // Stop any previous bridge for this profile before starting the new one
        self.stop_profile(profile_id).await;

        let bin = Self::resolve_binary().ok_or_else(|| {
            "未找到内置 sing-box 代理核心，请重新安装完整版 Claudaddy.dmg".to_string()
        })?;

        let listen_port = allocate_ephemeral_loopback_port()?;
        let mut sb_json = build_singbox_config_json(listen_port, &node);
        // When a host TUN client (Clash Verge / Surge / Mihomo Fake-IP mode) overwrites
        // /etc/resolv.conf with only Fake-IP (198.18.0.0/15) or loopback nameservers,
        // binding sing-box to the physical NIC (auto_detect_interface=true) cannot reach
        // Fake-IP DNS or would receive Fake-IPs. Fall back to direct public UDP DNS.
        if host_resolv_conf_is_fake_ip_only()
            && let Some(servers) = sb_json
                .get_mut("dns")
                .and_then(|d| d.get_mut("servers"))
                .and_then(|s| s.as_array_mut())
        {
            servers.clear();
            servers.push(serde_json::json!({
                "type": "udp",
                "tag": "local-dns",
                "server": "223.5.5.5",
                "server_port": 53
            }));
        }
        fs::create_dir_all(profile_vm_dir).map_err(|e| format!("创建节点运行目录失败: {e}"))?;
        let config_path = profile_vm_dir.join("singbox.json");
        let bytes = serde_json::to_vec_pretty(&sb_json).map_err(|e| e.to_string())?;
        fs::write(&config_path, bytes).map_err(|e| format!("写入 sing-box 配置失败: {e}"))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600));
        }

        let mut child = Command::new(&bin)
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动 sing-box 代理核心失败: {e}"))?;

        let deadline = Instant::now() + Duration::from_millis(3500);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut se) = child.stderr.take() {
                    let _ = se.read_to_string(&mut err_buf).await;
                }
                let _ = fs::remove_file(&config_path);
                let tail = err_buf
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("节点配置无效或端口占用");
                return Err(format!("sing-box 节点启动失败 ({status}): {tail}"));
            }
            if TcpStream::connect(("127.0.0.1", listen_port)).await.is_ok() {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        if !ready {
            let _ = child.kill().await;
            let _ = fs::remove_file(&config_path);
            return Err("sing-box 节点启动超时（本地回环端口未就绪）".into());
        }

        // Drain stderr in background so the pipe buffer never blocks long-running sing-box
        if let Some(mut stderr) = child.stderr.take() {
            let pid_log = profile_id.to_string();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let msg = String::from_utf8_lossy(&buf[..n]);
                    if msg.contains("ERROR") || msg.contains("FATAL") {
                        warn!(profile = %pid_log, msg = %msg.trim(), "sing-box warning");
                    }
                }
            });
        }

        info!(
            profile = %profile_id,
            protocol = %node.protocol,
            listen_port,
            "started isolated per-VM sing-box SOCKS5 bridge"
        );

        let mut guard = self.instances.lock().await;
        guard.insert(
            profile_id.to_string(),
            RunningSingBox {
                raw_spec: raw.to_string(),
                listen_port,
                config_path,
                child,
            },
        );

        let mut effective = cfg.clone();
        effective.raw_spec = Some(format!("socks5://127.0.0.1:{listen_port}"));
        Ok(effective)
    }

    pub async fn stop_profile(&self, profile_id: &str) {
        let removed = self.instances.lock().await.remove(profile_id);
        if let Some(mut inst) = removed {
            let _ = inst.child.kill().await;
            let _ = fs::remove_file(&inst.config_path);
        }
    }

    pub async fn stop_all(&self) {
        let all: Vec<RunningSingBox> = self
            .instances
            .lock()
            .await
            .drain()
            .map(|(_, v)| v)
            .collect();
        for mut inst in all {
            let _ = inst.child.kill().await;
            let _ = fs::remove_file(&inst.config_path);
        }
    }
}

fn host_resolv_conf_is_fake_ip_only() -> bool {
    let Ok(raw) = fs::read_to_string("/etc/resolv.conf") else {
        return false;
    };
    let mut found_any = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("nameserver") else {
            continue;
        };
        let Some(ip_str) = rest.split_whitespace().next() else {
            continue;
        };
        let Ok(ip) = ip_str.parse::<std::net::IpAddr>() else {
            continue;
        };
        found_any = true;
        let is_fake_or_loopback = match ip {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                v4.is_loopback() || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
            }
            std::net::IpAddr::V6(v6) => v6.is_loopback(),
        };
        if !is_fake_or_loopback {
            return false;
        }
    }
    found_any
}

fn allocate_ephemeral_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法分配本地回环端口: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("无法读取回环端口: {e}"))?
        .port();
    drop(listener);
    Ok(port)
}
