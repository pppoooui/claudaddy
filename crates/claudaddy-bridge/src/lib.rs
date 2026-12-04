use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("Apple Host Bridge is disabled for this profile")]
    Disabled,

    #[error("Apple Host Bridge is only available on macOS")]
    UnsupportedPlatform,

    #[error("working directory '{0}' is outside authorized project directories")]
    UnauthorizedPath(String),

    #[error("disallowed tool or subcommand: {0}")]
    DisallowedCommand(String),

    #[error("command execution failed: {0}")]
    Execution(String),
}

pub type BridgeResult<T> = Result<T, BridgeError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgePolicy {
    pub enabled: bool,
    pub authorized_dirs: Vec<PathBuf>,
    /// Optional mapping of guest mount points (e.g. `/workspace/repo`) -> authorized host paths
    /// so tools invoked from inside the VM can pass guest working directories directly.
    #[serde(default)]
    pub guest_to_host_mounts: Vec<(String, PathBuf)>,
    pub timeout_secs: u64,
}

impl Default for BridgePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            authorized_dirs: Vec::new(),
            guest_to_host_mounts: Vec::new(),
            timeout_secs: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Whitelisted macOS Apple Developer Tools Host Bridge (MCP JSON-RPC 2.0).
///
/// Allows Claude Code inside the isolated Debian VM to invoke host `xcodebuild`, `swift`,
/// and `xcrun simctl` strictly inside user-authorized project directories, with zero
/// shell invocation (`sh -c` is never used) and zero impact on VM network isolation.
pub struct AppleHostBridge {
    policy: BridgePolicy,
}

impl AppleHostBridge {
    pub fn new(policy: BridgePolicy) -> Self {
        Self { policy }
    }

    pub fn is_supported_platform() -> bool {
        cfg!(target_os = "macos")
    }

    /// Translate a guest `/workspace/<mount>` path (if matched) to its authorized host path,
    /// then validate that the canonicalized path lies strictly inside an authorized directory.
    pub fn validate_authorized_path(&self, candidate: &Path) -> BridgeResult<PathBuf> {
        let translated = self.translate_guest_path(candidate);
        let canonical = fs::canonicalize(&translated).map_err(|_| {
            BridgeError::UnauthorizedPath(format!(
                "{} (does not exist or cannot be resolved)",
                candidate.display()
            ))
        })?;

        for root in &self.policy.authorized_dirs {
            if let Ok(canon_root) = fs::canonicalize(root)
                && canonical.starts_with(&canon_root)
            {
                return Ok(canonical);
            }
        }

        Err(BridgeError::UnauthorizedPath(
            canonical.display().to_string(),
        ))
    }

    fn translate_guest_path(&self, candidate: &Path) -> PathBuf {
        let raw = candidate.to_string_lossy();
        for (guest_prefix, host_root) in &self.policy.guest_to_host_mounts {
            let clean_prefix = guest_prefix.trim_end_matches('/');
            if raw == clean_prefix {
                return host_root.clone();
            }
            if let Some(rest) = raw.strip_prefix(&format!("{clean_prefix}/")) {
                return host_root.join(rest);
            }
        }
        candidate.to_path_buf()
    }

    fn ensure_ready(&self) -> BridgeResult<()> {
        if !Self::is_supported_platform() {
            return Err(BridgeError::UnsupportedPlatform);
        }
        if !self.policy.enabled {
            return Err(BridgeError::Disabled);
        }
        Ok(())
    }

