use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use claudaddy_core::AppPaths;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::{VmError, VmResult};

mod bundle;
mod publish;

use bundle::install_from_bundle_blocking;

pub const DEFAULT_RELEASE_MANIFEST_URL: &str =
    "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-nocloud-arm64.tar.xz";
pub const ROOTFS_FILENAME: &str = "debian-arm64-base.raw";
pub const KERNEL_FILENAME: &str = "vmlinuz";
pub const INITRD_FILENAME: &str = "initrd.img";

const MAX_METADATA_BYTES: usize = 1024 * 1024; // 1 MiB for manifest.json / SHA512SUMS
const MAX_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB compressed download cap
pub(crate) const MAX_EXTRACTED_BYTES: u64 = 32 * 1024 * 1024 * 1024; // 32 GiB logical/sparse disk cap

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // Benchmark/FakeIP 198.18.0.0/15
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3
        || o[0] >= 240 // 240.0.0.0/4 reserved
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 ULA
        || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn validate_remote_image_url(raw: &str) -> VmResult<reqwest::Url> {
    let url = reqwest::Url::parse(raw)
        .map_err(|e| VmError::Runtime(format!("invalid image URL '{raw}': {e}")))?;
    validate_remote_url_parsed(&url)?;
    Ok(url)
}

fn validate_remote_url_parsed(url: &reqwest::Url) -> VmResult<()> {
    if url.scheme() != "https" {
        return Err(VmError::Runtime(format!(
            "image downloads require HTTPS (rejected scheme '{}')",
            url.scheme()
        )));
    }
    let host_raw = url
        .host_str()
        .ok_or_else(|| VmError::Runtime("image URL missing host".into()))?;
    let host_lower = host_raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
    {
        return Err(VmError::Runtime(format!(
            "image URL host '{host_raw}' is blocked (local/private target)"
        )));
    }
    let ip_candidate = host_lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host_lower);
    if let Ok(ip) = ip_candidate.parse::<IpAddr>()
        && is_blocked_ip(ip)
    {
        return Err(VmError::Runtime(format!(
            "image URL IP '{ip}' is blocked (private/loopback/reserved)"
        )));
    }
    Ok(())
}

fn build_image_download_client(enforce_https_and_ssrf: bool) -> VmResult<reqwest::Client> {
    let redirect_policy = if enforce_https_and_ssrf {
        reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects while downloading image");
            }
            if let Err(e) = validate_remote_url_parsed(attempt.url()) {
                return attempt.error(e.to_string());
            }
            attempt.follow()
        })
    } else {
        reqwest::redirect::Policy::limited(5)
    };

    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .redirect(redirect_policy)
        .build()
        .map_err(|e| VmError::Runtime(e.to_string()))
}

async fn read_response_bytes_capped(
    resp: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> VmResult<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(VmError::Runtime(format!(
            "{label} exceeds maximum allowed size ({max_bytes} bytes)"
        )));
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| VmError::Runtime(format!("stream error {label}: {e}")))?;
        if out.len().saturating_add(bytes.len()) > max_bytes {
            return Err(VmError::Runtime(format!(
                "{label} exceeds maximum allowed size ({max_bytes} bytes)"
            )));
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

fn tar_binary() -> &'static str {
    #[cfg(unix)]
    {
        "/usr/bin/tar"
    }
    #[cfg(not(unix))]
    {
        "tar"
    }
}

