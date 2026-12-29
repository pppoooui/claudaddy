use std::collections::HashMap;
use std::fs;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::fingerprint::is_utc_plus_eight_timezone;
use super::store_lock::{
    StoreLock, ensure_private_dir, extract_port_from_corrupted_json, is_vm_lock_held,
    write_json_atomic,
};
use super::{
    DEFAULT_PROXY_START_PORT, GlobalConfig, ProfileConfig, TranslationMode, validate_profile_id,
};
use crate::error::{CoreError, CoreResult};
use crate::paths::AppPaths;

/// Describes a corrupted `profile.json` skipped during profile enumeration so healthy profiles
/// remain accessible and recoverable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorruptedProfile {
    pub id: String,
    pub path: String,
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_port: Option<u16>,
}

/// Result of enumerating profiles on disk, separating healthy profiles from unreadable ones.
#[derive(Debug, Clone, Default)]
pub struct ProfileListReport {
    pub profiles: Vec<ProfileConfig>,
    pub corrupted: Vec<CorruptedProfile>,
}

/// Persistent multi-profile store managing isolated profile directories on disk.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    paths: AppPaths,
}

impl ProfileStore {
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn ensure_layout(&self) -> CoreResult<()> {
        ensure_private_dir(self.paths.data_dir())?;
        ensure_private_dir(&self.paths.profiles_dir())?;
        Ok(())
    }

    fn acquire_lock(&self) -> CoreResult<StoreLock> {
        StoreLock::acquire(self.paths.data_dir())
    }

