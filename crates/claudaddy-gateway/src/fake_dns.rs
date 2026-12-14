use std::collections::HashMap;
use std::net::Ipv4Addr;

/// Synthetic FakeIP DNS responder (RFC 2544 `198.18.0.0/15` pool).
///
/// Guarantees **0% host DNS leakage**: guest DNS queries NEVER invoke the host OS resolver.
/// Instead, every domain receives a deterministic FakeIP (`198.18.x.y`), and when the VM opens
/// a TCP socket to that FakeIP, the L2/L3 gateway resolves it back to the domain name and dials
/// the residential SOCKS5 (`ATYP=DOMAINNAME`) or HTTP `CONNECT` proxy so DNS resolves remotely
/// at the static residential exit node.
#[derive(Debug)]
pub struct FakeDnsTable {
    next_offset: u32,
    domain_to_ip: HashMap<String, Ipv4Addr>,
    ip_to_domain: HashMap<Ipv4Addr, String>,
}

impl Default for FakeDnsTable {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDnsTable {
    pub fn new() -> Self {
        Self {
            next_offset: 2, // 198.18.0.2 .. 198.19.255.254
            domain_to_ip: HashMap::new(),
            ip_to_domain: HashMap::new(),
        }
    }

    pub fn is_fake_ip(ip: Ipv4Addr) -> bool {
        let o = ip.octets();
        o[0] == 198 && (o[1] == 18 || o[1] == 19)
    }

    pub fn allocate(&mut self, domain: &str) -> Ipv4Addr {
        let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
        if let Some(&ip) = self.domain_to_ip.get(&normalized) {
            return ip;
        }

        // Wrap safely inside 198.18.0.2..198.19.255.254 (131,068 addresses)
        let offset = self.next_offset;
        self.next_offset = if self.next_offset >= 0x0001_FFFD {
            2
        } else {
            self.next_offset + 1
        };

        let b1 = 18 + ((offset >> 16) as u8 & 1);
        let b2 = ((offset >> 8) & 0xFF) as u8;
        let b3 = (offset & 0xFF) as u8;
        let ip = Ipv4Addr::new(198, b1, b2, b3);

        if let Some(old_domain) = self.ip_to_domain.insert(ip, normalized.clone()) {
            self.domain_to_ip.remove(&old_domain);
        }
        self.domain_to_ip.insert(normalized, ip);
        ip
    }

    pub fn lookup_domain(&self, ip: Ipv4Addr) -> Option<&str> {
        self.ip_to_domain.get(&ip).map(String::as_str)
    }

