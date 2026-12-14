use std::path::{Path, PathBuf};

use directories::ProjectDirs;

/// Cross-platform application data directory layout.
///
/// - macOS: `~/Library/Application Support/com.claudaddy.ClauDaddy` (or `CLAUDADDY_DATA_DIR`)
/// - Windows: `%APPDATA%\claudaddy\ClauDaddy\data` (or `CLAUDADDY_DATA_DIR`)
/// - Linux: `~/.local/share/claudaddy` (or `CLAUDADDY_DATA_DIR`)
#[derive(Debug, Clone)]
pub struct AppPaths {
    data_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        if let Ok(custom) = std::env::var("CLAUDADDY_DATA_DIR") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return Self {
                    data_dir: PathBuf::from(trimmed),
                };
            }
        }

        if let Some(proj) = ProjectDirs::from("com", "claudaddy", "ClauDaddy") {
            return Self {
                data_dir: proj.data_local_dir().to_path_buf(),
            };
        }

        Self {
            data_dir: PathBuf::from(".claudaddy"),
        }
    }

    pub fn from_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: dir.into(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn global_config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.data_dir.join("profiles")
    }

    pub fn profile_dir(&self, profile_id: &str) -> PathBuf {
        self.profiles_dir().join(profile_id)
    }

    pub fn profile_config_path(&self, profile_id: &str) -> PathBuf {
        self.profile_dir(profile_id).join("profile.json")
    }

    pub fn profile_cache_path(&self, profile_id: &str) -> PathBuf {
        self.profile_dir(profile_id).join("cache.sqlite")
    }

    /// Reserved directory for Phase 2 (macOS APFS CoW disk image / VM state)
    /// and Phase 4 (Windows WSL2 per-profile metadata).
    pub fn profile_vm_dir(&self, profile_id: &str) -> PathBuf {
        self.profile_dir(profile_id).join("vm")
    }

    /// Cross-process advisory lock file held while this profile's VM is running.
    pub fn profile_vm_lock_path(&self, profile_id: &str) -> PathBuf {
        self.profile_vm_dir(profile_id).join("vm.lock")
    }

    /// Persistent host directory holding the single shared official `@anthropic-ai/claude-code`
    /// installation mounted into every VM via VirtioFS (`/opt/claudaddy-claude`) so Claude Code
    /// is downloaded once and usable simultaneously by all VMs while accounts remain 100% isolated.
    pub fn shared_claude_dir(&self) -> PathBuf {
        self.data_dir.join("shared-claude")
    }
}