    pub fn load_global(&self) -> CoreResult<GlobalConfig> {
        let path = self.paths.global_config_path();
        if !path.exists() {
            return Ok(GlobalConfig::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn set_log_retention_days(&self, days: u16) -> CoreResult<()> {
        if !matches!(days, 7 | 14 | 30) {
            return Err(std::io::Error::other("请选择 7、14 或 30 天").into());
        }
        let _lock = self.acquire_lock()?;
        let mut global = self.load_global()?;
        global.log_retention_days = Some(days);
        self.save_global_unlocked(&global)
    }

    pub fn save_global(&self, cfg: &GlobalConfig) -> CoreResult<()> {
        let _lock = self.acquire_lock()?;
        self.save_global_unlocked(cfg)
    }

    fn save_global_unlocked(&self, cfg: &GlobalConfig) -> CoreResult<()> {
        self.ensure_layout()?;
        write_json_atomic(&self.paths.global_config_path(), cfg)
    }

    /// Enumerate all healthy profiles on disk while reporting any corrupted `profile.json` files
    /// instead of aborting the whole store.
    pub fn list_profiles_report(&self) -> CoreResult<ProfileListReport> {
        let dir = self.paths.profiles_dir();
        if !dir.exists() {
            return Ok(ProfileListReport::default());
        }
        let mut profiles = Vec::new();
        let mut corrupted = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let cfg_path = entry.path().join("profile.json");
            if !cfg_path.exists() {
                continue;
            }
            let dir_id = entry.file_name().to_string_lossy().to_string();
            let raw = match fs::read_to_string(&cfg_path) {
                Ok(s) => s,
                Err(e) => {
                    corrupted.push(CorruptedProfile {
                        id: dir_id,
                        path: cfg_path.display().to_string(),
                        error: e.to_string(),
                        recovered_port: None,
                    });
                    continue;
                }
            };
            match parse_and_normalize_profile(&raw, &dir_id) {
                Ok(profile) => profiles.push(profile),
                Err(e) => {
                    corrupted.push(CorruptedProfile {
                        id: dir_id,
                        path: cfg_path.display().to_string(),
                        error: e.to_string(),
                        recovered_port: extract_port_from_corrupted_json(&raw),
                    });
                }
            }
        }
        profiles.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        corrupted.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(ProfileListReport {
            profiles,
            corrupted,
        })
    }

    pub fn list_profiles(&self) -> CoreResult<Vec<ProfileConfig>> {
        Ok(self.list_profiles_report()?.profiles)
    }

    pub fn load_profile(&self, profile_id: &str) -> CoreResult<ProfileConfig> {
        validate_profile_id(profile_id)?;
        let path = self.paths.profile_config_path(profile_id);
        if !path.exists() {
            return Err(CoreError::ProfileNotFound(profile_id.to_string()));
        }
        let raw = fs::read_to_string(path)?;
        parse_and_normalize_profile(&raw, profile_id)
    }

    pub fn next_available_port(&self) -> CoreResult<u16> {
        let report = self.list_profiles_report()?;
        pick_next_port(&report)
    }

    pub fn create_profile(
        &self,
        id: &str,
        name: Option<&str>,
        port: Option<u16>,
    ) -> CoreResult<ProfileConfig> {
        validate_profile_id(id)?;
        let _lock = self.acquire_lock()?;
        self.create_profile_unlocked(id, name, port)
    }

    fn create_profile_unlocked(
        &self,
        id: &str,
        name: Option<&str>,
        port: Option<u16>,
    ) -> CoreResult<ProfileConfig> {
        validate_profile_id(id)?;
        self.ensure_layout()?;

        let cfg_path = self.paths.profile_config_path(id);
        if cfg_path.exists() {
            return Err(CoreError::ProfileAlreadyExists(id.to_string()));
        }

        let report = self.list_profiles_report()?;
        if let Some(bad) = report.corrupted.iter().find(|p| p.recovered_port.is_none()) {
            return Err(std::io::Error::other(format!("无法从 {} 确认端口，请先恢复该配置", bad.path)).into());
        }
        let assigned_port = match port {
            Some(p) if p > 0 => {
                check_port_conflict(&report, id, p)?;
                p
            }
            _ => pick_next_port(&report)?,
        };

        let display_name = name.unwrap_or(id);
        let profile = ProfileConfig::new(id, display_name, assigned_port)?;

        ensure_private_dir(&self.paths.profile_dir(id))?;
        ensure_private_dir(&self.paths.profile_vm_dir(id))?;
        write_json_atomic(&cfg_path, &profile)?;

        let mut global = self.load_global()?;
        if global.active_profile_id.is_none() {
            global.active_profile_id = Some(profile.id.clone());
            self.save_global_unlocked(&global)?;
        }

        Ok(profile)
    }

    /// Atomically load the latest on-disk profile under lock, apply `mutate`, and save it back.
    /// Returns `CoreError::ProfileNotFound` if the profile was deleted, preventing resurrection.
    pub fn update_profile<F>(&self, profile_id: &str, mutate: F) -> CoreResult<ProfileConfig>
    where
        F: FnOnce(&mut ProfileConfig) -> CoreResult<()>,
    {
        validate_profile_id(profile_id)?;
        let _lock = self.acquire_lock()?;
        let mut profile = self.load_profile(profile_id)?;
        mutate(&mut profile)?;
        self.write_existing_profile_unlocked(&mut profile)?;
        Ok(profile)
    }

    /// Atomically update ONLY `translation.mode` on the latest on-disk profile without writing
    /// runtime keychain secrets, ephemeral proxy specs, or stale config snapshots.
    pub fn update_translation_mode(
        &self,
        profile_id: &str,
        mode: TranslationMode,
    ) -> CoreResult<ProfileConfig> {
        self.update_profile(profile_id, |profile| {
            profile.translation.mode = mode;
            Ok(())
        })
    }

    pub fn save_profile(&self, profile: &mut ProfileConfig) -> CoreResult<()> {
        validate_profile_id(&profile.id)?;
        let _lock = self.acquire_lock()?;
        self.ensure_layout()?;
        self.write_existing_profile_unlocked(profile)
    }

    fn write_existing_profile_unlocked(&self, profile: &mut ProfileConfig) -> CoreResult<()> {
        validate_profile_id(&profile.id)?;
        let cfg_path = self.paths.profile_config_path(&profile.id);
        if !cfg_path.exists() {
            return Err(CoreError::ProfileNotFound(profile.id.clone()));
        }
        if profile.proxy_port > 0 {
            let report = self.list_profiles_report()?;
            check_port_conflict(&report, &profile.id, profile.proxy_port)?;
        }
        normalize_profile_in_place(profile);
        profile.updated_at = Utc::now();
        ensure_private_dir(&self.paths.profile_dir(&profile.id))?;
        ensure_private_dir(&self.paths.profile_vm_dir(&profile.id))?;
        write_json_atomic(&cfg_path, profile)
    }

    pub fn delete_profile(&self, profile_id: &str) -> CoreResult<()> {
        validate_profile_id(profile_id)?;
        let _lock = self.acquire_lock()?;
        let dir = self.paths.profile_dir(profile_id);
        if !dir.exists() {
            return Err(CoreError::ProfileNotFound(profile_id.to_string()));
        }
        if is_vm_lock_held(&self.paths.profile_vm_lock_path(profile_id))? {
            return Err(CoreError::VmRunning(profile_id.to_string()));
        }
        fs::remove_dir_all(dir)?;

        let mut global = self.load_global()?;
        if global.active_profile_id.as_deref() == Some(profile_id) {
            global.active_profile_id = self.list_profiles()?.into_iter().next().map(|p| p.id);
            self.save_global_unlocked(&global)?;
        }
        Ok(())
    }

    pub fn set_active_profile(&self, profile_id: &str) -> CoreResult<()> {
        let _lock = self.acquire_lock()?;
        let _ = self.load_profile(profile_id)?;
        let mut global = self.load_global()?;
        global.active_profile_id = Some(profile_id.to_string());
        self.save_global_unlocked(&global)
    }

    pub fn ensure_default_profile(&self) -> CoreResult<ProfileConfig> {
        let _lock = self.acquire_lock()?;
        let existing = self.list_profiles()?;
        if let Some(first) = existing.into_iter().next() {
            return Ok(first);
        }
        self.create_profile_unlocked("default", Some("默认虚拟机"), None)
    }
}

fn parse_and_normalize_profile(raw: &str, expected_dir_id: &str) -> CoreResult<ProfileConfig> {
    validate_profile_id(expected_dir_id)?;
    let mut profile: ProfileConfig = serde_json::from_str(raw)?;
    validate_profile_id(&profile.id)?;
    if profile.id != expected_dir_id {
        return Err(CoreError::InvalidProfileId(format!(
            "{} (does not match directory '{}')",
            profile.id, expected_dir_id
        )));
    }
    normalize_profile_in_place(&mut profile);
    Ok(profile)
}

fn normalize_profile_in_place(profile: &mut ProfileConfig) {
    profile
        .fingerprint
        .ensure_populated(&profile.id, profile.vm.utc_plus_eight);
    profile.vm.utc_plus_eight = is_utc_plus_eight_timezone(&profile.fingerprint.timezone);
    profile.vm.sync_project_mounts();
}

fn used_ports_map(report: &ProfileListReport) -> HashMap<u16, String> {
    let mut map = HashMap::new();
    for p in &report.profiles {
        if p.proxy_port > 0 {
            map.insert(p.proxy_port, p.id.clone());
        }
    }
    for c in &report.corrupted {
        if let Some(port) = c.recovered_port {
            map.entry(port).or_insert_with(|| c.id.clone());
        }
    }
    map
}

fn check_port_conflict(
    report: &ProfileListReport,
    self_id: &str,
    port: u16,
) -> CoreResult<()> {
    for p in &report.profiles {
        if p.id != self_id && p.proxy_port == port {
            return Err(CoreError::PortConflict(port, p.id.clone()));
        }
    }
    for c in &report.corrupted {
        if c.id != self_id && c.recovered_port == Some(port) {
            return Err(CoreError::PortConflict(port, c.id.clone()));
        }
    }
    Ok(())
}

fn pick_next_port(report: &ProfileListReport) -> CoreResult<u16> {
    let used = used_ports_map(report);
    (DEFAULT_PROXY_START_PORT..=u16::MAX).find(|port| !used.contains_key(port))
        .ok_or_else(|| std::io::Error::other("没有可用的 Profile 端口").into())
}
