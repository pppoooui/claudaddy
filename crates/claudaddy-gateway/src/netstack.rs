use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration as StdDuration, Instant as StdInstant};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket as TcpSocket, SocketBuffer as TcpSocketBuffer, State as TcpState};
use smoltcp::time::{Duration as SmolDuration, Instant as SmolInstant};
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, IpAddress, IpCidr, IpProtocol, Ipv4Address,
    Ipv4Packet, UdpPacket,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{RwLock, mpsc, watch};
use tracing::{debug, warn};

use crate::fake_dns::FakeDnsTable;
use crate::tunnel::{TunnelStream, TunnelTarget, dial_tunnel};

mod device;
mod packets;
#[cfg(unix)]
mod unix_gateway;

use device::VirtualEthDevice;
pub use device::{GatewayStats, GatewayStatsSnapshot, HostForwardSpec, ZeroLeakGatewayConfig};
use packets::{build_eth_ipv4_udp_frame, build_minimal_dhcp_reply, peek_tcp_syn};
#[cfg(unix)]
pub use unix_gateway::RunningUnixGateway;

pub const GATEWAY_MAC: [u8; 6] = [0x02, 0xCD, 0x00, 0x00, 0x00, 0x01];
pub const GATEWAY_IP: Ipv4Addr = Ipv4Addr::new(10, 200, 0, 1);
pub const GUEST_IP: Ipv4Addr = Ipv4Addr::new(10, 200, 0, 2);
pub const SUBNET_PREFIX: u8 = 24;

const MAX_TCP_SOCKETS: usize = 256;
const MAX_LISTENING_SOCKETS: usize = 64;
const LISTENING_SOCKET_TTL: StdDuration = StdDuration::from_secs(15);
const TCP_SOCKET_TIMEOUT_SECS: u64 = 60;
const TCP_SOCKET_KEEPALIVE_SECS: u64 = 20;

enum TcpBridge {
    /// Waiting for guest-initiated TCP handshake completion.
    Listening {
        dst_ip: Ipv4Addr,
        dst_port: u16,
        created_at: StdInstant,
        saw_syn_received: bool,
    },
    /// Active bidirectional stream (either Guest -> Upstream Proxy, OR Host -> Guest CDP forward).
    Connected {
        to_peer: Option<mpsc::Sender<Vec<u8>>>,
        from_peer: mpsc::Receiver<Vec<u8>>,
        pending_tx_to_guest: VecDeque<u8>,
        peer_closed: bool,
        guest_half_closed: bool,
        is_egress: bool,
        opened_policy_epoch: u64,
        policy_aborted: bool,
    },
}

/// Core L2/L3 zero-leak packet router and userspace TCP/IP stack.
pub struct ZeroLeakRouter {
    config: Arc<RwLock<ZeroLeakGatewayConfig>>,
    policy_epoch_tx: Arc<watch::Sender<u64>>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    stats: Arc<GatewayStats>,
    dns: FakeDnsTable,
    device: VirtualEthDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    tcp_bridges: HashMap<SocketHandle, TcpBridge>,
    next_ephemeral_port: u16,
    epoch: StdInstant,
}

impl Drop for ZeroLeakRouter {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

impl ZeroLeakRouter {
    pub fn new(config: ZeroLeakGatewayConfig) -> Self {
        let mut device = VirtualEthDevice::new();
        let hw_addr = EthernetAddress(GATEWAY_MAC);
        let iface_cfg = Config::new(hw_addr.into());
        let mut iface = Interface::new(iface_cfg, &mut device, SmolInstant::from_millis(0));
        iface.update_ip_addrs(|addrs| {
            let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(GATEWAY_IP), SUBNET_PREFIX));
        });
        iface.set_any_ip(true);
        let _ = iface.routes_mut().add_default_ipv4_route(GATEWAY_IP);

        let (policy_epoch_tx, _) = watch::channel(0u64);
        let (shutdown_tx, _) = watch::channel(false);

