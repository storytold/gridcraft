//! Address checks and bounded DNS resolution for web fetches.
//!
//! Every resolved IP must be publicly routable so a workbook cannot reach loopback, private LANs,
//! link-local metadata endpoints, multicast, documentation or other reserved ranges.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Instant;

/// Why resolving a host failed before any HTTP connection opened.
pub(crate) enum ResolveError {
    TimedOut,
    NotFound,
}

/// Whether `ip` is a publicly routable address.
///
/// IPv4-mapped IPv6 (`::ffff:0:0/96`), well-known NAT64 (`64:ff9b::/96`), 6to4 (`2002::/16`) and
/// Teredo (`2001:0::/32`) carry embedded IPv4 targets; those targets must pass the IPv4 rules too.
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    let refused = a == 0 // 0.0.0.0/8 unspecified / "this network"
        || a == 10 // 10.0.0.0/8 private (RFC 1918)
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 shared / CGNAT (RFC 6598)
        || a == 127 // 127.0.0.0/8 loopback
        || (a == 169 && b == 254) // 169.254.0.0/16 link-local and cloud metadata
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 private (RFC 1918)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF protocol assignments
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 documentation (TEST-NET-1)
        || (a == 192 && b == 88 && c == 99) // 192.88.99.0/24 deprecated 6to4 relay
        || (a == 192 && b == 168) // 192.168.0.0/16 private (RFC 1918)
        || (a == 198 && (18..=19).contains(&b)) // 198.18.0.0/15 benchmarking
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 documentation (TEST-NET-2)
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 documentation (TEST-NET-3)
        || a >= 224; // 224.0.0.0/4 multicast, 240.0.0.0/4 reserved, 255.255.255.255 broadcast
    !refused
}

fn is_public_v6(v6: Ipv6Addr) -> bool {
    let seg = v6.segments();
    // Well-known NAT64 prefix (64:ff9b::/96, RFC 6052): check the synthesized IPv4 target.
    // Local-use NAT64 (64:ff9b:1::/48, RFC 8215) falls outside 2000::/3 and is refused wholesale.
    if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
        return is_public_v4(ipv4_from_segments(seg[6], seg[7]));
    }
    // Only global unicast (2000::/3) is reachable on the public internet. Refusing everything
    // outside it covers ::/128, ::1/128, deprecated ::/96 IPv4-compatible, ::ffff:0:0:0/96 SIIT,
    // 100::/64 discard, fc00::/7 ULA, fe80::/10 link-local, fec0::/10 site-local and ff00::/8 multicast.
    if (seg[0] & 0xe000) != 0x2000 {
        return false;
    }
    // 2002::/16 (6to4): the embedded IPv4 target sits in segments 1..=2.
    if seg[0] == 0x2002 {
        return is_public_v4(ipv4_from_segments(seg[1], seg[2]));
    }
    // 2001:0000::/32 (Teredo, RFC 4380): server is in segments 2..=3, bit-flipped client in 6..=7.
    if seg[0] == 0x2001 && seg[1] == 0x0000 {
        let server = ipv4_from_segments(seg[2], seg[3]);
        let client = ipv4_from_segments(!seg[6], !seg[7]);
        return is_public_v4(server) && is_public_v4(client);
    }
    let reserved = (seg[0] == 0x2001 && seg[1] == 0x0db8) // 2001:db8::/32 documentation (RFC 3849)
        || (seg[0] == 0x3fff && (seg[1] & 0xf000) == 0x0000) // 3fff::/20 documentation (RFC 9637)
        || (seg[0] == 0x2001 && seg[1] == 0x0002 && seg[2] == 0x0000) // 2001:2::/48 benchmarking
        || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x0010) // 2001:10::/28 ORCHID
        || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x0020); // 2001:20::/28 ORCHIDv2
    !reserved
}

fn ipv4_from_segments(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
}

/// Checks that every resolved address is allowed. Mixed records (one public, one private) fail.
pub(crate) fn all_allowed(addrs: &[SocketAddr], allow_loopback: bool) -> bool {
    !addrs.is_empty() && addrs.iter().all(|a| is_public_ip(a.ip()) || (allow_loopback && a.ip().is_loopback()))
}

/// Monotonic clock reading. Only compiled off wasm32, where `Instant::now` is safe.
#[expect(clippy::disallowed_methods, reason = "only compiled off wasm32; see clippy.toml")]
pub(crate) fn now() -> Instant {
    Instant::now()
}

/// Resolves `(host, port)` under `deadline`.
///
/// `to_socket_addrs` has no timeout of its own, so the lookup runs on a helper thread and is
/// abandoned once the deadline expires.
pub(crate) fn resolve_bounded(host: &str, port: u16, deadline: Instant) -> Result<Vec<SocketAddr>, ResolveError> {
    let remaining = deadline.saturating_duration_since(now());
    if remaining.is_zero() {
        return Err(ResolveError::TimedOut);
    }
    let (tx, rx) = mpsc::channel();
    let host = host.to_string();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send((host.as_str(), port).to_socket_addrs());
        })
        .map_err(|_| ResolveError::NotFound)?;
    match rx.recv_timeout(remaining) {
        Ok(Ok(addrs)) => Ok(addrs.collect()),
        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => Err(ResolveError::NotFound),
        Err(RecvTimeoutError::Timeout) => Err(ResolveError::TimedOut),
    }
}