fn validate_tar_listing_entries(verbose_listing: &str, plain_listing: &str) -> VmResult<()> {
    let mut saw_disk_raw = false;
    let mut total_declared_bytes = 0u64;

    for raw_line in verbose_listing.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let kind = line.as_bytes()[0];
        if kind != b'-' && kind != b'd' {
            return Err(VmError::Runtime(format!(
                "tar archive contains disallowed entry type '{}': {line}",
                kind as char
            )));
        }
        // Parse declared file size from either BSD tar (`perm links user group size ...`) or
        // GNU tar (`perm user/group size ...`).
        if kind == b'-' {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let size_opt = if fields.len() >= 5 && fields[1].chars().all(|c| c.is_ascii_digit()) {
                fields[4].parse::<u64>().ok()
            } else if fields.len() >= 3 {
                fields[2].parse::<u64>().ok()
            } else {
                None
            };
            if let Some(sz) = size_opt {
                total_declared_bytes = total_declared_bytes.saturating_add(sz);
                if total_declared_bytes > MAX_EXTRACTED_BYTES {
                    return Err(VmError::Runtime(format!(
                        "tar archive declared extracted size exceeds limit ({MAX_EXTRACTED_BYTES} bytes)"
                    )));
                }
            }
        }
    }

    for raw_path in plain_listing.lines() {
        let entry = raw_path.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.starts_with('/') || entry.starts_with('\\') || entry.contains('\\') {
            return Err(VmError::Runtime(format!(
                "tar archive contains unsafe absolute path: {entry}"
            )));
        }
        for comp in Path::new(entry).components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(VmError::Runtime(format!(
                        "tar archive contains unsafe traversal path: {entry}"
                    )));
                }
            }
        }
        if entry == "disk.raw" || entry == "./disk.raw" {
            saw_disk_raw = true;
        }
    }

    if !saw_disk_raw {
        return Err(VmError::Runtime(
            "tar archive does not contain required 'disk.raw' entry".into(),
        ));
    }
    Ok(())
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageFileEntry {
    pub name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_name: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub compressed_size_bytes: u64,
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
    pub bundled_available: bool,
    pub bundled_version: Option<String>,
}

fn is_valid_bundle_dir(dir: &Path) -> bool {
    if !dir.is_dir() || !dir.join("manifest.json").is_file() {
        return false;
    }
    dir.join("debian-arm64-base.raw.zst").is_file() || dir.join(ROOTFS_FILENAME).is_file()
}

/// Locate the offline pre-baked VM base image bundled inside `ClauDaddy.app/Contents/Resources/vm-image/`
/// (or overridden via `CLAUDADDY_BUNDLED_IMAGE_DIR` for testing/dev).
pub fn resolve_bundled_image_dir() -> Option<PathBuf> {
    if let Some(env_dir) = std::env::var_os("CLAUDADDY_BUNDLED_IMAGE_DIR") {
        let candidate = PathBuf::from(env_dir);
        if is_valid_bundle_dir(&candidate) {
            return Some(candidate);
        }
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(macos_dir) = exe.parent()
    {
        if let Some(contents_dir) = macos_dir.parent() {
            let candidate = contents_dir.join("Resources").join("vm-image");
            if is_valid_bundle_dir(&candidate) {
                return Some(candidate);
            }
        }
        let sibling = macos_dir.join("vm-image");
        if is_valid_bundle_dir(&sibling) {
            return Some(sibling);
        }
    }

    None
}

pub(crate) fn validate_safe_filename(name: &str) -> VmResult<()> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(VmError::Runtime(format!(
            "unsafe manifest filename rejected: {name}"
        )));
    }
    Ok(())
}

