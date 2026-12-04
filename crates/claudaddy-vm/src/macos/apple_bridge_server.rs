#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use claudaddy_bridge::{AppleHostBridge, BridgePolicy};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::{debug, warn};

use crate::backend::{MountSpec, VmError, VmResult};

/// Spawn a per-VM host Unix domain socket listener that bridges guest vsock port 5050 MCP
/// JSON-RPC 2.0 requests (forwarded by `claudaddy-vz-helper`) into `AppleHostBridge`.
pub(crate) fn spawn_apple_bridge_server(
    socket_path: &Path,
    profile_id: String,
    mounts: &[MountSpec],
) -> VmResult<tokio::task::JoinHandle<()>> {
    if socket_path.exists() {
        let _ = fs::remove_file(socket_path);
    }
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| VmError::Runtime(e.to_string()))?;
    }

    let listener = UnixListener::bind(socket_path).map_err(|e| {
        VmError::Runtime(format!(
            "failed to bind Apple Host Bridge socket {}: {e}",
            socket_path.display()
        ))
    })?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));
    }

    let policy = BridgePolicy {
        enabled: true,
        authorized_dirs: mounts.iter().map(|m| m.host_path.clone()).collect(),
        guest_to_host_mounts: mounts
            .iter()
            .map(|m| (m.guest_mount_point.clone(), m.host_path.clone()))
            .collect(),
        timeout_secs: 300,
    };
    let bridge = Arc::new(AppleHostBridge::new(policy));

    let handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let bridge = Arc::clone(&bridge);
                    let pid = profile_id.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_bridge_connection(stream, bridge).await {
                            debug!(profile = %pid, error = %e, "Apple bridge vsock connection closed");
                        }
                    });
                }
                Err(e) => {
                    warn!(profile = %profile_id, error = %e, "Apple bridge socket accept failed");
                    break;
                }
            }
        }
    });

    Ok(handle)
}

/// Serve both newline-delimited JSON-RPC (MCP stdio 2024-11-05+) and `Content-Length` framed
/// JSON-RPC requests over one guest vsock stream.
async fn handle_bridge_connection(
    stream: UnixStream,
    bridge: Arc<AppleHostBridge>,
) -> std::io::Result<()> {
    let (rd, mut wr) = stream.into_split();
    let mut reader = BufReader::new(rd);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let (payload_str, use_content_length) =
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                let len: usize = rest.trim().parse().unwrap_or(0);
                // Consume remaining headers until blank line
                loop {
                    let mut hdr = String::new();
                    let hn = reader.read_line(&mut hdr).await?;
                    if hn == 0 || hdr.trim().is_empty() {
                        break;
                    }
                }
                if len == 0 || len > 8 * 1024 * 1024 {
                    continue;
                }
                let mut body = vec![0u8; len];
                reader.read_exact(&mut body).await?;
                (String::from_utf8_lossy(&body).into_owned(), true)
            } else {
                (trimmed.to_string(), false)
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

        let resp = bridge.handle_mcp_jsonrpc(&req).await;
        write_rpc_response(&mut wr, &resp, use_content_length).await?;
    }

    Ok(())
}

async fn write_rpc_response(
    wr: &mut tokio::net::unix::OwnedWriteHalf,
    resp: &Value,
    use_content_length: bool,
) -> std::io::Result<()> {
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

pub(crate) fn cleanup_bridge_socket(path: Option<&PathBuf>) {
    if let Some(p) = path {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[tokio::test]
    async fn apple_bridge_unix_socket_handles_mcp_roundtrip_and_guest_path_mapping() {
        let tmp = TempDir::new().unwrap();
        let workspace = tmp.path().join("proj");
        fs::create_dir_all(&workspace).unwrap();
        let sock_path = tmp.path().join("apple-bridge.sock");

        let mounts = vec![MountSpec {
            host_path: workspace.clone(),
            guest_tag: "proj".into(),
            guest_mount_point: "/workspace/proj".into(),
            read_only: false,
        }];
        let handle = spawn_apple_bridge_server(&sock_path, "test-vm".into(), &mounts).unwrap();

        let stream = UnixStream::connect(&sock_path).await.unwrap();
        let (rd, mut wr) = stream.into_split();
        let mut reader = BufReader::new(rd);

        // 1. initialize
        let init_req = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
        wr.write_all(format!("{init_req}\n").as_bytes()).await.unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let init_resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(init_resp["id"], 1);
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "claudaddy-apple-bridge");

        // 2. tools/list
        line.clear();
        let list_req = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        wr.write_all(format!("{list_req}\n").as_bytes()).await.unwrap();
        reader.read_line(&mut line).await.unwrap();
        let list_resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 3);

        // 3. Read-only `apple_swift --version` using guest `/workspace/proj` path on macOS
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
            wr.write_all(format!("{call_req}\n").as_bytes()).await.unwrap();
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

        handle.abort();
        cleanup_bridge_socket(Some(&sock_path));
    }
}
