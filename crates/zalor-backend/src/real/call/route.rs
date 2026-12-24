//! A network change under a running call. When the address the system would send from changes
//! (Wi-Fi to mobile data, a VPN, a cable), the old socket's path through the router is dead:
//! the call gets a new socket. Whether Zalo's relay follows the new address is unverified.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const CHECK_EVERY: Duration = Duration::from_secs(1);

/// The local address the system would use towards `to`. Sends nothing.
fn local_towards(to: SocketAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(to).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

/// How many of a call's destinations are remembered (the relays it asks, then the one in use).
const PEERS: usize = 8;

/// The route a call's packets take.
#[derive(Default)]
pub(super) struct Route {
    peer: Option<SocketAddr>,
    /// The local address last seen towards each destination: two relays may be reached from
    /// two addresses (a split VPN), which is no change.
    seen: Vec<(SocketAddr, IpAddr)>,
    checked: Option<Instant>,
}

impl Route {
    /// Where the call's packets go.
    pub(super) fn sends_to(&mut self, to: SocketAddr) {
        self.peer = Some(to);
    }

    /// Whether the network changed since the last look (at most one look a second).
    pub(super) fn changed(&mut self, now: Instant) -> bool {
        self.changed_with(now, local_towards)
    }

    fn changed_with(&mut self, now: Instant, look: impl Fn(SocketAddr) -> Option<IpAddr>) -> bool {
        let Some(peer) = self.peer else { return false };
        if self.checked.is_some_and(|t| now < t + CHECK_EVERY) {
            return false;
        }
        self.checked = Some(now);
        // No route at the moment (between two networks): wait for one.
        let Some(local) = look(peer) else {
            return false;
        };
        match self.seen.iter().find(|s| s.0 == peer) {
            Some(&(_, old)) if old == local => false,
            Some(_) => {
                // What was seen towards the others belongs to the old network.
                self.seen.clear();
                self.seen.push((peer, local));
                true
            }
            None => {
                if self.seen.len() >= PEERS {
                    self.seen.remove(0);
                }
                self.seen.push((peer, local));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_address_is_a_change() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let wifi = Some(IpAddr::from([192, 168, 1, 5]));
        let mobile = Some(IpAddr::from([10, 1, 2, 3]));
        let mut r = Route::default();
        assert!(!r.changed_with(t0, |_| wifi), "nothing sent yet");
        r.sends_to("127.0.0.1:3000".parse().unwrap());
        assert!(!r.changed_with(at(1), |_| wifi), "the first look");
        assert!(!r.changed_with(at(2), |_| None), "no network for a moment");
        assert!(!r.changed_with(at(3), |_| wifi), "the same one again");
        assert!(!r.changed_with(at(3), |_| mobile), "too soon to look");
        assert!(r.changed_with(at(4), |_| mobile));
        assert!(!r.changed_with(at(5), |_| mobile));
    }

    #[test]
    fn packets_to_other_destinations_neither_hide_a_change_nor_make_one() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let a: SocketAddr = "127.0.0.1:3000".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let (wifi, vpn, mobile) = (
            IpAddr::from([192, 168, 1, 5]),
            IpAddr::from([10, 8, 0, 2]),
            IpAddr::from([10, 1, 2, 3]),
        );
        // Two relays, one of them behind a split VPN: switching between them is no change.
        let home = |to| Some(if to == a { wifi } else { vpn });
        let mut r = Route::default();
        for s in 0..6 {
            r.sends_to(if s % 2 == 0 { a } else { b });
            assert!(!r.changed_with(at(s), home), "second {s}");
        }
        // A ping to the other one between two looks does not forget what was seen.
        r.sends_to(b);
        r.sends_to(a);
        assert!(r.changed_with(at(6), |_| Some(mobile)));
        r.sends_to(b);
        assert!(
            !r.changed_with(at(7), |_| Some(mobile)),
            "one change, not two"
        );
    }

    #[test]
    fn the_system_names_an_address_for_loopback() {
        let ip = local_towards("127.0.0.1:9".parse().unwrap());
        assert_eq!(ip, Some(IpAddr::from([127, 0, 0, 1])));
    }
}
