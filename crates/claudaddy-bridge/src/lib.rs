use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

const MAX_CAPTURED_BYTES: usize = 1024 * 1024;
const TRUNCATION_MARKER: &str = "\n...[claudaddy-bridge: output truncated]";
const MAX_BRIDGE_ARGS: usize = 128;

const ALLOWED_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "USER",
    "LANG",
    "LC_ALL",
    "DEVELOPER_DIR",
    "SDKROOT",
];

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
    /// Returns a generic `UnauthorizedPath` error without leaking canonical host path details.
    pub fn validate_authorized_path(&self, candidate: &Path) -> BridgeResult<PathBuf> {
        let translated = self.translate_guest_path(candidate);
        let canonical = fs::canonicalize(&translated).map_err(|_| {
            BridgeError::UnauthorizedPath("requested working directory is not authorized".into())
        })?;

        if !canonical.is_dir() {
            return Err(BridgeError::UnauthorizedPath(
                "requested working directory is not authorized".into(),
            ));
        }

        for root in &self.policy.authorized_dirs {
            if let Ok(canon_root) = fs::canonicalize(root)
                && canonical.starts_with(&canon_root)
            {
                return Ok(canonical);
            }
        }

        Err(BridgeError::UnauthorizedPath(
            "requested working directory is not authorized".into(),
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
                validate_simctl_args(args, &safe_cwd)?;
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

/// RAII guard that unconditionally kills the entire child process group (`-pgid`)
/// when dropped unless explicitly disarmed after normal exit / timeout cleanup.
struct ProcessGroupGuard {
    #[cfg(unix)]
    pgid: Option<libc::pid_t>,
}

impl ProcessGroupGuard {
    fn new(pid: Option<u32>) -> Self {
        #[cfg(unix)]
        {
            Self {
                pgid: pid
                    .and_then(|p| libc::pid_t::try_from(p).ok())
                    .filter(|&p| p > 0),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Self {}
        }
    }

    fn kill_now(&self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }

    fn disarm(&mut self) {
        #[cfg(unix)]
        {
            self.pgid = None;
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.take() {
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
                let mut status: libc::c_int = 0;
                let _ = libc::waitpid(pgid, &mut status, libc::WNOHANG);
            }
        }
    }
}

async fn read_pipe_capped<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut captured = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        if captured.len() < max_bytes {
            let take = (max_bytes - captured.len()).min(n);
            captured.extend_from_slice(&chunk[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok((captured, truncated))
}

fn format_captured_stream(bytes: &[u8], truncated: bool) -> String {
    let mut out = String::from_utf8_lossy(bytes).into_owned();
    if truncated {
        out.push_str(TRUNCATION_MARKER);
    }
    out
}

/// Spawn a command in its own process group with a clean allowlisted environment,
/// bounded output capture, `kill_on_drop(true)`, and an RAII `ProcessGroupGuard`.
async fn run_command_with_timeout(
    binary: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> BridgeResult<BridgeExecOutput> {
    run_command_with_timeout_capped(binary, args, cwd, timeout, MAX_CAPTURED_BYTES).await
}

async fn run_command_with_timeout_capped(
    binary: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    max_captured_bytes: usize,
) -> BridgeResult<BridgeExecOutput> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    for key in ALLOWED_ENV_KEYS {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }

    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|e| BridgeError::Execution(e.to_string()))?;

    let mut pg_guard = ProcessGroupGuard::new(child.id());
    let stdout_pipe = child.stdout.take().expect("stdout was piped");
    let stderr_pipe = child.stderr.take().expect("stderr was piped");

    let collect = async {
        let (status, (stdout_bytes, stdout_trunc), (stderr_bytes, stderr_trunc)) = tokio::try_join!(
            child.wait(),
            read_pipe_capped(stdout_pipe, max_captured_bytes),
            read_pipe_capped(stderr_pipe, max_captured_bytes),
        )?;
        Ok::<_, std::io::Error>((status, stdout_bytes, stdout_trunc, stderr_bytes, stderr_trunc))
    };

    let (status, stdout_bytes, stdout_trunc, stderr_bytes, stderr_trunc) =
        match tokio::time::timeout(timeout, collect).await {
            Ok(res) => {
                let out = res.map_err(|e| BridgeError::Execution(e.to_string()))?;
                pg_guard.disarm();
                out
            }
            Err(_) => {
                pg_guard.kill_now();
                let _ = child.kill().await;
                let _ = child.wait().await;
                pg_guard.disarm();
                return Err(BridgeError::Execution(
                    "host bridge command timed out (process group terminated)".into(),
                ));
            }
        };

    Ok(BridgeExecOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: format_captured_stream(&stdout_bytes, stdout_trunc),
        stderr: format_captured_stream(&stderr_bytes, stderr_trunc),
    })
}

fn check_common_args(args: &[String], tool: &str) -> BridgeResult<()> {
    if args.is_empty() {
        return Err(BridgeError::DisallowedCommand(format!(
            "empty {tool} arguments"
        )));
    }
    if args.len() > MAX_BRIDGE_ARGS {
        return Err(BridgeError::DisallowedCommand(format!(
            "{tool} argument count exceeds limit ({MAX_BRIDGE_ARGS})"
        )));
    }
    for arg in args {
        if arg.contains('\0') || arg.contains('\n') || arg.contains('\r') {
            return Err(BridgeError::DisallowedCommand(format!(
                "{tool} argument contains disallowed control characters"
            )));
        }
    }
    Ok(())
}

fn is_safe_ident(val: &str, max_len: usize) -> bool {
    !val.is_empty()
        && val.len() <= max_len
        && !val.starts_with('-')
        && !val.contains("..")
        && val
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn is_safe_positive_jobs(val: &str) -> bool {
    val.parse::<u32>().is_ok_and(|n| (1..=128).contains(&n))
}

fn validate_swift_args(args: &[String]) -> BridgeResult<()> {
    check_common_args(args, "swift")?;

    // Reject any `--flag=value` smuggling across all swift invocations.
    for arg in args {
        if arg.starts_with("--") && arg.contains('=') {
            return Err(BridgeError::DisallowedCommand(format!(
                "swift flag '{arg}' is not allowed (use allowlisted flags without '=')"
            )));
        }
    }

    let first = args[0].as_str();
    match first {
        "--version" => {
            if args.len() != 1 {
                return Err(BridgeError::DisallowedCommand(
                    "swift --version does not accept additional arguments".into(),
                ));
            }
            Ok(())
        }
        "build" | "test" => {
            let mut i = 1;
            while i < args.len() {
                let flag = args[i].as_str();
                match flag {
                    "--verbose"
                    | "-v"
                    | "--quiet"
                    | "-q"
                    | "--enable-test-discovery"
                    | "--build-tests"
                    | "--parallel"
                    | "--list-tests"
                    | "--show-bin-path" => {
                        i += 1;
                    }
                    "-c" | "--configuration" => {
                        let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                            BridgeError::DisallowedCommand(format!(
                                "swift flag '{flag}' requires a value"
                            ))
                        })?;
                        if !matches!(val, "debug" | "release") {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "swift configuration '{val}' is not allowed (expected debug or release)"
                            )));
                        }
                        i += 2;
                    }
                    "--target" | "--product" => {
                        let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                            BridgeError::DisallowedCommand(format!(
                                "swift flag '{flag}' requires a value"
                            ))
                        })?;
                        if !is_safe_ident(val, 128) {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "swift {flag} value '{val}' is invalid"
                            )));
                        }
                        i += 2;
                    }
                    "--filter" | "--skip" if first == "test" => {
                        let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                            BridgeError::DisallowedCommand(format!(
                                "swift flag '{flag}' requires a value"
                            ))
                        })?;
                        if val.is_empty()
                            || val.len() > 256
                            || val.starts_with('-')
                            || val.contains("..")
                        {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "swift {flag} value '{val}' is invalid"
                            )));
                        }
                        i += 2;
                    }
                    "-j" | "--jobs" => {
                        let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                            BridgeError::DisallowedCommand(format!(
                                "swift flag '{flag}' requires a value"
                            ))
                        })?;
                        if !is_safe_positive_jobs(val) {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "swift jobs value '{val}' must be 1..=128"
                            )));
                        }
                        i += 2;
                    }
                    other => {
                        return Err(BridgeError::DisallowedCommand(format!(
                            "swift flag or argument '{other}' is not in the whitelist"
                        )));
                    }
                }
            }
            Ok(())
        }
        "package" => {
            let sub = args.get(1).map(String::as_str).ok_or_else(|| {
                BridgeError::DisallowedCommand("swift package requires a subcommand".into())
            })?;
            if !matches!(sub, "describe" | "show-dependencies" | "dump-package") {
                return Err(BridgeError::DisallowedCommand(format!(
                    "swift package subcommand '{sub}' is not whitelisted"
                )));
            }
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--verbose" | "-v" | "--quiet" | "-q" => {
                        i += 1;
                    }
                    "--type" => {
                        let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                            BridgeError::DisallowedCommand("swift package --type requires a value".into())
                        })?;
                        if !matches!(val, "text" | "json" | "dot" | "flatlist") {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "swift package --type '{val}' is not allowed"
                            )));
                        }
                        i += 2;
                    }
                    other => {
                        return Err(BridgeError::DisallowedCommand(format!(
                            "swift package argument '{other}' is not in the whitelist"
                        )));
                    }
                }
            }
            Ok(())
        }
        other => Err(BridgeError::DisallowedCommand(format!(
            "swift subcommand '{other}' is not whitelisted"
        ))),
    }
}

