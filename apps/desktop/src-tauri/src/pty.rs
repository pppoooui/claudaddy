use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use claudaddy_core::Utf8StreamDecoder;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct PtyOutputPayload {
    pub session_id: String,
    pub data: String,
    pub attachment: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PtyExitPayload {
    pub session_id: String,
}

#[derive(Default)]
struct Transcript {
    text: String,
    attachment: Option<String>,
}

struct PtySession {
    generation: u64,
    history: Arc<Mutex<Transcript>>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Interactive cross-platform PTY supervisor powering the embedded 100% original Claude Code TUI.
#[derive(Clone, Default)]
pub struct PtyManager {
    sessions: Arc<Mutex<HashMap<String, PtySession>>>,
    next_generation: Arc<AtomicU64>,
}

pub struct PtySpawnOptions {
    pub privacy: claudaddy_core::profile::CliPrivacy,
    pub session_id: String,
    pub cwd: Option<String>,
    pub reuse: bool,
    pub attachment: Option<String>,
    pub proxy_url: String,
    pub cols: u16,
    pub rows: u16,
    pub auto_launch_claude: bool,
}

impl PtyManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attach(
        &self,
        session_id: &str,
        attachment: Option<&str>,
    ) -> Result<Option<String>, String> {
        let mut sessions = lock_unpoisoned(&self.sessions);
        Self::attach_existing(sessions.get_mut(session_id), attachment)
    }

    fn attach_existing(
        session: Option<&mut PtySession>,
        attachment: Option<&str>,
    ) -> Result<Option<String>, String> {
        let Some(session) = session else {
            return Ok(None);
        };
        if session
            .child
            .try_wait()
            .map_err(|err| err.to_string())?
            .is_some()
        {
            return Ok(None);
        }
        let mut history = lock_unpoisoned(&session.history);
        history.attachment = attachment.map(str::to_owned);
        Ok(Some(history.text.clone()))
    }

    pub fn spawn(&self, app: AppHandle, opts: PtySpawnOptions) -> Result<String, String> {
        let PtySpawnOptions {
            privacy,
            session_id,
            cwd,
            reuse,
            attachment,
            proxy_url,
            cols,
            rows,
            auto_launch_claude,
        } = opts;
        let mut guard = lock_unpoisoned(&self.sessions);
        if reuse
            && let Some(history) =
                Self::attach_existing(guard.get_mut(&session_id), attachment.as_deref())?
        {
            return Ok(history);
        }
        if let Some(mut old) = guard.remove(&session_id) {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(12),
                cols: cols.max(40),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to allocate PTY: {e}"))?;

        #[cfg(target_os = "windows")]
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into());
        #[cfg(not(target_os = "windows"))]
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());

        let mut cmd = CommandBuilder::new(&shell);
        #[cfg(not(target_os = "windows"))]
        cmd.arg("-l");

        if let Some(dir) = cwd.as_deref()
            && !dir.trim().is_empty()
            && Path::new(dir).is_dir()
        {
            cmd.cwd(dir);
        }

        apply_pty_privacy(&mut cmd, &privacy);
        cmd.env("ANTHROPIC_BASE_URL", &proxy_url);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("CLAUDADDY_ACTIVE", "1");

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn shell '{shell}': {e}"))?;
        drop(pair.slave);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to clone PTY reader: {e}"));
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to acquire PTY writer: {e}"));
            }
        };

        // Print a crisp one-line banner and optionally invoke official `claude` CLI directly.
        if auto_launch_claude {
            let boot = "if command -v claude >/dev/null 2>&1; then clear && claude; else printf '\\n\\033[1;33m[Claudaddy]\\033[0m ANTHROPIC_BASE_URL=%s 已就绪。\\n未检测到本机 claude CLI，可执行: npm install -g @anthropic-ai/claude-code 或切换到隔离 VM 模式运行。\\n\\n' \"$ANTHROPIC_BASE_URL\"; fi\n";
            let _ = writer.write_all(boot.as_bytes());
            let _ = writer.flush();
        }

        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let history = Arc::new(Mutex::new(Transcript {
            text: String::new(),
            attachment,
        }));
        let output_history = Arc::clone(&history);
        let sessions_ref = Arc::clone(&self.sessions);
        let sid_thread = session_id.clone();

        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut utf8 = Utf8StreamDecoder::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let tail = utf8.finish();
                        if !tail.is_empty() {
                            let att = lock_unpoisoned(&output_history).attachment.clone();
                            let _ = app.emit(
                                "pty-output",
                                PtyOutputPayload {
                                    session_id: sid_thread.clone(),
                                    data: tail,
                                    attachment: att,
                                },
                            );
                        }
                        // Only reap & emit exit if this generation is still the active session
                        let mut removed_current = None;
                        {
                            let mut map = lock_unpoisoned(&sessions_ref);
                            if map
                                .get(&sid_thread)
                                .is_some_and(|sess| sess.generation == generation)
                            {
                                removed_current = map.remove(&sid_thread);
                            }
                        }
                        if let Some(mut sess) = removed_current {
                            let _ = sess.child.wait();
                            let _ = app.emit(
                                "pty-exit",
                                PtyExitPayload {
                                    session_id: sid_thread.clone(),
                                },
                            );
                        }
                        break;
                    }
                    Ok(n) => {
                        let text = utf8.push(&buf[..n]);
                        if !text.is_empty() {
                            let mut buf = lock_unpoisoned(&output_history);
                            buf.text.push_str(&text);
                            if buf.text.len() > 256 * 1024 {
                                let mut start = buf.text.len() - 192 * 1024;
                                while !buf.text.is_char_boundary(start) {
                                    start += 1;
                                }
                                buf.text.drain(..start);
                            }
                            let attachment = buf.attachment.clone();
                            drop(buf);
                            let _ = app.emit(
                                "pty-output",
                                PtyOutputPayload {
                                    session_id: sid_thread.clone(),
                                    data: text,
                                    attachment,
                                },
                            );
                        }
                    }
                }
            }
        });

        guard.insert(
            session_id,
            PtySession {
                generation,
                history,
                master: pair.master,
                writer,
                child,
            },
        );
        Ok(String::new())
    }

    pub fn write(&self, session_id: &str, data: &str) -> Result<(), String> {
        let mut guard = lock_unpoisoned(&self.sessions);
        let sess = guard
            .get_mut(session_id)
            .ok_or_else(|| format!("PTY session '{session_id}' not found"))?;
        sess.writer
            .write_all(data.as_bytes())
            .map_err(|e| e.to_string())?;
        sess.writer.flush().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let guard = lock_unpoisoned(&self.sessions);
        if let Some(sess) = guard.get(session_id) {
            sess.master
                .resize(PtySize {
                    rows: rows.max(5),
                    cols: cols.max(20),
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn close(&self, session_id: &str) {
        let removed = lock_unpoisoned(&self.sessions).remove(session_id);
        if let Some(mut sess) = removed {
            let _ = sess.child.kill();
            let _ = sess.child.wait();
        }
    }

    pub fn close_all(&self) {
        let all: Vec<PtySession> = lock_unpoisoned(&self.sessions)
            .drain()
            .map(|(_, v)| v)
            .collect();
        for mut sess in all {
            let _ = sess.child.kill();
            let _ = sess.child.wait();
        }
    }
}

/// Open macOS native Terminal.app directly in `cwd` with `ANTHROPIC_BASE_URL`
/// exported so the user can also run 100% native system terminal alongside the embedded TUI.
pub fn open_in_system_terminal(
    cwd: Option<&str>,
    proxy_url: &str,
    privacy: &claudaddy_core::profile::CliPrivacy,
) -> Result<(), String> {
    if proxy_url.chars().any(char::is_control) {
        return Err("无效的代理地址（包含非法控制字符）".into());
    }
    if let Some(dir) = cwd
        && dir.chars().any(char::is_control)
    {
        return Err("工作目录路径包含非法控制字符，已拒绝打开系统终端".into());
    }
    #[cfg(target_os = "macos")]
    {
        let cd_part = match cwd {
            Some(dir) if !dir.trim().is_empty() => {
                format!("cd {} && ", shell_quote(dir))
            }
            _ => String::new(),
        };
        let flags = terminal_privacy_exports(privacy);
        let cmd = format!(
            "{cd_part}{flags}export ANTHROPIC_BASE_URL={} && echo '[Claudaddy] ANTHROPIC_BASE_URL='$ANTHROPIC_BASE_URL && (command -v claude >/dev/null 2>&1 && claude || echo '请先安装官方 Claude Code: npm i -g @anthropic-ai/claude-code')",
            shell_quote(proxy_url)
        );
        let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let script =
            format!("tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell");
        let status = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&script)
            .status()
            .map_err(|e| format!("failed to launch Terminal.app: {e}"))?;
        if !status.success() {
            return Err("osascript returned non-zero status".into());
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (cwd, proxy_url);
        Err("system terminal launcher is currently configured for macOS".into())
    }
}

#[cfg(target_os = "macos")]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn apply_pty_privacy(cmd: &mut CommandBuilder, privacy: &claudaddy_core::profile::CliPrivacy) {
    for (key, enabled) in privacy.flags() {
        if enabled {
            cmd.env(key, "1");
        } else {
            cmd.env_remove(key);
        }
    }
}

#[cfg(target_os = "macos")]
fn terminal_privacy_exports(privacy: &claudaddy_core::profile::CliPrivacy) -> String {
    privacy
        .flags()
        .into_iter()
        .map(|(k, on)| {
            if on {
                format!("export {k}=1 && ")
            } else {
                format!("unset {k} && ")
            }
        })
        .collect()
}

#[cfg(target_os = "macos")]
#[test]
fn host_terminal_privacy_respects_default_and_custom_flags() {
    use claudaddy_core::profile::CliPrivacy;
    let custom = CliPrivacy {
        disable_error_reporting: false,
        disable_nonessential_traffic: true,
        ..Default::default()
    };
    let mut cmd = CommandBuilder::new("/bin/sh");
    for privacy in [CliPrivacy::default(), custom] {
        apply_pty_privacy(&mut cmd, &privacy);
        let exports = terminal_privacy_exports(&privacy);
        for (key, on) in privacy.flags() {
            assert_eq!(cmd.get_env(key), on.then(|| std::ffi::OsStr::new("1")));
            let expected = if on {
                format!("export {key}=1 && ")
            } else {
                format!("unset {key} && ")
            };
            assert!(exports.contains(&expected));
        }
    }
}
