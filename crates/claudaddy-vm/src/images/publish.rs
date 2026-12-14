use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::{NamedTempFile, TempDir};
use crate::backend::{VmError, VmResult};

pub(super) fn active_dir(root: &Path) -> PathBuf {
    match fs::read_to_string(root.join("active-image")) {
        Ok(name) if name.starts_with(".tmp") && !name.contains(['/', '\\']) => root.join(name),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => root.to_owned(),
        _ => root.join(".invalid-active-image"),
    }
}

/// Readers pin a directory by reading the pointer once. After atomically switching the active
/// pointer, obsolete `.tmp*` staging directories from earlier upgrades are cleaned up so
/// multi-GB image generations do not accumulate unboundedly on disk.
pub(super) fn activate(root: &Path, staging: TempDir) -> VmResult<()> {
    let publish = || -> std::io::Result<()> {
        let active_name = staging
            .path()
            .file_name()
            .ok_or_else(|| std::io::Error::other("missing staging directory name"))?
            .to_os_string();
        let mut pointer = NamedTempFile::new_in(root)?;
        pointer.write_all(active_name.as_encoded_bytes())?;
        pointer.as_file().sync_all()?;
        pointer.persist(root.join("active-image"))?;
        let _published = staging.keep();

        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name == active_name {
                    continue;
                }
                let name_str = name.to_string_lossy();
                if name_str.starts_with(".tmp")
                    && entry.file_type().is_ok_and(|ft| ft.is_dir())
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(())
    };
    publish().map_err(|e| VmError::Runtime(format!("cannot activate image: {e}")))
}