fn validate_xcodebuild_destination(dest: &str) -> bool {
    if dest.is_empty() || dest.len() > 256 || dest.starts_with('-') || dest.contains("..") {
        return false;
    }
    let mut count = 0usize;
    for pair in dest.split(',') {
        let Some((k, v)) = pair.split_once('=') else {
            return false;
        };
        let key = k.trim();
        let val = v.trim();
        if !matches!(key, "platform" | "name" | "id" | "OS" | "arch" | "variant") {
            return false;
        }
        if val.is_empty()
            || val.contains('=')
            || val.contains('/')
            || val.contains('\\')
            || !val
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.' | b'(' | b')'))
        {
            return false;
        }
        count += 1;
    }
    count > 0
}

fn validate_xcodebuild_test_filter(spec: &str) -> bool {
    !spec.is_empty()
        && spec.len() <= 256
        && !spec.contains("..")
        && !spec.contains('=')
        && !spec.starts_with('/')
        && spec
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':'))
}

fn validate_xcodebuild_args(args: &[String]) -> BridgeResult<()> {
    check_common_args(args, "xcodebuild")?;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(spec) = arg.strip_prefix("-only-testing:") {
            if !validate_xcodebuild_test_filter(spec) {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid xcodebuild -only-testing filter '{spec}'"
                )));
            }
            i += 1;
            continue;
        }
        if let Some(spec) = arg.strip_prefix("-skip-testing:") {
            if !validate_xcodebuild_test_filter(spec) {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid xcodebuild -skip-testing filter '{spec}'"
                )));
            }
            i += 1;
            continue;
        }

        // Block any KEY=VALUE build setting overrides (e.g. CC=, SWIFT_EXEC=, LD=, etc.)
        if arg.contains('=') {
            return Err(BridgeError::DisallowedCommand(format!(
                "xcodebuild build setting override '{arg}' is blocked by whitelist"
            )));
        }

        match arg {
            "-version"
            | "-list"
            | "-showsdks"
            | "-showdestinations"
            | "-quiet"
            | "-json"
            | "build"
            | "test"
            | "clean"
            | "analyze"
            | "build-for-testing"
            | "test-without-building" => {
                i += 1;
            }
            "-scheme" => {
                let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                    BridgeError::DisallowedCommand("xcodebuild -scheme requires a value".into())
                })?;
                if val.is_empty()
                    || val.len() > 128
                    || val.starts_with('-')
                    || val.contains('/')
                    || val.contains('\\')
                    || val.contains("..")
                    || val.contains('=')
                {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "invalid xcodebuild -scheme value '{val}'"
                    )));
                }
                i += 2;
            }
            "-configuration" => {
                let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                    BridgeError::DisallowedCommand(
                        "xcodebuild -configuration requires a value".into(),
                    )
                })?;
                if val.is_empty()
                    || val.len() > 64
                    || val.starts_with('-')
                    || val.contains("..")
                    || val.contains('=')
                    || !val
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.'))
                {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "invalid xcodebuild -configuration value '{val}'"
                    )));
                }
                i += 2;
            }
            "-destination" => {
                let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                    BridgeError::DisallowedCommand("xcodebuild -destination requires a value".into())
                })?;
                if !validate_xcodebuild_destination(val) {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "invalid xcodebuild -destination value '{val}'"
                    )));
                }
                i += 2;
            }
            "-sdk" => {
                let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                    BridgeError::DisallowedCommand("xcodebuild -sdk requires a value".into())
                })?;
                if val.is_empty()
                    || val.len() > 64
                    || val.starts_with('-')
                    || val.contains("..")
                    || !val
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
                {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "invalid xcodebuild -sdk value '{val}'"
                    )));
                }
                i += 2;
            }
            "-jobs" => {
                let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                    BridgeError::DisallowedCommand("xcodebuild -jobs requires a value".into())
                })?;
                if !is_safe_positive_jobs(val) {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "xcodebuild -jobs value '{val}' must be 1..=128"
                    )));
                }
                i += 2;
            }
            other => {
                return Err(BridgeError::DisallowedCommand(format!(
                    "xcodebuild flag or action '{other}' is blocked by whitelist"
                )));
            }
        }
    }

    Ok(())
}