/// Validate that an image manifest contains the required boot files before publishing:
/// - Must include `debian-arm64-base.raw` (no empty/diskless manifests).
/// - If either `vmlinuz` or `initrd.img` is listed, BOTH must be present.
/// - No duplicate or unsafe filenames; when `require_sha256` is true, every file needs a valid hex SHA-256.
pub(crate) fn validate_manifest_completeness(
    manifest: &ImageManifest,
    require_sha256: bool,
) -> VmResult<()> {
    if manifest.files.is_empty() {
        return Err(VmError::Runtime(
            "image manifest has empty file list (missing required root disk)".into(),
        ));
    }

    let mut seen = HashSet::new();
    for entry in &manifest.files {
        validate_safe_filename(&entry.name)?;
        if !seen.insert(entry.name.as_str()) {
            return Err(VmError::Runtime(format!(
                "duplicate file entry in image manifest: {}",
                entry.name
            )));
        }
        if require_sha256 {
            let hex_s = entry.sha256.trim();
            if hex_s.len() != 64 || !hex_s.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(VmError::Runtime(format!(
                    "manifest entry '{}' has missing or invalid SHA-256 checksum",
                    entry.name
                )));
            }
        }
    }

    if !seen.contains(ROOTFS_FILENAME) {
        return Err(VmError::Runtime(format!(
            "image manifest missing required root disk '{ROOTFS_FILENAME}'"
        )));
    }

    let has_kernel = seen.contains(KERNEL_FILENAME);
    let has_initrd = seen.contains(INITRD_FILENAME);
    if has_kernel != has_initrd {
        return Err(VmError::Runtime(
            "image manifest must include both 'vmlinuz' and 'initrd.img' for direct Linux boot"
                .into(),
        ));
    }

    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageDownloadProgress {
    pub file_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

/// Manages the local Debian arm64 (macOS) / x64 (Windows) base image store with
/// staged atomic publication and strict SHA-256 verification.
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
        publish::active_dir(&self.image_dir).join(KERNEL_FILENAME)
    }

    pub fn initrd_path(&self) -> PathBuf {
        publish::active_dir(&self.image_dir).join(INITRD_FILENAME)
    }

    pub fn rootfs_path(&self) -> PathBuf {
        publish::active_dir(&self.image_dir).join(ROOTFS_FILENAME)
    }

    pub fn manifest_path(&self) -> PathBuf {
        publish::active_dir(&self.image_dir).join("manifest.json")
    }

    pub fn inspect_local_status(&self) -> BaseImageStatus {
        let generation = publish::active_dir(&self.image_dir);
        let has_rootfs = generation.join(ROOTFS_FILENAME).exists();
        let has_kernel = generation.join(KERNEL_FILENAME).exists() && generation.join(INITRD_FILENAME).exists();

        let (ready, boot_mode, missing) = if has_rootfs && has_kernel {
            (true, "linux".to_string(), Vec::new())
        } else if has_rootfs {
            (true, "efi".to_string(), Vec::new())
        } else {
            (false, "efi".to_string(), vec![ROOTFS_FILENAME.to_string()])
        };

        let installed_version = if ready {
            fs::read_to_string(generation.join("manifest.json"))
                .ok()
                .and_then(|raw| serde_json::from_str::<ImageManifest>(&raw).ok())
                .map(|m| m.version)
                .or_else(|| Some("debian-12-arm64".to_string()))
        } else {
            None
        };

        let bundled_dir = resolve_bundled_image_dir();
        let bundled_version = bundled_dir
            .as_ref()
            .and_then(|d| fs::read_to_string(d.join("manifest.json")).ok())
            .and_then(|raw| serde_json::from_str::<ImageManifest>(&raw).ok())
            .map(|m| m.version);

        BaseImageStatus {
            ready,
            boot_mode,
            image_dir: self.image_dir.display().to_string(),
            kernel_path: generation.join(KERNEL_FILENAME).display().to_string(),
            initrd_path: generation.join(INITRD_FILENAME).display().to_string(),
            rootfs_path: generation.join(ROOTFS_FILENAME).display().to_string(),
            missing_files: missing,
            installed_version,
            default_manifest_url: DEFAULT_RELEASE_MANIFEST_URL.to_string(),
            bundled_available: bundled_dir.is_some(),
            bundled_version,
        }
    }

    pub async fn install_from_bundle<F>(
        &self,
        bundle_dir: &Path,
        on_progress: F,
    ) -> VmResult<BaseImageStatus>
    where
        F: Fn(ImageDownloadProgress) + Send + Sync + 'static,
    {
        let image_dir = self.image_dir.clone();
        let bundle_dir = bundle_dir.to_path_buf();
        let mgr = self.clone();

        tokio::task::spawn_blocking(move || {
            install_from_bundle_blocking(&image_dir, &bundle_dir, &on_progress)?;
            let status = mgr.inspect_local_status();
            if !status.ready {
                return Err(VmError::Runtime(
                    "bundled image installation did not produce a bootable root disk".into(),
                ));
            }
            Ok(status)
        })
        .await
        .map_err(|e| VmError::Runtime(format!("bundle extraction task failed: {e}")))?
    }

    pub async fn install_bundled_if_available<F>(
        &self,
        on_progress: F,
    ) -> VmResult<Option<BaseImageStatus>>
    where
        F: Fn(ImageDownloadProgress) + Send + Sync + 'static,
    {
        let Some(bundle_dir) = resolve_bundled_image_dir() else {
            return Ok(None);
        };
        let status = self.install_from_bundle(&bundle_dir, on_progress).await?;
        Ok(Some(status))
    }

    /// Download either a direct `.tar.xz` official Debian arm64 cloud image OR a `manifest.json`
    /// multi-file release bundle, verifying every file inside an isolated staging directory
    /// before switching the active image files.
    pub async fn download_and_verify<F>(
        &self,
        source_url: Option<&str>,
        on_progress: F,
    ) -> VmResult<BaseImageStatus>
    where
        F: FnMut(ImageDownloadProgress),
    {
        self.download_and_verify_impl(source_url, true, on_progress)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn download_and_verify_for_test<F>(
        &self,
        source_url: Option<&str>,
        on_progress: F,
    ) -> VmResult<BaseImageStatus>
    where
        F: FnMut(ImageDownloadProgress),
    {
        self.download_and_verify_impl(source_url, false, on_progress)
            .await
    }

    async fn download_and_verify_impl<F>(
        &self,
        source_url: Option<&str>,
        enforce_https_and_ssrf: bool,
        mut on_progress: F,
    ) -> VmResult<BaseImageStatus>
    where
        F: FnMut(ImageDownloadProgress),
    {
        fs::create_dir_all(&self.image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
        let url = source_url.unwrap_or(DEFAULT_RELEASE_MANIFEST_URL);

        if enforce_https_and_ssrf {
            validate_remote_image_url(url)?;
        }

        let client = build_image_download_client(enforce_https_and_ssrf)?;

        if url.ends_with(".tar.xz") {
            return self
                .download_tar_xz(&client, url, &mut on_progress)
                .await;
        }

        on_progress(ImageDownloadProgress {
            file_name: "manifest.json".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            stage: "fetching_manifest".into(),
        });

        let manifest_resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| VmError::Runtime(format!("failed to fetch manifest: {e}")))?
            .error_for_status()
            .map_err(|e| VmError::Runtime(format!("manifest HTTP error: {e}")))?;
        let manifest_bytes =
            read_response_bytes_capped(manifest_resp, MAX_METADATA_BYTES, "manifest.json").await?;
        let manifest: ImageManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| VmError::Runtime(format!("invalid manifest JSON: {e}")))?;

        validate_manifest_completeness(&manifest, true)?;

        // Stage ALL downloads into a temporary directory so a failure on any later file
        // NEVER leaves a mismatched mix of new kernel + old rootfs in `self.image_dir`.
        let staging =
            tempfile::tempdir_in(&self.image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
        let previous = publish::active_dir(&self.image_dir);
        for entry in &manifest.files {
            let final_target = previous.join(&entry.name);
            if final_target.exists() && verify_file_sha256(&final_target, &entry.sha256)? {
                fs::hard_link(&final_target, staging.path().join(&entry.name))
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                on_progress(ImageDownloadProgress {
                    file_name: entry.name.clone(),
                    downloaded_bytes: entry.size_bytes,
                    total_bytes: entry.size_bytes,
                    stage: "verified_cached".into(),
                });
                continue;
            }

            if enforce_https_and_ssrf {
                validate_remote_image_url(&entry.url)?;
            }

            let staged_file = staging.path().join(&entry.name);
            let resp = client
                .get(&entry.url)
                .send()
                .await
                .map_err(|e| VmError::Runtime(format!("download {} failed: {e}", entry.name)))?
                .error_for_status()
                .map_err(|e| VmError::Runtime(format!("HTTP error for {}: {e}", entry.name)))?;

            if let Some(cl) = resp.content_length()
                && cl > MAX_DOWNLOAD_BYTES
            {
                return Err(VmError::Runtime(format!(
                    "download {} exceeds maximum allowed size ({MAX_DOWNLOAD_BYTES} bytes)",
                    entry.name
                )));
            }

            let total = resp.content_length().unwrap_or(entry.size_bytes);
            let mut out =
                File::create(&staged_file).map_err(|e| VmError::Runtime(e.to_string()))?;
            let mut hasher = Sha256::new();
            let mut downloaded = 0u64;
            let mut stream = resp.bytes_stream();

            while let Some(chunk) = stream.next().await {
                let bytes = chunk
                    .map_err(|e| VmError::Runtime(format!("stream error {}: {e}", entry.name)))?;
                downloaded = downloaded.saturating_add(bytes.len() as u64);
                if downloaded > MAX_DOWNLOAD_BYTES {
                    return Err(VmError::Runtime(format!(
                        "download {} exceeded maximum allowed size ({MAX_DOWNLOAD_BYTES} bytes)",
                        entry.name
                    )));
                }
                out.write_all(&bytes)
                    .map_err(|e| VmError::Runtime(e.to_string()))?;
                hasher.update(&bytes);
                on_progress(ImageDownloadProgress {
                    file_name: entry.name.clone(),
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    stage: "downloading".into(),
                });
            }
            out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
            out.sync_all().map_err(|e| VmError::Runtime(e.to_string()))?;
            drop(out);

            let actual_hex = hex::encode(hasher.finalize());
            if !actual_hex.eq_ignore_ascii_case(entry.sha256.trim()) {
                return Err(VmError::Runtime(format!(
                    "SHA-256 mismatch for {}: expected {}, got {}",
                    entry.name, entry.sha256, actual_hex
                )));
            }

            on_progress(ImageDownloadProgress {
                file_name: entry.name.clone(),
                downloaded_bytes: downloaded,
                total_bytes: total,
                stage: "verified".into(),
            });
        }

        // All files verified! Now publish staged files and manifest atomically.
        let staged_manifest = staging.path().join("manifest.json");
        let manifest_json =
            serde_json::to_string_pretty(&manifest).map_err(|e| VmError::Runtime(e.to_string()))?;
        let mut mf = File::create(&staged_manifest).map_err(|e| VmError::Runtime(e.to_string()))?;
        mf.write_all(manifest_json.as_bytes())
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        mf.sync_all()
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        drop(mf);

        publish::activate(&self.image_dir, staging)?;

        let status = self.inspect_local_status();
        if !status.ready {
            return Err(VmError::Runtime(
                "downloaded image manifest did not leave a bootable root disk".into(),
            ));
        }
        Ok(status)
    }

    async fn download_tar_xz<F>(
        &self,
        client: &reqwest::Client,
        url: &str,
        on_progress: &mut F,
    ) -> VmResult<BaseImageStatus>
    where
        F: FnMut(ImageDownloadProgress),
    {
        let archive_url = validate_remote_image_url(url)?;
        let filename = archive_url
            .path_segments()
            .and_then(|mut parts| parts.next_back())
            .ok_or_else(|| VmError::Runtime("missing archive name".into()))?;
        let sums_url = archive_url
            .join("SHA512SUMS")
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        validate_remote_url_parsed(&sums_url)?;
        let sums_resp = client
            .get(sums_url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        let sums_bytes =
            read_response_bytes_capped(sums_resp, MAX_METADATA_BYTES, "SHA512SUMS").await?;
        let sums = String::from_utf8(sums_bytes)
            .map_err(|e| VmError::Runtime(format!("invalid UTF-8 in SHA512SUMS: {e}")))?;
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

        let staging =
            tempfile::tempdir_in(&self.image_dir).map_err(|e| VmError::Runtime(e.to_string()))?;
        let archive_part = staging.path().join("archive.part");
        let mut digest = sha2::Sha512::new();
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| VmError::Runtime(format!("download failed: {e}")))?
            .error_for_status()
            .map_err(|e| VmError::Runtime(format!("HTTP error: {e}")))?;

        if let Some(cl) = resp.content_length()
            && cl > MAX_DOWNLOAD_BYTES
        {
            return Err(VmError::Runtime(format!(
                "archive download exceeds maximum allowed size ({MAX_DOWNLOAD_BYTES} bytes)"
            )));
        }

        let total = resp.content_length().unwrap_or(0);
        let mut out = File::create(&archive_part).map_err(|e| VmError::Runtime(e.to_string()))?;
        let mut downloaded = 0u64;
        let mut stream = resp.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| VmError::Runtime(format!("stream error: {e}")))?;
            downloaded = downloaded.saturating_add(bytes.len() as u64);
            if downloaded > MAX_DOWNLOAD_BYTES {
                return Err(VmError::Runtime(format!(
                    "archive download exceeded maximum allowed size ({MAX_DOWNLOAD_BYTES} bytes)"
                )));
            }
            digest.update(&bytes);
            out.write_all(&bytes)
                .map_err(|e| VmError::Runtime(e.to_string()))?;
            on_progress(ImageDownloadProgress {
                file_name: "debian-12-nocloud-arm64.tar.xz".into(),
                downloaded_bytes: downloaded,
                total_bytes: total,
                stage: "downloading".into(),
            });
        }
        out.flush().map_err(|e| VmError::Runtime(e.to_string()))?;
        out.sync_all().map_err(|e| VmError::Runtime(e.to_string()))?;
        drop(out);
        if !hex::encode(digest.finalize()).eq_ignore_ascii_case(expected) {
            return Err(VmError::Runtime("archive SHA-512 mismatch".into()));
        }

        // Inspect tar entries BEFORE extracting to reject symlinks/hardlinks, `..`, absolute
        // paths, and declared sizes exceeding MAX_EXTRACTED_BYTES.
        let tar = tar_binary();
        let tv_out = tokio::process::Command::new(tar)
            .arg("-tvJf")
            .arg(&archive_part)
            .output()
            .await
            .map_err(|e| VmError::Runtime(format!("tar inspection failed: {e}")))?;
        if !tv_out.status.success() {
            return Err(VmError::Runtime("tar listing returned non-zero status".into()));
        }
        let t_out = tokio::process::Command::new(tar)
            .arg("-tJf")
            .arg(&archive_part)
            .output()
            .await
            .map_err(|e| VmError::Runtime(format!("tar path inspection failed: {e}")))?;
        if !t_out.status.success() {
            return Err(VmError::Runtime("tar path listing returned non-zero status".into()));
        }
        validate_tar_listing_entries(
            &String::from_utf8_lossy(&tv_out.stdout),
            &String::from_utf8_lossy(&t_out.stdout),
        )?;

        on_progress(ImageDownloadProgress {
            file_name: ROOTFS_FILENAME.into(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            stage: "extracting".into(),
        });

        let status = tokio::process::Command::new(tar)
            .arg("--no-same-owner")
            .arg("--no-same-permissions")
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
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.len() == 0
            || metadata.len() > MAX_EXTRACTED_BYTES
        {
            return Err(VmError::Runtime("invalid disk.raw in image archive".into()));
        }
        fs::rename(&extracted, staging.path().join(ROOTFS_FILENAME))
            .map_err(|e| VmError::Runtime(e.to_string()))?;
        publish::activate(&self.image_dir, staging)?;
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
mod tests;