    /// Process a raw RFC 1035 DNS wire query packet and build a synthetic DNS wire response.
    pub fn handle_dns_query(&mut self, query: &[u8]) -> Option<Vec<u8>> {
        if query.len() < 12 {
            return None;
        }
        let tx_id = &query[0..2];
        let flags_in = u16::from_be_bytes([query[2], query[3]]);
        let qdcount = u16::from_be_bytes([query[4], query[5]]);
        if qdcount == 0 {
            return None;
        }

        let (domain, next_pos) = parse_dns_qname(query, 12)?;
        if next_pos + 4 > query.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([query[next_pos], query[next_pos + 1]]);
        let qclass = u16::from_be_bytes([query[next_pos + 2], query[next_pos + 3]]);
        let question_slice = &query[12..next_pos + 4];

        let rd = flags_in & 0x0100;

        // Validate hostname strictly against RFC 1035/1123 and private/local/IP blocklists.
        // Return NXDOMAIN (RCODE=3) with 0 answers so guests fail fast without allocating a FakeIP.
        if !crate::tunnel::validate_public_hostname(&domain) {
            let flags_nxdomain: u16 = 0x8080 | rd | 0x0003;
            let mut resp = Vec::with_capacity(question_slice.len() + 12);
            resp.extend_from_slice(tx_id);
            resp.extend_from_slice(&flags_nxdomain.to_be_bytes());
            resp.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
            resp.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT = 0
            resp.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
            resp.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
            resp.extend_from_slice(question_slice);
            return Some(resp);
        }

        // QR=1 (response), RA=1 (recursion available), RCODE=0 (NOERROR)
        let flags_out: u16 = 0x8080 | rd;

        let mut resp = Vec::with_capacity(question_slice.len() + 32);
        resp.extend_from_slice(tx_id);
        resp.extend_from_slice(&flags_out.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1

        // Only synthesize A records (QTYPE=1, QCLASS=IN=1).
        // For AAAA (28) / HTTPS (65) / others, return NOERROR with 0 answers so guests cleanly use IPv4 FakeIP.
        if qtype == 1 && qclass == 1 && !domain.is_empty() {
            let ip = self.allocate(&domain);
            resp.extend_from_slice(&1u16.to_be_bytes()); // ANCOUNT = 1
            resp.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
            resp.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
            resp.extend_from_slice(question_slice);

            // Answer RR: pointer to offset 12 (0xC00C)
            resp.extend_from_slice(&[0xC0, 0x0C]);
            resp.extend_from_slice(&1u16.to_be_bytes()); // TYPE = A
            resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS = IN
            resp.extend_from_slice(&10u32.to_be_bytes()); // TTL = 10s
            resp.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH = 4
            resp.extend_from_slice(&ip.octets());
        } else {
            resp.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT = 0
            resp.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
            resp.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
            resp.extend_from_slice(question_slice);
        }

        Some(resp)
    }
}

fn parse_dns_qname(packet: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut total_len = 0usize;
    let mut hops = 0usize;
    while offset < packet.len() && hops < 128 {
        hops += 1;
        let len = packet[offset] as usize;
        if len == 0 {
            return Some((labels.join("."), offset + 1));
        }
        // Compression pointer is not expected in question section, and label length must be 1..=63.
        if (len & 0xC0) != 0 || len > 63 {
            return None;
        }
        offset += 1;
        if offset + len > packet.len() {
            return None;
        }
        total_len += if labels.is_empty() { len } else { len + 1 };
        if total_len > 253 {
            return None;
        }
        let label = std::str::from_utf8(&packet[offset..offset + len]).ok()?;
        labels.push(label.to_string());
        offset += len;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn build_test_dns_query(domain: &str, qtype: u16) -> Vec<u8> {
        let mut p = vec![
            0x12, 0x34, // tx id
            0x01, 0x00, // standard query RD=1
            0x00, 0x01, // qdcount=1
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        for label in domain.split('.') {
            p.push(label.len() as u8);
            p.extend_from_slice(label.as_bytes());
        }
        p.push(0);
        p.extend_from_slice(&qtype.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // IN
        p
    }

    #[test]
    fn fake_dns_synthesizes_a_record_and_suppresses_aaaa() {
        let mut dns = FakeDnsTable::new();
        let q = build_test_dns_query("api.anthropic.com", 1);
        let resp = dns.handle_dns_query(&q).unwrap();

        assert_eq!(&resp[0..2], &[0x12, 0x34]);
        assert_eq!(u16::from_be_bytes([resp[6], resp[7]]), 1); // ANCOUNT=1
        let ip_bytes = &resp[resp.len() - 4..];
        let ip = Ipv4Addr::new(ip_bytes[0], ip_bytes[1], ip_bytes[2], ip_bytes[3]);
        assert!(FakeDnsTable::is_fake_ip(ip));
        assert_eq!(dns.lookup_domain(ip), Some("api.anthropic.com"));

        // AAAA query returns NOERROR with 0 answers
        let q6 = build_test_dns_query("api.anthropic.com", 28);
        let r6 = dns.handle_dns_query(&q6).unwrap();
        assert_eq!(u16::from_be_bytes([r6[6], r6[7]]), 0);
    }

    #[test]
    fn fake_dns_rejects_private_loopback_ip_literals_and_crlf_qnames() {
        let mut dns = FakeDnsTable::new();
        for bad in [
            "127.0.0.1",
            "localhost",
            "sub.localhost",
            "printer.local",
            "host.internal",
            "router.home.arpa",
            "[::1]",
            "192.168.1.1",
            "198.18.9.9",
            "evil.com\r\nX-Injected: 1",
            "evil.com:443",
            "bad host.com",
        ] {
            let q = build_test_dns_query(bad, 1);
            let resp = dns.handle_dns_query(&q).unwrap();
            let flags = u16::from_be_bytes([resp[2], resp[3]]);
            let rcode = flags & 0x000F;
            let ancount = u16::from_be_bytes([resp[6], resp[7]]);
            assert_eq!(rcode, 3, "expected NXDOMAIN for '{bad}'");
            assert_eq!(ancount, 0, "expected 0 answers for '{bad}'");
        }
        assert!(dns.ip_to_domain.is_empty());

        // Overlong QNAME (>253 bytes) returns None
        let overlong = format!(
            "{}.{}.{}.{}.com",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(63)
        );
        assert!(overlong.len() > 253);
        let q_long = build_test_dns_query(&overlong, 1);
        assert!(dns.handle_dns_query(&q_long).is_none());
    }
}
