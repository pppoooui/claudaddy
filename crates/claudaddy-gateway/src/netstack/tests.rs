use super::*;
use claudaddy_core::StaticProxyConfig;
use std::os::unix::net::UnixDatagram;
use std::time::Duration;
use tokio::net::TcpListener;

async fn spawn_mock_socks5_server<F, Fut>(handler: F) -> u16
where
    F: Fn(TcpStream, String, u16) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut greet = [0u8; 4];
                if s.read_exact(&mut greet).await.is_err() {
                    return;
                }
                let _ = s.write_all(&[0x05, 0x02]).await;

                let mut ulen = [0u8; 2];
                if s.read_exact(&mut ulen).await.is_err() {
                    return;
                }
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
                if s.read_exact(&mut hdr).await.is_err() {
                    return;
                }
                assert_eq!(hdr[3], 0x03);
                let mut dlen = [0u8; 1];
                let _ = s.read_exact(&mut dlen).await;
                let mut domain = vec![0u8; dlen[0] as usize];
                let _ = s.read_exact(&mut domain).await;
                let mut pbuf = [0u8; 2];
                let _ = s.read_exact(&mut pbuf).await;
                let target_port = u16::from_be_bytes(pbuf);
                let domain_str = String::from_utf8(domain).unwrap();

                let _ = s
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await;

                handler(s, domain_str, target_port).await;
            });
        }
    });

    port
}

async fn resolve_fake_ip(
    guest_sock: &tokio::net::UnixDatagram,
    guest_mac: EthernetAddress,
    domain: &str,
) -> Ipv4Addr {
    let dns_q = crate::fake_dns::tests::build_test_dns_query(domain, 1);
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
    Ipv4Addr::new(
        ans[ans.len() - 4],
        ans[ans.len() - 3],
        ans[ans.len() - 2],
        ans[ans.len() - 1],
    )
}

#[tokio::test]
async fn zero_leak_netstack_routes_fakeip_dns_and_tcp_over_socks5() {
    let seen = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let socks_port = spawn_mock_socks5_server(move |mut s, domain_str, target_port| {
        let seen_inner = Arc::clone(&seen_clone);
        async move {
            seen_inner
                .lock()
                .await
                .push((domain_str.clone(), target_port));
            let mut payload = [0u8; 1024];
            if let Ok(n) = s.read(&mut payload).await
                && n > 0
            {
                let body = String::from_utf8_lossy(&payload[..n]);
                let reply = format!("SOCKS5-OK:{domain_str}:{target_port}:{body}");
                let _ = s.write_all(reply.as_bytes()).await;
            }
            let _ = s.shutdown().await;
        }
    })
    .await;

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

    let fake_ip = resolve_fake_ip(&guest_sock, guest_mac, "api.anthropic.com").await;
    assert!(FakeDnsTable::is_fake_ip(fake_ip));

    let mut guest_sockets = SocketSet::new(vec![]);
    let mut tcp = TcpSocket::new(
        TcpSocketBuffer::new(vec![0u8; 16384]),
        TcpSocketBuffer::new(vec![0u8; 16384]),
    );
    let cx = guest_iface.context();
    tcp.connect(cx, (IpAddress::Ipv4(fake_ip), 443), 49152)
        .unwrap();
    let h = guest_sockets.add(tcp);

    let start = StdInstant::now();
    let mut sent_payload = false;
    let mut received = String::new();
    let mut buf = vec![0u8; 4096];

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
    assert_eq!(
        seen.lock().await.as_slice(),
        &[("api.anthropic.com".to_string(), 443)]
    );
    running.shutdown().await;
}

