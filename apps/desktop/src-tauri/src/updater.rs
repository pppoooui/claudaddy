use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Emitter;

use claudaddy_gateway::{detect_host_system_proxy, is_blocked_ip, validate_public_hostname};

pub const DEFAULT_UPDATE_MANIFEST_URL: &str =
    "https://github.com/pppoooui/claudaddy/releases/latest/download/latest.json";
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/pppoooui/claudaddy/releases/latest";
const DEFAULT_RELEASES_WEB_URL: &str =
    "https://github.com/pppoooui/claudaddy/releases/latest";

const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_UPDATE_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Embedded 32-byte raw Ed25519 release signing public key (base64).
/// Private key is stored strictly offline outside the repository.
pub const UPDATER_ED25519_PUBLIC_KEY_B64: &str =
    "3wvIIUJvqdRcIIb2Vz1NIJeCkqA2qR8Mjrtw1mZQR64=";

static UPDATE_INSTALL_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedPlatformArtifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub vm_image_sha256: Option<String>,
    #[serde(default)]
    pub vm_kernel_sha256: Option<String>,
    #[serde(default)]
    pub vm_initrd_sha256: Option<String>,
    #[serde(default)]
    pub full_url: Option<String>,
    #[serde(default)]
    pub full_sha256: Option<String>,
    #[serde(default)]
    pub full_size: Option<u64>,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedUpdateManifest {
    pub version: String,
    pub pub_date: String,
    #[serde(default)]
    pub notes: String,
    pub platforms: HashMap<String, SignedPlatformArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub signature_verified: bool,
    pub can_auto_install: bool,
    pub incremental_mode: String,
    pub download_size_bytes: Option<u64>,
    pub pub_date: Option<String>,
    pub notes: String,
    pub release_url: String,
    pub manifest_source: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInstallResult {
    pub installed_version: String,
    pub incremental_used: bool,
    pub vm_image_reused: bool,
    pub relaunch_required: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleaseIdent {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdent>,
}

impl SemVer {
    fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater, // release > prerelease
                (false, true) => Ordering::Less,    // prerelease < release
                (false, false) => self.prerelease.cmp(&other.prerelease),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(v: &str) -> Option<SemVer> {
    let trimmed = v.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    // Strip optional build metadata (+...)
    let without_build = match clean.split_once('+') {
        Some((before, build)) => {
            if build.is_empty()
                || !build
                    .split('.')
                    .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            {
                return None;
            }
            before
        }
        None => clean,
    };

    let (core, pre_opt) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let parse_num = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if s.len() > 1 && s.starts_with('0') {
            return None;
        }
        s.parse::<u64>().ok()
    };

    let major = parse_num(parts[0])?;
    let minor = parse_num(parts[1])?;
    let patch = parse_num(parts[2])?;

    let mut prerelease = Vec::new();
    if let Some(pre) = pre_opt {
        if pre.is_empty() {
            return None;
        }
        for seg in pre.split('.') {
            if seg.is_empty()
                || !seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                if seg.len() > 1 && seg.starts_with('0') {
                    return None;
                }
                prerelease.push(PrereleaseIdent::Numeric(seg.parse::<u64>().ok()?));
            } else {
                prerelease.push(PrereleaseIdent::AlphaNumeric(seg.to_string()));
            }
        }
    }

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// SemVer 2.0.0 version comparison:
/// - Rejects malformed version strings (returns `false`).
/// - Treats `1.2.0-rc.1 < 1.2.0`.
/// - On the stable channel (`current` has no prerelease tag), rejects prerelease candidates.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let (Some(cur), Some(cand)) = (parse_semver(current), parse_semver(candidate)) else {
        return false;
    };
    if !cur.is_prerelease() && cand.is_prerelease() {
        return false;
    }
    cand > cur
}

pub fn canonical_platform_payload(
    version: &str,
    plat_key: &str,
    art: &SignedPlatformArtifact,
    notes: &str,
) -> String {
    let notes_sha256 = hex::encode(Sha256::digest(notes.as_bytes()));
    format!(
        "claudaddy-update-v2\n{}\n{}\n{}\n{}\n{}\n{}",
        version.trim(),
        plat_key.trim(),
        art.url.trim(),
        art.sha256.trim().to_ascii_lowercase(),
        art.size,
        notes_sha256
    )
}

