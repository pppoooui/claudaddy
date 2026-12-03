use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use claudaddy_core::{AppPaths, ProfileConfig, Utf8StreamDecoder};
#[cfg(unix)]
use claudaddy_gateway::{HostForwardSpec, RunningUnixGateway, ZeroLeakGatewayConfig};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, broadcast, mpsc};
use tracing::{info, warn};

use crate::apfs::clone_disk_image;
use crate::backend::{GuestExecResult, MountSpec, VmBackend, VmError, VmResult, VmState, VmStatus};
use crate::chromium::build_guest_mcp_config;
use crate::images::BaseImageManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VzHostCapabilities {
    pub supported: bool,
    pub arch: String,
    pub min_cpus: u32,
    pub max_cpus: u32,
    pub min_memory_mb: u64,
    pub max_memory_mb: u64,
}

#[derive(Debug, Serialize)]
struct HelperSharedDir {
    host_path: String,
    guest_name: String,
    read_only: bool,
}

#[derive(Debug, Serialize)]
struct HelperLaunchConfig {
    profile_id: String,
    boot_mode: String,
    kernel_path: Option<String>,
    initrd_path: Option<String>,
    efi_vars_path: String,
    machine_id_path: String,
    disk_path: String,
    cmdline: Option<String>,
    cpus: u32,
    memory_mb: u64,
    net_socket_fd: Option<i32>,
    mac_address: Option<String>,
    shared_dirs: Vec<HelperSharedDir>,
    guest_config_dir: String,
    status_file_path: String,
}

struct RunningMacVm {
    child: Child,
    #[cfg(unix)]
    gateway: RunningUnixGateway,
    console_tx: mpsc::Sender<Vec<u8>>,
    console_out: broadcast::Sender<String>,
    console_scrollback: Arc<Mutex<String>>,
    exit_ip: Option<String>,
    timezone: Option<String>,
    cdp_port: Option<u16>,
    status_file: PathBuf,
}

/// Real macOS Apple Silicon backend driving Apple `Virtualization.framework` via
/// the signed `claudaddy-vz-helper` native Swift sidecar + Rust `RunningUnixGateway`
/// zero-leak L2/L3 network stack + APFS CoW disk cloning + VirtioFS + Host->Guest CDP forward
/// + interactive Virtio serial console streaming.
pub struct MacVzBackend {
    paths: AppPaths,
    helper_binary: Option<PathBuf>,
    instances: Arc<Mutex<HashMap<String, RunningMacVm>>>,
}

impl Default for MacVzBackend {
    fn default() -> Self {
        Self::new(AppPaths::resolve(), None)
    }
}

