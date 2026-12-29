use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use claudaddy_core::{
    AppPaths, ProfileConfig, ResolvedProjectMount, is_vm_lock_held, validate_hostname,
    validate_locale, validate_machine_id, validate_profile_id, validate_timezone,
};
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
    HelperLaunchConfig, HelperSharedDir, generate_agent_token, sh_quote, write_guest_config_bundle,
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
    #[cfg(unix)]
    bridge_handle: Option<apple_bridge_server::AppleBridgeHandle>,
}

/// Real macOS Apple Silicon backend driving Apple `Virtualization.framework` via
/// the signed `claudaddy-vz-helper` native Swift sidecar + Rust `RunningUnixGateway`.
pub struct MacVzBackend {
    paths: AppPaths,
    helper_binary: Option<PathBuf>,
    instances: Arc<Mutex<HashMap<String, RunningMacVm>>>,
    profile_locks: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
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
            profile_locks: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn profile_lock(&self, profile_id: &str) -> Arc<Mutex<()>> {
        let mut map = self
            .profile_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.entry(profile_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn is_external_vm_running(&self, profile_id: &str) -> bool {
        is_vm_lock_held(&self.paths.profile_vm_lock_path(profile_id)).unwrap_or(false)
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
        #[cfg(debug_assertions)]
        {
            let dev_path =
                PathBuf::from("platform/macos-vz-helper/.build/release/claudaddy-vz-helper");
            if dev_path.exists() {
                return Some(dev_path);
            }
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
            .env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .envs(["HOME", "TMPDIR", "LANG"].into_iter().filter_map(|key| std::env::var_os(key).map(|v| (key,v))))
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

    #[cfg(unix)]
    pub async fn cdp_endpoint(&self, profile_id: &str) -> Option<(u16, String)> {
        let guard = self.instances.lock().await;
        let vm = guard.get(profile_id)?;
        Some((vm.cdp_port?, vm.gateway.cdp_token().to_owned()))
    }

    pub async fn host_cdp_port(&self, profile_id: &str) -> Option<u16> {
        let guard = self.instances.lock().await;
        guard.get(profile_id).and_then(|vm| vm.cdp_port)
    }

    pub async fn update_mounts(&self, profile_id: &str, mounts: &[MountSpec]) {
        #[cfg(unix)]
        if let Some(handle) = self.instances.lock().await.get(profile_id).and_then(|vm| vm.bridge_handle.as_ref()) {
            handle.update_mounts(mounts);
        }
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

async fn cleanup_dead_vm(mut dead: RunningMacVm) {
    if let Some(wd) = dead.watchdog_handle.take() {
        wd.abort();
    }
    #[cfg(unix)]
    {
        if let Some(bh) = dead.bridge_handle.take() {
            bh.stop();
            drop(bh);
        }
        dead.gateway.shutdown().await;
    }
    let _ = fs::remove_file(&dead.status_file);
}

fn validate_cmdline_workdir(workdir: &str) -> VmResult<()> {
    if workdir.is_empty() {
        return Ok(());
    }
    if workdir.len() > 128
        || workdir.contains("..")
        || !workdir
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(VmError::Runtime(format!(
            "unsafe claudaddy_workdir for kernel cmdline: '{workdir}'"
        )));
    }
    Ok(())
}

#[async_trait]
impl VmBackend for MacVzBackend {
    fn backend_name(&self) -> &'static str {
        "macos-virtualization-framework"
    }

    async fn provision(&self, profile: &ProfileConfig, base_image: &Path) -> VmResult<()> {
        validate_profile_id(&profile.id).map_err(|e| VmError::Runtime(e.to_string()))?;
        let _profile_guard = self.profile_lock(&profile.id).lock_owned().await;
        let dst = self.profile_disk_path(&profile.id);
        if dst.exists() {
            return Err(VmError::Runtime(format!(
                "VM disk already exists at {}; refusing to overwrite",
                dst.display()
            )));
        }
        let src = base_image.to_path_buf();
        let dst_clone = dst.clone();
        let method = tokio::task::spawn_blocking(move || clone_disk_image(&src, &dst_clone))
            .await
            .map_err(|e| VmError::Runtime(format!("disk clone task failed: {e}")))??;
        info!(
            profile = %profile.id,
            dst = %dst.display(),
            method = ?method,
            "provisioned isolated per-profile VM disk"
        );
        Ok(())
    }

    async fn start(&self, profile: &ProfileConfig, mounts: &[MountSpec]) -> VmResult<VmStatus> {
        validate_profile_id(&profile.id).map_err(|e| VmError::Runtime(e.to_string()))?;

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

            let _profile_guard = self.profile_lock(&profile.id).lock_owned().await;

            // Briefly inspect/remove existing instance under map lock without blocking other VMs.
            let dead_existing = {
                let mut guard = self.instances.lock().await;
                if let Some(existing) = guard.get_mut(&profile.id) {
                    if matches!(existing.child.try_wait(), Ok(None)) {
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
                    guard.remove(&profile.id)
                } else {
                    None
                }
            };
            if let Some(dead) = dead_existing {
                cleanup_dead_vm(dead).await;
            }

            if self.is_external_vm_running(&profile.id) {
                return Err(VmError::Runtime(format!(
                    "VM '{}' is already running in another process (vm/vm.lock is held); refusing to double-boot rootfs",
                    profile.id
                )));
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
                let src_rootfs = PathBuf::from(&img_status.rootfs_path);
                let dst_disk = disk_path.clone();
                tokio::task::spawn_blocking(move || clone_disk_image(&src_rootfs, &dst_disk))
                    .await
                    .map_err(|e| VmError::Runtime(format!("disk clone task failed: {e}")))??;
            }

            let mut fp = profile.fingerprint.clone();
            fp.ensure_populated(&profile.id, profile.vm.utc_plus_eight);
            let tz = fp.timezone.clone();
            let lang = fp.locale.clone();

            // Strictly re-validate fingerprint fields before interpolating into Linux kernel cmdline.
            if !validate_timezone(&tz) {
                return Err(VmError::Runtime(format!(
                    "invalid timezone '{tz}' for kernel cmdline"
                )));
            }
            if !validate_locale(&lang) {
                return Err(VmError::Runtime(format!(
                    "invalid locale '{lang}' for kernel cmdline"
                )));
            }
            if !validate_hostname(&fp.hostname) {
                return Err(VmError::Runtime(format!(
                    "invalid hostname '{}' for kernel cmdline",
                    fp.hostname
                )));
            }
            if !validate_machine_id(&fp.machine_id) {
                return Err(VmError::Runtime(format!(
                    "invalid machine_id '{}' for kernel cmdline",
                    fp.machine_id
                )));
            }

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
                    read_only: m.read_only,
                })
                .collect();

            let first_workdir = shared_dirs
                .first()
                .map(|d| d.guest_name.clone())
                .unwrap_or_default();
            validate_cmdline_workdir(&first_workdir)?;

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
            console::prepare_net_socket_buffers(guest_fd);

            // Launch helper and bridge; if any step fails after gateway/bridge start, cleanly
            // tear down both so no ports or sockets leak.
            let vm_dir = self.paths.profile_vm_dir(&profile.id);
            let guest_cfg_dir = vm_dir.join("guest-config");
            let shared_claude_dir = self.paths.shared_claude_dir();
            let config_path = vm_dir.join("launch.json");
            let status_file = vm_dir.join("status.json");
            let efi_vars_path = vm_dir.join("efi-vars.bin");
            let machine_id_path = vm_dir.join("machine-id.bin");

            let mut bridge_handle: Option<apple_bridge_server::AppleBridgeHandle> = None;

            let launch_res: VmResult<Child> = (|| {
                fs::create_dir_all(&guest_cfg_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
                fs::create_dir_all(&shared_claude_dir)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;

                write_guest_config_bundle(
                    &guest_cfg_dir,
                    profile,
                    &fp,
                    &agent_token,
                    &first_workdir,
                )?;

                if profile.vm.apple_bridge_enabled {
                    let sock_path = apple_bridge_server::compute_short_bridge_socket_path(
                        self.paths.data_dir(),
                        &profile.id,
                    )?;
                    let handle = apple_bridge_server::spawn_apple_bridge_server(
                        &sock_path,
                        profile.id.clone(),
                        mounts,
                    )?;
                    bridge_handle = Some(handle);
                }

                let helper_cfg = HelperLaunchConfig {
                    profile_id: profile.id.clone(),
                    boot_mode: img_status.boot_mode.clone(),
                    kernel_path: (img_status.boot_mode == "linux")
                        .then_some(img_status.kernel_path),
                    initrd_path: (img_status.boot_mode == "linux")
                        .then_some(img_status.initrd_path),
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
                    apple_bridge_socket_path: bridge_handle
                        .as_ref()
                        .map(|h| h.socket_path().display().to_string()),
                };

                let cfg_bytes = serde_json::to_vec_pretty(&helper_cfg)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                fs::write(&config_path, cfg_bytes)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;

                let mut cmd = Command::new(&helper);
                cmd.env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .envs(["HOME", "TMPDIR", "LANG"].into_iter().filter_map(|key| std::env::var_os(key).map(|v| (key,v)))).arg("--config")
                    .arg(&config_path)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .kill_on_drop(true);
                // Clear FD_CLOEXEC ONLY in the forked child immediately before exec so sibling
                // processes never inherit this VM's raw L2 Ethernet socket.
                unsafe {
                    cmd.pre_exec(move || console::clear_cloexec_in_pre_exec(guest_fd));
                }
                cmd.spawn()
                    .map_err(|e| VmError::Runtime(format!("failed to launch vz helper: {e}")))
            })();

            drop(guest_sock);

            let mut child = match launch_res {
                Ok(c) => c,
                Err(e) => {
                    if let Some(bh) = bridge_handle.take() {
                        bh.stop();
                        drop(bh);
                    }
                    gateway.shutdown().await;
                    return Err(e);
                }
            };

            let channels = console::attach_console_pumps(&mut child, profile.id.clone());
            let watchdog_handle = bound_agent_port.map(|agent_port| {
                console::spawn_boot_watchdog(
                    agent_port,
                    channels.tx.clone(),
                    agent_token.clone(),
                    profile.id.clone(),
                )
            });

            {
                let mut guard = self.instances.lock().await;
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
                    },
                );
            }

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
        validate_profile_id(profile_id).map_err(|e| VmError::Runtime(e.to_string()))?;
        let _profile_guard = self.profile_lock(profile_id).lock_owned().await;

        let running = {
            let mut guard = self.instances.lock().await;
            guard.remove(profile_id)
        };

        if let Some(mut running) = running {
            if let Some(wd) = running.watchdog_handle.take() {
                wd.abort();
            }
            #[cfg(unix)]
            {
                if let Some(bh) = running.bridge_handle.take() {
                    bh.stop();
                    drop(bh);
                }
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
        validate_profile_id(profile_id).map_err(|e| VmError::Runtime(e.to_string()))?;

        let dead_vm = {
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
                        cpu_percent: None,
                        memory_used_mb: None,
                        memory_limit_mb: Some(running.memory_mb),
                        vcpu_count: Some(running.cpus),
                    });
                }
                guard.remove(profile_id)
            } else {
                None
            }
        };

        if let Some(dead) = dead_vm {
            cleanup_dead_vm(dead).await;
        }

        // Detect still-running orphan VM held by another process via cross-process vm/vm.lock.
        if self.is_external_vm_running(profile_id) {
            return Ok(VmStatus {
                profile_id: profile_id.to_string(),
                backend: self.backend_name().into(),
                state: VmState::Running,
                exit_ip: None,
                timezone: None,
                chromium_cdp_port: None,
                claude_cli_version: None,
                cpu_percent: None,
                memory_used_mb: None,
                memory_limit_mb: None,
                vcpu_count: None,
            });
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
        validate_profile_id(profile_id).map_err(|e| VmError::Runtime(e.to_string()))?;
        if cmd.is_empty() {
            return Err(VmError::Runtime("empty command".into()));
        }
        let quoted: Vec<String> = cmd.iter().map(|arg| sh_quote(arg)).collect();
        let line = format!("{}\n", quoted.join(" "));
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