pub fn verify_ed25519_signature(
    public_key_b64: &str,
    payload: &[u8],
    sig_b64: &str,
) -> Result<(), String> {
    let pub_bytes = STANDARD
        .decode(public_key_b64.trim())
        .map_err(|e| format!("内置公钥解码失败：{e}"))?;
    let sig_bytes = STANDARD
        .decode(sig_b64.trim())
        .map_err(|e| format!("更新签名 Base64 解码失败：{e}"))?;
    let key = UnparsedPublicKey::new(&ED25519, pub_bytes);
    key.verify(payload, &sig_bytes)
        .map_err(|_| "更新清单 Ed25519 密码学签名校验失败，已拒绝安装".to_string())
}

pub fn validate_https_public_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|e| format!("更新 URL 格式无效：{e}"))?;
    if parsed.scheme() != "https" {
        return Err("更新地址仅允许使用 HTTPS 协议".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("更新地址禁止包含内嵌凭据".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "更新地址缺少主机名".to_string())?;
    let clean_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("更新地址禁止指向回环或内网 IP".into());
        }
    } else if !validate_public_hostname(clean_host) {
        return Err("更新地址主机名不合法或指向本机/内网域".into());
    }
    Ok(parsed)
}

pub fn sanitize_github_release_url(raw: Option<&str>, fallback: &str) -> String {
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback.to_string();
    };
    if let Ok(url) = validate_https_public_url(candidate)
        && let Some(host) = url.host_str()
    {
        let lower = host.to_ascii_lowercase();
        if lower == "github.com" || lower.ends_with(".github.com") {
            return url.to_string();
        }
    }
    fallback.to_string()
}

async fn ensure_public_dns_resolution(url: &reqwest::Url) -> Result<(), String> {
    let host = url
        .host_str()
        .ok_or_else(|| "更新地址缺少主机名".to_string())?;
    let clean_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err("更新地址解析到受限内网/回环 IP".into());
        }
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("更新域名解析失败：{e}"))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if is_blocked_ip(addr.ip()) {
            return Err("更新域名解析到受限内网或回环地址，已阻止请求".into());
        }
    }
    if !saw_any {
        return Err("更新域名未解析到有效地址".into());
    }
    Ok(())
}

fn current_platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

fn build_update_client(use_system_proxy: bool) -> Result<reqwest::Client, String> {
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("更新下载重定向次数过多");
        }
        match validate_https_public_url(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    });

    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .user_agent(format!("Claudaddy/{}", env!("CARGO_PKG_VERSION")))
        .redirect(redirect_policy);

    if use_system_proxy
        && let Some(spec) = detect_host_system_proxy()
        && let Ok(proxy) = spec.to_reqwest_proxy()
    {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|e| e.to_string())
}

async fn send_resilient(url: &reqwest::Url) -> Result<reqwest::Response, String> {
    let direct_attempt = async {
        ensure_public_dns_resolution(url).await?;
        let direct = build_update_client(false)?;
        direct
            .get(url.as_str())
            .send()
            .await
            .map_err(|e| format!("直连失败：{}", e.without_url()))
    }
    .await;

    match direct_attempt {
        Ok(resp) => Ok(resp),
        Err(direct_err) => {
            if detect_host_system_proxy().is_none() {
                return Err(format!("检查/下载更新网络失败：{direct_err}"));
            }
            let proxied = build_update_client(true)?;
            proxied
                .get(url.as_str())
                .send()
                .await
                .map_err(|e| format!("检查/下载更新网络失败：{}", e.without_url()))
        }
    }
}

async fn read_bounded_text(resp: reqwest::Response, max_bytes: usize) -> Result<String, String> {
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("读取更新清单流失败：{e}"))?;
        if buf.len().saturating_add(bytes.len()) > max_bytes {
            return Err(format!("更新清单体积超过上限 ({max_bytes} 字节)"));
        }
        buf.extend_from_slice(&bytes);
    }
    String::from_utf8(buf).map_err(|e| format!("更新清单非有效 UTF-8：{e}"))
}

