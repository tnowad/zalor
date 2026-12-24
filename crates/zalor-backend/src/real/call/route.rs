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

/// The route a call's packets take.
#[derive(Default)]
pub(super) struct Route {
    peer: Option<SocketAddr>,
    local: Option<IpAddr>,
    checked: Option<Instant>,
}

impl Route {
    /// Where the call's packets go.
    pub(super) fn sends_to(&mut self, to: SocketAddr) {
        if self.peer != Some(to) {
            *self = Self {
                peer: Some(to),
                ..Self::default()
            };
        }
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
        self.local.replace(local).is_some_and(|old| old != local)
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
    fn the_system_names_an_address_for_loopback() {
        let ip = local_towards("127.0.0.1:9".parse().unwrap());
        assert_eq!(ip, Some(IpAddr::from([127, 0, 0, 1])));
    }
}
