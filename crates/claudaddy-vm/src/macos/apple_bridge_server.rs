#![cfg(unix)]

use std::fs::{self, DirBuilder};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use claudaddy_bridge::{AppleHostBridge, BridgePolicy};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::backend::{MountSpec, VmError, VmResult};

const MAX_CONCURRENT_BRIDGE_CONNS: usize = 16;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINES: usize = 32;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_UNIX_SOCKET_PATH_LEN: usize = 103;

/// Handle owning a running per-VM Apple Host Bridge Unix socket server.
/// Dropping or stopping the handle cancels all active connections/builds and removes the socket.
pub(crate) struct AppleBridgeHandle {
    policy: Arc<RwLock<BridgePolicy>>,
    socket_path: PathBuf,
    shutdown_tx: watch::Sender<bool>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl AppleBridgeHandle {
    pub(crate) fn update_mounts(&self, mounts: &[MountSpec]) {
        *self.policy.write().unwrap_or_else(|e| e.into_inner()) = mount_policy(mounts);
    }

    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub(crate) fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
        self.accept_task.abort();
    }
}

impl Drop for AppleBridgeHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.accept_task.abort();
        let _ = fs::remove_file(&self.socket_path);
    }
}

/// Compute a guaranteed-short (`<= 103` bytes, safely under macOS `SUN_LEN = 104`) Unix socket
/// path inside a per-UID `0o700` directory `/tmp/cd-<uid>/ab-<16hex>.sock`.
pub(crate) fn compute_short_bridge_socket_path(
    data_dir: &Path,
    profile_id: &str,
) -> VmResult<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    let parent = PathBuf::from(format!("/tmp/cd-{uid}"));
    ensure_secure_socket_dir(&parent, uid)?;

    let mut hasher = Sha256::new();
    hasher.update(b"claudaddy-apple-bridge-sock-v1:");
    hasher.update(profile_id.as_bytes());
    hasher.update(b":");
    hasher.update(data_dir.as_os_str().as_encoded_bytes());
    let digest = hasher.finalize();
    let short_hex = hex::encode(&digest[..8]);

    let sock_path = parent.join(format!("ab-{short_hex}.sock"));
    if sock_path.as_os_str().len() > MAX_UNIX_SOCKET_PATH_LEN {
        return Err(VmError::Runtime(format!(
            "Apple Host Bridge socket path exceeds {MAX_UNIX_SOCKET_PATH_LEN} bytes: {}",
            sock_path.display()
        )));
    }
    Ok(sock_path)
}

fn ensure_secure_socket_dir(dir: &Path, expected_uid: u32) -> VmResult<()> {
    match fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            builder.mode(0o700);
            if let Err(create_err) = builder.create(dir)
                && create_err.kind() != ErrorKind::AlreadyExists
            {
                return Err(VmError::Runtime(format!(
                    "failed to create Apple Host Bridge socket dir {}: {create_err}",
                    dir.display()
                )));
            }
        }
        Err(e) => {
            return Err(VmError::Runtime(format!(
                "failed to stat Apple Host Bridge socket dir {}: {e}",
                dir.display()
            )));
        }
    }

    let meta = fs::symlink_metadata(dir).map_err(|e| {
        VmError::Runtime(format!(
            "failed to verify Apple Host Bridge socket dir {}: {e}",
            dir.display()
        ))
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(VmError::Runtime(format!(
            "Apple Host Bridge socket dir {} must be a real directory (not a symlink)",
            dir.display()
        )));
    }
    if meta.uid() != expected_uid {
        return Err(VmError::Runtime(format!(
            "Apple Host Bridge socket dir {} is owned by uid {}, expected {expected_uid}",
            dir.display(),
            meta.uid()
        )));
    }
    if (meta.mode() & 0o777) != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| {
            VmError::Runtime(format!(
                "failed to set 0700 permissions on {}: {e}",
                dir.display()
            ))
        })?;
    }
    Ok(())
}