async fn fetch_text_resilient(url_str: &str) -> Result<(reqwest::StatusCode, String), String> {
    let parsed = validate_https_public_url(url_str)?;
    let resp = send_resilient(&parsed).await?;
    let status = resp.status();
    let body = read_bounded_text(resp, MAX_MANIFEST_BYTES).await?;
    Ok((status, body))
}

#[derive(Debug, Deserialize)]
struct GithubReleaseApiResp {
    tag_name: Option<String>,
    published_at: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
}

fn is_incremental_artifact(art: &SignedPlatformArtifact) -> bool {
    art.vm_image_sha256
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
}

pub async fn check_for_updates(manifest_url: Option<String>) -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let url = manifest_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_MANIFEST_URL.to_string());
    let validated_manifest_url = validate_https_public_url(&url)?;

    let (status, body) = fetch_text_resilient(validated_manifest_url.as_str()).await?;
    if status.is_success() {
        let manifest: SignedUpdateManifest =
            serde_json::from_str(&body).map_err(|e| format!("解析签名更新清单失败：{e}"))?;
        let plat_key = current_platform_key();
        let art = manifest
            .platforms
            .get(&plat_key)
            .ok_or_else(|| format!("签名清单中缺少当前平台 ({plat_key}) 构建产物"))?;

        validate_https_public_url(&art.url)?;

        let canonical = canonical_platform_payload(&manifest.version, &plat_key, art, &manifest.notes);
        verify_ed25519_signature(
            UPDATER_ED25519_PUBLIC_KEY_B64,
            canonical.as_bytes(),
            &art.signature,
        )?;

        let update_available = is_newer_version(&current, &manifest.version);
        let incremental_mode = if is_incremental_artifact(art) {
            "增量应用包（复用本地离线底座镜像）".to_string()
        } else {
            "完整应用签名包".to_string()
        };

        let tag_clean = manifest.version.trim().trim_start_matches(['v', 'V']);
        let release_url = sanitize_github_release_url(
            Some(&format!(
                "https://github.com/pppoooui/claudaddy/releases/tag/v{tag_clean}"
            )),
            DEFAULT_RELEASES_WEB_URL,
        );

        return Ok(UpdateCheckResult {
            current_version: current,
            latest_version: manifest.version.clone(),
            update_available,
            signature_verified: true,
            can_auto_install: update_available && cfg!(target_os = "macos") && current_app_bundle_path().is_some(),
            incremental_mode,
            download_size_bytes: Some(art.size),
            pub_date: Some(manifest.pub_date),
            notes: manifest.notes,
            release_url,
            manifest_source: validated_manifest_url.to_string(),
            message: if update_available {
                format!("发现已通过 Ed25519 签名校验的新版本 v{}", manifest.version)
            } else {
                format!("当前已是最新版本 v{}（签名清单校验通过）", manifest.version)
            },
        });
    }

    // Fallback: inspect GitHub Releases metadata ONLY to inform version status (NEVER auto-install unsigned)
    let (gh_status, gh_body) = fetch_text_resilient(GITHUB_LATEST_RELEASE_API).await?;
    if !gh_status.is_success() {
        return Err(format!(
            "检查更新失败：清单返回 HTTP {status}，GitHub Releases 返回 HTTP {gh_status}"
        ));
    }
    let gh: GithubReleaseApiResp =
        serde_json::from_str(&gh_body).map_err(|e| format!("解析 GitHub Release 失败：{e}"))?;
    let latest_tag = gh
        .tag_name
        .unwrap_or_else(|| current.clone())
        .trim_start_matches(['v', 'V'])
        .to_string();
    let update_available = is_newer_version(&current, &latest_tag);
    let release_url = sanitize_github_release_url(gh.html_url.as_deref(), DEFAULT_RELEASES_WEB_URL);

    Ok(UpdateCheckResult {
        current_version: current,
        latest_version: latest_tag.clone(),
        update_available,
        signature_verified: false,
        can_auto_install: false,
        incremental_mode: "待发布签名清单 (latest.json)".into(),
        download_size_bytes: None,
        pub_date: gh.published_at,
        notes: gh.body.unwrap_or_default(),
        release_url,
        manifest_source: GITHUB_LATEST_RELEASE_API.into(),
        message: if update_available {
            format!(
                "GitHub Releases 已有 v{latest_tag}，但该版本尚未附带 Ed25519 签名清单，安全策略禁止无签名自动覆盖，请前往 Releases 页面下载。"
            )
        } else {
            format!("当前 v{} 已是最新版本（当前 Release 未附带增量签名清单）", env!("CARGO_PKG_VERSION"))
        },
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    Ok(hex::encode(hasher.finalize()))
}

fn current_app_bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    let app = contents.parent()?;
    if app.extension().and_then(|s| s.to_str()) == Some("app") {
        Some(app.to_path_buf())
    } else {
        None
    }
}

