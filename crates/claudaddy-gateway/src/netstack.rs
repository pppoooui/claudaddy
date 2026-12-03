use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant as StdInstant};

use claudaddy_core::StaticProxyConfig;
use serde::{Deserialize, Serialize};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{Socket as TcpSocket, SocketBuffer as TcpSocketBuffer, State as TcpState};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, EthernetRepr, IpAddress, IpCidr, IpProtocol,
    Ipv4Address, Ipv4Packet, Ipv4Repr, TcpPacket, UdpPacket, UdpRepr,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{RwLock, mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::fake_dns::FakeDnsTable;
use crate::tunnel::{TunnelTarget, dial_tunnel};

pub const GATEWAY_MAC: [u8; 6] = [0x02, 0xCD, 0x00, 0x00, 0x00, 0x01];
pub const GATEWAY_IP: Ipv4Addr = Ipv4Addr::new(10, 200, 0, 1);
pub const GUEST_IP: Ipv4Addr = Ipv4Addr::new(10, 200, 0, 2);
pub const SUBNET_PREFIX: u8 = 24;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GatewayStatsSnapshot {
    pub frames_rx: u64,
    pub frames_tx: u64,
    pub dns_queries_intercepted: u64,
    pub tcp_connections_opened: u64,
    pub tcp_connections_blocked: u64,
    pub host_forwards_opened: u64,
    pub bytes_to_upstream: u64,
    pub bytes_from_upstream: u64,
}

#[derive(Debug, Default)]
pub struct GatewayStats {
    pub frames_rx: AtomicU64,
    pub frames_tx: AtomicU64,
    pub dns_queries_intercepted: AtomicU64,
    pub tcp_connections_opened: AtomicU64,
    pub tcp_connections_blocked: AtomicU64,
    pub host_forwards_opened: AtomicU64,
    pub bytes_to_upstream: AtomicU64,
    pub bytes_from_upstream: AtomicU64,
}

impl GatewayStats {
    pub fn snapshot(&self) -> GatewayStatsSnapshot {
        GatewayStatsSnapshot {
            frames_rx: self.frames_rx.load(Ordering::Relaxed),
            frames_tx: self.frames_tx.load(Ordering::Relaxed),
            dns_queries_intercepted: self.dns_queries_intercepted.load(Ordering::Relaxed),
            tcp_connections_opened: self.tcp_connections_opened.load(Ordering::Relaxed),
            tcp_connections_blocked: self.tcp_connections_blocked.load(Ordering::Relaxed),
            host_forwards_opened: self.host_forwards_opened.load(Ordering::Relaxed),
            bytes_to_upstream: self.bytes_to_upstream.load(Ordering::Relaxed),
            bytes_from_upstream: self.bytes_from_upstream.load(Ordering::Relaxed),
        }
    }
}

/// Host loopback -> Guest VM TCP port forward (e.g., host `127.0.0.1:<auto>` -> guest `10.200.0.2:9222` Chromium CDP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostForwardSpec {
    /// Host loopback port (`0` = OS auto-assign).
    pub host_port: u16,
    /// Target TCP port inside the isolated VM (`10.200.0.2:<guest_port>`).
    pub guest_port: u16,
}

/// Configuration for a profile's isolated L2/L3 zero-leak VM gateway.
#[derive(Debug, Clone)]
pub struct ZeroLeakGatewayConfig {
    pub profile_id: String,
    pub static_proxy: StaticProxyConfig,
    /// Only host loopback port reachable from the VM (at `10.200.0.1:<allowed_host_proxy_port>`)
    /// so the guest's `claude` CLI can reach the profile's bidirectional translation proxy.
    pub allowed_host_proxy_port: u16,
    /// Host-to-Guest port forwards (e.g., Chromium CDP port 9222).
    pub host_forwards: Vec<HostForwardSpec>,
    pub connect_timeout: Duration,
}

/// Pure-Rust in-memory L2 Ethernet virtual NIC bridging `smoltcp` to our raw frame queues.
struct VirtualEthDevice {
    rx_queue: VecDeque<Vec<u8>>,
    tx_queue: VecDeque<Vec<u8>>,
}