/// Spawn a per-VM host Unix domain socket listener that bridges guest vsock port 5050 MCP
/// JSON-RPC 2.0 requests (forwarded by `claudaddy-vz-helper`) into `AppleHostBridge`.
pub(crate) fn spawn_apple_bridge_server(
    socket_path: &Path,
    profile_id: String,
    mounts: &[MountSpec],
) -> VmResult<AppleBridgeHandle> {
    if socket_path.as_os_str().len() > MAX_UNIX_SOCKET_PATH_LEN {
        return Err(VmError::Runtime(format!(
            "Apple Host Bridge socket path exceeds {MAX_UNIX_SOCKET_PATH_LEN} bytes: {}",
            socket_path.display()
        )));
    }
    if socket_path.exists() {
        let _ = fs::remove_file(socket_path);
    }
    if let Some(parent) = socket_path.parent() {
        let uid = unsafe { libc::geteuid() };
        ensure_secure_socket_dir(parent, uid)?;
    }

    let listener = UnixListener::bind(socket_path).map_err(|e| {
        VmError::Runtime(format!(
            "failed to bind Apple Host Bridge socket {}: {e}",
            socket_path.display()
        ))
    })?;
    let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));

    let policy = Arc::new(RwLock::new(mount_policy(mounts)));
    let bridge = Arc::clone(&policy);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_BRIDGE_CONNS));

    let accept_task = tokio::spawn(async move {
        let mut conn_tasks: JoinSet<()> = JoinSet::new();

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                Some(_) = conn_tasks.join_next(), if !conn_tasks.is_empty() => {}
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _)) => {
                            let Ok(permit) = Arc::clone(&semaphore).try_acquire_owned() else {
                                warn!(profile = %profile_id, "Apple bridge rejected connection: max concurrency ({MAX_CONCURRENT_BRIDGE_CONNS}) reached");
                                drop(stream);
                                continue;
                            };
                            let bridge = Arc::clone(&bridge);
                            let pid = profile_id.clone();
                            let mut conn_shutdown = shutdown_rx.clone();
                            conn_tasks.spawn(async move {
                                let _permit = permit;
                                tokio::select! {
                                    _ = conn_shutdown.wait_for(|&stopped| stopped) => {
                                        debug!(profile = %pid, "Apple bridge connection cancelled on shutdown");
                                    }
                                    res = handle_bridge_connection(stream, bridge) => {
                                        if let Err(e) = res {
                                            debug!(profile = %pid, error = %e, "Apple bridge vsock connection closed");
                                        }
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            warn!(profile = %profile_id, error = %e, "Apple bridge socket accept failed");
                            break;
                        }
                    }
                }
            }
        }

        conn_tasks.abort_all();
        while conn_tasks.join_next().await.is_some() {}
    });

    Ok(AppleBridgeHandle {
        policy,
        socket_path: socket_path.to_path_buf(),
        shutdown_tx,
        accept_task,
    })
}

/// Read a single newline-terminated line with a strict upper bound so a malicious peer
/// sending an infinite line without `\n` cannot OOM the host process.
async fn read_bounded_line(
    reader: &mut BufReader<OwnedReadHalf>,
    max_len: usize,
) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_len {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "bridge frame line exceeds maximum length",
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len() + available.len() > max_len {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "bridge frame line exceeds maximum length",
            ));
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
}