fn extract_team_identifier(app_bundle: &Path) -> Option<String> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-dvv"])
        .arg(app_bundle)
        .output()
        .ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    for line in combined.lines() {
        if let Some(rest) = line.trim().strip_prefix("TeamIdentifier=") {
            let team = rest.trim();
            if team.len() == 10 && team.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Some(team.to_string());
            }
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct VmImageManifestFile {
    name: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct VmImageManifest {
    #[serde(default)]
    files: Vec<VmImageManifestFile>,
}

fn read_expected_vm_blob_hashes(
    art: &SignedPlatformArtifact,
    staged_vm_img: &Path,
) -> (Option<String>, Option<String>, Option<String>) {
    let mut raw_zst = art
        .vm_image_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut kernel = art
        .vm_kernel_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut initrd = art
        .vm_initrd_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let manifest_path = staged_vm_img.join("manifest.json");
    if let Ok(text) = fs::read_to_string(&manifest_path)
        && let Ok(parsed) = serde_json::from_str::<VmImageManifest>(&text)
    {
        for f in parsed.files {
            let h = f.sha256.trim();
            if h.is_empty() {
                continue;
            }
            if f.name == "vmlinuz" && kernel.is_none() {
                kernel = Some(h.to_string());
            } else if f.name == "initrd.img" && initrd.is_none() {
                initrd = Some(h.to_string());
            } else if f.name == "debian-arm64-base.raw.zst" && raw_zst.is_none() {
                raw_zst = Some(h.to_string());
            }
        }
    }
    (raw_zst, kernel, initrd)
}

async fn download_and_verify_archive(
    app: &tauri::AppHandle,
    url_str: &str,
    expected_sha256: &str,
    expected_size: u64,
    archive_path: &Path,
) -> Result<(), String> {
    if expected_size == 0 || expected_size > MAX_UPDATE_ARCHIVE_BYTES {
        return Err(format!("签名清单声明的更新包大小无效 ({expected_size} 字节)"));
    }
    let parsed_url = validate_https_public_url(url_str)?;

    let _ = app.emit(
        "update-download-progress",
        UpdateDownloadProgress {
            downloaded_bytes: 0,
            total_bytes: expected_size,
            stage: "downloading".into(),
        },
    );

    let resp = send_resilient(&parsed_url).await?;
    if !resp.status().is_success() {
        return Err(format!("更新包下载返回 HTTP {}", resp.status()));
    }
    if let Some(cl) = resp.content_length()
        && cl != expected_size
    {
        return Err(format!(
            "更新包响应头体积 ({cl}) 与签名声明 ({expected_size}) 不一致，已中止下载"
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut out_file = fs::File::create(archive_path).map_err(|e| e.to_string())?;
    let mut downloaded = 0u64;
    let mut hasher = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("读取更新流失败：{e}"))?;
        downloaded = downloaded
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| "更新包体积计数溢出".to_string())?;
        if downloaded > expected_size {
            return Err(format!(
                "更新包实际下载体积超过签名声明 ({expected_size} 字节)，已中止安装"
            ));
        }
        out_file.write_all(&bytes).map_err(|e| e.to_string())?;
        hasher.update(&bytes);
        let _ = app.emit(
            "update-download-progress",
            UpdateDownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes: expected_size,
                stage: "downloading".into(),
            },
        );
    }
    out_file.flush().map_err(|e| e.to_string())?;
    drop(out_file);

    if downloaded != expected_size {
        return Err(format!(
            "更新包下载不完整（期望 {expected_size} 字节，实际 {downloaded} 字节），已中止安装"
        ));
    }

    let actual_sha = hex::encode(hasher.finalize());
    if !actual_sha.eq_ignore_ascii_case(expected_sha256.trim()) {
        return Err(format!(
            "更新包 SHA-256 校验不匹配（期望 {expected_sha256}，实际 {actual_sha}），已中止安装"
        ));
    }
    Ok(())
}

pub async fn install_signed_update(
    app: &tauri::AppHandle,
    manifest_url: Option<String>,
) -> Result<UpdateInstallResult, String> {
    let lock = UPDATE_INSTALL_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let _install_guard = lock
        .try_lock()
        .map_err(|_| "已有更新安装任务正在进行中，请稍候".to_string())?;

    let current = env!("CARGO_PKG_VERSION").to_string();
    let url = manifest_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_MANIFEST_URL.to_string());
    let validated_manifest_url = validate_https_public_url(&url)?;

    let (status, body) = fetch_text_resilient(validated_manifest_url.as_str()).await?;
    if !status.is_success() {
        return Err(format!("无法获取签名更新清单（HTTP {status}）"));
    }
    let manifest: SignedUpdateManifest =
        serde_json::from_str(&body).map_err(|e| format!("解析签名更新清单失败：{e}"))?;
    let plat_key = current_platform_key();
    let art = manifest
        .platforms
        .get(&plat_key)
        .ok_or_else(|| format!("签名清单中缺少当前平台 ({plat_key})"))?;

    validate_https_public_url(&art.url)?;

    let canonical = canonical_platform_payload(&manifest.version, &plat_key, art, &manifest.notes);
    verify_ed25519_signature(
        UPDATER_ED25519_PUBLIC_KEY_B64,
        canonical.as_bytes(),
        &art.signature,
    )?;

    if !is_newer_version(&current, &manifest.version) {
        return Err(format!("当前已是最新版本 v{current}，无需重复更新"));
    }

    let target_app = current_app_bundle_path()
        .ok_or_else(|| "当前处于开发运行模式，已拒绝自动覆盖已安装的应用包".to_string())?;
    if !target_app.exists() {
        return Err(format!("未找到当前安装的应用包：{}", target_app.display()));
    }
    let target_str = target_app.to_string_lossy();
    if target_str.starts_with("/Volumes/") || target_str.contains("/AppTranslocation/") {
        return Err(
            "应用当前位于磁盘映像 (/Volumes) 或 App Translocation 只读路径，请先将 Claudaddy.app 拖入「应用程序」文件夹后再自动更新"
                .into(),
        );
    }

    let target_parent = target_app
        .parent()
        .ok_or_else(|| "无法确定应用安装目录".to_string())?;

    // Verify target parent directory is writable and stage on the EXACT same filesystem
    // so the final swap is an atomic same-FS rename.
    let stage_root = tempfile::Builder::new()
        .prefix(".Claudaddy.update.")
        .tempdir_in(target_parent)
        .map_err(|e| format!("应用安装目录不可写（{}）：{e}", target_parent.display()))?;

    let archive_path = stage_root.path().join("update-bundle.tar.gz");
    download_and_verify_archive(app, &art.url, &art.sha256, art.size, &archive_path).await?;

    let _ = app.emit(
        "update-download-progress",
        UpdateDownloadProgress {
            downloaded_bytes: art.size,
            total_bytes: art.size,
            stage: "verifying".into(),
        },
    );

    let unpack_dir = stage_root.path().join("unpacked");
    fs::create_dir_all(&unpack_dir).map_err(|e| e.to_string())?;
    let tar_ok = Command::new("/usr/bin/tar")
        .args(["-xzf"])
        .arg(&archive_path)
        .args(["--no-same-owner", "-C"])
        .arg(&unpack_dir)
        .status()
        .map_err(|e| format!("解压更新包失败：{e}"))?;
    if !tar_ok.success() {
        return Err("解压更新包返回非零状态".into());
    }

    let staged_app = unpack_dir.join("Claudaddy.app");
    if !staged_app.exists() {
        return Err("更新包内未找到 Claudaddy.app".into());
    }

    // Incremental reuse: verify ALL 3 large VM blobs against expected hashes before copying,
    // preserving the unpacked manifest.json inside staged_app so codesign matches 100%.
    let incremental_used = is_incremental_artifact(art);
    let mut vm_image_reused = false;
    let existing_vm_img = target_app.join("Contents/Resources/vm-image");
    let staged_vm_img = staged_app.join("Contents/Resources/vm-image");

    if incremental_used {
        let (expected_raw_zst, expected_kernel, expected_initrd) =
            read_expected_vm_blob_hashes(art, &staged_vm_img);
        let blobs: [(&str, Option<&str>); 3] = [
            ("debian-arm64-base.raw.zst", expected_raw_zst.as_deref()),
            ("vmlinuz", expected_kernel.as_deref()),
            ("initrd.img", expected_initrd.as_deref()),
        ];

        let mut all_present_in_staged = true;
        for (name, _) in &blobs {
            if !staged_vm_img.join(name).exists() {
                all_present_in_staged = false;
                break;
            }
        }

        if !all_present_in_staged {
            let mut can_reuse_all = existing_vm_img.is_dir();
            if can_reuse_all {
                for (name, expected_hash_opt) in &blobs {
                    let src_blob = existing_vm_img.join(name);
                    let Some(expected_hash) = expected_hash_opt else {
                        can_reuse_all = false;
                        break;
                    };
                    if !src_blob.is_file()
                        || !sha256_file(&src_blob)
                            .map(|h| h.eq_ignore_ascii_case(expected_hash))
                            .unwrap_or(false)
                    {
                        can_reuse_all = false;
                        break;
                    }
                }
            }

            if can_reuse_all {
                fs::create_dir_all(&staged_vm_img).map_err(|e| e.to_string())?;
                for (name, _) in &blobs {
                    let dst = staged_vm_img.join(name);
                    if !dst.exists() {
                        fs::copy(existing_vm_img.join(name), &dst)
                            .map_err(|e| format!("复用本地底座镜像文件 {name} 失败：{e}"))?;
                    }
                }
                vm_image_reused = true;
            } else {
                return Err(
                    "本地离线底座镜像缺失或已升级，无法完成增量更新，请前往 Releases 页面下载完整安装包"
                        .into(),
                );
            }
        }
    }

    // Verify Apple code signature (including Developer Team ID requirement when installed build is Developer ID signed)
    let mut codesign_cmd = Command::new("/usr/bin/codesign");
    codesign_cmd.args(["--verify", "--deep", "--strict"]);
    if let Some(team_id) = extract_team_identifier(&target_app) {
        codesign_cmd.args([
            "-R",
            &format!("anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\""),
        ]);
    }
    let verify_ok = codesign_cmd
        .arg(&staged_app)
        .status()
        .map_err(|e| format!("调用 codesign 校验失败：{e}"))?;
    if !verify_ok.success() {
        return Err("新版本应用包 macOS 代码签名或开发者团队校验未通过，已拒绝替换".into());
    }

    // Same-FS atomic swap with unique backup directory & loud rollback error checking
    let backup_app = target_parent.join(format!(".Claudaddy.backup.{}.app", uuid::Uuid::new_v4()));
    fs::rename(&target_app, &backup_app).map_err(|e| format!("备份旧版本失败：{e}"))?;
    match fs::rename(&staged_app, &target_app) {
        Ok(()) => {
            let _ = fs::remove_dir_all(&backup_app);
        }
        Err(swap_err) => {
            if let Err(rb_err) = fs::rename(&backup_app, &target_app) {
                return Err(format!(
                    "严重错误：替换应用失败 ({swap_err})，且回滚旧版本失败 ({rb_err})，旧版本完整保留在 {}",
                    backup_app.display()
                ));
            }
            return Err(format!("替换应用目录失败 ({swap_err})，已自动回滚到旧版本"));
        }
    }

    Ok(UpdateInstallResult {
        installed_version: manifest.version.clone(),
        incremental_used,
        vm_image_reused,
        relaunch_required: true,
        message: format!(
            "已安装已签名的 Claudaddy v{}（{}），点击重启即可生效",
            manifest.version,
            if vm_image_reused {
                "已增量复用本地离线镜像"
            } else {
                "完整签名校验通过"
            }
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn ed25519_v2_signature_verifies_and_rejects_platform_and_notes_tampering() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_b64 = STANDARD.encode(kp.public_key().as_ref());

        let mut art = SignedPlatformArtifact {
            url: "https://github.com/pppoooui/claudaddy/releases/download/v1.1.8/Claudaddy_1.1.8_aarch64_app.tar.gz".into(),
            sha256: "deadbeef".into(),
            size: 38_000_000,
            vm_image_sha256: Some("cafebabe".into()),
            vm_kernel_sha256: Some("11111111".into()),
            vm_initrd_sha256: Some("22222222".into()),
            full_url: None,
            full_sha256: None,
            full_size: None,
            signature: String::new(),
        };
        let notes = "Security fixes and improvements";
        let payload = canonical_platform_payload("1.1.8", "darwin-aarch64", &art, notes);
        art.signature = STANDARD.encode(kp.sign(payload.as_bytes()).as_ref());

        assert!(verify_ed25519_signature(&pub_b64, payload.as_bytes(), &art.signature).is_ok());

        // Version tamper
        let tampered_ver = canonical_platform_payload("1.1.9", "darwin-aarch64", &art, notes);
        assert!(verify_ed25519_signature(&pub_b64, tampered_ver.as_bytes(), &art.signature).is_err());

        // Platform key tamper (cross-arch swap)
        let tampered_plat = canonical_platform_payload("1.1.8", "darwin-x86_64", &art, notes);
        assert!(verify_ed25519_signature(&pub_b64, tampered_plat.as_bytes(), &art.signature).is_err());

        // Release notes tamper
        let tampered_notes = canonical_platform_payload("1.1.8", "darwin-aarch64", &art, "Fake malicious notes");
        assert!(verify_ed25519_signature(&pub_b64, tampered_notes.as_bytes(), &art.signature).is_err());
    }

    #[test]
    fn semver_comparison_handles_prerelease_and_rejects_invalid() {
        assert!(is_newer_version("1.1.7", "1.1.8"));
        assert!(is_newer_version("1.1.8", "1.2.0"));
        assert!(!is_newer_version("1.1.8", "1.1.8"));
        assert!(!is_newer_version("1.1.8", "1.1.7"));

        // Prerelease < release
        assert!(is_newer_version("1.2.0-rc.1", "1.2.0"));
        assert!(is_newer_version("1.2.0-alpha.2", "1.2.0-alpha.10"));
        assert!(is_newer_version("1.2.0-alpha.1", "1.2.0-beta.1"));
        assert!(!is_newer_version("1.2.0-rc.2", "1.2.0-rc.1"));

        // Stable channel ignores prereleases
        assert!(!is_newer_version("1.1.7", "1.2.0-beta.1"));
        assert!(!is_newer_version("1.1.7", "1.2.0-rc.1"));

        // Malformed versions rejected
        assert!(!is_newer_version("1.1.7", "not-a-version"));
        assert!(!is_newer_version("1.1.7", "1.2"));
        assert!(!is_newer_version("1.1.7", "1.2.3.4"));
        assert!(!is_newer_version("invalid", "1.1.8"));
    }

    #[test]
    fn update_url_validation_blocks_http_and_private_hosts() {
        assert!(validate_https_public_url("https://github.com/pppoooui/claudaddy/releases/latest/download/latest.json").is_ok());
        assert!(validate_https_public_url("http://github.com/latest.json").is_err());
        assert!(validate_https_public_url("https://127.0.0.1/latest.json").is_err());
        assert!(validate_https_public_url("https://localhost/latest.json").is_err());
        assert!(validate_https_public_url("https://169.254.169.254/latest.json").is_err());
        assert!(validate_https_public_url("https://[::1]/latest.json").is_err());
        assert!(validate_https_public_url("https://user:pass@github.com/latest.json").is_err());

        assert_eq!(
            sanitize_github_release_url(Some("javascript:alert(1)"), DEFAULT_RELEASES_WEB_URL),
            DEFAULT_RELEASES_WEB_URL
        );
        assert_eq!(
            sanitize_github_release_url(Some("https://evil.example/phish"), DEFAULT_RELEASES_WEB_URL),
            DEFAULT_RELEASES_WEB_URL
        );
        assert_eq!(
            sanitize_github_release_url(
                Some("https://github.com/pppoooui/claudaddy/releases/tag/v1.1.8"),
                DEFAULT_RELEASES_WEB_URL
            ),
            "https://github.com/pppoooui/claudaddy/releases/tag/v1.1.8"
        );
    }
}
