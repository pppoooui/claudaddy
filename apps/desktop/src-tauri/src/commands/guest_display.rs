fn desktop_route_allowed(state: &AppState, profile: &claudaddy_core::ProfileConfig) -> bool {
    let route = &profile.static_proxy;
    (route.enabled && route.kill_switch)
        || (!route.enabled
            && !route.kill_switch
            && state
                .store
                .paths()
                .profile_vm_dir(&profile.id)
                .join("desktop-direct-approved")
                .is_file())
}

#[tauri::command]
async fn guest_display(
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    project: String,
) -> Result<(String, String), String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let label = window.label();
    let expected_desktop = format!("desktop-{profile_id}");
    if label != "main" && !label.starts_with("workspace-") && label != expected_desktop {
        return Err(format!("当前窗口 ({label}) 无权启动此虚拟机的访客桌面"));
    }

    let profile = state
        .store
        .load_profile(&profile_id)
        .map_err(|e| e.to_string())?;
    if !desktop_route_allowed(&state, &profile) {
        return Err("请先为此 VM 启用独立代理和断线阻断，再打开官方 Code。".into());
    }
    let mounts = profile.vm.resolved_project_mounts();
    let folder = mounts
        .iter()
        .find(|m| m.host_path == project)
        .ok_or("请选择授权项目目录")?
        .guest_path
        .clone();
    if state
        .vm_backend
        .host_agent_endpoint(&profile_id)
        .await
        .is_none()
    {
        start_profile_vm_inner(app, &state, profile_id.clone()).await?;
    }
    let active = state.vm_backend.active_mounts(&profile_id).await;
    if active.is_none() || mounts_pending_restart(active.as_deref(), &mounts) {
        return Err("目录授权变化，请重启 VM".into());
    }
    {
        let _guard = state.lock_proxy(&profile_id).await;
        let latest = state
            .store
            .load_profile(&profile_id)
            .map_err(|e| e.to_string())?;
        if !desktop_route_allowed(&state, &latest) {
            return Err("网络配置已改变，请重新打开".into());
        }
        let runtime = state.resolve_runtime_profile(latest).await?;
        state
            .vm_backend
            .update_static_proxy(&profile_id, runtime.static_proxy)
            .await;
    }
    let endpoint = state
        .vm_backend
        .host_agent_endpoint(&profile_id)
        .await
        .ok_or("VM 未就绪")?;
    let vm_dir = state.store.paths().profile_vm_dir(&profile_id);
    let ssh_dir = vm_dir.join("ssh");
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let script = tmp.path().join("ssh.py");
    let guest = tmp.path().join("guest.sh");
    std::fs::write(&script, include_str!("../official.py")).map_err(|e| e.to_string())?;
    std::fs::write(&guest, include_str!("../desktop-guest.sh")).map_err(|e| e.to_string())?;
    let alias = format!(
        "cd-{}",
        profile_id
            .bytes()
            .map(|x| format!("{x:02x}"))
            .collect::<String>()
    );
    let mut child = tokio::process::Command::new("/usr/bin/python3")
        .arg(&script)
        .arg(&alias)
        .arg(&ssh_dir)
        .arg(&folder)
        .arg(&guest)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = serde_json::to_vec(&endpoint).map_err(|e| e.to_string())?;
        stdin.write_all(&payload).await.map_err(|e| e.to_string())?;
    }
    let result = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !result.status.success() {
        let errors = String::from_utf8_lossy(&result.stderr);
        return Err(format!(
            "访客桌面启动失败。{}",
            errors
                .lines()
                .rev()
                .filter(|l| !l.starts_with("Command '['"))
                .take(4)
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let url = format!(
        "ws://{}{}",
        listener.local_addr().map_err(|e| e.to_string())?,
        path
    );

    // Mark official-display ONLY after guest desktop startup & local listener succeed.
    std::fs::create_dir_all(&vm_dir).map_err(|e| e.to_string())?;
    std::fs::write(vm_dir.join("official-display"), b"").map_err(|e| e.to_string())?;

    let ssh_config = ssh_dir.join("config");
    let handle = tokio::spawn(async move {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::AsyncReadExt;
        use tokio_tungstenite::tungstenite::{
            Message,
            handshake::server::{Request, Response},
        };
        let connect = async {
            loop {
                let (socket, _) = listener.accept().await.ok()?;
                let handshake =
                    tokio_tungstenite::accept_hdr_async(socket, |req: &Request, res: Response| {
                        if req.uri().path() == path {
                            Ok(res)
                        } else {
                            Err(tokio_tungstenite::tungstenite::http::Response::builder()
                                .status(403)
                                .body(None)
                                .unwrap())
                        }
                    });
                if let Ok(Ok(ws)) = tokio::time::timeout(Duration::from_secs(3), handshake).await {
                    return Some(ws);
                }
            }
        };
        let Ok(Some(ws)) = tokio::time::timeout(Duration::from_secs(60), connect).await else {
            return;
        };
        drop(listener);
        let Ok(mut ssh) = tokio::process::Command::new("/usr/bin/ssh")
            .arg("-F")
            .arg(&ssh_config)
            .args([
                "-oBatchMode=yes",
                &alias,
                "exec socat STDIO UNIX-CONNECT:/run/cdviewer/rfb",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        else {
            return;
        };
        let (mut sink, mut stream) = ws.split();
        let Some(mut input) = ssh.stdin.take() else {
            return;
        };
        let Some(mut output) = ssh.stdout.take() else {
            return;
        };
        let mut buffer = vec![0u8; 65536];
        loop {
            tokio::select! {
                ws_msg = stream.next() => {
                    match ws_msg {
                        Some(Ok(Message::Binary(data))) => {
                            if input.write_all(&data).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Ping(payload))) => {
                            if sink.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Pong(_)))
                        | Some(Ok(Message::Text(_)))
                        | Some(Ok(Message::Frame(_))) => {
                            continue;
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                            break;
                        }
                    }
                }
                read_res = output.read(&mut buffer) => {
                    match read_res {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sink.send(Message::binary(buffer[..n].to_vec())).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    });

    {
        let mut tasks = state.guest_display_tasks.lock().await;
        if let Some(old) = tasks.insert(profile_id, handle) {
            old.abort();
        }
    }

    Ok((url, folder))
}
