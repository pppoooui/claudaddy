use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use claudaddy_core::Utf8StreamDecoder;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct PtyOutputPayload {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PtyExitPayload {
    pub session_id: String,
}

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

/// Interactive cross-platform PTY supervisor powering the embedded 100% original Claude Code TUI.
#[derive(Clone, Default)]
pub struct PtyManager {
    sessions: Arc<Mutex<HashMap<String, PtySession>>>,
}

pub struct PtySpawnOptions {
    pub session_id: String,
    pub cwd: Option<String>,
    pub proxy_url: String,
    pub cols: u16,
    pub rows: u16,
    pub auto_launch_claude: bool,
}

impl PtyManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(&self, app: AppHandle, opts: PtySpawnOptions) -> Result<(), String> {
        let PtySpawnOptions {
            session_id,
            cwd,
            proxy_url,
            cols,
            rows,
            auto_launch_claude,
        } = opts;
        self.close(&session_id);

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

        cmd.env("ANTHROPIC_BASE_URL", &proxy_url);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("CLAUDADDY_ACTIVE", "1");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn shell '{shell}': {e}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to clone PTY reader: {e}"))?;
        let mut writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("failed to acquire PTY writer: {e}"))?;

        // Print a crisp one-line banner and optionally invoke official `claude` CLI directly.
        if auto_launch_claude {
            let boot = "if command -v claude >/dev/null 2>&1; then clear && claude; else printf '\\n\\033[1;33m[ClauDaddy]\\033[0m ANTHROPIC_BASE_URL=%s 已就绪。\\n未检测到本机 claude CLI，可执行: npm install -g @anthropic-ai/claude-code 或切换到隔离 VM 模式运行。\\n\\n' \"$ANTHROPIC_BASE_URL\"; fi\n";
            let _ = writer.write_all(boot.as_bytes());
            let _ = writer.flush();
        }

        let sid_thread = session_id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut utf8 = Utf8StreamDecoder::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let tail = utf8.finish();
                        if !tail.is_empty() {
                            let _ = app.emit(
                                "pty-output",
                                PtyOutputPayload {
                                    session_id: sid_thread.clone(),
                                    data: tail,
                                },
                            );
                        }
                        let _ = app.emit(
                            "pty-exit",
                            PtyExitPayload {
                                session_id: sid_thread.clone(),
                            },
                        );
                        break;
                    }
                    Ok(n) => {
                        let text = utf8.push(&buf[..n]);
                        if !text.is_empty() {
                            let _ = app.emit(
                                "pty-output",
                                PtyOutputPayload {
                                    session_id: sid_thread.clone(),
                                    data: text,
                                },
                            );
                        }
                    }
                }
            }
        });

        let mut guard = self.sessions.lock().expect("pty mutex poisoned");
        guard.insert(
            session_id,
            PtySession {
                master: pair.master,
                writer,
                child,
            },
        );
        Ok(())
    }

    pub fn write(&self, session_id: &str, data: &str) -> Result<(), String> {
        let mut guard = self.sessions.lock().expect("pty mutex poisoned");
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
        let guard = self.sessions.lock().expect("pty mutex poisoned");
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
        let mut guard = self.sessions.lock().expect("pty mutex poisoned");
        if let Some(mut sess) = guard.remove(session_id) {
            let _ = sess.child.kill();
        }
    }

    pub fn close_all(&self) {
        let mut guard = self.sessions.lock().expect("pty mutex poisoned");
        for (_, mut sess) in guard.drain() {
            let _ = sess.child.kill();
        }
    }
}

/// Open macOS native Terminal.app (or Windows Terminal) directly in `cwd` with `ANTHROPIC_BASE_URL`
/// exported so the user can also run 100% native system terminal alongside the embedded TUI.
pub fn open_in_system_terminal(cwd: Option<&str>, proxy_url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let cd_part = match cwd {
            Some(dir) if !dir.trim().is_empty() => {
                format!("cd {} && ", shell_quote(dir))
            }
            _ => String::new(),
        };
        let cmd = format!(
            "{cd_part}export ANTHROPIC_BASE_URL={} && echo '[ClauDaddy] ANTHROPIC_BASE_URL='$ANTHROPIC_BASE_URL && (command -v claude >/dev/null 2>&1 && claude || echo '请先安装官方 Claude Code: npm i -g @anthropic-ai/claude-code')",
            shell_quote(proxy_url)
        );
        let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell"
        );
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
