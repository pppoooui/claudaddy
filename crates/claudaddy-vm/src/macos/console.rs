#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use claudaddy_core::Utf8StreamDecoder;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::{Mutex, broadcast, mpsc};
use tracing::{info, warn};

pub(crate) struct ConsoleChannels {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub out: broadcast::Sender<String>,
    pub scrollback: Arc<Mutex<String>>,
}

/// Wire a running `claudaddy-vz-helper` child process's stdin/stdout/stderr to the
/// VM's Virtio serial console channels & bounded UTF-8 scrollback buffer.
pub(crate) fn attach_console_pumps(child: &mut Child, profile_id: String) -> ConsoleChannels {
    let (console_tx, mut console_rx) = mpsc::channel::<Vec<u8>>(128);
    let (console_out, _) = broadcast::channel::<String>(512);
    let console_scrollback = Arc::new(Mutex::new(String::new()));

    if let Some(mut child_stdin) = child.stdin.take() {
        tokio::spawn(async move {
            while let Some(data) = console_rx.recv().await {
                if child_stdin.write_all(&data).await.is_err() {
                    break;
                }
                let _ = child_stdin.flush().await;
            }
        });
    }

    if let Some(mut child_stdout) = child.stdout.take() {
        let out_tx = console_out.clone();
        let scroll = Arc::clone(&console_scrollback);
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            let mut decoder = Utf8StreamDecoder::new();
            loop {
                match child_stdout.read(&mut buf).await {
                    Ok(0) | Err(_) => {
                        let tail = decoder.finish();
                        if !tail.is_empty() {
                            let _ = out_tx.send(tail);
                        }
                        break;
                    }
                    Ok(n) => {
                        let text = decoder.push(&buf[..n]);
                        if text.is_empty() {
                            continue;
                        }
                        {
                            let mut s = scroll.lock().await;
                            s.push_str(&text);
                            if s.len() > 65536 {
                                let cut = s.len() - 49152;
                                let safe_cut = s.ceil_char_boundary(cut);
                                s.drain(..safe_cut);
                            }
                            let _ = out_tx.send(text);
                        }
                    }
                }
            }
        });
    }

    if let Some(mut child_stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok(n) = child_stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let line = String::from_utf8_lossy(&buf[..n]);
                info!(profile = %profile_id, helper_stderr = %line.trim());
            }
        });
    }

    ConsoleChannels {
        tx: console_tx,
        out: console_out,
        scrollback: console_scrollback,
    }
}

/// Lightweight self-healing boot watchdog: if guest agent port isn't accepting HTTP
/// within 5s, trigger `claudaddy-guest.service` recovery without touching healthy boots.
pub(crate) fn spawn_boot_watchdog(
    agent_port: u16,
    console_tx: mpsc::Sender<Vec<u8>>,
    agent_token: String,
    profile_id: String,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(3))
            .build()
            .ok();
        for delay_secs in [5u64, 6u64] {
            tokio::time::sleep(Duration::from_secs(delay_secs)).await;
            if let Some(c) = &client
                && let Ok(resp) = c
                    .get(format!("http://127.0.0.1:{agent_port}/v1/status"))
                    .bearer_auth(&agent_token)
                    .send()
                    .await
                && resp.status().is_success()
            {
                return;
            }
            warn!(
                profile = %profile_id,
                "guest agent still unreachable after boot; triggering claudaddy-guest.service self-heal"
            );
            let heal_cmd = b"\nmount -o remount,rw / 2>/dev/null || true; systemctl is-active --quiet claudaddy-guest.service || systemctl restart claudaddy-guest.service >/dev/null 2>&1\n";
            if console_tx.send(heal_cmd.to_vec()).await.is_err() {
                return;
            }
        }
    })
}

/// Configure `AF_UNIX` `SOCK_DGRAM` socket buffers to 4 MiB to avoid `ENOBUFS` bursts.
/// Keeps `FD_CLOEXEC` intact in the parent process so unrelated child processes never inherit
/// this raw L2 Ethernet socket; call `clear_cloexec_in_pre_exec` inside `Command::pre_exec`.
pub(crate) fn prepare_net_socket_buffers(guest_fd: i32) {
    unsafe {
        let buf_sz: libc::c_int = 4 * 1024 * 1024;
        libc::setsockopt(
            guest_fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&buf_sz as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        libc::setsockopt(
            guest_fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&buf_sz as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

/// Clear `FD_CLOEXEC` on `guest_fd` inside a child `pre_exec` hook (after `fork`, immediately
/// before `exec`) so only the spawned `claudaddy-vz-helper` inherits the L2 network socket.
pub(crate) unsafe fn clear_cloexec_in_pre_exec(guest_fd: i32) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(guest_fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(guest_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
