use std::backtrace::Backtrace;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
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
            (Regex::new(r"(?i)sk-[A-Za-z0-9_-]{12,}").unwrap(), "sk-[REDACTED]"),
            (Regex::new(r"(?i)Bearer\s+[A-Za-z0-9._~+/=-]{8,}").unwrap(), "Bearer [REDACTED]"),
            (Regex::new(r"(?i)([?&](?:token|key|api_key|apikey|password|pass|auth)=)[^&\s]+").unwrap(), "${1}[REDACTED]"),
            (Regex::new(r"(?i)([a-z0-9+.-]+://)([^/\s:@]+):([^/\s@]+)@").unwrap(), "${1}[USER]:[REDACTED]@"),
            (Regex::new(r"(?i)singbox://[A-Za-z0-9+/_=-]{16,}").unwrap(), "singbox://[REDACTED]"),
            (Regex::new(r#"(?i)("(?:password|api_key|access_token|refresh_token|authorization|secret)"\s*:\s*")[^"]+""#).unwrap(), r#"${1}[REDACTED]""#),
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

/// Install a zero-telemetry local panic/crash hook that persists full Rust backtraces to
/// `<data_dir>/logs/crash-<timestamp>.log` and prunes old crash files beyond 20 entries.
pub fn install_crash_hook(data_dir: PathBuf) {
    let dir = logs_dir(&data_dir);
    let _ = fs::create_dir_all(&dir);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let now = Utc::now();
        let ts_file = now.format("%Y%m%d-%H%M%S").to_string();
        let crash_path = dir.join(format!("crash-{ts_file}.log"));
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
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
        let bt = Backtrace::force_capture();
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
        let _ = fs::write(&crash_path, body);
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
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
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
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| {
                    let lower = n.to_ascii_lowercase();
                    (lower.starts_with("claudaddy") || lower.starts_with("claudaddy-vz-helper"))
                        && (lower.ends_with(".ips") || lower.ends_with(".crash"))
                })
        })
        .collect();
    matches.sort_by_key(|p| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
    });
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

fn read_sanitized_tail(path: &Path, max_bytes: usize) -> Option<String> {
    let raw = fs::read(path).ok()?;
    let slice = if raw.len() > max_bytes {
        &raw[raw.len() - max_bytes..]
    } else {
        &raw[..]
    };
    let text = String::from_utf8_lossy(slice);
    Some(sanitize_log_text(&text))
}

pub async fn export_local_diagnostics_bundle(
    state: &AppState,
    dest_path: Option<String>,
) -> Result<DiagnosticsExportResult, String> {
    let data_dir = state.store.paths().data_dir().to_path_buf();
    let ts = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let out_path = match dest_path.filter(|s| !s.trim().is_empty()) {
        Some(p) => {
            let mut pb = PathBuf::from(p);
            if pb.extension().is_none() {
                pb.set_extension("tar.gz");
            }
            pb
        }
        None => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.clone());
            home.join("Desktop")
                .join(format!("claudaddy-diagnostics-{ts}.tar.gz"))
        }
    };

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }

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
            "fingerprint_timezone": p.fingerprint.timezone,
            "fingerprint_locale": p.fingerprint.locale,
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
        serde_json::to_string_pretty(&summary).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    included.push("summary.json".into());

    // 2. Local app & crash logs (sanitized)
    let log_dir = logs_dir(&data_dir);
    if let Ok(rd) = fs::read_dir(&log_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && let Some(content) = read_sanitized_tail(&p, 512 * 1024)
            {
                let fname = entry.file_name().to_string_lossy().to_string();
                let _ = fs::write(stage.join("logs").join(&fname), content);
                included.push(format!("logs/{fname}"));
            }
        }
    }

    // 3. macOS DiagnosticReports for Claudaddy
    let mac_reports = collect_mac_crash_reports();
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

    // 5. Pack .tar.gz using macOS /usr/bin/tar
    let status = Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&out_path)
        .arg("-C")
        .arg(tmp.path())
        .arg(&root_name)
        .status()
        .map_err(|e| format!("打包诊断归档失败：{e}"))?;
    if !status.success() {
        return Err("tar 打包诊断文件返回非零退出码".into());
    }

    let size_bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(DiagnosticsExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        size_bytes,
        included_files: included,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_api_keys_tokens_and_proxy_credentials() {
        let raw = "Authorization: Bearer abcdef1234567890 key=sk-1234567890abcdef1234 url=https://a.com/sub?token=deadbeef123456 proxy=socks5://alice:s3cr3t@1.2.3.4:1080 singbox://eyJuYW1lIjoiYSJ9MTIzNDU2";
        let clean = sanitize_log_text(raw);
        assert!(!clean.contains("abcdef1234567890"));
        assert!(!clean.contains("sk-1234567890"));
        assert!(!clean.contains("deadbeef123456"));
        assert!(!clean.contains("s3cr3t"));
        assert!(!clean.contains("eyJuYW1lIjoiYSJ9"));
    }
}
