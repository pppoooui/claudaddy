use std::path::{Path, PathBuf};

use async_trait::async_trait;
use claudaddy_core::ProfileConfig;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VmError {
    #[error("vm backend '{0}' is not yet activated in Phase 1 (scheduled for {1})")]
    NotImplementedYet(&'static str, &'static str),

    #[error("unsupported host platform for vm backend: {0}")]
    UnsupportedPlatform(String),

    #[error("vm runtime error: {0}")]
    Runtime(String),
}

pub type VmResult<T> = Result<T, VmError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VmState {
    NotProvisioned,
    Stopped,
    Starting,
    Running,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountSpec {
    pub host_path: PathBuf,
    pub guest_tag: String,
    pub guest_mount_point: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmStatus {
    pub profile_id: String,
    pub backend: String,
    pub state: VmState,
    pub exit_ip: Option<String>,
    pub timezone: Option<String>,
    pub chromium_cdp_port: Option<u16>,
    pub claude_cli_version: Option<String>,
    #[serde(default)]
    pub cpu_percent: Option<f32>,
    #[serde(default)]
    pub memory_used_mb: Option<u64>,
    #[serde(default)]
    pub memory_limit_mb: Option<u64>,
    #[serde(default)]
    pub vcpu_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Platform-agnostic VM isolation backend contract.
///
/// - macOS (Apple Silicon, Phase 2): `MacVzBackend` via `Virtualization.framework` + `VirtioFS` + APFS CoW.
/// - Windows 64-bit (x64, Phase 4): `Wsl2Backend` via per-profile Debian x64 WSL2 instances.
#[async_trait]
pub trait VmBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;

    /// Provision or clone an isolated per-profile VM disk/instance from the verified base image.
    async fn provision(&self, profile: &ProfileConfig, base_image: &Path) -> VmResult<()>;

    /// Boot the profile VM wired to the host zero-leak gateway and authorized project mounts.
    async fn start(&self, profile: &ProfileConfig, mounts: &[MountSpec]) -> VmResult<VmStatus>;

    /// Gracefully shut down the profile VM.
    async fn stop(&self, profile_id: &str) -> VmResult<()>;

    /// Query current VM lifecycle status.
    async fn status(&self, profile_id: &str) -> VmResult<VmStatus>;

    /// Execute a command inside the isolated guest (e.g., `claude --version`, `claude update`, timezone sync).
    async fn exec_in_guest(&self, profile_id: &str, cmd: &[String]) -> VmResult<GuestExecResult>;
}