/// Serve both newline-delimited JSON-RPC (MCP stdio 2024-11-05+) and `Content-Length` framed
/// JSON-RPC requests over one guest vsock stream.
async fn handle_bridge_connection(
    stream: UnixStream,
    bridge: Arc<RwLock<BridgePolicy>>,
) -> io::Result<()> {
    let (rd, mut wr) = stream.into_split();
    let mut reader = BufReader::new(rd);

    loop {
        // Peek the first non-whitespace byte so JSON-RPC NDJSON frames can carry larger payloads
        // while header lines remain strictly capped at 8 KiB.
        let first_limit = {
            let peek = reader.fill_buf().await?;
            if peek.is_empty() {
                break;
            }
            if peek
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .is_some_and(|&b| b == b'{')
            {
                MAX_BODY_BYTES
            } else {
                MAX_HEADER_LINE_BYTES
            }
        };

        let first_line = match read_bounded_line(&mut reader, first_limit).await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "frame line exceeds maximum allowed size" }
                });
                let _ = write_rpc_response(&mut wr, &err_resp, false).await;
                return Ok(());
            }
            Err(e) => return Err(e),
        };

        let trimmed = first_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let (payload_str, use_content_length) = if trimmed.starts_with('{') {
            (trimmed.to_string(), false)
        } else {
            // Header-framed LSP / MCP `Content-Length` message: strictly validate all headers
            // and close the connection immediately on any framing violation to avoid stream desync.
            let mut content_length: Option<usize> = None;
            let mut header_count = 0usize;
            let mut current_header = trimmed.to_string();

            loop {
                header_count += 1;
                if header_count > MAX_HEADER_LINES {
                    let err_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "too many frame headers" }
                    });
                    let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                    return Ok(());
                }

                let Some((name, val)) = current_header.split_once(':') else {
                    let err_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "malformed frame header" }
                    });
                    let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                    return Ok(());
                };
                if name.trim().eq_ignore_ascii_case("content-length") {
                    match val.trim().parse::<usize>() {
                        Ok(parsed) if content_length.is_none() => content_length = Some(parsed),
                        _ => {
                            let err_resp = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": Value::Null,
                                "error": { "code": -32600, "message": "invalid Content-Length header" }
                            });
                            let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                            return Ok(());
                        }
                    }
                }

                match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES).await {
                    Ok(Some(hdr)) => {
                        let h = hdr.trim();
                        if h.is_empty() {
                            break;
                        }
                        current_header = h.to_string();
                    }
                    Ok(None) => return Ok(()),
                    Err(e) if e.kind() == ErrorKind::InvalidData => {
                        let err_resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": Value::Null,
                            "error": { "code": -32600, "message": "header line exceeds 8 KiB limit" }
                        });
                        let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                }
            }

            let Some(len) = content_length else {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "missing Content-Length header" }
                });
                let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                return Ok(());
            };
            if len == 0 || len > MAX_BODY_BYTES {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": format!("Content-Length {len} out of allowed bounds (1..={MAX_BODY_BYTES})") }
                });
                let _ = write_rpc_response(&mut wr, &err_resp, true).await;
                return Ok(());
            }

            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).await?;
            (String::from_utf8_lossy(&body).into_owned(), true)
        };

        let req: Value = match serde_json::from_str(&payload_str) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                write_rpc_response(&mut wr, &err_resp, use_content_length).await?;
                continue;
            }
        };

        // JSON-RPC notifications (no `id` field, e.g. `notifications/initialized`) require no response.
        if req.get("id").is_none() {
            continue;
        }

        // Re-read on every RPC, including connections opened before revocation.
        let current = bridge.read().unwrap_or_else(|e| e.into_inner()).clone();
        let resp = AppleHostBridge::new(current).handle_mcp_jsonrpc(&req).await;
        write_rpc_response(&mut wr, &resp, use_content_length).await?;
    }

    Ok(())
}

async fn write_rpc_response(
    wr: &mut tokio::net::unix::OwnedWriteHalf,
    resp: &Value,
    use_content_length: bool,
) -> io::Result<()> {
    let encoded = serde_json::to_string(resp).unwrap_or_else(|_| "{}".to_string());
    if use_content_length {
        let frame = format!("Content-Length: {}\r\n\r\n{}", encoded.len(), encoded);
        wr.write_all(frame.as_bytes()).await?;
    } else {
        wr.write_all(encoded.as_bytes()).await?;
        wr.write_all(b"\n").await?;
    }
    wr.flush().await
}

