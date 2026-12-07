use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use claudaddy_core::{AppPaths, ProfileConfig, ResolvedProjectMount};
#[cfg(unix)]
use claudaddy_gateway::{HostForwardSpec, RunningUnixGateway, ZeroLeakGatewayConfig};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, broadcast, mpsc};
use tracing::{info, warn};

use crate::apfs::clone_disk_image;
use crate::backend::{GuestExecResult, MountSpec, VmBackend, VmError, VmResult, VmState, VmStatus};
use crate::images::BaseImageManager;

#[cfg(unix)]
mod apple_bridge_server;
#[cfg(unix)]
mod console;
mod guest_config;

use guest_config::{
    HelperLaunchConfig, HelperSharedDir, generate_agent_token, write_guest_config_bundle,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VzHostCapabilities {
    pub supported: bool,
    pub arch: String,
    pub min_cpus: u32,
    pub max_cpus: u32,
    pub min_memory_mb: u64,
    pub max_memory_mb: u64,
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
    agent_port: Option<u16>,
    agent_token: String,
    status_file: PathBuf,
    cpus: u32,
    memory_mb: u64,
    active_mounts: Vec<ResolvedProjectMount>,
    watchdog_handle: Option<tokio::task::JoinHandle<()>>,
    bridge_handle: Option<tokio::task::JoinHandle<()>>,
    bridge_socket_path: Option<PathBuf>,
}

/// Real macOS Apple Silicon backend driving Apple `Virtualization.framework` via
/// the signed `claudaddy-vz-helper` native Swift sidecar + Rust `RunningUnixGateway`.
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

    pub async fn subscribe_console(
        &self,
        profile_id: &str,
    ) -> VmResult<(String, broadcast::Receiver<String>)> {
        let guard = self.instances.lock().await;
        let vm = guard
            .get(profile_id)
            .ok_or_else(|| VmError::Runtime(format!("VM '{profile_id}' is not running")))?;
        let history = vm.console_scrollback.lock().await;
        Ok((history.clone(), vm.console_out.subscribe()))
    }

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

    pub async fn host_cdp_port(&self, profile_id: &str) -> Option<u16> {
        let guard = self.instances.lock().await;
        guard.get(profile_id).and_then(|vm| vm.cdp_port)
    }

    pub async fn host_agent_endpoint(&self, profile_id: &str) -> Option<(u16, String)> {
        let guard = self.instances.lock().await;
        guard
            .get(profile_id)
            .and_then(|vm| vm.agent_port.map(|p| (p, vm.agent_token.clone())))
    }

    /// Return the exact list of project directories currently mounted inside the running VM
    /// (None if the VM is not running), so UI can surface pending mount/unmount changes accurately.
    pub async fn active_mounts(&self, profile_id: &str) -> Option<Vec<ResolvedProjectMount>> {
        let guard = self.instances.lock().await;
        guard.get(profile_id).map(|vm| vm.active_mounts.clone())
    }

    pub async fn update_static_proxy(
        &self,
        profile_id: &str,
        static_proxy: claudaddy_core::StaticProxyConfig,
    ) {
        #[cfg(unix)]
        {
            let mut guard = self.instances.lock().await;
            if let Some(vm) = guard.get_mut(profile_id) {
                vm.exit_ip = static_proxy.last_exit_ip.clone();
                vm.gateway.update_static_proxy(static_proxy).await;
                info!(profile = %profile_id, "hot-updated running VM zero-leak gateway proxy config");
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (profile_id, static_proxy);
        }
    }

    pub async fn update_exit_ip(&self, profile_id: &str, exit_ip: Option<String>) {
        let mut guard = self.instances.lock().await;
        if let Some(vm) = guard.get_mut(profile_id) {
            vm.exit_ip = exit_ip;
        }
    }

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
                    cpu_percent: None,
                    memory_used_mb: None,
                    memory_limit_mb: Some(existing.memory_mb),
                    vcpu_count: Some(existing.cpus),
                });
            }

            // Reject duplicate guest mount tags before starting the hypervisor.
            let mut seen_tags = HashSet::new();
            for m in mounts {
                if m.guest_tag.trim().is_empty() || !seen_tags.insert(m.guest_tag.as_str()) {
                    return Err(VmError::Runtime(format!(
                        "duplicate or empty guest mount name '{}'",
                        m.guest_tag
                    )));
                }
            }

            let helper = self
                .resolve_helper_binary()
                .ok_or_else(|| VmError::Runtime("claudaddy-vz-helper binary not found".into()))?;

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
                clone_disk_image(std::path::Path::new(&img_status.rootfs_path), &disk_path)?;
            }

            let (host_sock, guest_sock) = UnixDatagram::pair()
                .map_err(|e| VmError::Runtime(format!("socketpair failed: {e}")))?;

            let gw_cfg = ZeroLeakGatewayConfig {
                profile_id: profile.id.clone(),
                static_proxy: profile.static_proxy.clone(),
                allowed_host_proxy_port: profile.proxy_port,
                host_forwards: vec![
                    HostForwardSpec {
                        host_port: profile.vm.chromium_cdp_port,
                        guest_port: 9222,
                    },
                    HostForwardSpec {
                        host_port: 0,
                        guest_port: 9223,
                    },
                ],
                connect_timeout: Duration::from_secs(15),
            };
            let gateway = RunningUnixGateway::spawn_on_datagram(host_sock, gw_cfg)
                .await
                .map_err(|e| VmError::Runtime(format!("zero-leak gateway start failed: {e}")))?;

            let bound_cdp_port = gateway.host_port_for_guest(9222);
            let bound_agent_port = gateway.host_port_for_guest(9223);
            let agent_token = generate_agent_token();

            let guest_fd = guest_sock.as_raw_fd();
            console::prepare_inherited_net_fd(guest_fd);

            let mut fp = profile.fingerprint.clone();
            fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
            let tz = fp.timezone.clone();
            let lang = fp.locale.clone();

            let shared_dirs: Vec<HelperSharedDir> = mounts
                .iter()
                .map(|m| HelperSharedDir {
                    host_path: m.host_path.display().to_string(),
                    guest_name: m.guest_tag.clone(),
                    read_only: m.read_only,
                })
                .collect();
            let active_mounts: Vec<ResolvedProjectMount> = mounts
                .iter()
                .map(|m| ResolvedProjectMount {
                    host_path: m.host_path.display().to_string(),
                    guest_name: m.guest_tag.clone(),
                    guest_path: m.guest_mount_point.clone(),
                })
                .collect();

            let first_workdir = shared_dirs
                .first()
                .map(|d| d.guest_name.as_str())
                .unwrap_or("");

            let vm_dir = self.paths.profile_vm_dir(&profile.id);
            let guest_cfg_dir = vm_dir.join("guest-config");
            let shared_claude_dir = self.paths.shared_claude_dir();
            fs::create_dir_all(&guest_cfg_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
            fs::create_dir_all(&shared_claude_dir).map_err(|e| VmError::Runtime(e.to_string()))?;

            write_guest_config_bundle(&guest_cfg_dir, profile, &fp, &agent_token, first_workdir)?;

            // Wire real Apple Host Bridge Unix socket server when enabled for this profile
            let (bridge_socket_path, bridge_handle) = if profile.vm.apple_bridge_enabled {
                let sock_path = vm_dir.join("apple-bridge.sock");
                let handle = apple_bridge_server::spawn_apple_bridge_server(
                    &sock_path,
                    profile.id.clone(),
                    mounts,
                )?;
                (Some(sock_path), Some(handle))
            } else {
                (None, None)
            };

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
                        "console=hvc0 root=/dev/vda1 rw fastboot arm64.nosme arm64.nosve net.ifnames=0 claudaddy_proxy_port={} claudaddy_tz={} claudaddy_lang={} claudaddy_workdir={}",
                        profile.proxy_port, tz, lang, first_workdir
                    )
                }),
                cpus: profile.vm.cpus,
                memory_mb: profile.vm.memory_mb,
                net_socket_fd: Some(guest_fd),
                mac_address: Some(fp.mac_address.clone()),
                shared_dirs,
                guest_config_dir: guest_cfg_dir.display().to_string(),
                shared_claude_dir: shared_claude_dir.display().to_string(),
                status_file_path: status_file.display().to_string(),
                apple_bridge_socket_path: bridge_socket_path
                    .as_ref()
                    .map(|p| p.display().to_string()),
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

            let channels = console::attach_console_pumps(&mut child, profile.id.clone());
            let watchdog_handle = bound_agent_port.map(|agent_port| {
                console::spawn_boot_watchdog(
                    agent_port,
                    channels.tx.clone(),
                    agent_token.clone(),
                    profile.id.clone(),
                )
            });

            guard.insert(
                profile.id.clone(),
                RunningMacVm {
                    child,
                    gateway,
                    console_tx: channels.tx,
                    console_out: channels.out,
                    console_scrollback: channels.scrollback,
                    exit_ip: profile.static_proxy.last_exit_ip.clone(),
                    timezone: Some(tz.clone()),
                    cdp_port: bound_cdp_port,
                    agent_port: bound_agent_port,
                    agent_token,
                    status_file,
                    cpus: profile.vm.cpus,
                    memory_mb: profile.vm.memory_mb,
                    active_mounts,
                    watchdog_handle,
                    bridge_handle,
                    bridge_socket_path,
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
                cpu_percent: None,
                memory_used_mb: None,
                memory_limit_mb: Some(profile.vm.memory_mb),
                vcpu_count: Some(profile.vm.cpus),
            })
        }
    }

    async fn stop(&self, profile_id: &str) -> VmResult<()> {
        let mut guard = self.instances.lock().await;
        if let Some(mut running) = guard.remove(profile_id) {
            if let Some(wd) = running.watchdog_handle.take() {
                wd.abort();
            }
            if let Some(bh) = running.bridge_handle.take() {
                bh.abort();
            }
            #[cfg(unix)]
            {
                apple_bridge_server::cleanup_bridge_socket(running.bridge_socket_path.as_ref());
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
                    let _ =
                        tokio::time::timeout(Duration::from_secs(4), running.child.wait()).await;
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
        let mut exited = false;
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
                    cpu_percent: None,
                    memory_used_mb: None,
                    memory_limit_mb: Some(running.memory_mb),
                    vcpu_count: Some(running.cpus),
                });
            }
            exited = true;
        }
        if exited && let Some(mut dead) = guard.remove(profile_id) {
            if let Some(wd) = dead.watchdog_handle.take() {
                wd.abort();
            }
            if let Some(bh) = dead.bridge_handle.take() {
                bh.abort();
            }
            #[cfg(unix)]
            {
                apple_bridge_server::cleanup_bridge_socket(dead.bridge_socket_path.as_ref());
                dead.gateway.shutdown().await;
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
            cpu_percent: None,
            memory_used_mb: None,
            memory_limit_mb: None,
            vcpu_count: None,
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
