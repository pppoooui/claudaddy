pub mod apfs;
pub mod backend;
pub mod chromium;
pub mod images;
pub mod macos;
pub mod windows;

pub use apfs::{CloneMethod, clone_disk_image};
pub use backend::{GuestExecResult, MountSpec, VmBackend, VmError, VmResult, VmState, VmStatus};
pub use chromium::{CdpTargetTab, ChromiumStatus, build_guest_mcp_config, probe_chromium_cdp};
pub use images::{
    BaseImageManager, BaseImageStatus, DEFAULT_RELEASE_MANIFEST_URL, ImageDownloadProgress,
    ImageFileEntry, ImageManifest, resolve_bundled_image_dir, verify_file_sha256,
};
pub use macos::{MacVzBackend, VzHostCapabilities, timezone_to_locale};
pub use windows::Wsl2Backend;

/// Instantiate the default native VM backend for the current host OS.
pub fn default_vm_backend() -> Box<dyn VmBackend> {
    #[cfg(target_os = "macos")]
    {
        Box::new(MacVzBackend::default())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(Wsl2Backend)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Box::new(MacVzBackend::default())
    }
}