fn mount_policy(mounts: &[MountSpec]) -> BridgePolicy {
    // Exclude read-only mounts so Apple Host Bridge tools can only operate in writable project dirs.
    let rw_mounts: Vec<&MountSpec> = mounts.iter().filter(|m| !m.read_only).collect();
    BridgePolicy {
        enabled: true,
        authorized_dirs: rw_mounts.iter().map(|m| m.host_path.clone()).collect(),
        guest_to_host_mounts: rw_mounts
            .iter()
            .map(|m| (m.guest_mount_point.clone(), m.host_path.clone()))
            .collect(),
        timeout_secs: 300,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[tokio::test]
    async fn update_mounts_revokes_bridge_path_without_restarting_listener() {
        let tmp = TempDir::new().unwrap();
        let workspace = tmp.path().join("project");
        fs::create_dir(&workspace).unwrap();
        let path = compute_short_bridge_socket_path(tmp.path(), "policy").unwrap();
        let handle = spawn_apple_bridge_server(&path, "policy".into(), &[]).unwrap();
        let mut grant = MountSpec {
            host_path: workspace, guest_tag: "project".into(),
            guest_mount_point: "/workspace/project".into(), read_only: false,
        };
        let allowed = || AppleHostBridge::new(handle.policy.read().unwrap().clone())
            .validate_authorized_path(Path::new("/workspace/project")).is_ok();
        assert!(!allowed());
        handle.update_mounts(std::slice::from_ref(&grant));
        assert!(allowed());
        handle.update_mounts(&[]);
        assert!(!allowed());
        grant.read_only = true;
        handle.update_mounts(&[grant]);
        assert!(!allowed());
    }

    #[test]
    fn short_bridge_socket_path_stays_under_macos_sun_len_limit_for_max_profile_id() {
        let long_data_dir = PathBuf::from(
            "/Users/very-long-macos-username/Library/Application Support/com.claudaddy.ClauDaddy",
        );
        let max_profile_id = "a".repeat(48);
        let sock_path = compute_short_bridge_socket_path(&long_data_dir, &max_profile_id).unwrap();
        assert!(
            sock_path.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_LEN,
            "socket path {} exceeded {MAX_UNIX_SOCKET_PATH_LEN} bytes (len={})",
            sock_path.display(),
            sock_path.as_os_str().len()
        );
        let parent = sock_path.parent().unwrap();
        let meta = fs::symlink_metadata(parent).unwrap();
        assert!(meta.file_type().is_dir() && !meta.file_type().is_symlink());
        assert_eq!(meta.mode() & 0o777, 0o700);
    }

    #[tokio::test]
    async fn apple_bridge_unix_socket_handles_mcp_roundtrip_and_guest_path_mapping() {
        let tmp = TempDir::new().unwrap();
        let workspace = tmp.path().join("proj");
        let readonly_ws = tmp.path().join("ro-proj");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&readonly_ws).unwrap();
        let sock_path = compute_short_bridge_socket_path(tmp.path(), "test-vm-roundtrip").unwrap();

        let mounts = vec![
            MountSpec {
                host_path: workspace.clone(),
                guest_tag: "proj".into(),
                guest_mount_point: "/workspace/proj".into(),
                read_only: false,
            },
            MountSpec {
                host_path: readonly_ws.clone(),
                guest_tag: "ro-proj".into(),
                guest_mount_point: "/workspace/ro-proj".into(),
                read_only: true,
            },
        ];
        let handle = spawn_apple_bridge_server(&sock_path, "test-vm".into(), &mounts).unwrap();

        let stream = UnixStream::connect(&sock_path).await.unwrap();
        let (rd, mut wr) = stream.into_split();
        let mut reader = BufReader::new(rd);

        // 1. initialize
        let init_req = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
        wr.write_all(format!("{init_req}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let init_resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(init_resp["id"], 1);
        assert_eq!(
            init_resp["result"]["serverInfo"]["name"],
            "claudaddy-apple-bridge"
        );

        // 2. tools/list
        line.clear();
        let list_req = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        wr.write_all(format!("{list_req}\n").as_bytes())
            .await
            .unwrap();
        reader.read_line(&mut line).await.unwrap();
        let list_resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 3);

        // 3. Read-only mount MUST be excluded from Apple Host Bridge authorized dirs
        line.clear();
        let ro_req = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "apple_swift",
                "arguments": { "working_dir": "/workspace/ro-proj", "args": ["--version"] }
            }
        });
        wr.write_all(format!("{ro_req}\n").as_bytes())
            .await
            .unwrap();
        reader.read_line(&mut line).await.unwrap();
        let ro_resp: Value = serde_json::from_str(&line).unwrap();
        assert!(
            ro_resp.get("error").is_some(),
            "read-only mount must be rejected"
        );

        // 4. `apple_swift --version` using writable guest `/workspace/proj` path on macOS
        #[cfg(target_os = "macos")]
        {
            line.clear();
            let call_req = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "apple_swift",
                    "arguments": { "working_dir": "/workspace/proj", "args": ["--version"] }
                }
            });
            wr.write_all(format!("{call_req}\n").as_bytes())
                .await
                .unwrap();
            reader.read_line(&mut line).await.unwrap();
            let call_resp: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(call_resp["id"], 3);
            assert_eq!(call_resp["result"]["isError"], false);
            assert!(
                call_resp["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Swift")
            );
        }

        handle.update_mounts(&[]);
        let mut revoked = ro_req;
        revoked["params"]["arguments"]["working_dir"] = json!("/workspace/proj");
        line.clear();
        wr.write_all(format!("{revoked}\n").as_bytes())
            .await
            .unwrap();
        reader.read_line(&mut line).await.unwrap();
        assert!(
            serde_json::from_str::<Value>(&line)
                .unwrap()
                .get("error")
                .is_some()
        );

        // 5. Oversized Content-Length returns JSON-RPC error and closes the connection immediately
        let mut bad_stream = UnixStream::connect(&sock_path).await.unwrap();
        bad_stream
            .write_all(b"Content-Length: 999999999\r\n\r\nignored")
            .await
            .unwrap();
        let mut resp_buf = Vec::new();
        bad_stream.read_to_end(&mut resp_buf).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp_buf);
        assert!(resp_str.contains("Content-Length") && resp_str.contains("-32600"));

        // Dropping handle cleans up socket file
        drop(handle);
        assert!(!sock_path.exists());
    }
}
