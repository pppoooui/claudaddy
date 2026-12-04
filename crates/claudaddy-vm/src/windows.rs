use std::path::Path;

use async_trait::async_trait;
use claudaddy_core::ProfileConfig;

use crate::backend::{GuestExecResult, MountSpec, VmBackend, VmError, VmResult, VmState, VmStatus};

/// Phase 4 Windows 64-bit backend using isolated per-profile Debian x64 WSL2 distributions.
#[derive(Debug, Default)]
pub struct Wsl2Backend;

impl Wsl2Backend {
    pub fn distro_name_for_profile(profile_id: &str) -> String {
        format!("claudaddy-{profile_id}")
    }
}

#[async_trait]
impl VmBackend for Wsl2Backend {
    fn backend_name(&self) -> &'static str {
        "windows-wsl2"
    }

    async fn provision(&self, _profile: &ProfileConfig, _base_image: &Path) -> VmResult<()> {
        Err(VmError::NotImplementedYet(self.backend_name(), "Phase 4"))
    }

    async fn start(&self, _profile: &ProfileConfig, _mounts: &[MountSpec]) -> VmResult<VmStatus> {
        Err(VmError::NotImplementedYet(self.backend_name(), "Phase 4"))
    }

    async fn stop(&self, _profile_id: &str) -> VmResult<()> {
        Err(VmError::NotImplementedYet(self.backend_name(), "Phase 4"))
    }

    async fn status(&self, profile_id: &str) -> VmResult<VmStatus> {
        Ok(VmStatus {
            profile_id: profile_id.to_string(),
            backend: self.backend_name().to_string(),
            state: VmState::NotProvisioned,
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

    async fn exec_in_guest(&self, _profile_id: &str, _cmd: &[String]) -> VmResult<GuestExecResult> {
        Err(VmError::NotImplementedYet(self.backend_name(), "Phase 4"))
    }
}
