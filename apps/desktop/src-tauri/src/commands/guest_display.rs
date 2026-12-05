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
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    project: String,
) -> Result<(String, String), String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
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
        start_profile_vm(app, state.clone(), profile_id.clone()).await?;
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
        std::fs::write(
            state
                .store
                .paths()
                .profile_vm_dir(&profile_id)
                .join("official-display"),
            b"",
        )
        .map_err(|e| e.to_string())?;
    }
    let endpoint = state
        .vm_backend
        .host_agent_endpoint(&profile_id)
        .await
        .ok_or("VM 未就绪")?;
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
        .arg(script)
        .args([&alias, &folder])
        .arg(guest)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&endpoint).unwrap())
        .await
        .map_err(|e| e.to_string())?;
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
    tokio::spawn(async move {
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
        let mut input = ssh.stdin.take().unwrap();
        let mut output = ssh.stdout.take().unwrap();
        tokio::select! {
        _=async {while let Some(Ok(Message::Binary(data)))=stream.next().await{
        if input.write_all(&data).await.is_err(){break}
        }}=>{},
        _=async {let mut buffer=vec![0;65536];while let Ok(n)=output.read(&mut buffer).await{
        if n==0||sink.send(Message::binary(buffer[..n].to_vec())).await.is_err(){break}
        }}=>{}
        }
    });
    Ok((url, folder))
}
