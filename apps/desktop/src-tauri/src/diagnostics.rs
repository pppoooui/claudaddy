use std::backtrace::Backtrace;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use chrono::Utc;
use claudaddy_vm::VmBackend;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::AppState;

static SECRET_PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    SECRET_PATTERNS.get_or_init(|| {
        vec![
            (Regex::new(r#"(?i)(\b(?:api_?key|auth_?token|client_?secret|access_?token|refresh_?token|id_?token|session_?key|modelCode|machineModel|hardwareModel|crashReporterKey|deviceIdentifierForVendor|serialNumber|bootSessionUUID|deviceId|incident_id)\b["']?\s*[:=]\s*["']?)[^"'\s,;}]+(?:,[0-9]+)?"#).unwrap(), "${1}[REDACTED]"),
            (Regex::new(r#"(?i)(?:/private)?/users/[^/\s"':,;)\]}]+"#).unwrap(), "/Users/[USER]"),
            (Regex::new(r"(?i)sk-[A-Za-z0-9_-]{12,}").unwrap(), "sk-[REDACTED]"),
            (Regex::new(r"(?i)Bearer\s+[A-Za-z0-9._~+/=-]{8,}").unwrap(), "Bearer [REDACTED]"),
            (Regex::new(r"(?i)(Authorization\s*:\s*Basic\s+)[A-Za-z0-9+/=]{4,}").unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)\bBasic\s+[A-Za-z0-9+/=]{8,}").unwrap(), "Basic [REDACTED]"),
            (Regex::new(r#"(?i)(x-api-key\s*[:=]\s*)[^\s\r\n,;'"]+"#).unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)(Cookie\s*:\s*)[^\r\n]+").unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)([?&](?:token|key|api_key|apikey|password|pass|auth)=)[^&\s]+").unwrap(), "${1}[REDACTED]"),
            // user:pass@ in any URI scheme (http, https, socks5, socks5h, vless, trojan, hy2, etc.)
            (Regex::new(r"(?i)([a-z0-9+.-]+://)([^/\s:@]+):([^/\s@]+)@").unwrap(), "${1}[USER]:[REDACTED]@"),
            // Single-credential proxy URIs (vless://<uuid>@, trojan://<pw>@, hysteria2://<pw>@, ss://<b64>@, etc.)
            (Regex::new(r"(?i)((?:vless|trojan|hysteria2|hy2|anytls|tuic|ss|socks5|socks5h|http|https)://)([^/\s@#]+)@").unwrap(), "${1}[REDACTED]@"),
            // Base64-body proxy URIs without '@' (vmess://, ss://, singbox://)
            (Regex::new(r"(?i)(vmess://)[A-Za-z0-9+/_=-]{12,}").unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)(ss://)[A-Za-z0-9+/_=-]{16,}").unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)(singbox://)[A-Za-z0-9+/_=-]{12,}").unwrap(), "${1}[REDACTED]"),
            // Shorthand host:port:user:pass (e.g., 1.2.3.4:1080:alice:secret)
            (Regex::new(r#"(?i)\b([a-z0-9][a-z0-9.-]*:[0-9]{2,5}):([^:\s/@"']+):([^\s/@"',;]+)"#).unwrap(), "${1}:[USER]:[REDACTED]"),
            (Regex::new(r#"(?i)("(?:password|api_key|access_token|refresh_token|authorization|secret|x-api-key|cookie)"\s*:\s*")[^"]+""#).unwrap(), r#"${1}[REDACTED]""#),
            (Regex::new(r"(?i)[\w.+%-]+@[\w.-]+\.[a-z]{2,}").unwrap(), "[EMAIL]"),
        ]
    })
}

pub fn sanitize_log_text(input: &str) -> String {
    let mut out = input.to_string();
    for (re, repl) in secret_patterns() {
        out = re.replace_all(&out, *repl).into_owned();
    }
    out
}

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

#[cfg(unix)]
fn write_private_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(content)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(())
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    fs::write(path, content)
}

/// Install a zero-telemetry local panic/crash hook that persists sanitized Rust backtraces to
/// `<data_dir>/logs/crash-<timestamp>-<nanos>-<pid>.log` and prunes old crash files beyond 20 entries.
pub fn install_crash_hook(data_dir: PathBuf) {
    let dir = logs_dir(&data_dir);
    let _ = fs::create_dir_all(&dir);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let now = Utc::now();
        let ts_file = now.format("%Y%m%d-%H%M%S").to_string();
        let nanos = now.timestamp_subsec_nanos();
        let pid = std::process::id();
        let crash_path = dir.join(format!("crash-{ts_file}-{nanos:09}-{pid}.log"));
        let thread_name = sanitize_log_text(std::thread::current().name().unwrap_or("unnamed"));
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let bt = sanitize_log_text(&Backtrace::force_capture().to_string());
        let body = format!(
            "Claudaddy Crash Report (Zero Telemetry - Local Only)\n\
             Timestamp: {}\n\
             Version: {}\n\
             OS/Arch: {}/{}\n\
             Thread: {}\n\
             Location: {}\n\
             Message: {}\n\n\
             Backtrace:\n{}\n",
            now.to_rfc3339(),
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            thread_name,
            location,
            sanitize_log_text(&payload),
            bt
        );
        let _ = fs::create_dir_all(&dir);
        let _ = write_private_file(&crash_path, body.as_bytes());
        prune_old_crashes(&dir, 20);
        prev(info);
    }));
}

fn prune_old_crashes(dir: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .collect();
    files.sort();
    if files.len() > keep {
        for old in &files[..files.len() - keep] {
            let _ = fs::remove_file(old);
        }
    }
}

pub fn append_frontend_crash(
    data_dir: &Path,
    kind: &str,
    message: &str,
    stack: Option<&str>,
) -> Result<(), String> {
    let dir = logs_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("frontend-errors.log");
    // Rotate if over 2 MiB
    if let Ok(meta) = fs::metadata(&path)
        && meta.len() > 2 * 1024 * 1024
    {
        let _ = fs::rename(&path, dir.join("frontend-errors.prev.log"));
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path).map_err(|e| e.to_string())?;
    let ts = Utc::now().to_rfc3339();
    let msg = sanitize_log_text(message);
    let stk = stack
        .map(|s| sanitize_log_text(&s.chars().take(2000).collect::<String>()))
        .unwrap_or_default();
    writeln!(
        file,
        "[{ts}] [v{}] [{kind}] {msg}{}",
        env!("CARGO_PKG_VERSION"),
        if stk.is_empty() {
            String::new()
        } else {
            format!("\n{stk}\n---")
        }
    )
    .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashLogEntry {
    pub file_name: String,
    pub size_bytes: u64,
    pub modified_at_ms: i64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsOverview {
    pub log_dir: String,
    pub crash_count: usize,
    pub frontend_error_lines: usize,
    pub total_log_bytes: u64,
    pub recent_crashes: Vec<CrashLogEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsExportResult {
    pub output_path: String,
    pub size_bytes: u64,
    pub included_files: Vec<String>,
}

fn collect_mac_crash_reports() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let diag_dir = home.join("Library/Logs/DiagnosticReports");
    let Ok(rd) = fs::read_dir(diag_dir) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let lower = n.to_ascii_lowercase();
                (lower.starts_with("claudaddy") || lower.starts_with("claudaddy-vz-helper"))
                    && (lower.ends_with(".ips") || lower.ends_with(".crash"))
            })
        })
        .collect();
    matches.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    matches.reverse();
    matches.truncate(6);
    matches
}

pub fn build_diagnostics_overview(data_dir: &Path) -> DiagnosticsOverview {
    let dir = logs_dir(data_dir);
    let _ = fs::create_dir_all(&dir);
    let mut recent = Vec::new();
    let mut total_bytes = 0u64;

    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            total_bytes = total_bytes.saturating_add(meta.len());
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("crash-") && name.ends_with(".log") {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                recent.push(CrashLogEntry {
                    file_name: name,
                    size_bytes: meta.len(),
                    modified_at_ms: mtime,
                    source: "app".into(),
                });
            }
        }
    }

    for mac_path in collect_mac_crash_reports() {
        if let Ok(meta) = fs::metadata(&mac_path) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            recent.push(CrashLogEntry {
                file_name: mac_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string(),
                size_bytes: meta.len(),
                modified_at_ms: mtime,
                source: "macos".into(),
            });
        }
    }

    recent.sort_by_key(|a| std::cmp::Reverse(a.modified_at_ms));
    let crash_count = recent.len();
    recent.truncate(10);

    let fe_lines = fs::read_to_string(dir.join("frontend-errors.log"))
        .map(|s| s.lines().filter(|l| l.starts_with('[')).count())
        .unwrap_or(0);

    DiagnosticsOverview {
        log_dir: dir.to_string_lossy().to_string(),
        crash_count,
        frontend_error_lines: fe_lines,
        total_log_bytes: total_bytes,
        recent_crashes: recent,
    }
}

/// Stream only the trailing `max_bytes` of `path` using `SeekFrom::End`, advancing to the next
/// newline boundary when truncated so large logs never OOM and secret prefixes are never split.
fn read_sanitized_tail(path: &Path, max_bytes: usize) -> Option<String> {
    if max_bytes == 0 {
        return Some(String::new());
    }
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(crate::unix_o_nofollow_flag());
    }
    let mut file = options.open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let truncated = file_len > max_bytes as u64;
    if truncated {
        file.seek(SeekFrom::End(-(max_bytes as i64))).ok()?;
    }
    let mut buf = Vec::with_capacity(max_bytes.min(file_len as usize));
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;

    let slice = if truncated {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            &buf[pos + 1..]
        } else {
            // Single line longer than max_bytes: drop partial line so no half-prefix secret leaks
            &[]
        }
    } else {
        &buf[..]
    };
    let text = String::from_utf8_lossy(slice);
    Some(sanitize_log_text(&text))
}

