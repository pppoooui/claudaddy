use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::backend::{VmError, VmResult};

static COPY_SEQ: AtomicU64 = AtomicU64::new(0);

/// Clone a virtual disk image using macOS APFS Copy-on-Write (`clonefile(2)`) for instant,
/// zero-duplication per-profile VM provisioning. Falls back cleanly to atomic standard file copy
/// (write to a unique sibling temp file, fsync, and rename) so interrupted copies never leave a
/// half-written disk at `dst` that would block subsequent retries.
pub fn clone_disk_image(src: &Path, dst: &Path) -> VmResult<CloneMethod> {
    if !src.exists() {
        return Err(VmError::Runtime(format!(
            "source base disk image not found: {}",
            src.display()
        )));
    }
    let parent = dst.parent().ok_or_else(|| {
        VmError::Runtime(format!("invalid destination disk path: {}", dst.display()))
    })?;
    fs::create_dir_all(parent).map_err(|e| VmError::Runtime(e.to_string()))?;

    let file_name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rootfs.raw");
    let seq = COPY_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    #[cfg(target_os = "macos")]
    {
        if try_apfs_clonefile(src, &tmp) {
            if let Err(e) = harden_disk_permissions(&tmp) {
                let _ = fs::remove_file(&tmp);
                return Err(VmError::Runtime(format!(
                    "failed to set disk permissions: {e}"
                )));
            }
            if let Err(e) = fs::rename(&tmp, dst) {
                let _ = fs::remove_file(&tmp);
                return Err(VmError::Runtime(format!("atomic disk publish failed: {e}")));
            }
            return Ok(CloneMethod::ApfsCow);
        }
    }

    let src_file = File::open(src).map_err(|e| VmError::Runtime(e.to_string()))?;
    publish_copy(src_file, &tmp, dst)?;
    Ok(CloneMethod::StandardCopy)
}

fn publish_copy(mut source: impl io::Read, tmp: &Path, dst: &Path) -> VmResult<()> {
    let copy_res = (|| -> io::Result<()> {
        let mut dst_file = File::create(tmp)?;
        io::copy(&mut source, &mut dst_file)?;
        dst_file.sync_all()?;
        drop(dst_file);
        harden_disk_permissions(tmp)?;
        fs::rename(tmp, dst)?;
        Ok(())
    })();

    if let Err(e) = copy_res {
        let _ = fs::remove_file(tmp);
        return Err(VmError::Runtime(format!("disk copy failed: {e}")));
    }

    Ok(())
}

fn harden_disk_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneMethod {
    ApfsCow,
    StandardCopy,
}

#[cfg(target_os = "macos")]
fn try_apfs_clonefile(src: &Path, dst: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        fn clonefile(src: *const libc::c_char, dst: *const libc::c_char, flags: u32) -> libc::c_int;
    }

    let Ok(c_src) = CString::new(src.as_os_str().as_bytes()) else {
        return false;
    };
    let Ok(c_dst) = CString::new(dst.as_os_str().as_bytes()) else {
        return false;
    };

    // SAFETY: both pointers are valid NUL-terminated C strings.
    let rc = unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), 0) };
    rc == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn interrupted_standard_copy_leaves_destination_available_for_retry() {
        struct FailingReader;
        impl io::Read for FailingReader {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("simulated copy interruption"))
            }
        }

        use io::Read;
        let dir = TempDir::new().unwrap();
        let tmp = dir.path().join("disk.tmp");
        let dst = dir.path().join("disk.raw");
        let interrupted = b"partial".as_slice().chain(FailingReader);
        assert!(publish_copy(interrupted, &tmp, &dst).is_err());
        assert!(!tmp.exists());
        assert!(!dst.exists());
        publish_copy(b"complete".as_slice(), &tmp, &dst).unwrap();
        assert_eq!(fs::read(dst).unwrap(), b"complete");
    }

    #[test]
    fn clones_disk_image_and_preserves_independent_cow_writes() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("base.raw");
        let dst = tmp.path().join("profile-1/rootfs.raw");
        fs::write(&src, b"debian-arm64-base-bytes").unwrap();

        let method = clone_disk_image(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"debian-arm64-base-bytes");

        // No stray temp files remain
        let extras: Vec<_> = fs::read_dir(dst.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(extras.is_empty());

        // Mutating profile disk must NEVER affect base image (CoW isolation!)
        fs::write(&dst, b"profile-1-modified").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"debian-arm64-base-bytes");
        #[cfg(target_os = "macos")]
        assert!(matches!(method, CloneMethod::ApfsCow | CloneMethod::StandardCopy));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(method, CloneMethod::StandardCopy);
    }
}
