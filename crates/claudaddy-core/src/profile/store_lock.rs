use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::error::CoreResult;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Advisory exclusive file lock coordinating both in-process threads and cross-process
/// access (Desktop UI + CLI) to `ProfileStore` mutations and port allocation.
pub(crate) struct StoreLock {
    _file: File,
}

impl StoreLock {
    pub(crate) fn acquire(data_dir: &Path) -> CoreResult<Self> {
        fs::create_dir_all(data_dir)?;
        let lock_path = data_dir.join(".store.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        file.lock()?;
        Ok(Self { _file: file })
    }
}

/// Write JSON atomically using a per-call unique temporary file in the same directory so
/// concurrent writers never share or clobber a fixed `.json.tmp` path.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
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
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        use std::io::Write;
        f.write_all(data.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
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
