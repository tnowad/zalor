//! Noticing that the network came back, so the connection does not sit out its retry timer.
//!
//! Two sources, the first that answers wins:
//!
//! 1. The xdg-desktop-portal `org.freedesktop.portal.NetworkMonitor` (session bus): works
//!    inside Flatpak, and on the host its backend reads the kernel's routes (`GLib`'s
//!    `GNetworkMonitor`), so it does not care which network daemon runs (`NetworkManager`,
//!    systemd-networkd, `ConnMan`, iwd, dhcpcd).
//! 2. `NetworkManager`'s `State` (system bus), for hosts without a portal.
//!
//! Only a change from offline to online acts ([`Online::update`]): a route added while already
//! online (a VPN, a second interface) leaves a working connection alone. Bursts of signals are
//! settled for a moment before the state is read. Without either source nothing runs; the
//! realtime client still retries on its own schedule.

use std::time::Duration;

/// How long to let a burst of change signals settle before reading the state.
#[cfg(target_os = "linux")]
const SETTLE: Duration = Duration::from_secs(1);
/// The minimum time between two reconnects asked by this module.
pub const MIN_GAP: Duration = Duration::from_secs(10);

/// The last known online state; reports the offline-to-online edges.
#[derive(Debug, Default)]
pub struct Online {
    last: Option<bool>,
}

impl Online {
    /// Records `online`; `true` when the network just came back.
    pub fn update(&mut self, online: bool) -> bool {
        self.last.replace(online) == Some(false) && online
    }
}

/// The portal's view: `available` and `connectivity` (1 local, 2 limited, 3 captive portal,
/// 4 full). Without a connectivity answer (portal version 1) availability decides.
pub fn portal_online(available: bool, connectivity: Option<u32>) -> bool {
    available && connectivity.is_none_or(|c| c == 4)
}

/// `NetworkManager`'s `NM_STATE_CONNECTED_GLOBAL`.
pub fn nm_online(state: u32) -> bool {
    state == 70
}

/// Starts watching. `nudge` asks the connection to reconnect now.
pub fn spawn(nudge: Box<dyn Fn() + Send + Sync>) {
    #[cfg(target_os = "linux")]
    linux::spawn(nudge);
    #[cfg(not(target_os = "linux"))]
    let _ = nudge;
}

#[cfg(target_os = "linux")]
mod linux {
    use std::thread;
    use std::time::Instant;

    use zbus::blocking::{Connection, MessageIterator};
    use zbus::zvariant::OwnedValue;

    use super::{MIN_GAP, Online, SETTLE, nm_online, portal_online};

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const MONITOR: &str = "org.freedesktop.portal.NetworkMonitor";
    const NM: &str = "org.freedesktop.NetworkManager";
    const NM_PATH: &str = "/org/freedesktop/NetworkManager";

    pub(super) fn spawn(nudge: Box<dyn Fn() + Send + Sync>) {
        let started = thread::Builder::new()
            .name("zalor-network".into())
            .spawn(move || {
                let mut gate = Gate::default();
                let mut act = |online: bool| {
                    if gate.passes(online, Instant::now()) {
                        log::info!("the network is back; reconnecting");
                        nudge();
                    }
                };
                match portal_loop(&mut act) {
                    Ok(()) => return,
                    Err(e) => log::debug!("no network portal ({e}); trying NetworkManager"),
                }
                if let Err(e) = nm_loop(&mut act) {
                    log::debug!("not following the network (no portal or NetworkManager): {e}");
                }
            });
        if let Err(e) = started {
            log::debug!("cannot start the network watcher: {e}");
        }
    }

    /// The edge detector plus a minimum gap between nudges.
    #[derive(Default)]
    struct Gate {
        online: Online,
        last: Option<Instant>,
    }

    impl Gate {
        fn passes(&mut self, online: bool, now: Instant) -> bool {
            if !self.online.update(online) {
                return false;
            }
            if self.last.is_some_and(|t| now.duration_since(t) < MIN_GAP) {
                return false;
            }
            self.last = Some(now);
            true
        }
    }

    fn portal_state(conn: &Connection) -> zbus::Result<bool> {
        let call =
            |method: &str| conn.call_method(Some(PORTAL), PORTAL_PATH, Some(MONITOR), method, &());
        let available: bool = call("GetAvailable")?.body().deserialize()?;
        let connectivity = call("GetConnectivity")
            .ok()
            .and_then(|r| r.body().deserialize::<u32>().ok());
        Ok(portal_online(available, connectivity))
    }

    fn portal_loop(act: &mut impl FnMut(bool)) -> Result<(), Box<dyn std::error::Error>> {
        let conn = Connection::session()?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(MONITOR)?
            .member("changed")?
            .build();
        let changes = MessageIterator::for_match_rule(rule, &conn, None)?;
        // The first read also proves the portal implements the interface.
        act(portal_state(&conn)?);
        log::debug!("following the network through the portal");
        for message in changes {
            message?;
            thread::sleep(SETTLE);
            match portal_state(&conn) {
                Ok(online) => act(online),
                Err(e) => log::debug!("network portal read failed: {e}"),
            }
        }
        Ok(())
    }

    fn nm_state(conn: &Connection) -> zbus::Result<u32> {
        let value: OwnedValue = conn
            .call_method(
                Some(NM),
                NM_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(NM, "State"),
            )?
            .body()
            .deserialize()?;
        Ok(u32::try_from(&*value)?)
    }

    fn nm_loop(act: &mut impl FnMut(bool)) -> Result<(), Box<dyn std::error::Error>> {
        let conn = Connection::system()?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NM)?
            .member("StateChanged")?
            .build();
        let changes = MessageIterator::for_match_rule(rule, &conn, None)?;
        act(nm_online(nm_state(&conn)?));
        log::debug!("following the network through NetworkManager");
        for message in changes {
            if let Ok(state) = message?.body().deserialize::<u32>() {
                act(nm_online(state));
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use std::time::Duration;

        use super::*;

        #[test]
        fn the_gate_spaces_nudges_apart() {
            let t0 = Instant::now();
            let mut gate = Gate::default();
            assert!(!gate.passes(false, t0));
            assert!(gate.passes(true, t0));
            assert!(!gate.passes(false, t0 + Duration::from_secs(1)));
            // Flapping right back: too soon.
            assert!(!gate.passes(true, t0 + Duration::from_secs(2)));
            assert!(!gate.passes(false, t0 + Duration::from_secs(20)));
            assert!(gate.passes(true, t0 + Duration::from_secs(21)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_coming_back_online_counts() {
        let mut online = Online::default();
        // The first reading is not a change.
        assert!(!online.update(true));
        assert!(!online.update(true));
        assert!(!online.update(false));
        assert!(online.update(true));
        assert!(!online.update(true));

        let mut starting_offline = Online::default();
        assert!(!starting_offline.update(false));
        assert!(starting_offline.update(true));
    }

    #[test]
    fn the_portal_needs_full_connectivity_when_it_says() {
        assert!(portal_online(true, None));
        assert!(portal_online(true, Some(4)));
        assert!(!portal_online(true, Some(3)), "captive portal");
        assert!(!portal_online(true, Some(1)), "local only");
        assert!(!portal_online(false, Some(4)));
    }

    #[test]
    fn network_manager_is_online_only_when_global() {
        assert!(nm_online(70));
        for state in [0, 10, 20, 30, 40, 50, 60] {
            assert!(!nm_online(state), "{state}");
        }
    }
}