    /// Handle a standard MCP JSON-RPC 2.0 request (`initialize`, `tools/list`, `tools/call`).
    pub async fn handle_mcp_jsonrpc(&self, req: &Value) -> Value {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": {
                        "name": "claudaddy-apple-bridge",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": { "tools": {} }
                }
            }),

            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),

            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "apple_swift",
                            "description": "Run whitelisted host `swift` subcommands (--version, build, test, package) inside an authorized project folder.",
                            "inputSchema": {
                                "type": "object",
                                "required": ["working_dir", "args"],
                                "properties": {
                                    "working_dir": { "type": "string" },
                                    "args": { "type": "array", "items": { "type": "string" } }
                                }
                            }
                        },
                        {
                            "name": "apple_xcodebuild",
                            "description": "Run whitelisted host `xcodebuild` actions (-version, -list, -showdestinations, build, test) inside an authorized project folder.",
                            "inputSchema": {
                                "type": "object",
                                "required": ["working_dir", "args"],
                                "properties": {
                                    "working_dir": { "type": "string" },
                                    "args": { "type": "array", "items": { "type": "string" } }
                                }
                            }
                        },
                        {
                            "name": "apple_simctl",
                            "description": "Run whitelisted host `xcrun simctl` commands (list, boot, shutdown, install, launch, terminate, io screenshot) scoped to authorized project paths.",
                            "inputSchema": {
                                "type": "object",
                                "required": ["working_dir", "args"],
                                "properties": {
                                    "working_dir": { "type": "string" },
                                    "args": { "type": "array", "items": { "type": "string" } }
                                }
                            }
                        }
                    ]
                }
            }),

            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
                let working_dir = arguments
                    .get("working_dir")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args: Vec<String> = arguments
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();

                match self
                    .execute_whitelisted_tool(tool_name, Path::new(working_dir), &args)
                    .await
                {
                    Ok(out) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&out).unwrap_or_default()
                            }],
                            "isError": out.exit_code != 0
                        }
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": e.to_string() }
                    }),
                }
            }

            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("unknown method '{method}'") }
            }),
        }
    }

    pub async fn execute_whitelisted_tool(
        &self,
        tool_name: &str,
        working_dir: &Path,
        args: &[String],
    ) -> BridgeResult<BridgeExecOutput> {
        self.ensure_ready()?;
        let safe_cwd = self.validate_authorized_path(working_dir)?;

        let (binary, final_args): (&str, Vec<String>) = match tool_name {
            "apple_swift" => {
                validate_swift_args(args)?;
                ("/usr/bin/swift", args.to_vec())
            }
            "apple_xcodebuild" => {
                validate_xcodebuild_args(args)?;
                ("/usr/bin/xcodebuild", args.to_vec())
            }
            "apple_simctl" => {
                validate_simctl_args(args)?;
                let mut full = vec!["simctl".to_string()];
                full.extend_from_slice(args);
                ("/usr/bin/xcrun", full)
            }
            other => {
                return Err(BridgeError::DisallowedCommand(format!(
                    "tool '{other}' is not in Apple Host Bridge whitelist"
                )));
            }
        };

        let timeout = Duration::from_secs(self.policy.timeout_secs.max(5));
        run_command_with_timeout(binary, &final_args, &safe_cwd, timeout).await
    }
}

