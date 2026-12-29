use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use claudaddy_core::StaticProxyConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, mpsc, watch};
use tracing::{info, warn};

use super::{GatewayStats, ZeroLeakGatewayConfig, ZeroLeakRouter, wait_for_shutdown};

struct HostForwardConnectCmd {
    guest_port: u16,
    to_host: mpsc::Sender<Vec<u8>>,
    from_host: mpsc::Receiver<Vec<u8>>,
}

/// Handle to a running background Unix-socketpair zero-leak gateway task (macOS Virtualization.framework).
pub struct RunningUnixGateway {
    cdp_token: String,
    pub stats: Arc<GatewayStats>,
    pub config: Arc<RwLock<ZeroLeakGatewayConfig>>,
    policy_epoch_tx: Arc<watch::Sender<u64>>,
    /// Maps `guest_port` (e.g. 9222) -> bound host loopback port (`127.0.0.1:<port>`).
    pub forwarded_ports: HashMap<u16, u16>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    forward_handles: Vec<tokio::task::JoinHandle<()>>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl Drop for RunningUnixGateway {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        for h in self.forward_handles.drain(..) {
            h.abort();
        }
        self.join_handle.abort();
    }
}

impl RunningUnixGateway {
    /// Spawn a zero-leak gateway attached to the host side of a Unix `SOCK_DGRAM` socketpair,
    /// including any configured Host -> Guest TCP port forwards (such as VM Chromium CDP 9222).
    pub async fn spawn_on_datagram(
        host_sock: std::os::unix::net::UnixDatagram,
        cfg: ZeroLeakGatewayConfig,
    ) -> std::io::Result<Self> {
        let mut secret = [0u8; 32];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut secret)?;
        let cdp_token = secret
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        host_sock.set_nonblocking(true)?;
        // Enlarge AF_UNIX SOCK_DGRAM buffers on macOS to avoid ENOBUFS during bulk TCP bursts
        {
            use std::os::unix::io::AsRawFd;
            let fd = host_sock.as_raw_fd();
            let buf_sz: libc::c_int = 4 * 1024 * 1024;
            unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&buf_sz as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&buf_sz as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        let async_sock = tokio::net::UnixDatagram::from_std(host_sock)?;

        let profile_id = cfg.profile_id.clone();
        let forwards_spec = cfg.host_forwards.clone();
        let mut router = ZeroLeakRouter::new(cfg);
        let stats = router.stats();
        let config = router.config_handle();
        let policy_epoch_tx = router.policy_epoch_handle();
        let shutdown_tx = router.shutdown_handle();
        let mut policy_rx = policy_epoch_tx.subscribe();

        let (fwd_cmd_tx, mut fwd_cmd_rx) = mpsc::channel::<HostForwardConnectCmd>(64);
        let mut forwarded_ports = HashMap::new();
        let mut forward_handles: Vec<tokio::task::JoinHandle<()>> = Vec::new();

        for spec in forwards_spec {
            let listener = match TcpListener::bind(("127.0.0.1", spec.host_port)).await {
                Ok(l) => l,
                Err(e) => {
                    let _ = shutdown_tx.send(true);
                    for h in forward_handles.drain(..) {
                        h.abort();
                    }
                    return Err(e);
                }
            };
            let bound_port = match listener.local_addr() {
                Ok(addr) => addr.port(),
                Err(e) => {
                    let _ = shutdown_tx.send(true);
                    for h in forward_handles.drain(..) {
                        h.abort();
                    }
                    return Err(e);
                }
            };
            forwarded_ports.insert(spec.guest_port, bound_port);
            info!(
                profile = %profile_id,
                host_port = bound_port,
                guest_port = spec.guest_port,
                "bound host-to-guest zero-leak TCP forward"
            );

            let cmd_tx = fwd_cmd_tx.clone();
            let guest_port = spec.guest_port;
            let token = Arc::new(cdp_token.clone());
            let pending = Arc::new(tokio::sync::Semaphore::new(64));
            let fwd_shutdown_tx = Arc::clone(&shutdown_tx);
            let mut accept_shutdown_rx = shutdown_tx.subscribe();
            let h = tokio::spawn(async move {
                loop {
                    let stream = tokio::select! {
                        biased;
                        _ = wait_for_shutdown(&mut accept_shutdown_rx) => break,
                        res = listener.accept() => {
                            match res {
                                Ok((s, _)) => s,
                                Err(_) => break,
                            }
                        }
                    };
                    let _ = stream.set_nodelay(true);
                    let Ok(permit) = Arc::clone(&pending).try_acquire_owned() else {
                        continue;
                    };
                    let token = Arc::clone(&token);
                    let cmd_tx = cmd_tx.clone();
                    let mut rd_shutdown = fwd_shutdown_tx.subscribe();
                    let mut wr_shutdown = fwd_shutdown_tx.subscribe();
                    tokio::spawn(async move {
                        let mut stream = stream;
                        let initial = if guest_port == 9222 {
                            match tokio::select! {
                                _ = wait_for_shutdown(&mut rd_shutdown) => return,
                                result = tokio::time::timeout(
                                    Duration::from_secs(3),
                                    authenticate_cdp(&mut stream, &token),
                                ) => result,
                            } {
                                Ok(Some(data)) => Some(data),
                                _ => {
                                    let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                                    return;
                                }
                            }
                        } else {
                            None
                        };
                        drop(permit);
                        let (to_host_tx, mut to_host_rx) = mpsc::channel::<Vec<u8>>(64);
                        let (from_host_tx, from_host_rx) = mpsc::channel::<Vec<u8>>(64);

                        if cmd_tx
                            .send(HostForwardConnectCmd {
                                guest_port,
                                to_host: to_host_tx,
                                from_host: from_host_rx,
                            })
                            .await
                            .is_err()
                        {
                            return;
                        }
                        if let Some((bytes, upgrade)) = initial {
                            if from_host_tx.send(bytes).await.is_err() {
                                return;
                            }
                            // Never enter the raw relay unless Chromium actually switches protocols.
                            let upgraded = tokio::select! {
                                _ = wait_for_shutdown(&mut wr_shutdown) => return,
                                result = tokio::time::timeout(Duration::from_secs(15),
                                    forward_cdp_response(&mut stream, &mut to_host_rx, upgrade)) => result,
                            };
                            if !matches!(upgraded, Ok(Some(true))) {
                                return;
                            }
                        }
                        let (mut rd, mut wr) = stream.into_split();
                        let t1 = async move {
                            let mut buf = [0u8; 8192];
                            loop {
                                tokio::select! {
                                    biased;
                                    _ = from_host_tx.closed() => break,
                                    _ = wait_for_shutdown(&mut rd_shutdown) => break,
                                    res = rd.read(&mut buf) => {
                                        match res {
                                            Ok(0) | Err(_) => {
                                                let _ = from_host_tx.send(Vec::new()).await;
                                                break;
                                            }
                                            Ok(n) => {
                                                if from_host_tx.send(buf[..n].to_vec()).await.is_err() {
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        };
                        let t2 = async move {
                            loop {
                                tokio::select! {
                                    biased;
                                    _ = wait_for_shutdown(&mut wr_shutdown) => break,
                                    maybe_data = to_host_rx.recv() => {
                                        match maybe_data {
                                            Some(data) => {
                                                if data.is_empty() || wr.write_all(&data).await.is_err() {
                                                    break;
                                                }
                                            }
                                            None => break,
                                        }
                                    }
                                }
                            }
                            let _ = wr.shutdown().await;
                        };
                        let _ = tokio::join!(t1, t2);
                    });
                }
            });
            forward_handles.push(h);
        }

        let mut shutdown_rx = shutdown_tx.subscribe();
        let join_handle = tokio::spawn(async move {
            info!(profile = %profile_id, "zero-leak L2/L3 gateway task started");
            let mut rx_buf = vec![0u8; 4096];
            let mut tick = tokio::time::interval(Duration::from_millis(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut shutdown_rx) => {
                        break;
                    }
                    Ok(()) = policy_rx.changed() => {
                        for tx_frame in router.poll_and_drain_tx() {
                            let _ = async_sock.send(&tx_frame).await;
                        }
                    }
                    Some(cmd) = fwd_cmd_rx.recv() => {
                        router.open_host_to_guest_tcp(cmd.guest_port, cmd.to_host, cmd.from_host);
                        for tx_frame in router.poll_and_drain_tx() {
                            let _ = async_sock.send(&tx_frame).await;
                        }
                    }
                    recv_res = async_sock.recv(&mut rx_buf) => {
                        match recv_res {
                            Ok(n) if n > 0 => {
                                router.ingest_guest_frame(rx_buf[..n].to_vec());
                                for tx_frame in router.poll_and_drain_tx() {
                                    let _ = async_sock.send(&tx_frame).await;
                                }
                            }
                            Ok(_) => {}
                            Err(e) => {
                                warn!(profile = %profile_id, error = %e, "VM datagram socket closed");
                                break;
                            }
                        }
                    }
                    _ = tick.tick() => {
                        for tx_frame in router.poll_and_drain_tx() {
                            let _ = async_sock.send(&tx_frame).await;
                        }
                    }
                }
            }
            info!(profile = %profile_id, "zero-leak L2/L3 gateway task stopped");
        });

        Ok(Self {
            cdp_token,
            stats,
            config,
            policy_epoch_tx,
            forwarded_ports,
            shutdown_tx,
            forward_handles,
            join_handle,
        })
    }

    pub fn cdp_token(&self) -> &str {
        &self.cdp_token
    }

    pub fn host_port_for_guest(&self, guest_port: u16) -> Option<u16> {
        self.forwarded_ports.get(&guest_port).copied()
    }

    /// Hot-update the running VM gateway's upstream proxy / Kill Switch policy with zero VM restart.
    /// When policy changes (e.g. locking the network or switching proxy), bumps the policy epoch
    /// so all active external VM relays created under the previous policy are terminated immediately.
    pub async fn update_static_proxy(&self, static_proxy: StaticProxyConfig) {
        let changed = {
            let mut guard = self.config.write().await;
            let prev = &guard.static_proxy;
            let diff = prev.enabled != static_proxy.enabled
                || prev.kill_switch != static_proxy.kill_switch
                || prev.raw_spec != static_proxy.raw_spec;
            guard.static_proxy = static_proxy;
            diff
        };
        if changed {
            self.policy_epoch_tx
                .send_modify(|e| *e = e.saturating_add(1));
        }
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        for h in self.forward_handles.drain(..) {
            h.abort();
        }
        let _ = (&mut self.join_handle).await;
    }
}

// Authenticate HTTP and WebSocket upgrades before allocating a guest connection.
// Never forward the host-only credential to Chromium or to an older guest bridge.
async fn authenticate_cdp(
    stream: &mut tokio::net::TcpStream,
    token: &str,
) -> Option<(Vec<u8>, bool)> {
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 || data.len() + n > 32768 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if data.windows(4).any(|w| w == b"\r\n\r\n") {
            return parse_cdp_request(&data, token);
        }
    }
}

pub(super) fn parse_cdp_request(data: &[u8], token: &str) -> Option<(Vec<u8>, bool)> {
    use subtle::ConstantTimeEq;
    let mut lines = std::str::from_utf8(data.strip_suffix(b"\r\n\r\n")?)
        .ok()?
        .split("\r\n");
    let request = lines.next()?;
    if request.chars().any(char::is_control) || token.is_empty() {
        return None;
    }
    let mut clean = request.to_owned();
    let (mut authenticated, mut connection_upgrade, mut websocket) = (false, false, false);
    for line in lines {
        let (key, value) = line.split_once(':')?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || value.chars().any(|c| c.is_control() && c != '\t')
        {
            return None;
        }
        let value = value.trim_matches([' ', '\t']);
        match key.to_ascii_lowercase().as_str() {
            "x-claudaddy-cdp" => {
                if authenticated || !bool::from(value.as_bytes().ct_eq(token.as_bytes())) {
                    return None;
                }
                authenticated = true;
            }
            "connection" => {
                connection_upgrade |= value
                    .split(',')
                    .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
            }
            "keep-alive" | "proxy-connection" => (),
            "upgrade" => {
                if websocket || !value.eq_ignore_ascii_case("websocket") {
                    return None;
                }
                websocket = true;
            }
            // CDP discovery and tab management have no request body.
            "transfer-encoding" => return None,
            "content-length" if value != "0" => return None,
            _ => {
                clean.push_str("\r\n");
                clean.push_str(line);
            }
        }
    }
    if !authenticated {
        return None;
    }
    let upgrade = websocket && connection_upgrade;
    clean.push_str(if upgrade {
        "\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    } else {
        "\r\nConnection: close\r\n\r\n"
    });
    Some((clean.into_bytes(), upgrade))
}

// Keep the Guest write channel alive until the response arrives. Older Guest
// bridges tear down both directions on FIN. Never read a second HTTP request.
async fn forward_cdp_response(
    stream: &mut tokio::net::TcpStream,
    rx: &mut mpsc::Receiver<Vec<u8>>,
    upgrade: bool,
) -> Option<bool> {
    let mut buf = Vec::new();
    let end = loop {
        buf.extend(rx.recv().await?);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if buf.len() > 65536 {
            return None;
        }
    };
    let mut lines = std::str::from_utf8(&buf[..end]).ok()?.split("\r\n");
    let status = lines.next()?;
    if upgrade && status.split_ascii_whitespace().nth(1) == Some("101") {
        stream.write_all(&buf).await.ok()?;
        return Some(true);
    }
    let mut head = status.to_owned();
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        match key.to_ascii_lowercase().as_str() {
            "connection" | "keep-alive" | "proxy-connection" => continue,
            "content-length" => length = Some(value.trim().parse::<usize>().ok()?),
            "transfer-encoding" => chunked = true,
            _ => (),
        }
        head.push_str("\r\n");
        head.push_str(line);
    }
    head.push_str("\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await.ok()?;
    let mut remaining = if chunked {
        usize::MAX
    } else {
        length.unwrap_or(usize::MAX)
    };
    let mut part = &buf[end + 4..];
    let mut next;
    loop {
        let count = remaining.min(part.len());
        stream.write_all(&part[..count]).await.ok()?;
        remaining -= count;
        if remaining == 0 {
            break;
        }
        next = rx.recv().await?;
        part = &next;
    }
    Some(false)
}
