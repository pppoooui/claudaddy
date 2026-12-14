use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use claudaddy_core::StaticProxyConfig;
use rustls::ClientConfig;
use rustls_pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::proxy_spec::{
    EgressRoute, GatewayError, GatewayResult, ProxyScheme, StaticProxySpec, resolve_egress_route,
};

/// Bidirectional async stream returned by `dial_tunnel` (either plaintext TCP or TLS-wrapped
/// TCP when tunneling over an `https://` proxy).
pub enum TunnelStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for TunnelStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            TunnelStream::Tls(s) => Pin::new(&mut **s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TunnelStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            TunnelStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            TunnelStream::Tls(s) => Pin::new(&mut **s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Plain(s) => Pin::new(s).poll_flush(cx),
            TunnelStream::Tls(s) => Pin::new(&mut **s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            TunnelStream::Tls(s) => Pin::new(&mut **s).poll_shutdown(cx),
        }
    }
}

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

/// Returns `true` if `ip` is a loopback, private, link-local, multicast, broadcast, unspecified,
/// CGNAT, FakeIP/benchmark, documentation, or reserved IPv4/IPv6 address that MUST be blocked from
/// VM egress to protect the host network and LAN.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || o[0] == 0 // 0.0.0.0/8 ("this network")
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments 192.0.0.0/24
                || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1 192.0.2.0/24
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // Benchmark / FakeIP 198.18.0.0/15
                || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2 198.51.100.0/24
                || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3 203.0.113.0/24
                || o[0] >= 240 // Reserved 240.0.0.0/4 (incl. broadcast)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            // Block ::, ::1, and deprecated IPv4-compatible ::a.b.c.d (::/96)
            if segs[0] == 0
                && segs[1] == 0
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0
            {
                return true;
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (segs[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
                || (segs[0] & 0xffc0) == 0xfec0 // Deprecated site-local fec0::/10
                || (segs[0] == 0x2001 && segs[1] == 0x0db8) // Documentation 2001:db8::/32
        }
    }
}

/// Returns true if an IPv4 address is a private, loopback, link-local, or multicast host/LAN address
/// that MUST be blocked from VM egress to protect the host network.
pub fn is_blocked_private_ipv4(ip: Ipv4Addr) -> bool {
    is_blocked_ip(IpAddr::V4(ip))
}

/// Strictly validate a public DNS hostname per RFC 1035/1123:
/// - Total length 1..=253 bytes (after optional single trailing dot)
/// - At least 2 labels, each 1..=63 bytes, ASCII `[a-zA-Z0-9_-]`, no leading/trailing `-`
/// - Rejects control chars, CRLF, whitespace, `:`, `/`, `@`, `[`, `]`
/// - Rejects IPv4/IPv6 literals (including numeric/hex/octal shorthands)
/// - Rejects `localhost`, `*.localhost`, `*.local`, `*.internal`, `*.home.arpa`, `*.localdomain`
pub fn validate_public_hostname(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if host
        .bytes()
        .any(|b| !b.is_ascii() || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let h = host.strip_suffix('.').unwrap_or(host);
    if h.is_empty() || h.len() > 253 {
        return false;
    }
    if h.parse::<IpAddr>().is_ok() {
        return false;
    }

    let lower = h.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
        || lower.ends_with(".localdomain")
    {
        return false;
    }

    let mut label_count = 0usize;
    let mut last_label = "";
    for label in h.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return false;
        }
        label_count += 1;
        last_label = label;
    }

    if label_count < 2 {
        return false;
    }

    // TLD must be purely alphabetic (len >= 2) or valid punycode (`xn--...`),
    // rejecting numeric/octal/hex IPv4 shorthands like `127.1` or `0x7f.0.0.1`.
    let last_lower = last_label.to_ascii_lowercase();
    (last_lower.len() >= 2 && last_lower.bytes().all(|b| b.is_ascii_alphabetic()))
        || (last_lower.starts_with("xn--") && last_lower.len() > 4)
}