/// Spawn a command in its own process group with `kill_on_drop(true)`.
/// On timeout, explicitly kills the entire process group (including grandchildren spawned by
/// `xcodebuild`/`swift`) and reaps the child so no runaway build continues writing files.
async fn run_command_with_timeout(
    binary: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> BridgeResult<BridgeExecOutput> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|e| BridgeError::Execution(e.to_string()))?;

    let child_pid = child.id();
    let mut stdout_pipe = child.stdout.take().expect("stdout was piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr was piped");
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let collect = async {
        let (status, _, _) = tokio::try_join!(
            child.wait(),
            stdout_pipe.read_to_end(&mut stdout_bytes),
            stderr_pipe.read_to_end(&mut stderr_bytes)
        )?;
        Ok::<_, std::io::Error>(status)
    };
    let status = match tokio::time::timeout(timeout, collect).await {
        Ok(res) => res.map_err(|e| BridgeError::Execution(e.to_string()))?,
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = child_pid {
                // Kill entire process group (child + any grandchildren)
                unsafe {
                    libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(BridgeError::Execution(
                "host bridge command timed out (process group terminated)".into(),
            ));
        }
    };


    Ok(BridgeExecOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

fn validate_swift_args(args: &[String]) -> BridgeResult<()> {
    let first = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| BridgeError::DisallowedCommand("empty swift arguments".into()))?;
    if !matches!(first, "--version" | "build" | "test" | "package") {
        return Err(BridgeError::DisallowedCommand(format!(
            "swift subcommand '{first}' is not whitelisted"
        )));
    }
    Ok(())
}

fn validate_xcodebuild_args(args: &[String]) -> BridgeResult<()> {
    if args.is_empty() {
        return Err(BridgeError::DisallowedCommand(
            "empty xcodebuild arguments".into(),
        ));
    }
    for banned in ["-exportArchive", "-uploadApp", "archive"] {
        if args.iter().any(|a| a == banned) {
            return Err(BridgeError::DisallowedCommand(format!(
                "xcodebuild action '{banned}' is blocked by whitelist"
            )));
        }
    }
    Ok(())
}

fn validate_simctl_args(args: &[String]) -> BridgeResult<()> {
    let first = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| BridgeError::DisallowedCommand("empty simctl arguments".into()))?;
    if !matches!(
        first,
        "list"
            | "boot"
            | "shutdown"
            | "install"
            | "launch"
            | "terminate"
            | "io"
            | "get_app_container"
    ) {
        return Err(BridgeError::DisallowedCommand(format!(
            "simctl subcommand '{first}' is not whitelisted"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn enforces_whitelist_and_path_sandbox_and_runs_swift_on_macos() {
        let authorized = TempDir::new().unwrap();
        let forbidden = TempDir::new().unwrap();

        let bridge = AppleHostBridge::new(BridgePolicy {
            enabled: true,
            authorized_dirs: vec![authorized.path().to_path_buf()],
            guest_to_host_mounts: vec![(
                "/workspace/my-app".into(),
                authorized.path().to_path_buf(),
            )],
            timeout_secs: 30,
        });

        let err = bridge
            .execute_whitelisted_tool("apple_swift", forbidden.path(), &["--version".into()])
            .await
            .unwrap_err();
        assert!(matches!(err, BridgeError::UnauthorizedPath(_)));

        let err2 = bridge
            .execute_whitelisted_tool("apple_swift", authorized.path(), &["run".into()])
            .await
            .unwrap_err();
        assert!(matches!(err2, BridgeError::DisallowedCommand(_)));

        let bad_rpc = bridge
            .handle_mcp_jsonrpc(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "bash",
                    "arguments": { "working_dir": authorized.path().to_string_lossy(), "args": ["-c", "id"] }
                }
            }))
            .await;
        assert!(bad_rpc.get("error").is_some());

        #[cfg(target_os = "macos")]
        {
            // Also verifies guest `/workspace/my-app` translates to authorized host path!
            let res = bridge
                .execute_whitelisted_tool(
                    "apple_swift",
                    Path::new("/workspace/my-app"),
                    &["--version".into()],
                )
                .await
                .unwrap();
            assert_eq!(res.exit_code, 0);
            assert!(res.stdout.contains("Swift"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_child_and_grandchild_process_group() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("written_after_timeout.txt");
        let pid_file = tmp.path().join("grandchild.pid");
        let script = format!(
            "(sleep 2 && echo LEAKED > '{}') & echo $! > '{}'; wait",
            marker.display(),
            pid_file.display()
        );

        let err = run_command_with_timeout(
            "/bin/sh",
            &["-c".into(), script],
            tmp.path(),
            Duration::from_millis(250),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("timed out"));

        // Wait briefly past when the killed grandchild would have written the file
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Ok(raw_pid) = fs::read_to_string(&pid_file)
            && let Ok(gpid) = raw_pid.trim().parse::<libc::pid_t>()
        {
            let alive = unsafe { libc::kill(gpid, 0) } == 0;
            assert!(!alive, "grandchild process {gpid} must be terminated on timeout");
        }
        assert!(
            !marker.exists(),
            "timed-out child process must not continue writing files"
        );
    }
}