        Self {
            config: Arc::new(RwLock::new(config)),
            policy_epoch_tx: Arc::new(policy_epoch_tx),
            shutdown_tx: Arc::new(shutdown_tx),
            stats: Arc::new(GatewayStats::default()),
            dns: FakeDnsTable::new(),
            device,
            iface,
            sockets: SocketSet::new(vec![]),
            tcp_bridges: HashMap::new(),
            next_ephemeral_port: 40_000,
            epoch: StdInstant::now(),
        }
    }

    pub fn stats(&self) -> Arc<GatewayStats> {
        Arc::clone(&self.stats)
    }

    pub fn config_handle(&self) -> Arc<RwLock<ZeroLeakGatewayConfig>> {
        Arc::clone(&self.config)
    }

    pub(crate) fn policy_epoch_handle(&self) -> Arc<watch::Sender<u64>> {
        Arc::clone(&self.policy_epoch_tx)
    }

    #[cfg(unix)]
    pub(crate) fn shutdown_handle(&self) -> Arc<watch::Sender<bool>> {
        Arc::clone(&self.shutdown_tx)
    }

    fn now_smol(&self) -> SmolInstant {
        SmolInstant::from_millis(self.epoch.elapsed().as_millis() as i64)
    }

    /// Initiate a Host -> Guest TCP connection (e.g., to VM Chromium CDP on `10.200.0.2:9222`).
    pub fn open_host_to_guest_tcp(
        &mut self,
        guest_port: u16,
        to_host: mpsc::Sender<Vec<u8>>,
        from_host: mpsc::Receiver<Vec<u8>>,
    ) {
        if self.tcp_bridges.len() >= MAX_TCP_SOCKETS {
            warn!(guest_port, "host-to-guest forward rejected: MAX_TCP_SOCKETS reached");
            return;
        }
        let rx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let tx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let mut sock = TcpSocket::new(rx_buf, tx_buf);
        sock.set_nagle_enabled(false);
        sock.set_timeout(Some(SmolDuration::from_secs(TCP_SOCKET_TIMEOUT_SECS)));
        sock.set_keep_alive(Some(SmolDuration::from_secs(TCP_SOCKET_KEEPALIVE_SECS)));

        let local_port = self.next_ephemeral_port;
        self.next_ephemeral_port = if self.next_ephemeral_port >= 60_000 {
            40_000
        } else {
            self.next_ephemeral_port + 1
        };

        let cx = self.iface.context();
        if sock
            .connect(
                cx,
                (IpAddress::Ipv4(GUEST_IP), guest_port),
                (IpAddress::Ipv4(GATEWAY_IP), local_port),
            )
            .is_ok()
        {
            let handle = self.sockets.add(sock);
            self.stats
                .host_forwards_opened
                .fetch_add(1, Ordering::Relaxed);
            self.tcp_bridges.insert(
                handle,
                TcpBridge::Connected {
                    to_peer: Some(to_host),
                    from_peer: from_host,
                    pending_tx_to_guest: VecDeque::new(),
                    peer_closed: false,
                    guest_half_closed: false,
                    is_egress: false,
                    opened_policy_epoch: *self.policy_epoch_tx.borrow(),
                    policy_aborted: false,
                },
            );
        }
    }

    /// Feed a raw Ethernet II frame received from the guest VM.
    pub fn ingest_guest_frame(&mut self, frame: Vec<u8>) {
        self.stats.frames_rx.fetch_add(1, Ordering::Relaxed);

        if let Some(reply) = self.try_intercept_udp(&frame) {
            self.device.tx_queue.push_back(reply);
            return;
        }

        if let Some((dst_ip, dst_port)) = peek_tcp_syn(&frame) {
            self.ensure_tcp_listener(dst_ip, dst_port);
        }

        self.device.rx_queue.push_back(frame);
    }

    /// Drive `smoltcp` timers, TCP socket state transitions, half-close propagation,
    /// policy revocation, and relay channels.
    pub fn poll_and_drain_tx(&mut self) -> Vec<Vec<u8>> {
        let now = self.now_smol();
        self.iface.poll(now, &mut self.device, &mut self.sockets);

        let current_policy_epoch = *self.policy_epoch_tx.borrow();
        let handles: Vec<SocketHandle> = self.tcp_bridges.keys().copied().collect();
        let mut to_remove = Vec::new();

        for handle in handles {
            let state = self.sockets.get::<TcpSocket>(handle).state();

            let mut promoted = None;
            let mut evict_listener = false;
            if let Some(TcpBridge::Listening {
                dst_ip,
                dst_port,
                created_at,
                saw_syn_received,
            }) = self.tcp_bridges.get_mut(&handle)
            {
                if matches!(state, TcpState::Established | TcpState::CloseWait) {
                    promoted = Some((*dst_ip, *dst_port));
                } else if state == TcpState::SynReceived {
                    *saw_syn_received = true;
                } else if (state == TcpState::Listen && *saw_syn_received)
                    || created_at.elapsed() >= LISTENING_SOCKET_TTL
                {
                    evict_listener = true;
                }
            }

            if let Some((dst_ip, dst_port)) = promoted {
                let bridge = self.spawn_upstream_relay(dst_ip, dst_port, current_policy_epoch);
                self.tcp_bridges.insert(handle, bridge);
            } else if evict_listener {
                self.sockets.get_mut::<TcpSocket>(handle).abort();
                to_remove.push(handle);
                continue;
            }

            let sock = self.sockets.get_mut::<TcpSocket>(handle);

            if let Some(TcpBridge::Connected {
                to_peer,
                from_peer,
                pending_tx_to_guest,
                peer_closed,
                guest_half_closed,
                is_egress,
                opened_policy_epoch,
                policy_aborted,
            }) = self.tcp_bridges.get_mut(&handle)
            {
                // Enforce hot policy changes / Kill Switch tightening immediately on active egress relays.
                // Do NOT remove the socket from `self.sockets` yet — let `iface.poll(now2)` emit the
                // RST frame first, and reap the resulting `Closed` socket on the next tick.
                if *is_egress && *opened_policy_epoch != current_policy_epoch {
                    if !*policy_aborted {
                        *to_peer = None;
                        pending_tx_to_guest.clear();
                        *peer_closed = true;
                        *policy_aborted = true;
                        sock.abort();
                    } else if matches!(state, TcpState::Closed | TcpState::TimeWait) {
                        to_remove.push(handle);
                    }
                    continue;
                }

                // Guest -> Peer with backpressure
                if let Some(tx) = to_peer.as_ref()
                    && sock.can_recv()
                    && tx.capacity() > 0
                {
                    let mut buf = [0u8; 8192];
                    if let Ok(n) = sock.recv_slice(&mut buf)
                        && n > 0
                    {
                        self.stats
                            .bytes_to_upstream
                            .fetch_add(n as u64, Ordering::Relaxed);
                        if let Err(mpsc::error::TrySendError::Closed(_)) =
                            tx.try_send(buf[..n].to_vec())
                        {
                            *to_peer = None;
                        }
                    }
                }

                // Propagate guest write-side EOF (FIN) cleanly to peer WITHOUT closing the return path!
                if !*guest_half_closed
                    && matches!(
                        state,
                        TcpState::CloseWait | TcpState::LastAck | TcpState::Closing
                    )
                    && !sock.can_recv()
                {
                    *guest_half_closed = true;
                    *to_peer = None; // drops sender -> writer calls wr.shutdown().await
                }

                // Peer -> Guest with bounded buffer backpressure
                while pending_tx_to_guest.len() < 131_072 {
                    match from_peer.try_recv() {
                        Ok(chunk) => {
                            if chunk.is_empty() {
                                *peer_closed = true;
                                break;
                            }
                            self.stats
                                .bytes_from_upstream
                                .fetch_add(chunk.len() as u64, Ordering::Relaxed);
                            pending_tx_to_guest.extend(chunk);
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            *peer_closed = true;
                            break;
                        }
                    }
                }

                if sock.can_send() && !pending_tx_to_guest.is_empty() {
                    let contiguous = pending_tx_to_guest.make_contiguous();
                    if let Ok(sent) = sock.send_slice(contiguous)
                        && sent > 0
                    {
                        pending_tx_to_guest.drain(..sent);
                    }
                }

                // Only close our send direction to the guest after peer actually finishes AND buffer drains.
                if *peer_closed && pending_tx_to_guest.is_empty() {
                    if matches!(state, TcpState::SynSent | TcpState::SynReceived) {
                        sock.abort();
                    } else if matches!(state, TcpState::Established | TcpState::CloseWait) {
                        sock.close();
                    }
                }
            }

            if matches!(state, TcpState::Closed | TcpState::TimeWait) {
                to_remove.push(handle);
            }
        }

        for h in to_remove {
            self.tcp_bridges.remove(&h);
            self.sockets.remove(h);
        }

        let now2 = self.now_smol();
        self.iface.poll(now2, &mut self.device, &mut self.sockets);

        let mut out = Vec::with_capacity(self.device.tx_queue.len());
        while let Some(frame) = self.device.tx_queue.pop_front() {
            self.stats.frames_tx.fetch_add(1, Ordering::Relaxed);
            out.push(frame);
        }
        out
    }

    fn ensure_tcp_listener(&mut self, dst_ip: Ipv4Addr, dst_port: u16) {
        let already_listening = self.tcp_bridges.iter().any(|(h, b)| {
            matches!(
                b,
                TcpBridge::Listening {
                    dst_ip: ip,
                    dst_port: p,
                    ..
                } if *ip == dst_ip && *p == dst_port
            ) && self.sockets.get::<TcpSocket>(*h).state() == TcpState::Listen
        });
        if already_listening {
            return;
        }

        if self.tcp_bridges.len() >= MAX_TCP_SOCKETS {
            return;
        }
        let listening_count = self
            .tcp_bridges
            .values()
            .filter(|b| matches!(b, TcpBridge::Listening { .. }))
            .count();
        if listening_count >= MAX_LISTENING_SOCKETS {
            return;
        }

        let rx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let tx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let mut sock = TcpSocket::new(rx_buf, tx_buf);
        sock.set_nagle_enabled(false);
        sock.set_timeout(Some(SmolDuration::from_secs(TCP_SOCKET_TIMEOUT_SECS)));
        sock.set_keep_alive(Some(SmolDuration::from_secs(TCP_SOCKET_KEEPALIVE_SECS)));
        let local_ep = (IpAddress::Ipv4(dst_ip), dst_port);
        if sock.listen(local_ep).is_ok() {
            let handle = self.sockets.add(sock);
            self.tcp_bridges.insert(
                handle,
                TcpBridge::Listening {
                    dst_ip,
                    dst_port,
                    created_at: StdInstant::now(),
                    saw_syn_received: false,
                },
            );
        }
    }

    fn spawn_upstream_relay(
        &self,
        dst_ip: Ipv4Addr,
        dst_port: u16,
        opened_policy_epoch: u64,
    ) -> TcpBridge {
        let (to_up_tx, mut to_up_rx) = mpsc::channel::<Vec<u8>>(64);
        let (from_up_tx, from_up_rx) = mpsc::channel::<Vec<u8>>(64);

        let domain_lookup = if FakeDnsTable::is_fake_ip(dst_ip) {
            self.dns.lookup_domain(dst_ip).map(str::to_string)
        } else {
            None
        };

        let cfg_lock = Arc::clone(&self.config);
        let stats = Arc::clone(&self.stats);
        let mut policy_rx = self.policy_epoch_tx.subscribe();
        let mut shutdown_rx_dial = self.shutdown_tx.subscribe();
        let mut shutdown_rx_rd = self.shutdown_tx.subscribe();
        let mut shutdown_rx_wr = self.shutdown_tx.subscribe();
        let allowed_port_now = self
            .config
            .try_read()
            .map(|c| c.allowed_host_proxy_port)
            .unwrap_or(0);
        let is_egress = !(dst_ip == GATEWAY_IP && dst_port == allowed_port_now);

        tokio::spawn(async move {
            let cfg = cfg_lock.read().await.clone();
            let is_local_proxy = dst_ip == GATEWAY_IP && dst_port == cfg.allowed_host_proxy_port;

            let dial_fut = async {
                if is_local_proxy {
                    debug!(
                        profile = %cfg.profile_id,
                        port = dst_port,
                        "routing VM connection to profile local translation proxy"
                    );
                    TcpStream::connect(("127.0.0.1", dst_port))
                        .await
                        .map(TunnelStream::Plain)
                        .map_err(|e| crate::GatewayError::KillSwitchBlocked(e.to_string()))
                } else {
                    let target = match domain_lookup {
                        Some(domain) => TunnelTarget::Domain(domain, dst_port),
                        None => TunnelTarget::Ipv4(dst_ip, dst_port),
                    };
                    debug!(
                        profile = %cfg.profile_id,
                        target = ?target,
                        "dialing static residential proxy tunnel"
                    );
                    dial_tunnel(&cfg.static_proxy, &target, cfg.connect_timeout).await
                }
            };

            let stream_res = if is_local_proxy {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut shutdown_rx_dial) => {
                        Err(crate::GatewayError::KillSwitchBlocked("gateway shut down".into()))
                    }
                    _ = from_up_tx.closed() => {
                        Err(crate::GatewayError::KillSwitchBlocked("guest socket closed".into()))
                    }
                    res = dial_fut => res,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut shutdown_rx_dial) => {
                        Err(crate::GatewayError::KillSwitchBlocked("gateway shut down".into()))
                    }
                    _ = from_up_tx.closed() => {
                        Err(crate::GatewayError::KillSwitchBlocked("guest socket closed".into()))
                    }
                    _ = policy_rx.changed() => {
                        Err(crate::GatewayError::KillSwitchBlocked(
                            "connection aborted due to updated network policy".into(),
                        ))
                    }
                    res = dial_fut => res,
                }
            };

            let stream = match stream_res {
                Ok(s) => {
                    stats
                        .tcp_connections_opened
                        .fetch_add(1, Ordering::Relaxed);
                    s
                }
                Err(e) => {
                    stats
                        .tcp_connections_blocked
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(profile = %cfg.profile_id, dst = %dst_ip, port = dst_port, error = %e, "VM egress blocked by zero-leak gateway");
                    let _ = from_up_tx.send(Vec::new()).await;
                    return;
                }
            };

            let (mut rd, mut wr) = tokio::io::split(stream);

            let from_up_reader = from_up_tx.clone();
            let reader_fut = async move {
                let mut buf = [0u8; 8192];
                loop {
                    tokio::select! {
                        biased;
                        _ = from_up_reader.closed() => break,
                        _ = wait_for_shutdown(&mut shutdown_rx_rd) => break,
                        res = rd.read(&mut buf) => {
                            match res {
                                Ok(0) | Err(_) => {
                                    let _ = from_up_reader.send(Vec::new()).await;
                                    break;
                                }
                                Ok(n) => {
                                    if from_up_reader.send(buf[..n].to_vec()).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            };

            let writer_fut = async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = wait_for_shutdown(&mut shutdown_rx_wr) => break,
                        maybe_data = to_up_rx.recv() => {
                            match maybe_data {
                                Some(data) => {
                                    if wr.write_all(&data).await.is_err() {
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

            if is_local_proxy {
                let _ = tokio::join!(reader_fut, writer_fut);
            } else {
                tokio::select! {
                    _ = async { tokio::join!(reader_fut, writer_fut) } => {}
                    _ = policy_rx.changed() => {
                        warn!(profile = %cfg.profile_id, dst = %dst_ip, port = dst_port, "terminating active VM egress relay after policy update");
                        let _ = from_up_tx.send(Vec::new()).await;
                    }
                }
            }
        });

        TcpBridge::Connected {
            to_peer: Some(to_up_tx),
            from_peer: from_up_rx,
            pending_tx_to_guest: VecDeque::new(),
            peer_closed: false,
            guest_half_closed: false,
            is_egress,
            opened_policy_epoch,
            policy_aborted: false,
        }
    }

    fn try_intercept_udp(&mut self, raw: &[u8]) -> Option<Vec<u8>> {
        let eth = EthernetFrame::new_checked(raw).ok()?;
        if eth.ethertype() != EthernetProtocol::Ipv4 {
            return None;
        }
        let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
        if ip.next_header() != IpProtocol::Udp {
            return None;
        }
        let udp = UdpPacket::new_checked(ip.payload()).ok()?;
        let src_port = udp.src_port();
        let dst_port = udp.dst_port();

        // Intercept ANY DNS query (port 53), including hardcoded 8.8.8.8 / 1.1.1.1
        if dst_port == 53 {
            self.stats
                .dns_queries_intercepted
                .fetch_add(1, Ordering::Relaxed);
            let dns_reply = self.dns.handle_dns_query(udp.payload())?;
            return Some(build_eth_ipv4_udp_frame(
                EthernetAddress(GATEWAY_MAC),
                eth.src_addr(),
                ip.dst_addr(),
                ip.src_addr(),
                53,
                src_port,
                &dns_reply,
            ));
        }

        // Minimal DHCP DISCOVER/REQUEST (68 -> 67)
        if src_port == 68 && dst_port == 67 {
            let dhcp_reply = build_minimal_dhcp_reply(udp.payload())?;
            return Some(build_eth_ipv4_udp_frame(
                EthernetAddress(GATEWAY_MAC),
                EthernetAddress::BROADCAST,
                GATEWAY_IP,
                Ipv4Address::BROADCAST,
                67,
                68,
                &dhcp_reply,
            ));
        }

        None
    }
}

#[cfg(all(test, unix))]
mod tests;
