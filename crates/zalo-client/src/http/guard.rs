//! Which URLs a download may be sent to. Picture, file and video URLs come from chat partners
//! and from the server, so they must not reach this machine or its network.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

/// Why `url` must not be fetched, or `Ok`. Host names are resolved, and refused when any
/// answer is a local address; a name that does not resolve is left to the request (a proxy
/// may resolve it). `loopback` lets tests use a server on this machine.
pub(super) async fn check(url: &Url, loopback: bool) -> Result<(), &'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("not an http(s) URL");
    }
    let allowed = |ip: IpAddr| is_public(ip) || (loopback && ip.is_loopback());
    let ok = match url.host() {
        Some(Host::Ipv4(ip)) => allowed(ip.into()),
        Some(Host::Ipv6(ip)) => allowed(ip.into()),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            if name == "localhost" || name.ends_with(".localhost") {
                loopback
            } else {
                let port = url.port_or_known_default().unwrap_or(80);
                tokio::net::lookup_host((name, port))
                    .await
                    .map_or(true, |mut found| found.all(|a| allowed(a.ip())))
            }
        }
        None => false,
    };
    if ok { Ok(()) } else { Err("a local address") }
}

/// Not loopback, private, link-local, unspecified or multicast. 198.18.0.0/15 counts as
/// public: proxies hand it out as stand-ins for real hosts.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(ip),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(a == 0
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // Carrier-grade NAT, also used inside private networks and VPNs.
        || (a == 100 && (64..128).contains(&b)))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_classes() {
        for local in [
            "0.0.0.0",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:10.0.0.1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(!is_public(local.parse().unwrap()), "{local}");
        }
        for public in ["1.1.1.1", "118.69.0.1", "198.18.0.1", "2606:4700::1111"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }
}
