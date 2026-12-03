use std::net::Ipv4Addr;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use claudaddy_core::StaticProxyConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::proxy_spec::{GatewayError, GatewayResult, ProxyScheme, StaticProxySpec};

/// Target endpoint requested by a guest VM TCP connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelTarget {
    Domain(String, u16),
    Ipv4(Ipv4Addr, u16),
}

impl TunnelTarget {
    pub fn port(&self) -> u16 {
        match self {
            TunnelTarget::Domain(_, p) | TunnelTarget::Ipv4(_, p) => *p,
        }
    }

    pub fn host_string(&self) -> String {
        match self {
            TunnelTarget::Domain(d, _) => d.clone(),
            TunnelTarget::Ipv4(ip, _) => ip.to_string(),
        }
    }
}

/// Returns true if an IPv4 address is a private, loopback, link-local, or multicast host/LAN address
/// that MUST be blocked from VM egress to protect the host network.
pub fn is_blocked_private_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || (ip.octets()[0] == 100 && (ip.octets()[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
}

/// Dial an upstream TCP tunnel strictly through the profile's static residential proxy
/// (SOCKS5 with remote DNS `ATYP=0x03`, or HTTP CONNECT), honoring Kill Switch fail-closed rules.
pub async fn dial_tunnel(
    cfg: &StaticProxyConfig,
    target: &TunnelTarget,
    timeout: Duration,
) -> GatewayResult<TcpStream> {
    if let TunnelTarget::Ipv4(ip, _) = target
        && is_blocked_private_ipv4(*ip)
    {
        return Err(GatewayError::KillSwitchBlocked(format!(
            "blocked direct VM access to private/host IP {ip}"
        )));
    }

    if !cfg.enabled {
        if cfg.kill_switch {
            return Err(GatewayError::KillSwitchBlocked(
                "VM egress requires an enabled static residential proxy while kill_switch=true"
                    .into(),
            ));
        }
        // Only permitted when user explicitly disables both static_proxy AND kill_switch.
        let addr = format!("{}:{}", target.host_string(), target.port());
        let stream = tokio::time::timeout(timeout, TcpStream::connect(&addr))
            .await
            .map_err(|_| GatewayError::KillSwitchBlocked(format!("connect timeout to {addr}")))?
            .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?;
        let _ = stream.set_nodelay(true);
        return Ok(stream);
    }

    let raw = cfg.raw_spec.as_deref().unwrap_or("").trim();
    if raw.is_empty() {
        return Err(GatewayError::KillSwitchBlocked(
            "static proxy enabled but proxy spec is empty".into(),
        ));
    }
    let spec = StaticProxySpec::parse(raw)?;

    let fut = async {
        match spec.scheme {
            ProxyScheme::Socks5 => dial_socks5(&spec, target).await,
            ProxyScheme::Http | ProxyScheme::Https => dial_http_connect(&spec, target).await,
        }
    };

    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| {
            GatewayError::KillSwitchBlocked(format!(
                "static proxy tunnel timeout ({})",
                spec.redacted_display()
            ))
        })?
}

async fn dial_socks5(spec: &StaticProxySpec, target: &TunnelTarget) -> GatewayResult<TcpStream> {
    let mut stream = TcpStream::connect((spec.host.as_str(), spec.port))
        .await
        .map_err(|e| {
            GatewayError::KillSwitchBlocked(format!(
                "SOCKS5 proxy unreachable ({}): {e}",
                spec.redacted_display()
            ))
        })?;
    let _ = stream.set_nodelay(true);

    let has_auth = spec.username.is_some();
    if has_auth {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 greeting failed: {e}")))?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 greeting failed: {e}")))?;
    }

    let mut method_resp = [0u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 method read failed: {e}")))?;
    if method_resp[0] != 0x05 {
        return Err(GatewayError::KillSwitchBlocked(
            "invalid SOCKS5 server version".into(),
        ));
    }

    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let user = spec.username.as_deref().unwrap_or("").as_bytes();
            let pass = spec.password.as_deref().unwrap_or("").as_bytes();
            if user.len() > 255 || pass.len() > 255 {
                return Err(GatewayError::KillSwitchBlocked(
                    "SOCKS5 username/password exceeds 255 bytes".into(),
                ));
            }
            let mut auth_buf = Vec::with_capacity(3 + user.len() + pass.len());
            auth_buf.push(0x01); // RFC 1929 subnegotiation version
            auth_buf.push(user.len() as u8);
            auth_buf.extend_from_slice(user);
            auth_buf.push(pass.len() as u8);
            auth_buf.extend_from_slice(pass);
            stream
                .write_all(&auth_buf)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 auth write: {e}")))?;

            let mut auth_resp = [0u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 auth read: {e}")))?;
            if auth_resp[1] != 0x00 {
                return Err(GatewayError::KillSwitchBlocked(
                    "SOCKS5 authentication rejected by static proxy".into(),
                ));
            }
        }
        0xFF => {
            return Err(GatewayError::KillSwitchBlocked(
                "SOCKS5 proxy rejected all auth methods".into(),
            ));
        }
        other => {
            return Err(GatewayError::KillSwitchBlocked(format!(
                "unsupported SOCKS5 auth method 0x{other:02x}"
            )));
        }
    }

    // Build CONNECT request (ATYP=0x03 DOMAINNAME guarantees remote DNS resolution at exit IP!)
    let mut req = Vec::with_capacity(64);
    req.extend_from_slice(&[0x05, 0x01, 0x00]); // VER=5, CMD=CONNECT, RSV=0
    match target {
        TunnelTarget::Domain(domain, port) => {
            let d = domain.as_bytes();
            if d.is_empty() || d.len() > 255 {
                return Err(GatewayError::KillSwitchBlocked(
                    "invalid domain length for SOCKS5".into(),
                ));
            }
            req.push(0x03);
            req.push(d.len() as u8);
            req.extend_from_slice(d);
            req.extend_from_slice(&port.to_be_bytes());
        }
        TunnelTarget::Ipv4(ip, port) => {
            req.push(0x01);
            req.extend_from_slice(&ip.octets());
            req.extend_from_slice(&port.to_be_bytes());
        }
    }

    stream
        .write_all(&req)
        .await
        .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 CONNECT write: {e}")))?;

    let mut hdr = [0u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| GatewayError::KillSwitchBlocked(format!("SOCKS5 CONNECT reply: {e}")))?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(GatewayError::KillSwitchBlocked(format!(
            "SOCKS5 CONNECT failed with reply code 0x{:02x}",
            hdr[1]
        )));
    }

    // Drain BND.ADDR + BND.PORT
    match hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?;
        }
        0x03 => {
            let mut len_b = [0u8; 1];
            stream
                .read_exact(&mut len_b)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?;
            let mut skip = vec![0u8; len_b[0] as usize + 2];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?;
        }
        other => {
            return Err(GatewayError::KillSwitchBlocked(format!(
                "invalid SOCKS5 BND ATYP 0x{other:02x}"
            )));
        }
    }

    Ok(stream)
}

