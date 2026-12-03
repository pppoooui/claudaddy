use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use claudaddy_core::AppPaths;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::{VmError, VmResult};

pub const DEFAULT_RELEASE_MANIFEST_URL: &str =
    "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-nocloud-arm64.tar.xz";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageFileEntry {
    pub name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageManifest {
    pub version: String,
    pub arch: String,
    pub files: Vec<ImageFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseImageStatus {
    pub ready: bool,
    /// `"efi"` when single-disk UEFI `.raw` image is present; `"linux"` when kernel+initrd+rootfs exist.
    pub boot_mode: String,
    pub image_dir: String,
    pub kernel_path: String,
    pub initrd_path: String,
    pub rootfs_path: String,
    pub missing_files: Vec<String>,
    pub installed_version: Option<String>,
    pub default_manifest_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageDownloadProgress {
    pub file_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

/// Manages the local Debian arm64 (macOS) / x64 (Windows) base image store with
/// atomic downloads and strict SHA-256 verification.
#[derive(Debug, Clone)]
pub struct BaseImageManager {
    image_dir: PathBuf,
}

impl BaseImageManager {
    pub fn new(paths: &AppPaths) -> Self {
        let arch = if cfg!(target_arch = "aarch64") {
            "debian-arm64"
        } else {
            "debian-x64"
        };
        Self {
            image_dir: paths.data_dir().join("images").join(arch),
        }
    }

    pub fn from_dir(image_dir: impl Into<PathBuf>) -> Self {
        Self {
            image_dir: image_dir.into(),
        }
    }

    pub fn image_dir(&self) -> &Path {
        &self.image_dir
    }

    pub fn kernel_path(&self) -> PathBuf {
        self.image_dir.join("vmlinuz")
    }

    pub fn initrd_path(&self) -> PathBuf {
        self.image_dir.join("initrd.img")
    }

    pub fn rootfs_path(&self) -> PathBuf {
        self.image_dir.join("debian-arm64-base.raw")
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.image_dir.join("manifest.json")
    }

    pub fn inspect_local_status(&self) -> BaseImageStatus {
        let has_rootfs = self.rootfs_path().exists();
        let has_kernel = self.kernel_path().exists() && self.initrd_path().exists();

        // Single-disk UEFI Debian 12 arm64 image (`debian-arm64-base.raw`) boots directly via
        // VZEFIBootLoader without requiring separate kernel/initrd extraction!
        let (ready, boot_mode, missing) = if has_rootfs && has_kernel {
            (true, "linux".to_string(), Vec::new())
        } else if has_rootfs {
            (true, "efi".to_string(), Vec::new())
        } else {
            (
                false,
                "efi".to_string(),
                vec!["debian-arm64-base.raw".to_string()],
            )
        };

        let installed_version = fs::read_to_string(self.manifest_path())
            .ok()
            .and_then(|raw| serde_json::from_str::<ImageManifest>(&raw).ok())
            .map(|m| m.version)
            .or_else(|| has_rootfs.then(|| "debian-12-arm64".to_string()));

        BaseImageStatus {
            ready,
            boot_mode,
            image_dir: self.image_dir.display().to_string(),
            kernel_path: self.kernel_path().display().to_string(),
            initrd_path: self.initrd_path().display().to_string(),
            rootfs_path: self.rootfs_path().display().to_string(),
            missing_files: missing,
            installed_version,
            default_manifest_url: DEFAULT_RELEASE_MANIFEST_URL.to_string(),
        }
    }

    /// Download either a direct `.tar.xz` official Debian arm64 cloud image OR a `manifest.json`
    /// multi-file release bundle, verifying checksums and unpacking atomically.
    pub async fn download_and_verify<F>(
        &self,
        source_url: Option<&str>,
        mut on_progress: F,
    ) -> VmResult<BaseImageStatus>
    where
        F: FnMut(ImageDownloadProgress),
    {
        fs::create_dir_all(&self.image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
        let url = source_url.unwrap_or(DEFAULT_RELEASE_MANIFEST_URL);

        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| VmError::Runtime(e.to_string()))?;

        // Path A: Direct `.tar.xz` official Debian cloud image
        if url.ends_with(".tar.xz") {
            let archive_url =
                reqwest::Url::parse(url).map_err(|e| VmError::Runtime(e.to_string()))?;
            if archive_url.scheme() != "https" {
                return Err(VmError::Runtime("image archives require HTTPS".into()));
            }
            let filename = archive_url
                .path_segments()
                .and_then(|mut parts| parts.next_back())
                .ok_or_else(|| VmError::Runtime("missing archive name".into()))?;
            let sums_url = archive_url
                .join("SHA512SUMS")
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            let sums = client
                .get(sums_url)
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| VmError::Runtime(e.to_string()))?
                .text()
                .await
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            let expected = sums
                .lines()
                .find_map(|line| {
                    let mut fields = line.split_whitespace();
                    let hash = fields.next()?;
                    let name = fields.next()?.trim_start_matches('*');
                    (name == filename
                        && hash.len() == 128
                        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                    .then_some(hash)
                })
                .ok_or_else(|| VmError::Runtime("missing archive SHA-512 checksum".into()))?;
            let staging = tempfile::tempdir_in(&self.image_dir)
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            let archive_part = staging.path().join("archive.part");
            let mut digest = sha2::Sha512::new();
            let resp = client
                .get(url)
                .send()
                .await
                .map_err(|e| VmError::Runtime(format!("download failed: {e}")))?
                .error_for_status()
                .map_err(|e| VmError::Runtime(format!("HTTP error: {e}")))?;

            let total = resp.content_length().unwrap_or(0);
            let mut out =
                File::create(&archive_part).map_err(|e| VmError::Runtime(e.to_string()))?;
            let mut downloaded = 0u64;
            let mut stream = resp.bytes_stream();

            while let Some(chunk) = stream.next().await {
                let bytes = chunk.map_err(|e| VmError::Runtime(format!("stream error: {e}")))?;
                digest.update(&bytes);
                out.write_all(&bytes)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                downloaded += bytes.len() as u64;
                on_progress(ImageDownloadProgress {
                    file_name: "debian-12-nocloud-arm64.tar.xz".into(),
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    stage: "downloading".into(),
                });
            }
            out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
            drop(out);
            if !hex::encode(digest.finalize()).eq_ignore_ascii_case(expected) {
                return Err(VmError::Runtime("archive SHA-512 mismatch".into()));
            }

            on_progress(ImageDownloadProgress {
                file_name: "debian-arm64-base.raw".into(),
                downloaded_bytes: downloaded,
                total_bytes: total,
                stage: "extracting".into(),
            });

            let status = tokio::process::Command::new("tar")
                .arg("-xJf")
                .arg(&archive_part)
                .arg("-C")
                .arg(staging.path())
                .arg("disk.raw")
                .status()
                .await
                .map_err(|e| VmError::Runtime(format!("tar extraction failed: {e}")))?;
            let _ = fs::remove_file(&archive_part);
            if !status.success() {
                return Err(VmError::Runtime("tar returned non-zero status".into()));
            }

            let extracted = staging.path().join("disk.raw");
            let metadata =
                fs::symlink_metadata(&extracted).map_err(|e| VmError::Runtime(e.to_string()))?;
            if !metadata.is_file() || metadata.len() == 0 {
                return Err(VmError::Runtime("invalid disk.raw in image archive".into()));
            }
            fs::rename(&extracted, self.rootfs_path())
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            return Ok(self.inspect_local_status());
        }

        // Path B: JSON manifest with per-file SHA-256 verification
        on_progress(ImageDownloadProgress {
            file_name: "manifest.json".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            stage: "fetching_manifest".into(),
        });

        let manifest: ImageManifest = client
            .get(url)
            .send()
            .await
            .map_err(|e| VmError::Runtime(format!("failed to fetch manifest: {e}")))?
            .error_for_status()
            .map_err(|e| VmError::Runtime(format!("manifest HTTP error: {e}")))?
            .json()
            .await
            .map_err(|e| VmError::Runtime(format!("invalid manifest JSON: {e}")))?;

        for entry in &manifest.files {
            if entry.name.contains('/') || entry.name.contains('\\') || entry.name.contains("..") {
                return Err(VmError::Runtime(format!(
                    "unsafe manifest filename rejected: {}",
                    entry.name
                )));
            }
            let target = self.image_dir.join(&entry.name);
            if target.exists() && verify_file_sha256(&target, &entry.sha256)? {
                on_progress(ImageDownloadProgress {
                    file_name: entry.name.clone(),
                    downloaded_bytes: entry.size_bytes,
                    total_bytes: entry.size_bytes,
                    stage: "verified_cached".into(),
                });
                continue;
            }

            let part = self.image_dir.join(format!("{}.part", entry.name));
            let resp = client
                .get(&entry.url)
                .send()
                .await
                .map_err(|e| VmError::Runtime(format!("download {} failed: {e}", entry.name)))?
                .error_for_status()
                .map_err(|e| VmError::Runtime(format!("HTTP error for {}: {e}", entry.name)))?;

            let total = resp.content_length().unwrap_or(entry.size_bytes);
            let mut out = File::create(&part).map_err(|e| VmError::Runtime(e.to_string()))?;
            let mut hasher = Sha256::new();
            let mut downloaded = 0u64;
            let mut stream = resp.bytes_stream();

            while let Some(chunk) = stream.next().await {
                let bytes = chunk
                    .map_err(|e| VmError::Runtime(format!("stream error {}: {e}", entry.name)))?;
                out.write_all(&bytes)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                hasher.update(&bytes);
                downloaded += bytes.len() as u64;
                on_progress(ImageDownloadProgress {
                    file_name: entry.name.clone(),
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    stage: "downloading".into(),
                });
            }
            out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
            drop(out);

            let actual_hex = hex::encode(hasher.finalize());
            if !actual_hex.eq_ignore_ascii_case(entry.sha256.trim()) {
                let _ = fs::remove_file(&part);
                return Err(VmError::Runtime(format!(
                    "SHA-256 mismatch for {}: expected {}, got {}",
                    entry.name, entry.sha256, actual_hex
                )));
            }

            fs::rename(&part, &target).map_err(|e| VmError::Runtime(e.to_string()))?;
            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: downloaded,
                total_bytes: total,
                stage: "verified".into(),
            });
        }

        let manifest_json =
            serde_json::to_string_pretty(&manifest).map_err(|e| VmError::Runtime(e.to_string()))?;
        fs::write(self.manifest_path(), manifest_json)
            .map_err(|e| VmError::Runtime(e.to_string()))?;

        Ok(self.inspect_local_status())
    }
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> VmResult<bool> {
    let mut file = File::open(path).map_err(|e| VmError::Runtime(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    Ok(actual.eq_ignore_ascii_case(expected_hex.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn verifies_sha256_and_local_status() {
        let tmp = TempDir::new().unwrap();
        let mgr = BaseImageManager::from_dir(tmp.path());
        assert!(!mgr.inspect_local_status().ready);

        // Single-disk UEFI rootfs alone is ready in "efi" mode
        fs::write(mgr.rootfs_path(), b"rootfs-test").unwrap();
        let efi_st = mgr.inspect_local_status();
        assert!(efi_st.ready);
        assert_eq!(efi_st.boot_mode, "efi");

        // Adding kernel + initrd switches to "linux" mode
        fs::write(mgr.kernel_path(), b"kernel-test").unwrap();
        fs::write(mgr.initrd_path(), b"initrd-test").unwrap();
        let linux_st = mgr.inspect_local_status();
        assert!(linux_st.ready);
        assert_eq!(linux_st.boot_mode, "linux");

        let expected = hex::encode(Sha256::digest(b"kernel-test"));
        assert!(verify_file_sha256(&mgr.kernel_path(), &expected).unwrap());
        assert!(!verify_file_sha256(&mgr.kernel_path(), "0000").unwrap());
    }
}