#[tokio::test]
async fn tcp_half_close_propagates_eof_and_receives_delayed_upstream_reply() {
    // Upstream waits for guest EOF (read_to_end), then sleeps 60ms before sending reply.
    let socks_port = spawn_mock_socks5_server(move |mut s, _, _| async move {
        let mut req = Vec::new();
        let _ = s.read_to_end(&mut req).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        let reply = format!("DELAYED-REPLY:{}", String::from_utf8_lossy(&req));
        let _ = s.write_all(reply.as_bytes()).await;
        let _ = s.shutdown().await;
    })
    .await;

    let (host_end, guest_end) = UnixDatagram::pair().unwrap();
    let cfg = ZeroLeakGatewayConfig {
        profile_id: "vm-halfclose".into(),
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

    let guest_mac = EthernetAddress([0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0x03]);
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

    let fake_ip = resolve_fake_ip(&guest_sock, guest_mac, "halfclose.example.com").await;

    let mut guest_sockets = SocketSet::new(vec![]);
    let mut tcp = TcpSocket::new(
        TcpSocketBuffer::new(vec![0u8; 16384]),
        TcpSocketBuffer::new(vec![0u8; 16384]),
    );
    tcp.connect(guest_iface.context(), (IpAddress::Ipv4(fake_ip), 80), 49153)
        .unwrap();
    let h = guest_sockets.add(tcp);

    let start = StdInstant::now();
    let mut half_closed = false;
    let mut received = String::new();
    let mut buf = vec![0u8; 4096];

    while start.elapsed() < Duration::from_secs(3) {
        let now = SmolInstant::from_millis(start.elapsed().as_millis() as i64);
        guest_iface.poll(now, &mut guest_dev, &mut guest_sockets);
        while let Some(f) = guest_dev.tx_queue.pop_front() {
            guest_sock.send(&f).await.unwrap();
        }
        {
            let sock = guest_sockets.get_mut::<TcpSocket>(h);
            if sock.may_send() && !half_closed {
                sock.send_slice(b"REQ-BODY").unwrap();
                sock.close(); // send FIN immediately while keeping receive side open!
                half_closed = true;
            }
            if sock.can_recv() {
                let mut tmp = [0u8; 1024];
                if let Ok(rn) = sock.recv_slice(&mut tmp)
                    && rn > 0
                {
                    received.push_str(&String::from_utf8_lossy(&tmp[..rn]));
                }
            }
            if sock.state() == TcpState::Closed && !received.is_empty() {
                break;
            }
        }
        if let Ok(Ok(rn)) =
            tokio::time::timeout(Duration::from_millis(10), guest_sock.recv(&mut buf)).await
            && rn > 0
        {
            guest_dev.rx_queue.push_back(buf[..rn].to_vec());
        }
    }

    assert_eq!(received, "DELAYED-REPLY:REQ-BODY");
    running.shutdown().await;
}

#[tokio::test]
async fn tightening_network_lock_terminates_active_long_lived_relay_and_blocks_new() {
    let socks_port = spawn_mock_socks5_server(move |mut s, _, _| async move {
        let mut buf = [0u8; 1024];
        while let Ok(n) = s.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if s.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    })
    .await;

    let (host_end, guest_end) = UnixDatagram::pair().unwrap();
    let cfg = ZeroLeakGatewayConfig {
        profile_id: "vm-lock".into(),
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

    let guest_mac = EthernetAddress([0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0x04]);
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

    let fake_ip = resolve_fake_ip(&guest_sock, guest_mac, "stream.example.com").await;

    let mut guest_sockets = SocketSet::new(vec![]);
    let mut tcp = TcpSocket::new(
        TcpSocketBuffer::new(vec![0u8; 16384]),
        TcpSocketBuffer::new(vec![0u8; 16384]),
    );
    tcp.connect(
        guest_iface.context(),
        (IpAddress::Ipv4(fake_ip), 443),
        49154,
    )
    .unwrap();
    let h = guest_sockets.add(tcp);

    let start = StdInstant::now();
    let mut sent_first = false;
    let mut got_first = false;
    let mut locked_now = false;
    let mut closed_after_lock = false;
    let mut buf = vec![0u8; 4096];

    while start.elapsed() < Duration::from_secs(3) {
        let now = SmolInstant::from_millis(start.elapsed().as_millis() as i64);
        guest_iface.poll(now, &mut guest_dev, &mut guest_sockets);
        while let Some(f) = guest_dev.tx_queue.pop_front() {
            guest_sock.send(&f).await.unwrap();
        }
        {
            let sock = guest_sockets.get_mut::<TcpSocket>(h);
            if sock.may_send() && !sent_first {
                sock.send_slice(b"CHUNK1").unwrap();
                sent_first = true;
            }
            if sock.can_recv() {
                let mut tmp = [0u8; 64];
                if let Ok(rn) = sock.recv_slice(&mut tmp)
                    && &tmp[..rn] == b"CHUNK1"
                {
                    got_first = true;
                }
            }
            if locked_now && sock.state() == TcpState::Closed {
                closed_after_lock = true;
                break;
            }
        }
        if got_first && !locked_now {
            running
                .update_static_proxy(StaticProxyConfig {
                    enabled: false,
                    raw_spec: None,
                    kill_switch: true,
                    ..Default::default()
                })
                .await;
            locked_now = true;
        }
        if let Ok(Ok(rn)) =
            tokio::time::timeout(Duration::from_millis(10), guest_sock.recv(&mut buf)).await
            && rn > 0
        {
            guest_dev.rx_queue.push_back(buf[..rn].to_vec());
        }
    }

    assert!(got_first, "initial chunk should succeed before lock");
    assert!(
        closed_after_lock,
        "existing egress TCP stream must be aborted immediately when network locks"
    );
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
        let mut h = sockets.add(cdp_sock);

        let start = StdInstant::now();
        let mut buf = vec![0u8; 4096];
        let mut replies = 0;

        while start.elapsed() < Duration::from_secs(3) {
            let now = SmolInstant::from_millis(start.elapsed().as_millis() as i64);
            guest_iface.poll(now, &mut guest_dev, &mut sockets);
            while let Some(f) = guest_dev.tx_queue.pop_front() {
                let _ = guest_sock.send(&f).await;
            }

            let sock = sockets.get_mut::<TcpSocket>(h);
            if sock.can_recv() {
                let mut req = [0u8; 1024];
                if let Ok(n) = sock.recv_slice(&mut req)
                    && n > 0
                {
                    assert!(String::from_utf8_lossy(&req[..n]).contains("Connection: close"));
                    assert!(
                        !String::from_utf8_lossy(&req[..n])
                            .to_lowercase()
                            .contains("x-claudaddy-cdp")
                    );
                    let body = r#"{"Browser":"Chromium/131.0"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.send_slice(resp.as_bytes());
                    replies += 1;
                }
            }
            if replies == 1 && sock.send_queue() > 0 {
                // Leave the first connection open like a persistent HTTP server.
                let mut second = TcpSocket::new(
                    TcpSocketBuffer::new(vec![0u8; 16384]),
                    TcpSocketBuffer::new(vec![0u8; 16384]),
                );
                second.listen(9222).unwrap();
                h = sockets.add(second);
            } else if replies == 2 && sock.send_queue() == 0 {
                break;
            }

            if let Ok(Ok(rn)) =
                tokio::time::timeout(Duration::from_millis(5), guest_sock.recv(&mut buf)).await
                && rn > 0
            {
                guest_dev.rx_queue.push_back(buf[..rn].to_vec());
            }
        }
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://127.0.0.1:{host_cdp_port}/json/version");
    assert_eq!(client.get(&url).send().await.unwrap().status(), 403);
    assert_eq!(
        client
            .get(&url)
            .header("x-claudaddy-cdp", "wrong")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for _ in 0..2 {
        let resp: serde_json::Value = client
            .get(&url)
            .header("x-claudaddy-cdp", running.cdp_token())
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert_eq!(resp["Browser"], "Chromium/131.0");
    }
    assert_eq!(running.stats.snapshot().host_forwards_opened, 2);

    guest_task.await.unwrap();
    running.shutdown().await;
}

#[tokio::test]
async fn cdp_shutdown_interrupts_partial_handshake() {
    let (host_end, _guest_end) = UnixDatagram::pair().unwrap();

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

    let mut incomplete = TcpStream::connect(("127.0.0.1", host_cdp_port))
        .await
        .unwrap();
    incomplete.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    running.shutdown().await;
    let result = tokio::time::timeout(Duration::from_secs(1), incomplete.read(&mut [0; 1])).await;
    assert!(
        matches!(result, Ok(Ok(0) | Err(_))),
        "CDP handshake outlived shutdown"
    );
}

#[test]
fn cdp_upgrade_requires_both_headers_and_strips_credentials() {
    let parse = |headers: &str| {
        unix_gateway::parse_cdp_request(
            format!("GET / HTTP/1.1\r\nx-claudaddy-cdp: token\r\n{headers}\r\n\r\n").as_bytes(),
            "token",
        )
    };
    let (bytes, ws) = parse("Connection: keep-alive, UpGrAdE\r\nUpgrade: WebSocket").unwrap();
    assert!(ws);
    assert_eq!(
        bytes,
        b"GET / HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    let (bytes, ws) = parse("Connection: notupgrade\r\nUpgrade: websocket\r\nKeep-Alive: 2\r\nProxy-Connection: keep-alive").unwrap();
    assert!(!ws);
    assert_eq!(bytes, b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
}

#[test]
fn cdp_rejects_duplicates_invalid_headers_and_pipeline() {
    for extra in [
        "X-Claudaddy-CDP: token",
        "x-claudaddy-cdp : token",
        "A: x\ry",
        "A: x\ny",
        "Host: x\r\n\r\nGET / HTTP/1.1",
    ] {
        let data = format!("GET / HTTP/1.1\r\nx-claudaddy-cdp: token\r\n{extra}\r\n\r\n");
        assert!(unix_gateway::parse_cdp_request(data.as_bytes(), "token").is_none());
    }
}