async fn dial_http_connect(
    spec: &StaticProxySpec,
    target: &TunnelTarget,
) -> GatewayResult<TcpStream> {
    let mut stream = TcpStream::connect((spec.host.as_str(), spec.port))
        .await
        .map_err(|e| {
            GatewayError::KillSwitchBlocked(format!(
                "HTTP proxy unreachable ({}): {e}",
                spec.redacted_display()
            ))
        })?;
    let _ = stream.set_nodelay(true);

    let authority = format!("{}:{}", target.host_string(), target.port());
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(user) = &spec.username {
        let cred = format!("{user}:{}", spec.password.as_deref().unwrap_or(""));
        let encoded = BASE64.encode(cred.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    req.push_str("Proxy-Connection: Keep-Alive\r\n\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| GatewayError::KillSwitchBlocked(format!("HTTP CONNECT write: {e}")))?;

    let mut resp_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while resp_buf.len() < 8192 {
        stream
            .read_exact(&mut byte)
            .await
            .map_err(|e| GatewayError::KillSwitchBlocked(format!("HTTP CONNECT read: {e}")))?;
        resp_buf.push(byte[0]);
        if resp_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }

    let head = String::from_utf8_lossy(&resp_buf);
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains(" 200") {
        return Err(GatewayError::KillSwitchBlocked(format!(
            "HTTP CONNECT rejected: {status_line}"
        )));
    }

    Ok(stream)
}
