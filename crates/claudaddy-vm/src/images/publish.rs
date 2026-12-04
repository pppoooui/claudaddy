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

/// Readers pin a directory by reading the pointer once. Existing legacy images and
/// prior generations stay available to boots that already captured their paths.
pub(super) fn activate(root: &Path, staging: TempDir) -> VmResult<()> {
    let publish = || -> std::io::Result<()> {
        let mut pointer = NamedTempFile::new_in(root)?;
        pointer.write_all(staging.path().file_name().unwrap().as_encoded_bytes())?;
        pointer.as_file().sync_all()?;
        pointer.persist(root.join("active-image"))?;
        let _published = staging.keep();
        Ok(())
    };
    publish().map_err(|e| VmError::Runtime(format!("cannot activate image: {e}")))
}
