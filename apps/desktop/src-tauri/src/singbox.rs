use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use claudaddy_core::StaticProxyConfig;
use claudaddy_gateway::{
    build_singbox_config_json_with_auth, is_singbox_node_spec, parse_proxy_node,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{info, warn};

struct RunningSingBox {
    raw_spec: String,
    listen_port: u16,
    username: String,
    password: String,
    config_path: PathBuf,
    child: Child,
}

impl RunningSingBox {
    fn socks5_url(&self) -> String {
        format!(
            "socks5://{}:{}@127.0.0.1:{}",
            self.username, self.password, self.listen_port
        )
    }

    async fn shutdown(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        let _ = fs::remove_file(&self.config_path);
    }
}

impl Drop for RunningSingBox {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = fs::remove_file(&self.config_path);
    }
}

/// A started, verified candidate `sing-box` instance that has not yet been committed
/// as the profile's active bridge. Dropping it without calling `commit_candidate`
/// cleanly kills the candidate process and removes its `0o600` temp config file,
/// leaving any previously active bridge completely intact.
pub struct CandidateSingBox {
    instance: Option<RunningSingBox>,
    effective_cfg: StaticProxyConfig,
}

impl CandidateSingBox {
    pub fn effective_config(&self) -> &StaticProxyConfig {
        &self.effective_cfg
    }
}

/// RAII guard for one-shot ephemeral `sing-box` instances (e.g., standalone translation calls
/// when the profile's proxy is not running). Kills the process and deletes the config on drop.
pub struct EphemeralSingBox {
    _instance: RunningSingBox,
}

/// Manages lightweight per-VM `sing-box` loopback SOCKS5 bridges (`127.0.0.1:<port>`)
/// with random per-instance SOCKS5 credentials, unique `0o600` config files,
/// per-profile async serialization, and candidate-first atomic swaps.
#[derive(Clone, Default)]
pub struct SingBoxManager {
    instances: Arc<Mutex<HashMap<String, RunningSingBox>>>,
    profile_locks: Arc<Mutex<HashMap<String, Weak<Mutex<()>>>>>,
}

impl SingBoxManager {
    pub fn new() -> Self {
        Self::default()
    }

