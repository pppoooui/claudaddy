use std::fs;
use std::path::Path;

use crate::backend::{VmError, VmResult};

/// Clone a virtual disk image using macOS APFS Copy-on-Write (`clonefile(2)`) for instant,
/// zero-duplication per-profile VM provisioning. Falls back cleanly to standard file copy
/// on non-APFS volumes or non-macOS platforms.
pub fn clone_disk_image(src: &Path, dst: &Path) -> VmResult<CloneMethod> {
    if !src.exists() {
        return Err(VmError::Runtime(format!(
            "source base disk image not found: {}",
            src.display()
        )));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| VmError::Runtime(e.to_string()))?;
    }
    if dst.exists() {
        fs::remove_file(dst).map_err(|e| VmError::Runtime(e.to_string()))?;
    }

    #[cfg(target_os = "macos")]
    {
        if try_apfs_clonefile(src, dst) {
            return Ok(CloneMethod::ApfsCow);
        }
    }

    fs::copy(src, dst).map_err(|e| VmError::Runtime(format!("disk copy failed: {e}")))?;
    Ok(CloneMethod::StandardCopy)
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
    fn clones_disk_image_and_preserves_independent_cow_writes() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("base.raw");
        let dst = tmp.path().join("profile-1/rootfs.raw");
        fs::write(&src, b"debian-arm64-base-bytes").unwrap();

        let method = clone_disk_image(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"debian-arm64-base-bytes");

        // Mutating profile disk must NEVER affect base image (CoW isolation!)
        fs::write(&dst, b"profile-1-modified").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"debian-arm64-base-bytes");
        #[cfg(target_os = "macos")]
        assert!(matches!(method, CloneMethod::ApfsCow | CloneMethod::StandardCopy));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(method, CloneMethod::StandardCopy);
    }
}
