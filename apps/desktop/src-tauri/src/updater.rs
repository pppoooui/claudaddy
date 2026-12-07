use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Emitter;

use claudaddy_gateway::detect_host_system_proxy;

pub const DEFAULT_UPDATE_MANIFEST_URL: &str =
    "https://github.com/pppoooui/claudaddy/releases/latest/download/latest.json";
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/pppoooui/claudaddy/releases/latest";

/// Embedded 32-byte raw Ed25519 release signing public key (base64).
/// Private key is stored strictly offline outside the repository.
pub const UPDATER_ED25519_PUBLIC_KEY_B64: &str =
    "3wvIIUJvqdRcIIb2Vz1NIJeCkqA2qR8Mjrtw1mZQR64=";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedDeltaArtifact {
    pub url: String,
    pub sha256: String,
    pub target_sha256: String,
    pub size: u64,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedPlatformArtifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub vm_image_sha256: Option<String>,
    pub signature: String,
    #[serde(default)]
    pub deltas: HashMap<String, SignedDeltaArtifact>,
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

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => candidate.trim() != current.trim(),
    }
}

pub fn canonical_platform_payload(
    version: &str,
    pub_date: &str,
    art: &SignedPlatformArtifact,
) -> String {
    format!(
        "claudaddy-update-v1\n{}\n{}\n{}\n{}\n{}\n{}",
        version.trim(),
        pub_date.trim(),
        art.url.trim(),
        art.sha256.trim().to_ascii_lowercase(),
        art.size,
        art.vm_image_sha256
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    )
}