impl VirtualEthDevice {
    fn new() -> Self {
        Self {
            rx_queue: VecDeque::new(),
            tx_queue: VecDeque::new(),
        }
    }
}

struct FrameRxToken(Vec<u8>);

impl RxToken for FrameRxToken {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

struct FrameTxToken<'a>(&'a mut VecDeque<Vec<u8>>);

impl<'a> TxToken for FrameTxToken<'a> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let r = f(&mut buf);
        self.0.push_back(buf);
        r
    }
}

impl Device for VirtualEthDevice {
    type RxToken<'a> = FrameRxToken;
    type TxToken<'a> = FrameTxToken<'a>;

    fn receive(
        &mut self,
        _timestamp: SmolInstant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let frame = self.rx_queue.pop_front()?;
        Some((FrameRxToken(frame), FrameTxToken(&mut self.tx_queue)))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        Some(FrameTxToken(&mut self.tx_queue))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps.checksum = ChecksumCapabilities::default();
        caps
    }
}

enum TcpBridge {
    /// Waiting for guest-initiated TCP handshake completion.
    Listening { dst_ip: Ipv4Addr, dst_port: u16 },
    /// Active bidirectional stream (either Guest -> Upstream Proxy, OR Host -> Guest CDP forward).
    Connected {
        to_peer: mpsc::Sender<Vec<u8>>,
        from_peer: mpsc::Receiver<Vec<u8>>,
        pending_tx_to_guest: VecDeque<u8>,
        peer_closed: bool,
    },
}

struct HostForwardConnectCmd {
    guest_port: u16,
    to_host: mpsc::Sender<Vec<u8>>,
    from_host: mpsc::Receiver<Vec<u8>>,
}

/// Core L2/L3 zero-leak packet router and userspace TCP/IP stack.
///
/// Supports:
/// - Guest -> Internet TCP strictly through SOCKS5 (`ATYP=DOMAINNAME`) / HTTP `CONNECT` + Kill Switch
/// - Zero-leak FakeIP DNS (`198.18.0.0/15`, intercepting gateway & hardcoded `8.8.8.8`/`1.1.1.1`)
/// - Built-in DHCPv4 server (`10.200.0.2/24`, gw/dns `10.200.0.1`)
/// - Host -> Guest TCP forwarding (`127.0.0.1:<cdp_port>` -> `10.200.0.2:9222` VM Chromium CDP)
pub struct ZeroLeakRouter {
    config: Arc<RwLock<ZeroLeakGatewayConfig>>,
    stats: Arc<GatewayStats>,
    dns: FakeDnsTable,
    device: VirtualEthDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    tcp_bridges: HashMap<SocketHandle, TcpBridge>,
    next_ephemeral_port: u16,
    epoch: StdInstant,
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