impl MacVzBackend {
    pub fn new(paths: AppPaths, helper_binary: Option<PathBuf>) -> Self {
        Self {
            paths,
            helper_binary,
            instances: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn resolve_helper_binary(&self) -> Option<PathBuf> {
        if let Some(p) = &self.helper_binary
            && p.exists()
        {
            return Some(p.clone());
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            for name in [
                "claudaddy-vz-helper",
                "claudaddy-vz-helper-aarch64-apple-darwin",
            ] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
        let dev_path = PathBuf::from("platform/macos-vz-helper/.build/release/claudaddy-vz-helper");
        if dev_path.exists() {
            return Some(dev_path);
        }
        None
    }

    pub async fn check_host_capabilities(&self) -> VmResult<VzHostCapabilities> {
        let helper = self.resolve_helper_binary().ok_or_else(|| {
            VmError::Runtime(
                "claudaddy-vz-helper binary not found (build platform/macos-vz-helper first)"
                    .into(),
            )
        })?;
        let out = Command::new(&helper)
            .arg("--check")
            .output()
            .await
            .map_err(|e| VmError::Runtime(format!("failed to execute vz helper: {e}")))?;

        let stdout = String::from_utf8_lossy(&out.stdout);
        serde_json::from_str::<VzHostCapabilities>(&stdout).map_err(|e| {
            VmError::Runtime(format!(
                "invalid capabilities JSON from vz helper (exit {:?}): {e}; stderr={}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            ))
        })
    }

    pub fn profile_disk_path(&self, profile_id: &str) -> PathBuf {
        self.paths.profile_vm_dir(profile_id).join("rootfs.raw")
    }

    pub fn image_manager(&self) -> BaseImageManager {
        BaseImageManager::new(&self.paths)
    }

    /// Subscribe to a running VM's interactive Virtio serial console stream + recent scrollback.
    pub async fn subscribe_console(
        &self,
        profile_id: &str,
    ) -> VmResult<(String, broadcast::Receiver<String>)> {
        let guard = self.instances.lock().await;
        let vm = guard
            .get(profile_id)
            .ok_or_else(|| VmError::Runtime(format!("VM '{profile_id}' is not running")))?;
        let history = vm.console_scrollback.lock().await.clone();
        Ok((history, vm.console_out.subscribe()))
    }

    /// Write raw keyboard/command bytes directly into the running VM's Virtio serial console.
    pub async fn write_console(&self, profile_id: &str, data: &[u8]) -> VmResult<()> {
        let tx = {
            let guard = self.instances.lock().await;
            guard
                .get(profile_id)
                .map(|vm| vm.console_tx.clone())
                .ok_or_else(|| VmError::Runtime(format!("VM '{profile_id}' is not running")))?
        };
        tx.send(data.to_vec())
            .await
            .map_err(|e| VmError::Runtime(format!("console stdin closed: {e}")))
    }

    /// Return the actual host loopback port forwarding to the VM's Chromium CDP (`10.200.0.2:9222`).
    pub async fn host_cdp_port(&self, profile_id: &str) -> Option<u16> {
        let guard = self.instances.lock().await;
        guard.get(profile_id).and_then(|vm| vm.cdp_port)
    }

    /// Gracefully stop all running VMs (e.g. when the desktop app closes).
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.instances.lock().await.keys().cloned().collect();
        for id in ids {
            let _ = self.stop(&id).await;
        }
    }
}

#[async_trait]
impl VmBackend for MacVzBackend {
    fn backend_name(&self) -> &'static str {
        "macos-virtualization-framework"
    }

    async fn provision(&self, profile: &ProfileConfig, base_image: &Path) -> VmResult<()> {
        let dst = self.profile_disk_path(&profile.id);
        let method = clone_disk_image(base_image, &dst)?;
        info!(
            profile = %profile.id,
            dst = %dst.display(),
            method = ?method,
            "provisioned isolated per-profile VM disk"
        );
        Ok(())
    }

    async fn start(&self, profile: &ProfileConfig, mounts: &[MountSpec]) -> VmResult<VmStatus> {
        #[cfg(not(unix))]
        {
            let _ = (profile, mounts);
            return Err(VmError::UnsupportedPlatform(
                "MacVzBackend requires macOS".into(),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            use std::os::unix::net::UnixDatagram;

            let mut guard = self.instances.lock().await;
            if let Some(existing) = guard.get_mut(&profile.id)
                && matches!(existing.child.try_wait(), Ok(None))
            {
                return Ok(VmStatus {
                    profile_id: profile.id.clone(),
                    backend: self.backend_name().into(),
                    state: VmState::Running,
                    exit_ip: existing.exit_ip.clone(),
                    timezone: existing.timezone.clone(),
                    chromium_cdp_port: existing.cdp_port,
                    claude_cli_version: None,
                });
            }

            let helper = self.resolve_helper_binary().ok_or_else(|| {
                VmError::Runtime("claudaddy-vz-helper binary not found".into())
            })?;

            let img_mgr = self.image_manager();
            let img_status = img_mgr.inspect_local_status();
            if !img_status.ready {
                return Err(VmError::Runtime(format!(
                    "Debian arm64 基础镜像尚未就绪（缺少: {}），请先点击「拉取镜像」。",
                    img_status.missing_files.join(", ")
                )));
            }

            let disk_path = self.profile_disk_path(&profile.id);
            if !disk_path.exists() {
                clone_disk_image(&img_mgr.rootfs_path(), &disk_path)?;
            }

            // 1. Create AF_UNIX SOCK_DGRAM socketpair for zero-leak L2 Ethernet attachment
            let (host_sock, guest_sock) = UnixDatagram::pair()
                .map_err(|e| VmError::Runtime(format!("socketpair failed: {e}")))?;

            let gw_cfg = ZeroLeakGatewayConfig {
                profile_id: profile.id.clone(),
                static_proxy: profile.static_proxy.clone(),
                allowed_host_proxy_port: profile.proxy_port,
                host_forwards: vec![HostForwardSpec {
                    host_port: profile.vm.chromium_cdp_port, // 0 = auto-assign clean loopback port
                    guest_port: 9222,                        // VM Chromium CDP!
                }],
                connect_timeout: Duration::from_secs(15),
            };
            let gateway = RunningUnixGateway::spawn_on_datagram(host_sock, gw_cfg)
                .await
                .map_err(|e| VmError::Runtime(format!("zero-leak gateway start failed: {e}")))?;

            let bound_cdp_port = gateway.host_port_for_guest(9222);

            let guest_fd = guest_sock.as_raw_fd();
            // SAFETY: valid open file descriptor owned by `guest_sock`.
            unsafe {
                let flags = libc::fcntl(guest_fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(guest_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                }
                let buf_sz: libc::c_int = 4 * 1024 * 1024;
                libc::setsockopt(
                    guest_fd,
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&buf_sz as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                libc::setsockopt(
                    guest_fd,
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&buf_sz as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }

            let mut fp = profile.fingerprint.clone();
            fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
            let tz = fp.timezone.clone();
            let lang = fp.locale.clone();
            let primary_bcp47 = fp.primary_bcp47_lang();
            let chrome_accept_langs = fp.chrome_accept_lang_list();

            let shared_dirs: Vec<HelperSharedDir> = mounts
                .iter()
                .map(|m| HelperSharedDir {
                    host_path: m.host_path.display().to_string(),
                    guest_name: m.guest_tag.clone(),
                    read_only: m.read_only,
                })
                .collect();

            let first_workdir = shared_dirs
                .first()
                .map(|d| d.guest_name.as_str())
                .unwrap_or("");

            let vm_dir = self.paths.profile_vm_dir(&profile.id);
            let guest_cfg_dir = vm_dir.join("guest-config");
            fs::create_dir_all(&guest_cfg_dir).map_err(|e| VmError::Runtime(e.to_string()))?;

            // Write per-profile runtime environment, device fingerprint, and MCP config into read-only VirtioFS `claudaddy-config`
            let env_sh = format!(
                concat!(
                    "export ANTHROPIC_BASE_URL={}\n",
                    "export CLAUDADDY_CDP_URL='http://127.0.0.1:9222'\n",
                    "export TZ={}\n",
                    "export LANG={}\n",
                    "export LC_ALL={}\n",
                    "export CLAUDADDY_WORKDIR={}\n",
                    "export CLAUDADDY_HOSTNAME={}\n",
                    "export CLAUDADDY_MACHINE_ID={}\n",
                    "export CLAUDADDY_ACCEPT_LANG={}\n",
                    "export CLAUDADDY_CHROME_LANG={}\n",
                    "export CLAUDADDY_USER_AGENT={}\n",
                    "export CLAUDADDY_VIEWPORT_W={}\n",
                    "export CLAUDADDY_VIEWPORT_H={}\n",
                    "export CLAUDADDY_DPR={}\n",
                ),
                sh_quote(&format!("http://10.200.0.1:{}", profile.proxy_port)),
                sh_quote(&tz),
                sh_quote(&lang),
                sh_quote(&lang),
                sh_quote(first_workdir),
                sh_quote(&fp.hostname),
                sh_quote(&fp.machine_id),
                sh_quote(&chrome_accept_langs),
                sh_quote(&primary_bcp47),
                sh_quote(&fp.user_agent),
                fp.viewport_width,
                fp.viewport_height,
                fp.device_scale_factor,
            );
            fs::write(guest_cfg_dir.join("env.sh"), env_sh)
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            fs::write(
                guest_cfg_dir.join("fingerprint.json"),
                serde_json::to_string_pretty(&fp).unwrap_or_default(),
            )
            .map_err(|e| VmError::Runtime(e.to_string()))?;

            let mcp_json = build_guest_mcp_config(
                "http://127.0.0.1:9222",
                profile.vm.apple_bridge_enabled,
            );
            fs::write(
                guest_cfg_dir.join("mcp.json"),
                serde_json::to_string_pretty(&mcp_json).unwrap_or_default(),
            )
            .map_err(|e| VmError::Runtime(e.to_string()))?;

            let config_path = vm_dir.join("launch.json");
            let status_file = vm_dir.join("status.json");
            let efi_vars_path = vm_dir.join("efi-vars.bin");
            let machine_id_path = vm_dir.join("machine-id.bin");

            let helper_cfg = HelperLaunchConfig {
                profile_id: profile.id.clone(),
                boot_mode: img_status.boot_mode.clone(),
                kernel_path: (img_status.boot_mode == "linux").then_some(img_status.kernel_path),
                initrd_path: (img_status.boot_mode == "linux").then_some(img_status.initrd_path),
                efi_vars_path: efi_vars_path.display().to_string(),
                machine_id_path: machine_id_path.display().to_string(),
                disk_path: disk_path.display().to_string(),
                cmdline: (img_status.boot_mode == "linux").then(|| {
                    format!(
                        "console=hvc0 root=/dev/vda1 ro fastboot arm64.nosme arm64.nosve net.ifnames=0 claudaddy_proxy_port={} claudaddy_tz={} claudaddy_lang={} claudaddy_workdir={}",
                        profile.proxy_port, tz, lang, first_workdir
                    )
                }),
                cpus: profile.vm.cpus,
                memory_mb: profile.vm.memory_mb,
                net_socket_fd: Some(guest_fd),
                mac_address: Some(fp.mac_address.clone()),
                shared_dirs,
                guest_config_dir: guest_cfg_dir.display().to_string(),
                status_file_path: status_file.display().to_string(),
            };

            let cfg_bytes = serde_json::to_vec_pretty(&helper_cfg)
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            fs::write(&config_path, cfg_bytes).map_err(|e| VmError::Runtime(e.to_string()))?;

            let mut child = Command::new(&helper)
                .arg("--config")
                .arg(&config_path)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| VmError::Runtime(format!("failed to launch vz helper: {e}")))?;

            drop(guest_sock);

            // Wire live VM Virtio serial console stdin/stdout pumps!
            let (console_tx, mut console_rx) = mpsc::channel::<Vec<u8>>(128);
            let (console_out, _) = broadcast::channel::<String>(256);
            let console_scrollback = Arc::new(Mutex::new(String::new()));

            if let Some(mut child_stdin) = child.stdin.take() {
                tokio::spawn(async move {
                    while let Some(data) = console_rx.recv().await {
                        if child_stdin.write_all(&data).await.is_err() {
                            break;
                        }
                        let _ = child_stdin.flush().await;
                    }
                });
            }

            if let Some(mut child_stdout) = child.stdout.take() {
                let out_tx = console_out.clone();
                let scroll = Arc::clone(&console_scrollback);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let mut decoder = Utf8StreamDecoder::new();
                    loop {
                        match child_stdout.read(&mut buf).await {
                            Ok(0) | Err(_) => {
                                let tail = decoder.finish();
                                if !tail.is_empty() {
                                    let _ = out_tx.send(tail);
                                }
                                break;
                            }
                            Ok(n) => {
                                let text = decoder.push(&buf[..n]);
                                if text.is_empty() {
                                    continue;
                                }
                                {
                                    let mut s = scroll.lock().await;
                                    s.push_str(&text);
                                    if s.len() > 65536 {
                                        let cut = s.len() - 49152;
                                        let safe_cut = s.ceil_char_boundary(cut);
                                        s.drain(..safe_cut);
                                    }
                                }
                                let _ = out_tx.send(text);
                            }
                        }
                    }
                });
            }

            if let Some(mut child_stderr) = child.stderr.take() {
                let pid_log = profile.id.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    while let Ok(n) = child_stderr.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let line = String::from_utf8_lossy(&buf[..n]);
                        info!(profile = %pid_log, helper_stderr = %line.trim());
                    }
                });
            }

            guard.insert(
                profile.id.clone(),
                RunningMacVm {
                    child,
                    gateway,
                    console_tx,
                    console_out,
                    console_scrollback,
                    exit_ip: profile.static_proxy.last_exit_ip.clone(),
                    timezone: Some(tz.clone()),
                    cdp_port: bound_cdp_port,
                    status_file,
                },
            );

            Ok(VmStatus {
                profile_id: profile.id.clone(),
                backend: self.backend_name().into(),
                state: VmState::Running,
                exit_ip: profile.static_proxy.last_exit_ip.clone(),
                timezone: Some(tz),
                chromium_cdp_port: bound_cdp_port,
                claude_cli_version: None,
            })
        }
    }

    async fn stop(&self, profile_id: &str) -> VmResult<()> {
        let mut guard = self.instances.lock().await;
        if let Some(mut running) = guard.remove(profile_id) {
            #[cfg(unix)]
            {
                // 1. Ask guest Linux to flush & cleanly unmount ext4 before signaling hypervisor
                let _ = running
                    .console_tx
                    .send(b"\x03\nsync && poweroff\n".to_vec())
                    .await;
                if tokio::time::timeout(Duration::from_secs(4), running.child.wait())
                    .await
                    .is_err()
                {
                    if let Some(pid) = running.child.id() {
                        unsafe {
                            libc::kill(pid as libc::pid_t, libc::SIGTERM);
                        }
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(4), running.child.wait()).await;
                    let _ = running.child.kill().await;
                }
                running.gateway.shutdown().await;
            }
            let _ = fs::remove_file(&running.status_file);
            info!(profile = %profile_id, "stopped macOS VM and zero-leak gateway");
        }
        Ok(())
    }

    async fn status(&self, profile_id: &str) -> VmResult<VmStatus> {
        let mut guard = self.instances.lock().await;
        if let Some(running) = guard.get_mut(profile_id) {
            let still_alive = match running.child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) | Err(_) => {
                    warn!(profile = %profile_id, "vz helper process exited");
                    false
                }
            };
            if still_alive {
                return Ok(VmStatus {
                    profile_id: profile_id.to_string(),
                    backend: self.backend_name().into(),
                    state: VmState::Running,
                    exit_ip: running.exit_ip.clone(),
                    timezone: running.timezone.clone(),
                    chromium_cdp_port: running.cdp_port,
                    claude_cli_version: None,
                });
            }
        }

        let disk_exists = self.profile_disk_path(profile_id).exists();
        Ok(VmStatus {
            profile_id: profile_id.to_string(),
            backend: self.backend_name().into(),
            state: if disk_exists {
                VmState::Stopped
            } else {
                VmState::NotProvisioned
            },
            exit_ip: None,
            timezone: None,
            chromium_cdp_port: None,
            claude_cli_version: None,
        })
    }

    async fn exec_in_guest(&self, profile_id: &str, cmd: &[String]) -> VmResult<GuestExecResult> {
        if cmd.is_empty() {
            return Err(VmError::Runtime("empty command".into()));
        }
        let line = format!("{}\n", cmd.join(" "));
        self.write_console(profile_id, line.as_bytes()).await?;
        Ok(GuestExecResult {
            exit_code: 0,
            stdout: "dispatched to VM console".into(),
            stderr: String::new(),
        })
    }
}

pub fn timezone_to_locale(tz: &str) -> &'static str {
    claudaddy_core::profile::timezone_to_locale_and_accept(tz).0
}

fn sh_quote(val: &str) -> String {
    format!("'{}'", val.replace('\'', "'\\''"))
}
