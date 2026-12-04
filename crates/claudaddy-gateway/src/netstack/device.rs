use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use claudaddy_core::StaticProxyConfig;
use serde::{Deserialize, Serialize};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::time::Instant as SmolInstant;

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
pub(crate) struct VirtualEthDevice {
    pub(crate) rx_queue: VecDeque<Vec<u8>>,
    pub(crate) tx_queue: VecDeque<Vec<u8>>,
}

impl VirtualEthDevice {
    pub(crate) fn new() -> Self {
        Self {
            rx_queue: VecDeque::new(),
            tx_queue: VecDeque::new(),
        }
    }
}

pub(crate) struct FrameRxToken(Vec<u8>);

impl RxToken for FrameRxToken {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

pub(crate) struct FrameTxToken<'a>(&'a mut VecDeque<Vec<u8>>);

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