fn is_forbidden_export_parent(canonical_parent: &Path) -> bool {
    crate::sensitive::blocked_for(canonical_parent, true)
}

fn validate_export_destination(dest: &Path) -> Result<PathBuf, String> {
    if !dest.is_absolute() {
        return Err("诊断包导出路径必须为绝对路径".into());
    }
    if dest.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("诊断包导出路径禁止包含 '..'".into());
    }
    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "诊断包导出文件名无效".to_string())?;
    let out_path = if file_name.ends_with(".tar.gz") {
        dest.to_path_buf()
    } else if dest.extension().is_none() {
        dest.with_file_name(format!("{file_name}.tar.gz"))
    } else {
        return Err("诊断包导出路径必须以 .tar.gz 结尾".into());
    };

    // Reject symlinks on the target file itself
    if let Ok(meta) = fs::symlink_metadata(&out_path)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err("诊断包导出目标不能是符号链接或目录".into());
    }

    let parent = out_path
        .parent()
        .ok_or_else(|| "诊断包导出路径缺少父目录".to_string())?;
    if !parent.exists() {
        return Err("诊断包导出目标父目录不存在，请选择已有目录".into());
    }
    if let Ok(pmeta) = fs::symlink_metadata(parent)
        && pmeta.file_type().is_symlink()
    {
        return Err("诊断包导出目标目录不能是符号链接".into());
    }

    let canon_parent = fs::canonicalize(parent).map_err(|e| format!("无法规范化导出目录：{e}"))?;
    if is_forbidden_export_parent(&canon_parent) {
        return Err("禁止将诊断包导出到系统目录或敏感凭据目录".into());
    }

    let leaf = out_path
        .file_name()
        .ok_or_else(|| "诊断包导出文件名无效".to_string())?;
    Ok(canon_parent.join(leaf))
}