fn configure_tcp_keepalive(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let fd = stream.as_raw_fd();
        let enable: libc::c_int = 1;
        let idle_secs: libc::c_int = 30;
        let intvl_secs: libc::c_int = 10;
        let probes: libc::c_int = 3;
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_KEEPALIVE,
                (&enable as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            #[cfg(target_os = "macos")]
            {
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPALIVE,
                    (&idle_secs as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPINTVL,
                    (&intvl_secs as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPCNT,
                    (&probes as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
            #[cfg(target_os = "linux")]
            {
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPIDLE,
                    (&idle_secs as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPINTVL,
                    (&intvl_secs as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                let _ = libc::setsockopt(
                    fd,
                    libc::IPPROTO_TCP,
                    libc::TCP_KEEPCNT,
                    (&probes as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
    }
}

fn validate_tunnel_target(target: &TunnelTarget) -> GatewayResult<()> {
    match target {
        TunnelTarget::Ipv4(ip, _) => {
            if is_blocked_ip(IpAddr::V4(*ip)) {
                return Err(GatewayError::KillSwitchBlocked(format!(
                    "blocked direct VM access to private/host IP {ip}"
                )));
            }
        }
        TunnelTarget::Domain(host, _) => {
            if !validate_public_hostname(host) {
                return Err(GatewayError::KillSwitchBlocked(format!(
                    "blocked VM access to invalid or private hostname '{host}'"
                )));
            }
        }
    }
    Ok(())
}

fn default_tls_client_config() -> Arc<ClientConfig> {
    static TLS_CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(TLS_CFG.get_or_init(|| {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("valid default rustls protocol versions")
            .with_root_certificates(root_store)
            .with_no_client_auth();
        Arc::new(cfg)
    }))
}

/// Dial an upstream TCP tunnel strictly through the unified egress policy
/// (SOCKS5 with remote DNS `ATYP=0x03`, HTTP CONNECT, or TLS-encrypted HTTPS CONNECT),
/// honoring Kill Switch fail-closed rules.
pub async fn dial_tunnel(
    cfg: &StaticProxyConfig,
    target: &TunnelTarget,
    timeout: Duration,
) -> GatewayResult<TunnelStream> {
    validate_tunnel_target(target)?;

    match resolve_egress_route(cfg)? {
        EgressRoute::StaticProxy(spec) => dial_via_proxy_spec(&spec, target, timeout, "static").await,
        EgressRoute::HostSystemProxy(sys_proxy) => {
            dial_via_proxy_spec(&sys_proxy, target, timeout, "host system").await
        }
        EgressRoute::HostDirect => {
            let deadline = Instant::now() + timeout;
            let validated_addrs: Vec<SocketAddr> = match target {
                TunnelTarget::Ipv4(ip, port) => vec![SocketAddr::new(IpAddr::V4(*ip), *port)],
                TunnelTarget::Domain(host, port) => {
                    let resolved: Vec<SocketAddr> = tokio::time::timeout(
                        timeout,
                        tokio::net::lookup_host((host.as_str(), *port)),
                    )
                    .await
                    .map_err(|_| {
                        GatewayError::KillSwitchBlocked(format!(
                            "DNS lookup timeout for {host}:{port}"
                        ))
                    })?
                    .map_err(|e| GatewayError::KillSwitchBlocked(e.to_string()))?
                    .collect();

                    if resolved.is_empty() {
                        return Err(GatewayError::KillSwitchBlocked(format!(
                            "DNS lookup returned no addresses for {host}:{port}"
                        )));
                    }
                    // Reject if ANY resolved address is private/loopback/reserved (anti-DNS-rebinding).
                    for addr in &resolved {
                        if is_blocked_ip(addr.ip()) {
                            return Err(GatewayError::KillSwitchBlocked(format!(
                                "blocked DNS resolution for '{host}' to private/host IP {}",
                                addr.ip()
                            )));
                        }
                    }
                    resolved
                }
            };

            let mut last_err = None;
            for addr in validated_addrs {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(GatewayError::KillSwitchBlocked(format!(
                        "connect timeout to {}:{}",
                        target.host_string(),
                        target.port()
                    )));
                }
                match tokio::time::timeout(remaining, TcpStream::connect(addr)).await {
                    Ok(Ok(stream)) => {
                        configure_tcp_keepalive(&stream);
                        return Ok(TunnelStream::Plain(stream));
                    }
                    Ok(Err(e)) => last_err = Some(e.to_string()),
                    Err(_) => {
                        return Err(GatewayError::KillSwitchBlocked(format!(
                            "connect timeout to {addr}"
                        )));
                    }
                }
            }
            Err(GatewayError::KillSwitchBlocked(last_err.unwrap_or_else(
                || {
                    format!(
                        "failed to connect to {}:{}",
                        target.host_string(),
                        target.port()
                    )
                },
            )))
        }
    }
}

async fn dial_via_proxy_spec(
    spec: &StaticProxySpec,
    target: &TunnelTarget,
    timeout: Duration,
    label: &str,
) -> GatewayResult<TunnelStream> {
    let fut = async {
        match spec.scheme {
            ProxyScheme::Socks5 => dial_socks5(spec, target).await.map(TunnelStream::Plain),
            ProxyScheme::Http => dial_http_connect(spec, target)
                .await
                .map(TunnelStream::Plain),
            ProxyScheme::Https => {
                dial_https_connect_with_tls(spec, target, default_tls_client_config()).await
            }
        }
    };

    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| {
            GatewayError::KillSwitchBlocked(format!(
                "{label} proxy tunnel timeout ({})",
                spec.redacted_display()
            ))
        })?
}

async fn dial_socks5(spec: &StaticProxySpec, target: &TunnelTarget) -> GatewayResult<TcpStream> {
    validate_tunnel_target(target)?;
    let mut stream = TcpStream::connect((spec.host.as_str(), spec.port))
        .await
        .map_err(|e| {
            GatewayError::KillSwitchBlocked(format!(
                "SOCKS5 proxy unreachable ({}): {e}",
                spec.redacted_display()
            ))
        })?;
    configure_tcp_keepalive(&stream);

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

    // Build CONNECT request (ATYP=0x03 DOMAINNAME guarantees remote DNS resolution at exit IP)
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

async fn perform_http_connect_handshake<S>(
    stream: &mut S,
    spec: &StaticProxySpec,
    target: &TunnelTarget,
) -> GatewayResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    validate_tunnel_target(target)?;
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
    stream
        .flush()
        .await
        .map_err(|e| GatewayError::KillSwitchBlocked(format!("HTTP CONNECT flush: {e}")))?;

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
    if !resp_buf.ends_with(b"\r\n\r\n") {
        return Err(GatewayError::KillSwitchBlocked(
            "HTTP CONNECT response header too large or unterminated".into(),
        ));
    }

    let head = String::from_utf8_lossy(&resp_buf);
    let status_line = head.lines().next().unwrap_or("");
    let ok_200 = status_line.starts_with("HTTP/")
        && status_line.split_whitespace().nth(1) == Some("200");
    if !ok_200 {
        return Err(GatewayError::KillSwitchBlocked(format!(
            "HTTP CONNECT rejected: {status_line}"
        )));
    }
    Ok(())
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
    configure_tcp_keepalive(&stream);
    perform_http_connect_handshake(&mut stream, spec, target).await?;
    Ok(stream)
}

async fn dial_https_connect_with_tls(
    spec: &StaticProxySpec,
    target: &TunnelTarget,
    tls_config: Arc<ClientConfig>,
) -> GatewayResult<TunnelStream> {
    validate_tunnel_target(target)?;
    let tcp = TcpStream::connect((spec.host.as_str(), spec.port))
        .await
        .map_err(|e| {
            GatewayError::KillSwitchBlocked(format!(
                "HTTPS proxy unreachable ({}): {e}",
                spec.redacted_display()
            ))
        })?;
    configure_tcp_keepalive(&tcp);

    let host_clean = spec
        .host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let server_name = ServerName::try_from(host_clean).map_err(|_| {
        GatewayError::KillSwitchBlocked(format!(
            "invalid TLS server name for HTTPS proxy: {}",
            spec.host
        ))
    })?;

    let connector = TlsConnector::from(tls_config);
    let mut tls_stream = connector.connect(server_name, tcp).await.map_err(|e| {
        GatewayError::KillSwitchBlocked(format!(
            "HTTPS proxy TLS handshake failed ({}): {e}",
            spec.redacted_display()
        ))
    })?;

    // Proxy-Authorization and CONNECT are sent ONLY after TLS encryption is established.
    perform_http_connect_handshake(&mut tls_stream, spec, target).await?;
    Ok(TunnelStream::Tls(Box::new(tls_stream)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::ServerConfig;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    const TEST_CERT_DER_B64: &str = "MIIBaDCCAQ+gAwIBAgIUAKUdS4dV2A66y0OM7Evy2Iyz5rAwCgYIKoZIzj0EAwIwFDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MTIwNDAwMzE0N1oYDzIxMjYxMTEwMDAzMTQ3WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAQVLI8tLfu7Zb69rdyomIzxa59zoOtB9D8pF2uduRSsKFYYLKuUbxjK3xl5e5n+7AII2nOfWdREkZ4jOUS7+6bkoz0wOzAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEwHQYDVR0OBBYEFJ4GiIUCgbGquc9XpK9GMCGWhqWpMAoGCCqGSM49BAMCA0cAMEQCIAKsUOZoroEZrgFEgd27fV0ObJ5Gvx5tsPlwpyNGPLD9AiBMxkgONzqM0axVMqd4kncnXt4wzm5uBpnqDkxiV03TIw==";
    const TEST_KEY_DER_B64: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgfzGfCFWpZOjma3apoArxN0ca5SKcsKCs3UAplSgLymmhRANCAAQVLI8tLfu7Zb69rdyomIzxa59zoOtB9D8pF2uduRSsKFYYLKuUbxjK3xl5e5n+7AII2nOfWdREkZ4jOUS7+6bk";

    #[tokio::test]
    async fn http_and_https_tls_connect_work_and_protect_credentials() {
        // 1. Plain HTTP CONNECT proxy
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = http_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = s.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT api.anthropic.com:443 HTTP/1.1\r\n"));
            assert!(req.contains(&format!(
                "Proxy-Authorization: Basic {}\r\n",
                BASE64.encode("user@corp:p@ss+1")
            )));
            s.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut echo = [0u8; 64];
            let rn = s.read(&mut echo).await.unwrap();
            s.write_all(&echo[..rn]).await.unwrap();
        });

        let http_spec = StaticProxySpec::parse(&format!(
            "http://user%40corp:p%40ss+1@127.0.0.1:{http_port}"
        ))
        .unwrap();
        let mut s1 = dial_http_connect(&http_spec, &TunnelTarget::Domain("api.anthropic.com".into(), 443))
            .await
            .unwrap();
        s1.write_all(b"PING-HTTP").await.unwrap();
        let mut out1 = [0u8; 9];
        s1.read_exact(&mut out1).await.unwrap();
        assert_eq!(&out1, b"PING-HTTP");

        // 2. Real TLS HTTPS CONNECT proxy (verifies TLS handshake completes before CONNECT/auth!)
        let cert_der = BASE64.decode(TEST_CERT_DER_B64).unwrap();
        let key_der = BASE64.decode(TEST_KEY_DER_B64).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server_cfg = ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

        let https_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let https_port = https_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = https_listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            let mut buf = [0u8; 1024];
            let n = tls.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT api.anthropic.com:443 HTTP/1.1\r\n"));
            assert!(req.contains(&format!(
                "Proxy-Authorization: Basic {}\r\n",
                BASE64.encode("alice:tls+secret")
            )));
            tls.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut echo = [0u8; 64];
            let rn = tls.read(&mut echo).await.unwrap();
            tls.write_all(&echo[..rn]).await.unwrap();
        });

        let mut root_store = rustls::RootCertStore::empty();
        root_store
            .add(CertificateDer::from(cert_der))
            .unwrap();
        let client_tls = Arc::new(
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(root_store)
                .with_no_client_auth(),
        );
        let https_spec = StaticProxySpec::parse(&format!(
            "https://alice:tls+secret@127.0.0.1:{https_port}"
        ))
        .unwrap();
        let mut s2 = dial_https_connect_with_tls(
            &https_spec,
            &TunnelTarget::Domain("api.anthropic.com".into(), 443),
            client_tls,
        )
        .await
        .unwrap();
        s2.write_all(b"PING-TLS").await.unwrap();
        let mut out2 = [0u8; 8];
        s2.read_exact(&mut out2).await.unwrap();
        assert_eq!(&out2, b"PING-TLS");
    }

    #[tokio::test]
    async fn blocks_private_loopback_ipv6_fakeip_and_crlf_targets() {
        for blocked_ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.5",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.9.9",
            "198.19.255.1",
            "240.0.0.1",
            "0.0.0.0",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "::ffff:198.18.0.2",
        ] {
            let ip: IpAddr = blocked_ip.parse().unwrap();
            assert!(is_blocked_ip(ip), "expected {blocked_ip} to be blocked");
        }
        assert!(!is_blocked_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_blocked_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_blocked_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(!is_blocked_ip("::ffff:1.1.1.1".parse().unwrap()));

        assert!(validate_public_hostname("api.anthropic.com"));
        assert!(validate_public_hostname("_srv.api.example.com"));
        for bad_host in [
            "127.0.0.1",
            "localhost",
            "foo.localhost",
            "mac.local",
            "db.internal",
            "router.home.arpa",
            "[::1]",
            "::1",
            "192.168.1.1",
            "198.18.9.9",
            "evil.com\r\nProxy-Authorization: leaked",
            "evil.com:443",
            "evil host.com",
            "singlelabel",
        ] {
            assert!(
                !validate_public_hostname(bad_host),
                "expected '{bad_host}' to be rejected"
            );
        }

        // dial_tunnel in HostDirect mode must reject all private/loopback/CRLF targets with KillSwitchBlocked
        let direct_cfg = StaticProxyConfig {
            enabled: false,
            kill_switch: false,
            ..Default::default()
        };
        for target in [
            TunnelTarget::Ipv4(Ipv4Addr::new(127, 0, 0, 1), 80),
            TunnelTarget::Ipv4(Ipv4Addr::new(192, 168, 1, 1), 80),
            TunnelTarget::Ipv4(Ipv4Addr::new(198, 18, 9, 9), 443),
            TunnelTarget::Domain("127.0.0.1".into(), 80),
            TunnelTarget::Domain("localhost".into(), 80),
            TunnelTarget::Domain("[::1]".into(), 80),
            TunnelTarget::Domain("192.168.1.1".into(), 80),
            TunnelTarget::Domain("198.18.9.9".into(), 443),
            TunnelTarget::Domain("evil.com\r\nX-Test: 1".into(), 443),
        ] {
            let res = dial_tunnel(&direct_cfg, &target, Duration::from_secs(1)).await;
            assert!(
                matches!(res, Err(GatewayError::KillSwitchBlocked(_))),
                "expected KillSwitchBlocked for {target:?}"
            );
        }
    }
}