        Self {
            config: Arc::new(RwLock::new(config)),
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
        let rx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let tx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let mut sock = TcpSocket::new(rx_buf, tx_buf);
        sock.set_nagle_enabled(false);

        let local_port = self.next_ephemeral_port;
        self.next_ephemeral_port = if self.next_ephemeral_port >= 60_000 {
            40_000
        } else {
            self.next_ephemeral_port + 1
        };

        let cx = self.iface.context();
        if sock
            .connect(cx, (IpAddress::Ipv4(GUEST_IP), guest_port), (IpAddress::Ipv4(GATEWAY_IP), local_port))
            .is_ok()
        {
            let handle = self.sockets.add(sock);
            self.stats
                .host_forwards_opened
                .fetch_add(1, Ordering::Relaxed);
            self.tcp_bridges.insert(
                handle,
                TcpBridge::Connected {
                    to_peer: to_host,
                    from_peer: from_host,
                    pending_tx_to_guest: VecDeque::new(),
                    peer_closed: false,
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

    /// Drive `smoltcp` timers, TCP socket state transitions, and relay channels.
    pub fn poll_and_drain_tx(&mut self) -> Vec<Vec<u8>> {
        let now = self.now_smol();
        self.iface.poll(now, &mut self.device, &mut self.sockets);

        let handles: Vec<SocketHandle> = self.tcp_bridges.keys().copied().collect();
        let mut to_remove = Vec::new();

        for handle in handles {
            let state = self.sockets.get::<TcpSocket>(handle).state();

            if let Some(TcpBridge::Listening { dst_ip, dst_port }) = self.tcp_bridges.get(&handle)
                && matches!(state, TcpState::Established | TcpState::CloseWait)
            {
                let dst_ip = *dst_ip;
                let dst_port = *dst_port;
                let bridge = self.spawn_upstream_relay(dst_ip, dst_port);
                self.tcp_bridges.insert(handle, bridge);
            }

            let sock = self.sockets.get_mut::<TcpSocket>(handle);

            if let Some(TcpBridge::Connected {
                to_peer,
                from_peer,
                pending_tx_to_guest,
                peer_closed,
            }) = self.tcp_bridges.get_mut(&handle)
            {
                // Guest -> Peer (Upstream proxy OR Host CDP client) with clean backpressure
                if sock.can_recv() && to_peer.capacity() > 0 {
                    let mut buf = [0u8; 8192];
                    if let Ok(n) = sock.recv_slice(&mut buf)
                        && n > 0
                    {
                        self.stats
                            .bytes_to_upstream
                            .fetch_add(n as u64, Ordering::Relaxed);
                        if let Err(mpsc::error::TrySendError::Closed(_)) =
                            to_peer.try_send(buf[..n].to_vec())
                        {
                            sock.abort();
                        }
                    }
                }

                // Peer -> Guest (Upstream proxy OR Host CDP client) with bounded buffer backpressure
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

                if *peer_closed
                    && pending_tx_to_guest.is_empty()
                    && !matches!(state, TcpState::SynSent | TcpState::SynReceived)
                {
                    sock.close();
                }

                if state == TcpState::CloseWait && pending_tx_to_guest.is_empty() {
                    sock.close();
                }
            }

            if state == TcpState::Closed || state == TcpState::TimeWait {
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
                    dst_port: p
                } if *ip == dst_ip && *p == dst_port
            ) && self.sockets.get::<TcpSocket>(*h).state() == TcpState::Listen
        });
        if already_listening {
            return;
        }

        let rx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let tx_buf = TcpSocketBuffer::new(vec![0u8; 65536]);
        let mut sock = TcpSocket::new(rx_buf, tx_buf);
        sock.set_nagle_enabled(false);
        let local_ep = (IpAddress::Ipv4(dst_ip), dst_port);
        if sock.listen(local_ep).is_ok() {
            let handle = self.sockets.add(sock);
            self.tcp_bridges
                .insert(handle, TcpBridge::Listening { dst_ip, dst_port });
        }
    }

    fn spawn_upstream_relay(&self, dst_ip: Ipv4Addr, dst_port: u16) -> TcpBridge {
        let (to_up_tx, mut to_up_rx) = mpsc::channel::<Vec<u8>>(64);
        let (from_up_tx, from_up_rx) = mpsc::channel::<Vec<u8>>(64);

        let domain_lookup = if FakeDnsTable::is_fake_ip(dst_ip) {
            self.dns.lookup_domain(dst_ip).map(str::to_string)
        } else {
            None
        };

        let cfg_lock = Arc::clone(&self.config);
        let stats = Arc::clone(&self.stats);

        tokio::spawn(async move {
            let cfg = cfg_lock.read().await.clone();

            let stream_res = if dst_ip == GATEWAY_IP && dst_port == cfg.allowed_host_proxy_port {
                debug!(
                    profile = %cfg.profile_id,
                    port = dst_port,
                    "routing VM connection to profile local translation proxy"
                );
                TcpStream::connect(("127.0.0.1", dst_port))
                    .await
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

            let (mut rd, mut wr) = stream.into_split();

            let reader = tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                loop {
                    match rd.read(&mut buf).await {
                        Ok(0) | Err(_) => {
                            let _ = from_up_tx.send(Vec::new()).await;
                            break;
                        }
                        Ok(n) => {
                            if from_up_tx.send(buf[..n].to_vec()).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });

            let writer = tokio::spawn(async move {
                while let Some(data) = to_up_rx.recv().await {
                    if wr.write_all(&data).await.is_err() {
                        break;
                    }
                }
                let _ = wr.shutdown().await;
            });

            let _ = tokio::join!(reader, writer);
        });

        TcpBridge::Connected {
            to_peer: to_up_tx,
            from_peer: from_up_rx,
            pending_tx_to_guest: VecDeque::new(),
            peer_closed: false,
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

fn peek_tcp_syn(raw: &[u8]) -> Option<(Ipv4Addr, u16)> {
    let eth = EthernetFrame::new_checked(raw).ok()?;
    if eth.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
    if ip.next_header() != IpProtocol::Tcp {
        return None;
    }
    let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
    if tcp.syn() && !tcp.ack() {
        let b = ip.dst_addr().octets();
        return Some((Ipv4Addr::new(b[0], b[1], b[2], b[3]), tcp.dst_port()));
    }
    None
}

fn build_eth_ipv4_udp_frame(
    src_mac: EthernetAddress,
    dst_mac: EthernetAddress,
    src_ip: Ipv4Address,
    dst_ip: Ipv4Address,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> Vec<u8> {
    let eth_repr = EthernetRepr {
        src_addr: src_mac,
        dst_addr: dst_mac,
        ethertype: EthernetProtocol::Ipv4,
    };
    let udp_repr = UdpRepr { src_port, dst_port };
    let ip_repr = Ipv4Repr {
        src_addr: src_ip,
        dst_addr: dst_ip,
        next_header: IpProtocol::Udp,
        payload_len: udp_repr.header_len() + payload.len(),
        hop_limit: 64,
    };

    let total_len = eth_repr.buffer_len() + ip_repr.buffer_len() + ip_repr.payload_len;
    let mut buf = vec![0u8; total_len];
    let mut eth_frame = EthernetFrame::new_unchecked(&mut buf);
    eth_repr.emit(&mut eth_frame);

    let mut ip_pkt = Ipv4Packet::new_unchecked(eth_frame.payload_mut());
    ip_repr.emit(&mut ip_pkt, &ChecksumCapabilities::default());

    let mut udp_pkt = UdpPacket::new_unchecked(ip_pkt.payload_mut());
    udp_repr.emit(
        &mut udp_pkt,
        &IpAddress::Ipv4(src_ip),
        &IpAddress::Ipv4(dst_ip),
        payload.len(),
        |p| p.copy_from_slice(payload),
        &ChecksumCapabilities::default(),
    );
    buf
}

fn build_minimal_dhcp_reply(req: &[u8]) -> Option<Vec<u8>> {
    if req.len() < 244 || req[0] != 1 {
        return None;
    }
    if req[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let mut i = 240usize;
    let mut msg_type = 0u8;
    while i < req.len() {
        let code = req[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        if i + 1 >= req.len() {
            break;
        }
        let len = req[i + 1] as usize;
        if i + 2 + len > req.len() {
            break;
        }
        if code == 53 && len == 1 {
            msg_type = req[i + 2];
        }
        i += 2 + len;
    }

    let reply_type = match msg_type {
        1 => 2u8,
        3 => 5u8,
        _ => return None,
    };

    let mut resp = vec![0u8; 300];
    resp[0] = 2;
    resp[1] = 1;
    resp[2] = 6;
    resp[4..8].copy_from_slice(&req[4..8]);
    resp[10..12].copy_from_slice(&req[10..12]);
    resp[16..20].copy_from_slice(&GUEST_IP.octets());
    resp[20..24].copy_from_slice(&GATEWAY_IP.octets());
    resp[28..44].copy_from_slice(&req[28..44]);
    resp[236..240].copy_from_slice(&[99, 130, 83, 99]);

    let opts: &[u8] = &[
        53, 1, reply_type,
        54, 4, 10, 200, 0, 1,
        51, 4, 0x00, 0x01, 0x51, 0x80,
        1, 4, 255, 255, 255, 0,
        3, 4, 10, 200, 0, 1,
        6, 4, 10, 200, 0, 1,
        255,
    ];
    resp[240..240 + opts.len()].copy_from_slice(opts);
    resp.truncate(240 + opts.len());
    Some(resp)
}

/// Handle to a running background Unix-socketpair zero-leak gateway task (macOS Virtualization.framework).
#[cfg(unix)]
pub struct RunningUnixGateway {
    pub stats: Arc<GatewayStats>,
    pub config: Arc<RwLock<ZeroLeakGatewayConfig>>,
    /// Maps `guest_port` (e.g. 9222) -> bound host loopback port (`127.0.0.1:<port>`).
    pub forwarded_ports: HashMap<u16, u16>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    forward_handles: Vec<tokio::task::JoinHandle<()>>,
    join_handle: tokio::task::JoinHandle<()>,
}

#[cfg(unix)]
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

        let (fwd_cmd_tx, mut fwd_cmd_rx) = mpsc::channel::<HostForwardConnectCmd>(64);
        let mut forwarded_ports = HashMap::new();
        let mut forward_handles = Vec::new();

        for spec in forwards_spec {
            let listener = TcpListener::bind(("127.0.0.1", spec.host_port)).await?;
            let bound_port = listener.local_addr()?.port();
            forwarded_ports.insert(spec.guest_port, bound_port);
            info!(
                profile = %profile_id,
                host_port = bound_port,
                guest_port = spec.guest_port,
                "bound host-to-guest zero-leak TCP forward"
            );

            let cmd_tx = fwd_cmd_tx.clone();
            let guest_port = spec.guest_port;
            let h = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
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

                    tokio::spawn(async move {
                        let (mut rd, mut wr) = stream.into_split();
                        let t1 = tokio::spawn(async move {
                            let mut buf = [0u8; 8192];
                            loop {
                                match rd.read(&mut buf).await {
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
                        });
                        let t2 = tokio::spawn(async move {
                            while let Some(data) = to_host_rx.recv().await {
                                if data.is_empty() || wr.write_all(&data).await.is_err() {
                                    break;
                                }
                            }
                            let _ = wr.shutdown().await;
                        });
                        let _ = tokio::join!(t1, t2);
                    });
                }
            });
            forward_handles.push(h);
        }

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let join_handle = tokio::spawn(async move {
            info!(profile = %profile_id, "zero-leak L2/L3 gateway task started");
            let mut rx_buf = vec![0u8; 4096];
            let mut tick = tokio::time::interval(Duration::from_millis(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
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
            forwarded_ports,
            shutdown_tx: Some(shutdown_tx),
            forward_handles,
            join_handle,
        })
    }

    pub fn host_port_for_guest(&self, guest_port: u16) -> Option<u16> {
        self.forwarded_ports.get(&guest_port).copied()
    }

    pub async fn shutdown(mut self) {
        for h in self.forward_handles.drain(..) {
            h.abort();
        }
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.join_handle.await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::net::UnixDatagram;

    async fn spawn_mock_socks5_echo() -> (u16, Arc<tokio::sync::Mutex<Vec<(String, u16)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen);

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let seen_inner = Arc::clone(&seen_clone);
                tokio::spawn(async move {
                    let mut greet = [0u8; 4];
                    let _ = s.read_exact(&mut greet).await;
                    let _ = s.write_all(&[0x05, 0x02]).await;

                    let mut ulen = [0u8; 2];
                    let _ = s.read_exact(&mut ulen).await;
                    let mut user = vec![0u8; ulen[1] as usize];
                    let _ = s.read_exact(&mut user).await;
                    let mut plen = [0u8; 1];
                    let _ = s.read_exact(&mut plen).await;
                    let mut pass = vec![0u8; plen[0] as usize];
                    let _ = s.read_exact(&mut pass).await;
                    assert_eq!(&user, b"alice");
                    assert_eq!(&pass, b"secret");
                    let _ = s.write_all(&[0x01, 0x00]).await;

                    let mut hdr = [0u8; 4];
                    let _ = s.read_exact(&mut hdr).await;
                    assert_eq!(hdr[3], 0x03);
                    let mut dlen = [0u8; 1];
                    let _ = s.read_exact(&mut dlen).await;
                    let mut domain = vec![0u8; dlen[0] as usize];
                    let _ = s.read_exact(&mut domain).await;
                    let mut pbuf = [0u8; 2];
                    let _ = s.read_exact(&mut pbuf).await;
                    let target_port = u16::from_be_bytes(pbuf);
                    let domain_str = String::from_utf8(domain).unwrap();
                    seen_inner.lock().await.push((domain_str.clone(), target_port));

                    let _ = s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await;

                    let mut payload = [0u8; 1024];
                    if let Ok(n) = s.read(&mut payload).await
                        && n > 0
                    {
                        let body = String::from_utf8_lossy(&payload[..n]);
                        let reply = format!("SOCKS5-OK:{domain_str}:{target_port}:{body}");
                        let _ = s.write_all(reply.as_bytes()).await;
                    }
                    let _ = s.shutdown().await;
                });
            }
        });

        (port, seen)
    }

    #[tokio::test]
    async fn zero_leak_netstack_routes_fakeip_dns_and_tcp_over_socks5() {
        let (socks_port, seen_domains) = spawn_mock_socks5_echo().await;
        let (host_end, guest_end) = UnixDatagram::pair().unwrap();

        let cfg = ZeroLeakGatewayConfig {
            profile_id: "vm-test".into(),
            static_proxy: StaticProxyConfig {
                enabled: true,
                raw_spec: Some(format!("127.0.0.1:{socks_port}:alice:secret")),
                kill_switch: true,
                ..Default::default()
            },
            allowed_host_proxy_port: 18081,
            host_forwards: vec![],
            connect_timeout: Duration::from_secs(5),
        };

        let running = RunningUnixGateway::spawn_on_datagram(host_end, cfg)
            .await
            .unwrap();

        guest_end.set_nonblocking(true).unwrap();
        let guest_sock = tokio::net::UnixDatagram::from_std(guest_end).unwrap();

        let guest_mac = EthernetAddress([0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0x02]);
        let mut guest_dev = VirtualEthDevice::new();
        let mut guest_iface = Interface::new(
            Config::new(guest_mac.into()),
            &mut guest_dev,
            SmolInstant::from_millis(0),
        );
        guest_iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::v4(10, 200, 0, 2), 24));
        });
        guest_iface
            .routes_mut()
            .add_default_ipv4_route(Ipv4Address::new(10, 200, 0, 1))
            .unwrap();

        let dns_q = crate::fake_dns::tests::build_test_dns_query("api.anthropic.com", 1);
        let dns_frame = build_eth_ipv4_udp_frame(
            guest_mac,
            EthernetAddress(GATEWAY_MAC),
            Ipv4Address::new(10, 200, 0, 2),
            Ipv4Address::new(8, 8, 8, 8),
            54321,
            53,
            &dns_q,
        );
        guest_sock.send(&dns_frame).await.unwrap();

        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(2), guest_sock.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let eth = EthernetFrame::new_checked(&buf[..n]).unwrap();
        let ip = Ipv4Packet::new_checked(eth.payload()).unwrap();
        let udp = UdpPacket::new_checked(ip.payload()).unwrap();
        let ans = udp.payload();
        let fake_ip = Ipv4Addr::new(
            ans[ans.len() - 4],
            ans[ans.len() - 3],
            ans[ans.len() - 2],
            ans[ans.len() - 1],
        );
        assert!(FakeDnsTable::is_fake_ip(fake_ip));

        let mut guest_sockets = SocketSet::new(vec![]);
        let tcp_rx = TcpSocketBuffer::new(vec![0u8; 16384]);
        let tcp_tx = TcpSocketBuffer::new(vec![0u8; 16384]);
        let mut tcp = TcpSocket::new(tcp_rx, tcp_tx);
        let cx = guest_iface.context();
        tcp.connect(cx, (IpAddress::Ipv4(fake_ip), 443), 49152)
            .unwrap();
        let h = guest_sockets.add(tcp);

        let start = StdInstant::now();
        let mut sent_payload = false;
        let mut received = String::new();

        while start.elapsed() < Duration::from_secs(3) {
            let now = SmolInstant::from_millis(start.elapsed().as_millis() as i64);
            guest_iface.poll(now, &mut guest_dev, &mut guest_sockets);
            while let Some(f) = guest_dev.tx_queue.pop_front() {
                guest_sock.send(&f).await.unwrap();
            }

            {
                let sock = guest_sockets.get_mut::<TcpSocket>(h);
                if sock.may_send() && !sent_payload {
                    sock.send_slice(b"HELLO-CLAUDE").unwrap();
                    sent_payload = true;
                }
                if sock.can_recv() {
                    let mut tmp = [0u8; 1024];
                    if let Ok(rn) = sock.recv_slice(&mut tmp)
                        && rn > 0
                    {
                        received.push_str(&String::from_utf8_lossy(&tmp[..rn]));
                        if received.contains("SOCKS5-OK:") {
                            break;
                        }
                    }
                }
            }

            if let Ok(Ok(rn)) =
                tokio::time::timeout(Duration::from_millis(10), guest_sock.recv(&mut buf)).await
                && rn > 0
            {
                guest_dev.rx_queue.push_back(buf[..rn].to_vec());
            }
        }

        assert_eq!(received, "SOCKS5-OK:api.anthropic.com:443:HELLO-CLAUDE");
        let domains = seen_domains.lock().await;
        assert_eq!(domains.as_slice(), &[("api.anthropic.com".to_string(), 443)]);

        running.shutdown().await;
    }

    #[tokio::test]
    async fn zero_leak_netstack_host_to_guest_cdp_forwarding() {
        let (host_end, guest_end) = UnixDatagram::pair().unwrap();

        let cfg = ZeroLeakGatewayConfig {
            profile_id: "vm-cdp".into(),
            static_proxy: StaticProxyConfig::default(),
            allowed_host_proxy_port: 18081,
            host_forwards: vec![HostForwardSpec {
                host_port: 0,
                guest_port: 9222,
            }],
            connect_timeout: Duration::from_secs(5),
        };

        let running = RunningUnixGateway::spawn_on_datagram(host_end, cfg)
            .await
            .unwrap();
        let host_cdp_port = running.host_port_for_guest(9222).unwrap();

        // Simulate guest VM listening on 10.200.0.2:9222 (Chromium CDP!)
        guest_end.set_nonblocking(true).unwrap();
        let guest_sock = tokio::net::UnixDatagram::from_std(guest_end).unwrap();

        let guest_task = tokio::spawn(async move {
            let guest_mac = EthernetAddress([0x02, 0xCC, 0xDD, 0xEE, 0xFF, 0x02]);
            let mut guest_dev = VirtualEthDevice::new();
            let mut guest_iface = Interface::new(
                Config::new(guest_mac.into()),
                &mut guest_dev,
                SmolInstant::from_millis(0),
            );
            guest_iface.update_ip_addrs(|a| {
                let _ = a.push(IpCidr::new(IpAddress::v4(10, 200, 0, 2), 24));
            });

            let mut sockets = SocketSet::new(vec![]);
            let mut cdp_sock = TcpSocket::new(
                TcpSocketBuffer::new(vec![0u8; 16384]),
                TcpSocketBuffer::new(vec![0u8; 16384]),
            );
            cdp_sock.listen(9222).unwrap();
            let h = sockets.add(cdp_sock);

            let start = StdInstant::now();
            let mut buf = vec![0u8; 4096];
            let mut replied = false;

            while start.elapsed() < Duration::from_secs(3) {
                let now = SmolInstant::from_millis(start.elapsed().as_millis() as i64);
                guest_iface.poll(now, &mut guest_dev, &mut sockets);
                while let Some(f) = guest_dev.tx_queue.pop_front() {
                    let _ = guest_sock.send(&f).await;
                }

                let sock = sockets.get_mut::<TcpSocket>(h);
                if sock.can_recv() && !replied {
                    let mut req = [0u8; 1024];
                    if let Ok(n) = sock.recv_slice(&mut req)
                        && n > 0
                    {
                        let body = r#"{"Browser":"Chromium/131.0"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.send_slice(resp.as_bytes());
                        replied = true;
                    }
                }
                if replied && sock.send_queue() == 0 {
                    sock.close();
                }

                if let Ok(Ok(rn)) =
                    tokio::time::timeout(Duration::from_millis(5), guest_sock.recv(&mut buf)).await
                    && rn > 0
                {
                    guest_dev.rx_queue.push_back(buf[..rn].to_vec());
                }
            }
        });

        // Host dials 127.0.0.1:<host_cdp_port> and reaches guest 10.200.0.2:9222!
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp: serde_json::Value = client
            .get(format!("http://127.0.0.1:{host_cdp_port}/json/version"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert_eq!(resp["Browser"], "Chromium/131.0");
        assert_eq!(running.stats.snapshot().host_forwards_opened, 1);

        guest_task.abort();
        running.shutdown().await;
    }
}