fn is_safe_simctl_device(dev: &str) -> bool {
    !dev.is_empty()
        && dev.len() <= 128
        && !dev.starts_with('-')
        && !dev.contains('/')
        && !dev.contains('\\')
        && !dev.contains("..")
}

fn is_safe_bundle_id(bundle: &str) -> bool {
    !bundle.is_empty()
        && bundle.len() <= 256
        && !bundle.starts_with('-')
        && !bundle.contains("..")
        && bundle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validate that `rel` is a safe relative path strictly inside `safe_cwd` with NO `..`,
/// NO absolute prefix, and NO symlink at any existing path component.
fn validate_safe_relative_workspace_path(safe_cwd: &Path, rel: &str) -> BridgeResult<()> {
    if rel.is_empty() || rel == "-" {
        return Err(BridgeError::UnauthorizedPath(
            "simctl path must be a relative path inside the authorized workspace".into(),
        ));
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return Err(BridgeError::UnauthorizedPath(
            "simctl path must be a relative path inside the authorized workspace".into(),
        ));
    }

    let mut normal_count = 0usize;
    let mut cur = safe_cwd.to_path_buf();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                normal_count += 1;
                cur.push(part);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(BridgeError::UnauthorizedPath(
                                "simctl path must not traverse or target symlinks".into(),
                            ));
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        // Target (or parent) does not exist yet; no symlink can exist below it.
                    }
                    Err(_) => {
                        return Err(BridgeError::UnauthorizedPath(
                            "simctl path could not be verified safely".into(),
                        ));
                    }
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BridgeError::UnauthorizedPath(
                    "simctl path must not contain '..' or root prefixes".into(),
                ));
            }
        }
    }

    if normal_count == 0 {
        return Err(BridgeError::UnauthorizedPath(
            "simctl path must name a file inside the authorized workspace".into(),
        ));
    }
    Ok(())
}

