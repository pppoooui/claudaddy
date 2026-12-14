use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::error::CoreResult;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Create a directory tree and enforce owner-only `0o700` permissions on Unix.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Configure `OpenOptions` with `0o600` creation mode on Unix.
pub(crate) fn private_open_options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

/// Best-effort enforce `0o600` permissions on an existing file on Unix.
pub(crate) fn harden_file_mode(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Check whether a cross-process VM advisory lock (`<profile_dir>/vm/vm.lock`) is currently held
/// by a live process using non-blocking exclusive `flock`.
pub fn is_vm_lock_held(vm_lock_path: &Path) -> CoreResult<bool> {
    let file = match OpenOptions::new().read(true).write(true).open(vm_lock_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            match OpenOptions::new().read(true).open(vm_lock_path) {
                Ok(f) => f,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(err) => return Err(err.into()),
            }
        }
        Err(e) => return Err(e.into()),
    };

    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Advisory exclusive file lock coordinating both in-process threads and cross-process
/// access (Desktop UI + CLI) to `ProfileStore` mutations and port allocation.
pub(crate) struct StoreLock {
    _file: File,
}

impl StoreLock {
    pub(crate) fn acquire(data_dir: &Path) -> CoreResult<Self> {
        ensure_private_dir(data_dir)?;
        let lock_path = data_dir.join(".store.lock");
        let file = private_open_options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        harden_file_mode(&lock_path);
        file.lock()?;
        Ok(Self { _file: file })
    }
}

/// Write JSON atomically using a per-call unique temporary file in the same directory so
/// concurrent writers never share or clobber a fixed `.json.tmp` path.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));
    let data = serde_json::to_string_pretty(value)?;

    let write_res = (|| -> std::io::Result<()> {
        let mut f = private_open_options()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        harden_file_mode(&tmp);
        use std::io::Write;
        f.write_all(data.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        harden_file_mode(path);
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Best-effort scan for `"proxy_port": <u16>` inside a corrupted profile JSON so port
/// allocation avoids colliding with an unreadable profile's port when possible.
pub(crate) fn extract_port_from_corrupted_json(raw: &str) -> Option<u16> {
    let idx = raw.find("\"proxy_port\"")?;
    let rest = &raw[idx + "\"proxy_port\"".len()..];
    let colon = rest.find(':')?;
    let digits: String = rest[colon + 1..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u16>().ok().filter(|&p| p > 0)
}