fn copy_file_nofollow(src: &Path, dst: &Path) -> Result<(), String> {
    let mut reader = File::open(src).map_err(|e| format!("读取临时诊断归档失败：{e}"))?;
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: i32 = 0x0100;
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        const O_NOFOLLOW: i32 = 0o100000;
        #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
        const O_NOFOLLOW: i32 = 0o400000;
        opts.custom_flags(O_NOFOLLOW);
    }
    let mut writer = opts
        .open(dst)
        .map_err(|e| format!("写入诊断包失败（已拒绝软链跟随）：{e}"))?;
    std::io::copy(&mut reader, &mut writer).map_err(|e| format!("写入诊断包数据失败：{e}"))?;
    writer.flush().map_err(|e| format!("刷新诊断包失败：{e}"))?;
    Ok(())
}

pub async fn export_local_diagnostics_bundle(
    state: &AppState,
    dest_path: Option<String>,
    include_macos_crash_reports: bool,
) -> Result<DiagnosticsExportResult, String> {
    let data_dir = state.store.paths().data_dir().to_path_buf();
    let ts = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let raw_out_path = match dest_path.filter(|s| !s.trim().is_empty()) {
        Some(p) => PathBuf::from(p.trim()),
        None => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.clone());
            home.join("Desktop")
                .join(format!("claudaddy-diagnostics-{ts}.tar.gz"))
        }
    };
    let out_path = validate_export_destination(&raw_out_path)?;

    let tmp = tempfile::tempdir().map_err(|e| format!("创建临时目录失败：{e}"))?;
    let root_name = format!("claudaddy-diagnostics-{ts}");
    let stage = tmp.path().join(&root_name);
    fs::create_dir_all(stage.join("logs")).map_err(|e| e.to_string())?;
    fs::create_dir_all(stage.join("vm-logs")).map_err(|e| e.to_string())?;

    let mut included = Vec::new();

    // 1. System & sanitized profiles summary (zero secrets / tokens / keys)
    let macos_ver = Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let loaded = state
        .store
        .list_profiles_report()
        .map_err(|e| e.to_string())?;
    let mut profile_summaries = Vec::new();
    for p in &loaded.profiles {
        let vm_state = state
            .vm_backend
            .status(&p.id)
            .await
            .map(|s| format!("{:?}", s.state))
            .unwrap_or_else(|_| "unknown".into());
        profile_summaries.push(serde_json::json!({
            "id": p.id,
            "name": p.name,
            "proxy_port": p.proxy_port,
            "translation_mode": p.translation.mode,
            "translation_provider": p.translation.provider,
            "translation_model": p.translation.model,
            "upstream_lang": p.translation.upstream_lang,
            "static_proxy_enabled": p.static_proxy.enabled,
            "kill_switch": p.static_proxy.kill_switch,
            "last_country_code": p.static_proxy.last_country_code,
            "last_timezone": p.static_proxy.last_timezone,
            "last_ip_is_isp": p.static_proxy.last_ip_is_isp,
            "vm_cpus": p.vm.cpus,
            "vm_memory_mb": p.vm.memory_mb,
            "vm_state": vm_state,
        }));
    }
    let summary = serde_json::json!({
        "generated_at": Utc::now().to_rfc3339(),
        "telemetry": "none (local export only)",
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "macos_version": macos_ver,
        "profiles": profile_summaries,
        "corrupted_profiles_count": loaded.corrupted.len(),
    });
    fs::write(
        stage.join("summary.json"),
        sanitize_log_text(&serde_json::to_string_pretty(&summary).unwrap_or_default()),
    )
    .map_err(|e| e.to_string())?;
    included.push("summary.json".into());

    // 2. Local app & crash logs (sanitized)
    let log_dir = logs_dir(&data_dir);
    if let Ok(rd) = fs::read_dir(&log_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && matches!(p.extension().and_then(|s| s.to_str()), Some("log" | "err"))
                && let Some(content) = read_sanitized_tail(&p, 512 * 1024)
            {
                let fname = entry.file_name().to_string_lossy().to_string();
                let _ = fs::write(stage.join("logs").join(&fname), content);
                included.push(format!("logs/{fname}"));
            }
        }
    }

    // 3. macOS DiagnosticReports for Claudaddy
    let mac_reports = if include_macos_crash_reports {
        collect_mac_crash_reports()
    } else {
        Vec::new()
    };
    if !mac_reports.is_empty() {
        let mac_dir = stage.join("mac-crash-reports");
        let _ = fs::create_dir_all(&mac_dir);
        for rp in mac_reports {
            if let Some(content) = read_sanitized_tail(&rp, 512 * 1024) {
                let fname = rp
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let _ = fs::write(mac_dir.join(&fname), content);
                included.push(format!("mac-crash-reports/{fname}"));
            }
        }
    }

    // 4. Per-VM sanitized runtime logs (never copying secrets/configs/disk images)
    for p in &loaded.profiles {
        let vm_dir = state.store.paths().profile_vm_dir(&p.id);
        let Ok(rd) = fs::read_dir(&vm_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let fp = entry.path();
            let fname = entry.file_name().to_string_lossy().to_string();
            if fp.is_file()
                && (fname.ends_with(".log") || fname.ends_with(".err"))
                && let Some(content) = read_sanitized_tail(&fp, 256 * 1024)
            {
                let out_name = format!("{}_{}", p.id, fname);
                let _ = fs::write(stage.join("vm-logs").join(&out_name), content);
                included.push(format!("vm-logs/{out_name}"));
            }
        }
    }

    // 5. Pack .tar.gz into temp file first, then copy to destination with O_NOFOLLOW
    let tmp_tar = tmp.path().join("diagnostics.tar.gz");
    let status = Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&tmp_tar)
        .arg("-C")
        .arg(tmp.path())
        .arg(&root_name)
        .status()
        .map_err(|e| format!("打包诊断归档失败：{e}"))?;
    if !status.success() {
        return Err("tar 打包诊断文件返回非零退出码".into());
    }

    copy_file_nofollow(&tmp_tar, &out_path)?;

    let size_bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(DiagnosticsExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        size_bytes,
        included_files: included,
    })
}