    async fn lock_profile(&self, profile_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.profile_locks.lock().await;
            locks.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = locks.get(profile_id).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(Mutex::new(()));
                locks.insert(profile_id.to_owned(), Arc::downgrade(&fresh));
                fresh
            }
        };
        lock.lock_owned().await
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
            // Dev workspace binaries directory relative to target/{debug,release}
            #[cfg(debug_assertions)]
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
    /// `RunningUnixGateway` and `reqwest`. Uses candidate-first swap so a failed
    /// node change NEVER tears down the previously working bridge.
    pub async fn ensure_effective_proxy(
        &self,
        profile_id: &str,
        profile_vm_dir: &Path,
        cfg: &StaticProxyConfig,
    ) -> Result<StaticProxyConfig, String> {
        let _profile_guard = self.lock_profile(profile_id).await;
        let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
        if !cfg.enabled || !is_singbox_node_spec(raw) {
            self.stop_profile_unlocked(profile_id).await;
            return Ok(cfg.clone());
        }

        // Fast-path: reuse already running healthy bridge if the node spec hasn't changed
        {
            let mut guard = self.instances.lock().await;
            if let Some(existing) = guard.get_mut(profile_id)
                && existing.raw_spec == raw
                && matches!(existing.child.try_wait(), Ok(None))
            {
                let mut effective = cfg.clone();
                effective.raw_spec = Some(existing.socks5_url());
                return Ok(effective);
            }
        }

        // Start candidate FIRST while keeping any old instance alive
        let candidate = spawn_verified_singbox(profile_id, profile_vm_dir, raw).await?;
        let socks_url = candidate.socks5_url();

        // Atomically swap in candidate and shut down the replaced old instance
        let old = {
            let mut guard = self.instances.lock().await;
            guard.insert(profile_id.to_string(), candidate)
        };
        if let Some(old_inst) = old {
            old_inst.shutdown().await;
        }

        let mut effective = cfg.clone();
        effective.raw_spec = Some(socks_url);
        Ok(effective)
    }

    /// Prepare a candidate `sing-box` bridge WITHOUT modifying `self.instances` yet.
    /// Used by `save_static_proxy_settings` to verify a new node before committing
    /// Keychain / profile store updates. If `cfg` doesn't need `sing-box`, returns
    /// a `CandidateSingBox` with `instance = None` and the original `cfg`.
    pub async fn prepare_candidate_proxy(
        &self,
        profile_id: &str,
        profile_vm_dir: &Path,
        cfg: &StaticProxyConfig,
    ) -> Result<CandidateSingBox, String> {
        let _profile_guard = self.lock_profile(profile_id).await;
        let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
        if !cfg.enabled || !is_singbox_node_spec(raw) {
            return Ok(CandidateSingBox {
                instance: None,
                effective_cfg: cfg.clone(),
            });
        }

        // Reuse check: if already running with exact same spec, no need to spawn a duplicate
        {
            let mut guard = self.instances.lock().await;
            if let Some(existing) = guard.get_mut(profile_id)
                && existing.raw_spec == raw
                && matches!(existing.child.try_wait(), Ok(None))
            {
                let mut effective = cfg.clone();
                effective.raw_spec = Some(existing.socks5_url());
                return Ok(CandidateSingBox {
                    instance: None,
                    effective_cfg: effective,
                });
            }
        }

        let candidate = spawn_verified_singbox(profile_id, profile_vm_dir, raw).await?;
        let mut effective = cfg.clone();
        effective.raw_spec = Some(candidate.socks5_url());
        Ok(CandidateSingBox {
            instance: Some(candidate),
            effective_cfg: effective,
        })
    }

    /// Commit a previously prepared candidate into `self.instances` (or stop any old bridge
    /// if the new config no longer uses `sing-box`).
    pub async fn commit_candidate_proxy(
        &self,
        profile_id: &str,
        mut candidate: CandidateSingBox,
        new_cfg_uses_singbox: bool,
    ) {
        let _profile_guard = self.lock_profile(profile_id).await;
        if let Some(inst) = candidate.instance.take() {
            let old = {
                let mut guard = self.instances.lock().await;
                guard.insert(profile_id.to_string(), inst)
            };
            if let Some(old_inst) = old {
                old_inst.shutdown().await;
            }
        } else if !new_cfg_uses_singbox {
            self.stop_profile_unlocked(profile_id).await;
        }
    }

    /// Resolve a one-shot ephemeral proxy (reusing an active bridge if present, or starting a
    /// temporary `sing-box` cleaned up automatically when the returned guard drops).
    pub async fn resolve_ephemeral_proxy(
        &self,
        profile_id: &str,
        profile_vm_dir: &Path,
        cfg: &StaticProxyConfig,
    ) -> Result<(StaticProxyConfig, Option<EphemeralSingBox>), String> {
        let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
        if !cfg.enabled || !is_singbox_node_spec(raw) {
            return Ok((cfg.clone(), None));
        }
        {
            let mut guard = self.instances.lock().await;
            if let Some(existing) = guard.get_mut(profile_id)
                && existing.raw_spec == raw
                && matches!(existing.child.try_wait(), Ok(None))
            {
                let mut effective = cfg.clone();
                effective.raw_spec = Some(existing.socks5_url());
                return Ok((effective, None));
            }
        }
        let ephemeral = spawn_verified_singbox(profile_id, profile_vm_dir, raw).await?;
        let mut effective = cfg.clone();
        effective.raw_spec = Some(ephemeral.socks5_url());
        Ok((effective, Some(EphemeralSingBox { _instance: ephemeral })))
    }

    async fn stop_profile_unlocked(&self, profile_id: &str) {
        let removed = self.instances.lock().await.remove(profile_id);
        if let Some(inst) = removed {
            inst.shutdown().await;
        }
    }

    pub async fn stop_profile(&self, profile_id: &str) {
        let _profile_guard = self.lock_profile(profile_id).await;
        self.stop_profile_unlocked(profile_id).await;
    }

    pub async fn stop_all(&self) {
        let all: Vec<RunningSingBox> = self
            .instances
            .lock()
            .await
            .drain()
            .map(|(_, v)| v)
            .collect();
        for inst in all {
            inst.shutdown().await;
        }
    }
}