pub fn canonical_delta_payload(
    from_version: &str,
    to_version: &str,
    delta: &SignedDeltaArtifact,
) -> String {
    format!(
        "claudaddy-delta-v1\n{}\n{}\n{}\n{}\n{}\n{}",
        from_version.trim(),
        to_version.trim(),
        delta.url.trim(),
        delta.sha256.trim().to_ascii_lowercase(),
        delta.target_sha256.trim().to_ascii_lowercase(),
        delta.size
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

fn current_platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

async fn build_update_client() -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .user_agent(format!("Claudaddy/{}", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(spec) = detect_host_system_proxy()
        && let Ok(proxy) = spec.to_reqwest_proxy()
    {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|e| e.to_string())
}

async fn fetch_text_resilient(url: &str) -> Result<(reqwest::StatusCode, String), String> {
    let direct = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .user_agent(format!("Claudaddy/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;

    let first = direct.get(url).send().await;
    let resp = match first {
        Ok(r) => r,
        Err(_) => {
            let proxied = build_update_client().await?;
            proxied
                .get(url)
                .send()
                .await
                .map_err(|e| format!("检查更新网络失败：{}", e.without_url()))?
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    Ok((status, body))
}

#[derive(Debug, Deserialize)]
struct GithubReleaseApiResp {
    tag_name: Option<String>,
    published_at: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
}

pub async fn check_for_updates(manifest_url: Option<String>) -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let url = manifest_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_MANIFEST_URL.to_string());

    let (status, body) = fetch_text_resilient(&url).await?;
    if status.is_success() {
        let manifest: SignedUpdateManifest =
            serde_json::from_str(&body).map_err(|e| format!("解析签名更新清单失败：{e}"))?;
        let plat_key = current_platform_key();
        let art = manifest
            .platforms
            .get(&plat_key)
            .ok_or_else(|| format!("签名清单中缺少当前平台 ({plat_key}) 构建产物"))?;

        let canonical = canonical_platform_payload(&manifest.version, &manifest.pub_date, art);
        verify_ed25519_signature(
            UPDATER_ED25519_PUBLIC_KEY_B64,
            canonical.as_bytes(),
            &art.signature,
        )?;

        let update_available = is_newer_version(&current, &manifest.version);
        let (incremental_mode, download_size_bytes) = if let Some(delta) = art.deltas.get(&current) {
            let d_canon = canonical_delta_payload(&current, &manifest.version, delta);
            verify_ed25519_signature(
                UPDATER_ED25519_PUBLIC_KEY_B64,
                d_canon.as_bytes(),
                &delta.signature,
            )?;
            ("bsdiff 二进制差分增量包".into(), Some(delta.size))
        } else if art.vm_image_sha256.is_some() {
            ("增量应用包（复用本地 546MB 离线底座镜像）".into(), Some(art.size))
        } else {
            ("完整应用签名包".into(), Some(art.size))
        };

        return Ok(UpdateCheckResult {
            current_version: current,
            latest_version: manifest.version.clone(),
            update_available,
            signature_verified: true,
            can_auto_install: update_available && cfg!(target_os = "macos"),
            incremental_mode,
            download_size_bytes,
            pub_date: Some(manifest.pub_date),
            notes: manifest.notes,
            release_url: format!(
                "https://github.com/pppoooui/claudaddy/releases/tag/v{}",
                manifest.version.trim_start_matches('v')
            ),
            manifest_source: url,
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
        release_url: gh
            .html_url
            .unwrap_or_else(|| "https://github.com/pppoooui/claudaddy/releases/latest".into()),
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

pub async fn install_signed_update(
    app: &tauri::AppHandle,
    manifest_url: Option<String>,
) -> Result<UpdateInstallResult, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let url = manifest_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_MANIFEST_URL.to_string());

    let (status, body) = fetch_text_resilient(&url).await?;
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

    let canonical = canonical_platform_payload(&manifest.version, &manifest.pub_date, art);
    verify_ed25519_signature(
        UPDATER_ED25519_PUBLIC_KEY_B64,
        canonical.as_bytes(),
        &art.signature,
    )?;

    if !is_newer_version(&current, &manifest.version) {
        return Err(format!("当前已是最新版本 v{current}，无需重复更新"));
    }

    let target_app = current_app_bundle_path()
        .unwrap_or_else(|| PathBuf::from("/Applications/Claudaddy.app"));
    if !target_app.exists() {
        return Err(format!("未找到当前安装的应用包：{}", target_app.display()));
    }

    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let archive_path = tmp.path().join("update-bundle.tar.gz");
    let client = build_update_client().await?;

    let _ = app.emit(
        "update-download-progress",
        UpdateDownloadProgress {
            downloaded_bytes: 0,
            total_bytes: art.size,
            stage: "downloading".into(),
        },
    );

    let resp = client
        .get(&art.url)
        .send()
        .await
        .map_err(|e| format!("下载更新包失败：{}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("更新包下载返回 HTTP {}", resp.status()));
    }
    let total_bytes = resp.content_length().unwrap_or(art.size);
    let mut stream = resp.bytes_stream();
    let mut out_file = fs::File::create(&archive_path).map_err(|e| e.to_string())?;
    let mut downloaded = 0u64;
    let mut hasher = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("读取更新流失败：{e}"))?;
        out_file.write_all(&bytes).map_err(|e| e.to_string())?;
        hasher.update(&bytes);
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        let _ = app.emit(
            "update-download-progress",
            UpdateDownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes,
                stage: "downloading".into(),
            },
        );
    }
    drop(out_file);

    let actual_sha = hex::encode(hasher.finalize());
    if !actual_sha.eq_ignore_ascii_case(art.sha256.trim()) {
        return Err(format!(
            "更新包 SHA-256 校验不匹配（期望 {}，实际 {}），已中止安装",
            art.sha256, actual_sha
        ));
    }

    let _ = app.emit(
        "update-download-progress",
        UpdateDownloadProgress {
            downloaded_bytes: total_bytes,
            total_bytes,
            stage: "verifying".into(),
        },
    );

    let unpack_dir = tmp.path().join("unpacked");
    fs::create_dir_all(&unpack_dir).map_err(|e| e.to_string())?;
    let tar_ok = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&archive_path)
        .arg("-C")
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

    // Incremental reuse: preserve local 546MB offline VM image when manifest matches
    let mut vm_image_reused = false;
    let existing_vm_img = target_app.join("Contents/Resources/vm-image");
    let staged_vm_img = staged_app.join("Contents/Resources/vm-image");
    if !staged_vm_img.exists()
        && existing_vm_img.exists()
        && let Some(expected_vm_sha) = art.vm_image_sha256.as_deref().filter(|s| !s.is_empty())
    {
        let existing_raw = existing_vm_img.join("debian-arm64-base.raw.zst");
        if existing_raw.exists()
            && sha256_file(&existing_raw)
                .map(|h| h.eq_ignore_ascii_case(expected_vm_sha))
                .unwrap_or(false)
        {
            let ditto_ok = Command::new("/usr/bin/ditto")
                .arg(&existing_vm_img)
                .arg(&staged_vm_img)
                .status()
                .map_err(|e| e.to_string())?;
            if ditto_ok.success() {
                vm_image_reused = true;
            }
        }
    }

    // Verify Apple code signature before replacing the installed bundle
    let verify_ok = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&staged_app)
        .status()
        .map_err(|e| format!("调用 codesign 校验失败：{e}"))?;
    if !verify_ok.success() {
        return Err("新版本应用包 macOS 代码签名校验未通过，已拒绝替换".into());
    }

    // Atomic swap with rollback protection
    let backup_app = target_app.with_extension("app.bak");
    let _ = fs::remove_dir_all(&backup_app);
    fs::rename(&target_app, &backup_app).map_err(|e| format!("备份旧版本失败：{e}"))?;
    let swap_res = Command::new("/usr/bin/ditto")
        .arg(&staged_app)
        .arg(&target_app)
        .status();
    match swap_res {
        Ok(st) if st.success() => {
            let _ = fs::remove_dir_all(&backup_app);
        }
        _ => {
            let _ = fs::remove_dir_all(&target_app);
            let _ = fs::rename(&backup_app, &target_app);
            return Err("替换应用目录失败，已自动回滚到旧版本".into());
        }
    }

    Ok(UpdateInstallResult {
        installed_version: manifest.version.clone(),
        incremental_used: art.vm_image_sha256.is_some(),
        vm_image_reused,
        relaunch_required: true,
        message: format!(
            "已安装已签名的 Claudaddy v{}（{}），点击重启即可生效",
            manifest.version,
            if vm_image_reused {
                "已增量复用本地 546MB 离线镜像"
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
    fn ed25519_manifest_signature_verifies_and_rejects_tampering() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_b64 = STANDARD.encode(kp.public_key().as_ref());

        let mut art = SignedPlatformArtifact {
            url: "https://example.com/Claudaddy_1.1.8_aarch64_app.tar.gz".into(),
            sha256: "deadbeef".into(),
            size: 38_000_000,
            vm_image_sha256: Some("cafebabe".into()),
            signature: String::new(),
            deltas: HashMap::new(),
        };
        let payload = canonical_platform_payload("1.1.8", "2026-12-07T00:00:00Z", &art);
        art.signature = STANDARD.encode(kp.sign(payload.as_bytes()).as_ref());

        assert!(verify_ed25519_signature(&pub_b64, payload.as_bytes(), &art.signature).is_ok());

        let tampered = canonical_platform_payload("1.1.9", "2026-12-07T00:00:00Z", &art);
        assert!(verify_ed25519_signature(&pub_b64, tampered.as_bytes(), &art.signature).is_err());
    }

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("1.1.7", "1.1.8"));
        assert!(is_newer_version("1.1.8", "1.2.0"));
        assert!(!is_newer_version("1.1.8", "1.1.8"));
        assert!(!is_newer_version("1.1.8", "1.1.7"));
    }
}