fn clean_dir(dir: &Path, max_age: Option<std::time::Duration>) -> std::io::Result<usize> {
    if !dir.exists() || dir.is_symlink() {
        return Ok(0);
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if matches!(path.extension().and_then(|e| e.to_str()), Some("log" | "err")) {
            paths.push(path);
        }
    }
    let mut removed = 0;
    for path in paths {
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if !meta.is_file() || max_age.is_some_and(|age| {
            !meta.modified().and_then(|t| t.elapsed().map_err(std::io::Error::other))
                .is_ok_and(|elapsed| elapsed > age)
        }) {
            continue;
        }
        match fs::remove_file(path) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

pub fn clean_logs(state: &AppState, expired_only: bool) -> Result<usize, String> {
    let age = if expired_only {
        let days = state
            .store
            .load_global()
            .map_err(|e| e.to_string())?
            .log_retention_days
            .filter(|d| matches!(d, 7 | 14 | 30))
            .unwrap_or(14);
        Some(std::time::Duration::from_secs(u64::from(days) * 86400))
    } else {
        None
    };
    let paths = state.store.paths();
    let mut count = clean_dir(&logs_dir(paths.data_dir()), age).map_err(|e| e.to_string())?;
    if paths.profiles_dir().is_symlink() {
        return Ok(count);
    }
    for profile in state.store.list_profiles().map_err(|e| e.to_string())? {
        if !paths.profile_dir(&profile.id).is_symlink() {
            count +=
                clean_dir(&paths.profile_vm_dir(&profile.id), age).map_err(|e| e.to_string())?;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn redaction_preserves_adjacent_fields_and_home_export() {
        let text = sanitize_log_text("HOME=/Users/alice PATH=/usr/bin /private/USERS/Bob:ok,apiKey=abc authToken=def clientSecret=ghi");
        assert!(text.contains("HOME=/Users/[USER] PATH=/usr/bin /Users/[USER]:ok,"));
        for secret in ["abc", "def", "ghi"] { assert!(!text.contains(secret)); }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap();
        assert!(!is_forbidden_export_parent(&home));
        assert!(is_forbidden_export_parent(&home.join(".ssh")));
        assert!(is_forbidden_export_parent(Path::new("/dev")));
    }

    #[test]
    fn cleanup_removes_large_batches() {
        let dir = tempdir().unwrap();
        for i in 0..300 { fs::write(dir.path().join(format!("{i}.log")), "").unwrap(); }
        assert_eq!(clean_dir(dir.path(), None).unwrap(), 300);
        assert_eq!(clean_dir(dir.path(), None).unwrap(), 0);
    }

    #[test]
    fn privacy_redaction_and_retention() {
        let text = sanitize_log_text(
            r#"{"accessToken":"private1","refreshToken":"private2","modelCode":"Mac16,1"} idToken=private3 sessionKey: private4 name+test@example.com /Users/alice/repo"#,
        );
        for secret in ["private", "alice", "@example", "Mac16"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(text.contains("/Users/[USER]/repo"));
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.log");
        File::create(&old)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        fs::write(dir.path().join("new.err"), "active").unwrap();
        fs::write(dir.path().join("disk.img"), "keep").unwrap();
        assert_eq!(
            clean_dir(dir.path(), Some(std::time::Duration::from_secs(14 * 86400))).unwrap(),
            1
        );
        assert!(!old.exists());
        assert_eq!(clean_dir(dir.path(), None).unwrap(), 1);
        assert!(dir.path().join("disk.img").exists());
    }

    #[test]
    fn sanitizes_api_keys_tokens_and_all_proxy_protocols() {
        let raw = concat!(
            "Authorization: Bearer abcdef1234567890\n",
            "Authorization: Basic dXNlcjpzZWNyZXQ=\n",
            "x-api-key: sk-ant-api03-1234567890abcdef\n",
            "Cookie: session=topsecretcookie; csrf=abc\n",
            "url=https://a.com/sub?token=deadbeef123456\n",
            "proxy=socks5://alice:s3cr3t@1.2.3.4:1080\n",
            "vless://550e8400-e29b-41d4-a716-446655440000@node.example.com:443?security=reality#HK\n",
            "trojan://supersecretpw@node.example.com:443#JP\n",
            "ss://YWVzLTI1Ni1nY206cGFzc3dvcmQ=@node.example.com:8388#SG\n",
            "ss://YWVzLTI1Ni1nY206cGFzc3dvcmRAMTIzLjQ1LjY3Ljg5OjgzODg=\n",
            "vmess://eyJhZGQiOiIxLjIuMy40IiwicG9ydCI6NDQzfQ==\n",
            "hysteria2://hy2secretpw@node.example.com:443?sni=a.com\n",
            "hy2://anotherhy2pw@node.example.com:443\n",
            "anytls://anytlspw@node.example.com:443\n",
            "tuic://uuid:tuicpass@node.example.com:443\n",
            "singbox://eyJuYW1lIjoiYSJ9MTIzNDU2\n",
            "shorthand=203.0.113.10:1080:myuser:mypass123\n"
        );
        let clean = sanitize_log_text(raw);
        for leaked in [
            "abcdef1234567890",
            "dXNlcjpzZWNyZXQ=",
            "sk-ant-api03-1234567890",
            "topsecretcookie",
            "deadbeef123456",
            "s3cr3t",
            "550e8400-e29b-41d4-a716-446655440000",
            "supersecretpw",
            "YWVzLTI1Ni1nY206cGFzc3dvcmQ=",
            "YWVzLTI1Ni1nY206cGFzc3dvcmRAMTIzLjQ1LjY3Ljg5OjgzODg=",
            "eyJhZGQiOiIxLjIuMy40IiwicG9ydCI6NDQzfQ==",
            "hy2secretpw",
            "anotherhy2pw",
            "anytlspw",
            "tuicpass",
            "eyJuYW1lIjoiYSJ9",
            "mypass123",
        ] {
            assert!(
                !clean.contains(leaked),
                "leaked secret '{leaked}' in:\n{clean}"
            );
        }
    }

    #[test]
    fn read_sanitized_tail_seeks_to_newline_boundary() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("big.log");
        let content = format!(
            "{}\nline1 Authorization: Bearer secret123456789\nline2 ok\n",
            "A".repeat(200)
        );
        fs::write(&file, content).unwrap();
        let tail = read_sanitized_tail(&file, 64).unwrap();
        assert!(!tail.contains("secret123456789"));
        assert!(tail.contains("line2 ok"));
    }

    #[test]
    fn export_destination_rejects_non_targz_and_symlinks() {
        let dir = tempdir().unwrap();
        assert!(validate_export_destination(&dir.path().join("settings.json")).is_err());
        assert!(validate_export_destination(&dir.path().join("diag.tar.gz")).is_ok());

        #[cfg(unix)]
        {
            let target = dir.path().join("real.txt");
            fs::write(&target, b"x").unwrap();
            let link = dir.path().join("link.tar.gz");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(validate_export_destination(&link).is_err());
        }
    }
}
