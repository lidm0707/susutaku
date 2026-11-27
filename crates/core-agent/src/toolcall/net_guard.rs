//! SSRF guard for agent-driven HTTP: agents may only reach public internet
//! addresses — never loopback, private ranges, link-local (cloud metadata),
//! or this host's own services. Checked twice: on the host name before a
//! request, and on every resolved address at connect time (so DNS tricks and
//! redirects cannot reach an internal host either).

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// Host names that always point inside the machine or the cloud network.
const BLOCKED_HOSTS: [&str; 3] = ["localhost", "metadata.google.internal", "metadata"];
/// Name suffixes reserved for local / internal networks.
const BLOCKED_SUFFIXES: [&str; 4] = [".localhost", ".local", ".internal", ".lan"];

/// Shared address space for carrier-grade NAT (100.64.0.0/10).
const CGNAT_FIRST_OCTET: u8 = 100;
const CGNAT_SECOND_MIN: u8 = 64;
const CGNAT_SECOND_MAX: u8 = 127;
/// 198.18.0.0/15 benchmarking range.
const BENCH_FIRST_OCTET: u8 = 198;
const BENCH_SECOND_MIN: u8 = 18;
const BENCH_SECOND_MAX: u8 = 19;
/// 240.0.0.0/4 reserved, 0.0.0.0/8 "this network".
const RESERVED_FIRST_MIN: u8 = 240;
const THIS_NETWORK_FIRST: u8 = 0;
/// IPv6 unique-local fc00::/7 and link-local fe80::/10 prefixes.
const V6_UNIQUE_LOCAL_MASK: u16 = 0xfe00;
const V6_UNIQUE_LOCAL: u16 = 0xfc00;
const V6_LINK_LOCAL_MASK: u16 = 0xffc0;
const V6_LINK_LOCAL: u16 = 0xfe80;

pub const BLOCKED_MESSAGE: &str = "blocked: agents may only reach public internet addresses";

/// Whether `ip` is a routable public address.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    let cgnat = a == CGNAT_FIRST_OCTET && (CGNAT_SECOND_MIN..=CGNAT_SECOND_MAX).contains(&b);
    let bench = a == BENCH_FIRST_OCTET && (BENCH_SECOND_MIN..=BENCH_SECOND_MAX).contains(&b);
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || cgnat
        || bench
        || a == THIS_NETWORK_FIRST
        || a >= RESERVED_FIRST_MIN)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || first & V6_UNIQUE_LOCAL_MASK == V6_UNIQUE_LOCAL
        || first & V6_LINK_LOCAL_MASK == V6_LINK_LOCAL)
}

/// Host-name check before any request: internal names and non-public IP
/// literals are refused. `host` is lower-case, without port or brackets.
pub fn host_blocked(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || BLOCKED_HOSTS.contains(&host.as_str()) {
        return true;
    }
    if BLOCKED_SUFFIXES.iter().any(|s| host.ends_with(s)) {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(ip) => !is_public_ip(ip),
        // A bare name without a dot (e.g. `postgres`, `backend`) is a
        // container/LAN service name, never a public site.
        Err(_) => !host.contains('.'),
    }
}

/// ureq resolver that drops every non-public address; a host that only
/// resolves to internal addresses fails to connect.
pub fn resolve_public(netloc: &str) -> io::Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = netloc
        .to_socket_addrs()?
        .filter(|a| is_public_ip(a.ip()))
        .collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            BLOCKED_MESSAGE,
        ));
    }
    Ok(addrs)
}