fn validate_simctl_args(args: &[String], safe_cwd: &Path) -> BridgeResult<()> {
    check_common_args(args, "simctl")?;

    // Globally reject path/console redirection flags across all simctl subcommands.
    for arg in args {
        if arg == "--stdout"
            || arg.starts_with("--stdout=")
            || arg == "--stderr"
            || arg.starts_with("--stderr=")
            || arg == "--console"
            || arg == "--console-pty"
        {
            return Err(BridgeError::DisallowedCommand(format!(
                "simctl redirection flag '{arg}' is blocked by whitelist"
            )));
        }
    }

    let first = args[0].as_str();
    match first {
        "list" => {
            for arg in &args[1..] {
                match arg.as_str() {
                    "devices"
                    | "devicetypes"
                    | "runtimes"
                    | "pairs"
                    | "available"
                    | "-j"
                    | "--json"
                    | "-e"
                    | "-v" => {}
                    other if is_safe_simctl_device(other) => {}
                    other => {
                        return Err(BridgeError::DisallowedCommand(format!(
                            "simctl list argument '{other}' is not allowed"
                        )));
                    }
                }
            }
            Ok(())
        }
        "boot" | "shutdown" => {
            if args.len() != 2 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(format!(
                    "simctl {first} expects exactly one valid device identifier"
                )));
            }
            Ok(())
        }
        "bootstatus" => {
            if args.len() < 2 || args.len() > 4 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "invalid simctl bootstatus arguments".into(),
                ));
            }
            for flag in &args[2..] {
                if !matches!(flag.as_str(), "-b" | "-d") {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "simctl bootstatus flag '{flag}' is not allowed"
                    )));
                }
            }
            Ok(())
        }
        "openurl" => {
            if args.len() != 3 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "simctl openurl expects <device> <url>".into(),
                ));
            }
            let url = args[2].as_str();
            if url.is_empty()
                || url.len() > 2048
                || !url.contains("://")
                || url.bytes().any(|b| b.is_ascii_whitespace() || b < 0x20)
            {
                return Err(BridgeError::DisallowedCommand(
                    "invalid URL for simctl openurl".into(),
                ));
            }
            Ok(())
        }
        "launch" => {
            let mut i = 1;
            while i < args.len() && args[i].starts_with('-') {
                match args[i].as_str() {
                    "-w" | "--wait-for-debugger" | "--terminate-running-process" => i += 1,
                    other => {
                        return Err(BridgeError::DisallowedCommand(format!(
                            "simctl launch flag '{other}' is not allowed"
                        )));
                    }
                }
            }
            let Some(dev) = args.get(i) else {
                return Err(BridgeError::DisallowedCommand(
                    "simctl launch requires <device> <bundle_id>".into(),
                ));
            };
            let Some(bundle) = args.get(i + 1) else {
                return Err(BridgeError::DisallowedCommand(
                    "simctl launch requires <device> <bundle_id>".into(),
                ));
            };
            if !is_safe_simctl_device(dev) || !is_safe_bundle_id(bundle) {
                return Err(BridgeError::DisallowedCommand(
                    "invalid device or bundle id for simctl launch".into(),
                ));
            }
            Ok(())
        }
        "terminate" | "uninstall" => {
            if args.len() != 3 || !is_safe_simctl_device(&args[1]) || !is_safe_bundle_id(&args[2]) {
                return Err(BridgeError::DisallowedCommand(format!(
                    "simctl {first} expects <device> <bundle_id>"
                )));
            }
            Ok(())
        }
        "install" => {
            if args.len() != 3 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "simctl install expects <device> <relative_app_path>".into(),
                ));
            }
            validate_safe_relative_workspace_path(safe_cwd, &args[2])
        }
        "get_app_container" => {
            if !(3..=4).contains(&args.len())
                || !is_safe_simctl_device(&args[1])
                || !is_safe_bundle_id(&args[2])
            {
                return Err(BridgeError::DisallowedCommand(
                    "simctl get_app_container expects <device> <bundle_id> [container]".into(),
                ));
            }
            if let Some(container) = args.get(3)
                && !matches!(container.as_str(), "app" | "data" | "groups")
                && !is_safe_bundle_id(container)
            {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid simctl get_app_container container '{container}'"
                )));
            }
            Ok(())
        }
        "privacy" => {
            if !(4..=5).contains(&args.len()) || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "simctl privacy expects <device> <grant|revoke|reset> <service> [bundle_id]"
                        .into(),
                ));
            }
            if !matches!(args[2].as_str(), "grant" | "revoke" | "reset") {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid simctl privacy action '{}'",
                    args[2]
                )));
            }
            if args[3].is_empty()
                || !args[3]
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'-')
            {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid simctl privacy service '{}'",
                    args[3]
                )));
            }
            if let Some(bundle) = args.get(4)
                && !is_safe_bundle_id(bundle)
            {
                return Err(BridgeError::DisallowedCommand(format!(
                    "invalid simctl privacy bundle id '{bundle}'"
                )));
            }
            Ok(())
        }
        "ui" => {
            if !(3..=5).contains(&args.len()) || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "invalid simctl ui arguments".into(),
                ));
            }
            if !matches!(
                args[2].as_str(),
                "appearance" | "increase_contrast" | "content_size"
            ) {
                return Err(BridgeError::DisallowedCommand(format!(
                    "simctl ui subcommand '{}' is not allowed",
                    args[2]
                )));
            }
            for val in &args[3..] {
                if !is_safe_ident(val, 64) {
                    return Err(BridgeError::DisallowedCommand(format!(
                        "invalid simctl ui value '{val}'"
                    )));
                }
            }
            Ok(())
        }
        "status_bar" => {
            if args.len() < 3 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "invalid simctl status_bar arguments".into(),
                ));
            }
            match args[2].as_str() {
                "clear" | "list" => {
                    if args.len() != 3 {
                        return Err(BridgeError::DisallowedCommand(format!(
                            "simctl status_bar {} takes no extra arguments",
                            args[2]
                        )));
                    }
                    Ok(())
                }
                "override" => {
                    let mut i = 3;
                    while i < args.len() {
                        let flag = args[i].as_str();
                        if !matches!(
                            flag,
                            "--time"
                                | "--dataNetwork"
                                | "--wifiMode"
                                | "--wifiBars"
                                | "--cellularMode"
                                | "--cellularBars"
                                | "--operatorName"
                                | "--batteryState"
                                | "--batteryLevel"
                        ) {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "simctl status_bar flag '{flag}' is not allowed"
                            )));
                        }
                        let Some(val) = args.get(i + 1) else {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "simctl status_bar flag '{flag}' requires a value"
                            )));
                        };
                        if val.is_empty()
                            || val.len() > 64
                            || val.contains('/')
                            || val.contains("..")
                        {
                            return Err(BridgeError::DisallowedCommand(format!(
                                "invalid simctl status_bar value '{val}'"
                            )));
                        }
                        i += 2;
                    }
                    Ok(())
                }
                other => Err(BridgeError::DisallowedCommand(format!(
                    "simctl status_bar action '{other}' is not allowed"
                ))),
            }
        }
        "io" => {
            if args.len() < 4 || !is_safe_simctl_device(&args[1]) {
                return Err(BridgeError::DisallowedCommand(
                    "simctl io expects <device> <screenshot|recordVideo> [flags] <out_path>".into(),
                ));
            }
            let action = args[2].as_str();
            if !matches!(action, "screenshot" | "recordVideo") {
                return Err(BridgeError::DisallowedCommand(format!(
                    "simctl io action '{action}' is not whitelisted"
                )));
            }
            let mut i = 3;
            let mut out_path: Option<&str> = None;
            while i < args.len() {
                let tok = args[i].as_str();
                if tok.starts_with('-') {
                    if out_path.is_some() {
                        return Err(BridgeError::DisallowedCommand(
                            "simctl io flags must precede output path".into(),
                        ));
                    }
                    if action == "screenshot" {
                        if let Some(val) = tok.strip_prefix("--type=") {
                            if !matches!(val, "png" | "tiff" | "bmp" | "gif" | "jpeg") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io screenshot type '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if let Some(val) = tok.strip_prefix("--display=") {
                            if !matches!(val, "internal" | "external") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io display '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if let Some(val) = tok.strip_prefix("--mask=") {
                            if !matches!(val, "ignored" | "alpha" | "black") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io mask '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if matches!(tok, "--type" | "--display" | "--mask") {
                            let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                                BridgeError::DisallowedCommand(format!(
                                    "simctl io flag '{tok}' requires a value"
                                ))
                            })?;
                            let ok = match tok {
                                "--type" => matches!(val, "png" | "tiff" | "bmp" | "gif" | "jpeg"),
                                "--display" => matches!(val, "internal" | "external"),
                                "--mask" => matches!(val, "ignored" | "alpha" | "black"),
                                _ => false,
                            };
                            if !ok {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io {tok} value '{val}'"
                                )));
                            }
                            i += 2;
                            continue;
                        }
                    } else {
                        // recordVideo
                        if tok == "--force" {
                            i += 1;
                            continue;
                        }
                        if let Some(val) = tok.strip_prefix("--codec=") {
                            if !matches!(val, "h264" | "hevc") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io codec '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if let Some(val) = tok.strip_prefix("--display=") {
                            if !matches!(val, "internal" | "external") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io display '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if let Some(val) = tok.strip_prefix("--mask=") {
                            if !matches!(val, "ignored" | "alpha" | "black") {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io mask '{val}'"
                                )));
                            }
                            i += 1;
                            continue;
                        }
                        if matches!(tok, "--codec" | "--display" | "--mask") {
                            let val = args.get(i + 1).map(String::as_str).ok_or_else(|| {
                                BridgeError::DisallowedCommand(format!(
                                    "simctl io flag '{tok}' requires a value"
                                ))
                            })?;
                            let ok = match tok {
                                "--codec" => matches!(val, "h264" | "hevc"),
                                "--display" => matches!(val, "internal" | "external"),
                                "--mask" => matches!(val, "ignored" | "alpha" | "black"),
                                _ => false,
                            };
                            if !ok {
                                return Err(BridgeError::DisallowedCommand(format!(
                                    "invalid simctl io {tok} value '{val}'"
                                )));
                            }
                            i += 2;
                            continue;
                        }
                    }
                    return Err(BridgeError::DisallowedCommand(format!(
                        "simctl io flag '{tok}' is not allowed"
                    )));
                } else {
                    if out_path.is_some() {
                        return Err(BridgeError::DisallowedCommand(
                            "simctl io accepts only a single output path".into(),
                        ));
                    }
                    out_path = Some(tok);
                    i += 1;
                }
            }
            let Some(out_path) = out_path else {
                return Err(BridgeError::DisallowedCommand(
                    "simctl io requires an output file path".into(),
                ));
            };
            validate_safe_relative_workspace_path(safe_cwd, out_path)
        }
        other => Err(BridgeError::DisallowedCommand(format!(
            "simctl subcommand '{other}' is not whitelisted"
        ))),
    }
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

    #[test]
    fn swift_and_xcodebuild_strict_allowlists_reject_escape_flags() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        // Valid swift invocations
        assert!(validate_swift_args(&s(&["--version"])).is_ok());
        assert!(validate_swift_args(&s(&["build", "-c", "release", "--target", "App", "-j", "4"])).is_ok());
        assert!(validate_swift_args(&s(&["test", "--filter", "MyTests.testFoo", "--enable-test-discovery"])).is_ok());
        assert!(validate_swift_args(&s(&["package", "describe", "--type", "json"])).is_ok());

        // Malicious / disallowed swift flags
        for bad in [
            s(&["build", "--disable-sandbox"]),
            s(&["build", "--package-path", "/etc"]),
            s(&["build", "--scratch-path", "/tmp/x"]),
            s(&["build", "--build-path", "/tmp/x"]),
            s(&["build", "--cache-path", "/tmp/x"]),
            s(&["build", "-Xswiftc", "-O"]),
            s(&["build", "-Xcc", "-I/etc"]),
            s(&["build", "-Xlinker", "-rpath"]),
            s(&["build", "--configuration=release"]),
            s(&["package", "plugin", "evil"]),
        ] {
            assert!(
                validate_swift_args(&bad).is_err(),
                "expected swift args {bad:?} to be rejected"
            );
        }

        // Valid xcodebuild invocations
        assert!(validate_xcodebuild_args(&s(&["-version"])).is_ok());
        assert!(validate_xcodebuild_args(&s(&[
            "-scheme",
            "MyApp",
            "-configuration",
            "Debug",
            "-destination",
            "platform=iOS Simulator,name=iPhone 16",
            "-only-testing:MyAppTests/SmokeTest",
            "test",
        ]))
        .is_ok());

        // Malicious / disallowed xcodebuild flags & KEY=VALUE overrides
        for bad in [
            s(&["-xcconfig", "/etc/passwd", "build"]),
            s(&["-project", "/tmp/evil.xcodeproj", "build"]),
            s(&["-workspace", "/tmp/evil.xcworkspace", "build"]),
            s(&["-derivedDataPath", "/tmp/dd", "build"]),
            s(&["build", "CC=/tmp/evil.sh"]),
            s(&["build", "SWIFT_EXEC=/tmp/evil.sh"]),
            s(&["build", "LD=/tmp/evil.sh"]),
            s(&["archive"]),
            s(&["-exportArchive"]),
            s(&["-uploadApp"]),
        ] {
            assert!(
                validate_xcodebuild_args(&bad).is_err(),
                "expected xcodebuild args {bad:?} to be rejected"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn simctl_rejects_symlinks_outside_paths_and_redirections() {
        use std::os::unix::fs::symlink;

        let ws = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let ws_canon = fs::canonicalize(ws.path()).unwrap();
        fs::create_dir_all(ws_canon.join("shots")).unwrap();
        symlink(outside.path(), ws_canon.join("escape_link")).unwrap();
        symlink(outside.path().join("target.png"), ws_canon.join("direct_link.png")).unwrap();

        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        // Valid relative workspace screenshot path
        assert!(
            validate_simctl_args(&s(&["io", "booted", "screenshot", "--type=png", "shots/ok.png"]), &ws_canon)
                .is_ok()
        );

        // Absolute path, traversal, symlink dir, symlink file, and --stdout redirection must fail
        for bad in [
            s(&["io", "booted", "screenshot", "/tmp/evil.png"]),
            s(&["io", "booted", "screenshot", "../escape.png"]),
            s(&["io", "booted", "screenshot", "escape_link/pwn.png"]),
            s(&["io", "booted", "screenshot", "direct_link.png"]),
            s(&["io", "booted", "recordVideo", "--force", "escape_link/vid.mov"]),
            s(&["launch", "--stdout=/tmp/leak.txt", "booted", "com.example.app"]),
            s(&["launch", "--console-pty", "booted", "com.example.app"]),
        ] {
            assert!(
                validate_simctl_args(&bad, &ws_canon).is_err(),
                "expected simctl args {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn unauthorized_path_error_does_not_leak_canonical_host_path() {
        let authorized = TempDir::new().unwrap();
        let forbidden = TempDir::new().unwrap();
        let forbidden_canon = fs::canonicalize(forbidden.path()).unwrap();
        let bridge = AppleHostBridge::new(BridgePolicy {
            enabled: true,
            authorized_dirs: vec![authorized.path().to_path_buf()],
            guest_to_host_mounts: vec![],
            timeout_secs: 10,
        });
        let err = bridge.validate_authorized_path(forbidden.path()).unwrap_err();
        let msg = err.to_string();
        assert!(
            !msg.contains(&forbidden_canon.display().to_string()),
            "error message must not leak canonical host path: {msg}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn env_secrets_not_inherited_and_output_is_capped_with_truncation_marker() {
        let tmp = TempDir::new().unwrap();

        // Set a synthetic parent secret env var and ensure child does NOT inherit it
        unsafe {
            std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-super-secret-host-key");
            std::env::set_var("DEEPSEEK_API_KEY", "sk-deepseek-super-secret-host-key");
        }
        let env_out = run_command_with_timeout(
            "/bin/sh",
            &["-c".into(), "env".into()],
            tmp.path(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(env_out.exit_code, 0);
        assert!(!env_out.stdout.contains("sk-ant-super-secret-host-key"));
        assert!(!env_out.stdout.contains("sk-deepseek-super-secret-host-key"));

        // Output exceeding cap must be truncated while draining completely and preserving exit code
        let cap = 1024;
        let out = run_command_with_timeout_capped(
            "/bin/sh",
            &[
                "-c".into(),
                "head -c 65536 /dev/zero | tr '\\0' 'A'; head -c 65536 /dev/zero | tr '\\0' 'B' >&2; exit 7".into(),
            ],
            tmp.path(),
            Duration::from_secs(10),
            cap,
        )
        .await
        .unwrap();
        assert_eq!(out.exit_code, 7);
        assert!(out.stdout.ends_with(TRUNCATION_MARKER));
        assert!(out.stderr.ends_with(TRUNCATION_MARKER));
        assert_eq!(out.stdout.len(), cap + TRUNCATION_MARKER.len());
        assert_eq!(out.stderr.len(), cap + TRUNCATION_MARKER.len());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_future_kills_process_group_via_guard() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("should_not_exist.txt");
        let pid_file = tmp.path().join("child_group.pid");
        let script = format!(
            "(sleep 2 && echo LEAKED > '{}') & echo $! > '{}'; wait",
            marker.display(),
            pid_file.display()
        );

        let handle = tokio::spawn({
            let cwd = tmp.path().to_path_buf();
            async move {
                let _ = run_command_with_timeout(
                    "/bin/sh",
                    &["-c".into(), script],
                    &cwd,
                    Duration::from_secs(30),
                )
                .await;
            }
        });

        // Wait until grandchild PID file is written
        for _ in 0..40 {
            if pid_file.exists() && fs::read_to_string(&pid_file).is_ok_and(|s| !s.trim().is_empty()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // Cancel the task -> drops run_command_with_timeout -> triggers ProcessGroupGuard::drop
        handle.abort();
        let _ = handle.await;

        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(raw_pid) = fs::read_to_string(&pid_file)
            && let Ok(gpid) = raw_pid.trim().parse::<libc::pid_t>()
        {
            let alive = unsafe { libc::kill(gpid, 0) } == 0;
            assert!(!alive, "grandchild {gpid} must be killed when future is dropped");
        }
        assert!(!marker.exists());
    }
}
