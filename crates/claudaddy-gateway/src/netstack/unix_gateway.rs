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
                        break;
                    }

                    let mut rd_shutdown = fwd_shutdown_tx.subscribe();
                    let mut wr_shutdown = fwd_shutdown_tx.subscribe();
                    tokio::spawn(async move {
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
            stats,
            config,
            policy_epoch_tx,
            forwarded_ports,
            shutdown_tx,
            forward_handles,
            join_handle,
        })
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
            self.policy_epoch_tx.send_modify(|e| *e = e.saturating_add(1));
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