async fn spawn_verified_singbox(
    profile_id: &str,
    profile_vm_dir: &Path,
    raw: &str,
) -> Result<RunningSingBox, String> {
    let node = parse_proxy_node(raw).map_err(|e| e.to_string())?;
    let bin = SingBoxManager::resolve_binary().ok_or_else(|| {
        "未找到内置 sing-box 代理核心，请重新安装完整版 Claudaddy.dmg".to_string()
    })?;
    fs::create_dir_all(profile_vm_dir).map_err(|e| format!("创建节点运行目录失败: {e}"))?;

    let mut last_err = String::from("sing-box 节点启动失败");
    for attempt in 0..3 {
        let listen_port = allocate_ephemeral_loopback_port()?;
        let username = format!("cd{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let password = uuid::Uuid::new_v4().simple().to_string();

        let cfg_str = build_singbox_config_json_with_auth(
            &node.outbound,
            listen_port,
            &username,
            &password,
        )
        .map_err(|e| e.to_string())?;

        let final_bytes = if host_resolv_conf_is_fake_ip_only() {
            let mut sb_json: serde_json::Value =
                serde_json::from_str(&cfg_str).map_err(|e| e.to_string())?;
            if let Some(servers) = sb_json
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
            serde_json::to_vec_pretty(&sb_json).map_err(|e| e.to_string())?
        } else {
            cfg_str.into_bytes()
        };

        let config_path =
            profile_vm_dir.join(format!("singbox-{}.json", uuid::Uuid::new_v4()));
        write_private_config(&config_path, &final_bytes)?;

        let mut child = match Command::new(&bin)
            .env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .envs(["HOME", "TMPDIR", "LANG"].into_iter().filter_map(|key| std::env::var_os(key).map(|v| (key,v))))
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                let _ = fs::remove_file(&config_path);
                return Err(format!("启动 sing-box 代理核心失败: {e}"));
            }
        };

        let deadline = Instant::now() + Duration::from_millis(3500);
        let mut ready = false;
        let mut port_conflict = false;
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
                if tail.contains("address already in use") && attempt < 2 {
                    port_conflict = true;
                    last_err = format!("sing-box 端口冲突 ({listen_port})，重试中");
                    break;
                }
                return Err(format!("sing-box 节点启动失败 ({status}): {tail}"));
            }
            match probe_socks5_auth(listen_port, &username, &password).await {
                ProbeOutcome::Authenticated => {
                    if matches!(child.try_wait(), Ok(None)) {
                        ready = true;
                        break;
                    }
                }
                ProbeOutcome::WrongService => {
                    // Another process grabbed the ephemeral port; retry with a fresh port
                    port_conflict = true;
                    last_err = format!("回环端口 {listen_port} 被其他进程占用，正在重试");
                    break;
                }
                ProbeOutcome::NotReady => {}
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        if ready {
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
                "started isolated authenticated per-VM sing-box SOCKS5 bridge"
            );
            return Ok(RunningSingBox {
                raw_spec: raw.to_string(),
                listen_port,
                username,
                password,
                config_path,
                child,
            });
        }

        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = fs::remove_file(&config_path);
        if !port_conflict {
            return Err("sing-box 节点启动超时（本地回环 SOCKS5 鉴权未就绪）".into());
        }
    }

    Err(last_err)
}

enum ProbeOutcome {
    Authenticated,
    NotReady,
    WrongService,
}

/// Real RFC 1928 + RFC 1929 SOCKS5 username/password authentication probe.
async fn probe_socks5_auth(port: u16, username: &str, password: &str) -> ProbeOutcome {
    let connect = tokio::time::timeout(
        Duration::from_millis(250),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await;
    let Ok(Ok(mut stream)) = connect else {
        return ProbeOutcome::NotReady;
    };

    let res = tokio::time::timeout(Duration::from_millis(300), async {
        // RFC 1928 greeting: VER=5, NMETHODS=1, METHOD=0x02 (Username/Password)
        stream.write_all(&[0x05, 0x01, 0x02]).await.ok()?;
        let mut sel = [0u8; 2];
        stream.read_exact(&mut sel).await.ok()?;
        if sel != [0x05, 0x02] {
            return Some(false);
        }

        // RFC 1929 subnegotiation: VER=1, ULEN, UNAME, PLEN, PASSWD
        let u = username.as_bytes();
        let p = password.as_bytes();
        let mut req = Vec::with_capacity(3 + u.len() + p.len());
        req.push(0x01);
        req.push(u.len() as u8);
        req.extend_from_slice(u);
        req.push(p.len() as u8);
        req.extend_from_slice(p);
        stream.write_all(&req).await.ok()?;

        let mut auth_resp = [0u8; 2];
        stream.read_exact(&mut auth_resp).await.ok()?;
        Some(auth_resp == [0x01, 0x00])
    })
    .await;

    match res {
        Ok(Some(true)) => ProbeOutcome::Authenticated,
        Ok(Some(false)) => ProbeOutcome::WrongService,
        _ => ProbeOutcome::NotReady,
    }
}

fn write_private_config(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| format!("创建 sing-box 私有配置文件失败: {e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("写入 sing-box 配置失败: {e}"))?;
    file.flush()
        .map_err(|e| format!("刷新 sing-box 配置失败: {e}"))?;
    Ok(())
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
