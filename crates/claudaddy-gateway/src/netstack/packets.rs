use std::net::Ipv4Addr;

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, EthernetRepr, IpAddress, IpProtocol,
    Ipv4Address, Ipv4Packet, Ipv4Repr, TcpPacket, UdpPacket, UdpRepr,
};

use super::{GATEWAY_IP, GUEST_IP};

pub(crate) fn peek_tcp_syn(raw: &[u8]) -> Option<(Ipv4Addr, u16)> {
    let eth = EthernetFrame::new_checked(raw).ok()?;
    if eth.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
    if ip.more_frags() || ip.frag_offset() != 0 {
        return None;
    }
    if !ip.verify_checksum() {
        return None;
    }
    if ip.next_header() != IpProtocol::Tcp {
        return None;
    }
    let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
    if !tcp.verify_checksum(
        &IpAddress::Ipv4(ip.src_addr()),
        &IpAddress::Ipv4(ip.dst_addr()),
    ) {
        return None;
    }
    if tcp.syn() && !tcp.ack() {
        let b = ip.dst_addr().octets();
        return Some((Ipv4Addr::new(b[0], b[1], b[2], b[3]), tcp.dst_port()));
    }
    None
}

pub(crate) fn build_eth_ipv4_udp_frame(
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

pub(crate) fn build_minimal_dhcp_reply(req: &[u8]) -> Option<Vec<u8>> {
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
