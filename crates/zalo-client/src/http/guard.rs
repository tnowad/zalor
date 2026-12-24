//! Which URLs a download may be sent to. Picture, file and video URLs come from chat partners
//! and from the server, so they must not reach this machine or its network.
//!
//! IP addresses in URLs are judged by [`check`]. Host names are judged by [`Resolver`], which
//! hands the connector only the public addresses, so the address connected to is the one that
//! was checked (a name cannot change its answer in between). Behind a proxy the proxy resolves
//! the name, and [`check`] can only look it up beforehand.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

use super::reqwest_transport::CONNECT_TIMEOUT;

/// Why `url` must not be fetched, or `Ok`. With `proxied`, host names are resolved here and
/// refused when no answer is public; a name that does not resolve is left to the proxy.
/// `loopback` lets tests use a server on this machine.
pub(super) async fn check(url: &Url, loopback: bool, proxied: bool) -> Result<(), &'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("not an http(s) URL");
    }
    let ok = match url.host() {
        Some(Host::Ipv4(ip)) => allowed(ip.into(), loopback),
        Some(Host::Ipv6(ip)) => allowed(ip.into(), loopback),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            if name == "localhost" || name.ends_with(".localhost") {
                loopback
            } else if proxied {
                let port = url.port_or_known_default().unwrap_or(80);
                let lookup = tokio::net::lookup_host((name, port));
                match tokio::time::timeout(CONNECT_TIMEOUT, lookup).await {
                    Ok(Ok(found)) => !public_of(found, loopback).is_empty(),
                    _ => true,
                }
            } else {
                true
            }
        }
        None => false,
    };
    if ok { Ok(()) } else { Err("a local address") }
}

fn allowed(ip: IpAddr, loopback: bool) -> bool {
    is_public(ip) || (loopback && ip.is_loopback())
}

/// The answers that may be connected to. Local ones are left out rather than failing the name:
/// VPNs that answer with stand-in addresses often give a usable IPv4 and a local IPv6.
fn public_of(found: impl Iterator<Item = SocketAddr>, loopback: bool) -> Vec<SocketAddr> {
    found.filter(|a| allowed(a.ip(), loopback)).collect()
}

/// The DNS resolver of the download client.
pub(super) struct Resolver {
    /// Host names of the configured proxies: those are meant to be local.
    pub proxies: Vec<String>,
    pub loopback: bool,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let bare = host.trim_end_matches('.');
        let proxy = self.proxies.iter().any(|p| p.eq_ignore_ascii_case(bare));
        let loopback = self.loopback;
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .collect();
            let kept = if proxy {
                found
            } else {
                public_of(found.into_iter(), loopback)
            };
            if kept.is_empty() {
                return Err("refused: a local address".into());
            }
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// The host names of the proxies the environment names (the only proxy settings reqwest reads
/// in this build).
pub(super) fn proxy_hosts(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .into_iter()
    .filter_map(var)
    .filter_map(|value| {
        let value = value.trim();
        let url = match value.contains("://") {
            true => Url::parse(value),
            false => Url::parse(&format!("http://{value}")),
        };
        let host = url.ok()?.host_str()?.trim_end_matches('.').to_owned();
        Some(host)
    })
    .collect()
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
        // IETF protocol assignments, and the reserved block with the broadcast address.
        || matches!(ip.octets(), [192, 0, 0, _])
        || a >= 240
        // Carrier-grade NAT, also used inside private networks and VPNs.
        || (a == 100 && (64..128).contains(&b)))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| {
        let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
        Ipv4Addr::new(a, b, c, d)
    };
    // Addresses that carry an IPv4 address are as public as that address. An IPv6-only
    // network reaches IPv4 hosts through such NAT64 answers (64:ff9b::/96, RFC 6052, and
    // the /96 form of the local-use prefix of RFC 8215).
    match s {
        [0x64, 0xff9b, 0 | 1, 0, 0, 0, hi, lo] | [0, 0, 0, 0, 0xffff, 0, hi, lo] => {
            return is_public_v4(v4(hi, lo));
        }
        // 6to4.
        [0x2002, hi, lo, ..] => return is_public_v4(v4(hi, lo)),
        // Unspecified, loopback and the old IPv4-compatible form.
        [0, 0, 0, 0, 0, 0, ..] => return false,
        _ => {}
    }
    !(ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        // Site-local, deprecated but still local.
        || s[0] & 0xffc0 == 0xfec0)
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
            "fec0::1",
            "::10.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:0:192.168.0.1",
            "64:ff9b::10.0.0.1",
            "64:ff9b::127.0.0.1",
            "64:ff9b:1::192.168.1.1",
            "2002:a00:1::1",
            "ff02::1",
            "0.1.2.3",
            "100.127.255.255",
            "192.0.0.192",
            "240.0.0.1",
        ] {
            assert!(!is_public(local.parse().unwrap()), "{local}");
        }
        for public in [
            "1.1.1.1",
            "118.69.0.1",
            "198.18.0.1",
            "100.128.0.1",
            "2606:4700::1111",
            "64:ff9b::118.69.0.1",
            "::ffff:118.69.0.1",
        ] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    /// Other spellings of local hosts, as they come out of the URL parser.
    #[tokio::test]
    async fn spellings_of_local_hosts_are_refused() {
        for url in [
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f.0.0.1/",
            "http://0177.0.0.1/",
            "http://127.0.0.1./",
            "http://%31%32%37.0.0.1/",
            "http://\u{ff11}\u{ff12}\u{ff17}.0.0.1/",
            "http://0/",
            "http://[::1]/",
            "http://[::ffff:7f00:1]/",
            "http://localhost./",
            "http://LOCALHOST/",
            "http://a.localhost/",
        ] {
            let url = Url::parse(url).unwrap();
            assert!(check(&url, false, false).await.is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn the_resolver_hands_out_public_addresses_only() {
        let resolve = |proxies: &[&str], loopback| {
            let resolver = Resolver {
                proxies: proxies.iter().map(|&p| p.to_owned()).collect(),
                loopback,
            };
            resolver.resolve("localhost".parse().unwrap())
        };
        assert!(resolve(&[], false).await.is_err());
        assert!(resolve(&[], true).await.unwrap().count() > 0);
        // A proxy on this machine must still be found.
        assert!(resolve(&["LocalHost"], false).await.unwrap().count() > 0);
    }

    #[test]
    fn local_answers_are_left_out() {
        let found = ["198.18.0.5:0", "[fc00::5]:0", "10.0.0.1:0"].map(|a| a.parse().unwrap());
        assert_eq!(
            public_of(found.into_iter(), false),
            ["198.18.0.5:0".parse().unwrap()]
        );
    }

    #[test]
    fn proxy_hosts_come_from_the_environment() {
        let hosts = proxy_hosts(|name| match name {
            "HTTPS_PROXY" => Some("http://user:pw@Proxy.corp:3128".into()),
            "all_proxy" => Some("10.0.0.2:8080".into()),
            _ => None,
        });
        assert_eq!(hosts, ["proxy.corp", "10.0.0.2"]);
        assert!(proxy_hosts(|_| None).is_empty());
    }
}