/// Resolver pinned to the exact addresses already validated for one hop, preventing DNS rebinding.
#[derive(Debug)]
pub(crate) struct FixedResolver(pub(crate) Vec<SocketAddr>);

impl ureq::unversioned::resolver::Resolver for FixedResolver {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut out = <Self as ureq::unversioned::resolver::Resolver>::empty(self);
        for addr in &self.0 {
            if out.try_push(*addr).is_err() {
                break;
            }
        }
        if out.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, SocketAddr};

    use super::{all_allowed, is_public_ip};

    #[test]
    fn address_rules_table() {
        let cases: &[(&str, bool)] = &[
            // Allowed public IPv4
            ("1.1.1.1", true),
            ("8.8.8.8", true),
            ("93.184.216.34", true),
            ("100.63.255.255", true),
            ("100.128.0.1", true),
            ("172.15.255.255", true),
            ("172.32.0.1", true),
            ("192.169.0.1", true),
            ("198.17.255.255", true),
            ("198.20.0.1", true),
            // Refused IPv4: unspecified, private, shared, loopback, link-local, documentation,
            // benchmarking, protocol assignments, multicast, reserved, broadcast
            ("0.0.0.0", false),
            ("0.1.2.3", false),
            ("10.0.0.1", false),
            ("100.64.0.1", false),
            ("100.127.255.255", false),
            ("127.0.0.1", false),
            ("127.8.8.8", false),
            ("169.254.169.254", false),
            ("172.16.0.1", false),
            ("172.31.255.255", false),
            ("192.0.0.1", false),
            ("192.0.2.1", false),
            ("192.88.99.1", false),
            ("192.168.0.5", false),
            ("198.18.0.1", false),
            ("198.19.255.255", false),
            ("198.51.100.1", false),
            ("203.0.113.1", false),
            ("224.0.0.1", false),
            ("239.255.255.250", false),
            ("240.0.0.1", false),
            ("255.255.255.255", false),
            // Allowed public IPv6
            ("2606:2800:220:1::1", true),
            ("2001:4860:4860::8888", true),
            ("2a00:1450:4001::1", true),
            // Refused IPv6: unspecified, loopback, discard, ULA, link-local, site-local, multicast,
            // documentation (RFC 3849 & RFC 9637), benchmarking, ORCHID, unallocated
            ("::", false),
            ("::1", false),
            ("100::1", false),
            ("fc00::1", false),
            ("fd12:3456::1", false),
            ("fe80::1", false),
            ("fec0::1", false),
            ("ff02::1", false),
            ("2001:db8::1", false),
            ("3fff::1", false),
            ("3fff:0fff::1", false),
            ("2001:2::1", false),
            ("2001:10::1", false),
            ("2001:20::1", false),
            ("4000::1", false),
            // IPv4-mapped, IPv4-compatible and SIIT forms
            ("::ffff:93.184.216.34", true),
            ("::ffff:127.0.0.1", false),
            ("::ffff:10.1.2.3", false),
            ("::ffff:169.254.169.254", false),
            ("::ffff:192.0.2.1", false),
            ("::ffff:224.0.0.1", false),
            ("::ffff:0.0.0.0", false),
            ("::93.184.216.34", false),
            ("::127.0.0.1", false),
            ("::ffff:0:93.184.216.34", false),
            // Embedded IPv4: NAT64 (well-known vs local-use), 6to4, Teredo
            ("64:ff9b::5db8:d822", true),
            ("64:ff9b::7f00:1", false),
            ("64:ff9b::0a01:0203", false),
            ("64:ff9b::a9fe:a9fe", false),
            ("64:ff9b::c000:0201", false),
            ("64:ff9b:1::5db8:d822", false),
            ("2002:5db8:d822::1", true),
            ("2002:7f00:1::", false),
            ("2002:a9fe:a9fe::", false),
            ("2002:c000:0201::", false),
            // Teredo: public server (93.184.216.34) and public client (8.8.8.8 flipped -> f7f7:f7f7)
            ("2001:0:5db8:d822::f7f7:f7f7", true),
            // Teredo: private server (192.168.0.1) with public client
            ("2001:0:c0a8:1::f7f7:f7f7", false),
            // Teredo: public server with loopback client (127.0.0.1 flipped -> 80ff:fffe)
            ("2001:0:5db8:d822::80ff:fffe", false),
            // Teredo: public server with documentation client (192.0.2.1 flipped -> 3fff:fdfe)
            ("2001:0:5db8:d822::3fff:fdfe", false),
        ];

        for &(text, expected) in cases {
            let ip: IpAddr = text.parse().expect("valid IP literal");
            assert_eq!(is_public_ip(ip), expected, "unexpected result for {text}");
        }
    }

    #[test]
    fn mixed_public_and_private_records_are_refused() {
        let public: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let private: SocketAddr = "192.168.0.5:443".parse().unwrap();
        assert!(all_allowed(&[public], false));
        assert!(!all_allowed(&[public, private], false));
        assert!(!all_allowed(&[], false));
    }
}
