//! The login session: sleep, shutdown and the screen lock.
//!
//! From `org.freedesktop.login1` on the system bus, which systemd-logind provides and, on
//! systems without systemd (`OpenRC`, runit, s6, dinit), elogind provides with the same interface:
//!
//! - `PrepareForSleep(false)`, the machine woke up: the connection reconnects at once
//!   ([`zalor_model::Command::NetworkChanged`]) instead of waiting for the client's clock check
//!   (`real/session/connection.rs`), which stays as the fallback without logind.
//! - `PrepareForShutdown(true)`: the app quits as from the tray, so the chat cache and settings
//!   are written. A *delay* inhibitor taken at start (`Inhibit("shutdown", ..., "delay")`) gives
//!   it the few seconds that takes; it is released when the process exits.
//! - The session's `Lock` signal (`loginctl lock-session`, the idle daemon) and its `LockedHint`
//!   property (set by GNOME, KDE Plasma and other lockers): the app lock engages
//!   ([`zalor_ui::ShellRequest::LockApp`]) if the "Lock zalor with the screen" setting is on and a passcode
//!   is set.
//!
//! On the session bus, the `ActiveChanged(true)` signal of `org.freedesktop.ScreenSaver` (KDE,
//! Xfce, Cinnamon, MATE) and `org.gnome.ScreenSaver` covers lockers that do not tell logind.
//!
//! The session is found from `XDG_SESSION_ID`, then from the process (`GetSessionByPID`), then
//! as the user's display session: a systemd user service is not inside the session's scope,
//! so only the last finds it there. Without logind and a screen saver service, nothing here
//! runs and nothing changes.

use std::collections::HashMap;

/// What a logind or screen saver signal means for the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// The machine is going to sleep.
    Sleeping,
    /// The machine woke up.
    Resumed,
    /// The machine is shutting down or rebooting.
    ShuttingDown,
    /// The screen locked.
    Locked,
}

/// A `PrepareForSleep` argument.
pub fn sleep_event(going: bool) -> SessionEvent {
    if going {
        SessionEvent::Sleeping
    } else {
        SessionEvent::Resumed
    }
}

/// `LockedHint` became true in a `PropertiesChanged` signal's changed properties.
pub fn locked_hint<V>(
    changed: &HashMap<String, V>,
    read_bool: impl Fn(&V) -> Option<bool>,
) -> bool {
    changed
        .get("LockedHint")
        .and_then(read_bool)
        .unwrap_or(false)
}

/// What the watchers act on.
pub struct Actions {
    /// Reconnect a running connection now.
    pub nudge: Box<dyn Fn() + Send + Sync>,
    /// Quit as from the tray.
    pub quit: Box<dyn Fn() + Send + Sync>,
    /// Engage the app lock (when the setting allows it).
    pub lock: Box<dyn Fn() + Send + Sync>,
}

impl Actions {
    pub fn apply(&self, event: SessionEvent) {
        match event {
            SessionEvent::Sleeping => log::info!("the system is going to sleep"),
            SessionEvent::Resumed => {
                log::info!("the system woke up; reconnecting");
                (self.nudge)();
            }
            SessionEvent::ShuttingDown => {
                log::info!("the system is shutting down; quitting");
                crate::service::stopping();
                (self.quit)();
            }
            SessionEvent::Locked => {
                log::info!("the screen locked");
                (self.lock)();
            }
        }
    }
}

/// Starts watching the session. Without D-Bus (or off Linux) it does nothing.
pub fn spawn(actions: Actions) {
    #[cfg(target_os = "linux")]
    linux::spawn(std::sync::Arc::new(actions));
    #[cfg(not(target_os = "linux"))]
    let _ = actions;
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::thread;

    use zbus::blocking::{Connection, MessageIterator};
    use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};

    use super::{Actions, SessionEvent, locked_hint, sleep_event};
    use crate::system::sent_by_owner_of;

    const LOGIN1: &str = "org.freedesktop.login1";
    const LOGIN1_PATH: &str = "/org/freedesktop/login1";
    const MANAGER: &str = "org.freedesktop.login1.Manager";
    const SESSION: &str = "org.freedesktop.login1.Session";
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

    pub(super) fn spawn(actions: Arc<Actions>) {
        let login = actions.clone();
        let started = thread::Builder::new()
            .name("zalor-logind".into())
            .spawn(move || {
                let followed = Connection::system()
                    .and_then(|conn| Ok((conn, Connection::system()?)))
                    .map_err(Into::into)
                    .and_then(|(conn, queries)| logind_loop(&conn, &queries, &login));
                if let Err(e) = followed {
                    log::debug!("not following logind (no systemd-logind or elogind?): {e}");
                }
            });
        if let Err(e) = started {
            log::debug!("cannot start the logind watcher: {e}");
        }
        let started = thread::Builder::new()
            .name("zalor-screensaver".into())
            .spawn(move || {
                if let Err(e) = screensaver_loop(&actions) {
                    log::debug!("not following the screen saver: {e}");
                }
            });
        if let Err(e) = started {
            log::debug!("cannot start the screen saver watcher: {e}");
        }
    }

    fn manager_call<B>(conn: &Connection, method: &str, body: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        conn.call_method(Some(LOGIN1), LOGIN1_PATH, Some(MANAGER), method, body)
    }

    fn get_property(conn: &Connection, path: &str, iface: &str, name: &str) -> Option<OwnedValue> {
        conn.call_method(Some(LOGIN1), path, Some(PROPERTIES), "Get", &(iface, name))
            .ok()?
            .body()
            .deserialize()
            .ok()
    }

    /// This process's login session, if logind knows one.
    fn own_session(conn: &Connection) -> Option<OwnedObjectPath> {
        let reply =
            |r: zbus::Result<zbus::Message>| r.ok()?.body().deserialize::<OwnedObjectPath>().ok();
        if let Some(id) = std::env::var("XDG_SESSION_ID")
            .ok()
            .filter(|v| !v.is_empty())
            && let Some(path) = reply(manager_call(conn, "GetSession", &(id.as_str(),)))
        {
            return Some(path);
        }
        if let Some(path) = reply(manager_call(
            conn,
            "GetSessionByPID",
            &(std::process::id(),),
        )) {
            return Some(path);
        }
        // A user service: the user's display session (`Display`, a `(so)` structure).
        let value = get_property(
            conn,
            "/org/freedesktop/login1/user/self",
            "org.freedesktop.login1.User",
            "Display",
        )?;
        let Value::Structure(s) = &*value else {
            return None;
        };
        match s.fields() {
            [_, Value::ObjectPath(path)] if path.as_str() != "/" => {
                Some(OwnedObjectPath::from(path.to_owned()))
            }
            _ => None,
        }
    }

    /// `queries` is a second connection, for what is asked while `conn`'s signals are read.
    fn logind_loop(
        conn: &Connection,
        queries: &Connection,
        actions: &Actions,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Subscribe before anything else so no signal slips by.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(LOGIN1)?
            .build();
        let signals = MessageIterator::for_match_rule(rule, conn, None)?;
        // Held for the life of the process: closing the descriptor (at exit) ends the delay.
        let _shutdown_delay: Option<OwnedFd> = manager_call(
            conn,
            "Inhibit",
            &(
                "shutdown",
                "zalor",
                zalor_ui::i18n::t("system.saving_chats"),
                "delay",
            ),
        )
        .and_then(|r| r.body().deserialize())
        .map_err(|e| log::debug!("no shutdown delay: {e}"))
        .ok();
        let session = own_session(conn);
        match &session {
            Some(path) => log::debug!("login session: {}", path.as_str()),
            None => log::debug!(
                "no login session found; the screen lock is followed only through the screen saver"
            ),
        }
        for message in signals {
            let message = message?;
            let header = message.header();
            if !sent_by_owner_of(queries, &header, LOGIN1) {
                log::debug!("ignoring a signal that is not logind's");
                continue;
            }
            let (Some(member), Some(path)) = (header.member(), header.path()) else {
                continue;
            };
            let ours = session
                .as_ref()
                .is_some_and(|s| s.as_str() == path.as_str());
            let event = match (
                header.interface().map(zbus::names::InterfaceName::as_str),
                member.as_str(),
            ) {
                (Some(MANAGER), "PrepareForSleep") => {
                    message.body().deserialize::<bool>().ok().map(sleep_event)
                }
                (Some(MANAGER), "PrepareForShutdown") => message
                    .body()
                    .deserialize::<bool>()
                    .ok()
                    .filter(|&going| going)
                    .map(|_| SessionEvent::ShuttingDown),
                (Some(SESSION), "Lock") if ours => Some(SessionEvent::Locked),
                (Some(PROPERTIES), "PropertiesChanged") if ours => {
                    let Ok((iface, changed, _)) =
                        message
                            .body()
                            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    else {
                        continue;
                    };
                    (iface == SESSION && locked_hint(&changed, |v| bool::try_from(&**v).ok()))
                        .then_some(SessionEvent::Locked)
                }
                _ => None,
            };
            if let Some(event) = event {
                actions.apply(event);
            }
        }
        Ok(())
    }

    fn screensaver_loop(actions: &Actions) -> Result<(), Box<dyn std::error::Error>> {
        let conn = Connection::session()?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .member("ActiveChanged")?
            .build();
        for message in MessageIterator::for_match_rule(rule, &conn, None)? {
            let message = message?;
            let header = message.header();
            let known = header.interface().is_some_and(|i| {
                matches!(
                    i.as_str(),
                    "org.freedesktop.ScreenSaver" | "org.gnome.ScreenSaver"
                )
            });
            if known && message.body().deserialize::<bool>().unwrap_or(false) {
                actions.apply(SessionEvent::Locked);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        use super::*;

        /// Any user of the system bus can send a signal straight to our connection, whatever
        /// the match rule says: only logind's own may quit or lock the app.
        #[test]
        #[ignore = "needs a private session bus: dbus-run-session"]
        fn a_forged_shutdown_signal_is_ignored() {
            // dbus-run-session makes its socket under /tmp; a user's own bus does not.
            assert!(
                std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
                "refusing to run on a session bus that is not private"
            );
            let logind = Connection::session().unwrap();
            logind.object_server();
            logind.request_name(LOGIN1).unwrap();
            let ours = Connection::session().unwrap();
            let name = ours.unique_name().unwrap().to_owned();
            let quits = Arc::new(AtomicUsize::new(0));
            let wakes = Arc::new(AtomicUsize::new(0));
            let count = |n: &Arc<AtomicUsize>| {
                let n = Arc::clone(n);
                Box::new(move || {
                    n.fetch_add(1, Ordering::SeqCst);
                }) as Box<dyn Fn() + Send + Sync>
            };
            let actions = Actions {
                nudge: count(&wakes),
                quit: count(&quits),
                lock: Box::new(|| {}),
            };
            let queries = Connection::session().unwrap();
            thread::spawn(move || {
                logind_loop(&ours, &queries, &actions).map_err(|e| e.to_string())
            });
            thread::sleep(Duration::from_millis(500));

            let forger = Connection::session().unwrap();
            let emit = |conn: &Connection, member: &str, going: bool| {
                conn.emit_signal(Some(&name), LOGIN1_PATH, MANAGER, member, &(going,))
                    .unwrap();
            };
            emit(&forger, "PrepareForShutdown", true);
            thread::sleep(Duration::from_millis(200));
            emit(&logind, "PrepareForSleep", false);
            for _ in 0..100 {
                if wakes.load(Ordering::SeqCst) > 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(wakes.load(Ordering::SeqCst), 1);
            assert_eq!(quits.load(Ordering::SeqCst), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn prepare_for_sleep_maps_both_ways() {
        assert_eq!(sleep_event(true), SessionEvent::Sleeping);
        assert_eq!(sleep_event(false), SessionEvent::Resumed);
    }

    #[test]
    fn only_a_true_locked_hint_locks() {
        let read = |v: &Option<bool>| *v;
        let mut changed = HashMap::new();
        assert!(!locked_hint(&changed, read));
        changed.insert("LockedHint".to_owned(), Some(false));
        assert!(!locked_hint(&changed, read));
        changed.insert("LockedHint".to_owned(), Some(true));
        assert!(locked_hint(&changed, read));
        changed.insert("LockedHint".to_owned(), None);
        assert!(!locked_hint(&changed, read));
    }

    #[test]
    fn each_event_takes_its_action() {
        let counts: Arc<[AtomicU32; 3]> = Arc::new(Default::default());
        let action = |i: usize| {
            let counts = counts.clone();
            Box::new(move || {
                counts[i].fetch_add(1, Ordering::Relaxed);
            }) as Box<dyn Fn() + Send + Sync>
        };
        let actions = Actions {
            nudge: action(0),
            quit: action(1),
            lock: action(2),
        };
        actions.apply(SessionEvent::Sleeping);
        assert_eq!(
            counts.each_ref().map(|c| c.load(Ordering::Relaxed)),
            [0, 0, 0]
        );
        actions.apply(SessionEvent::Resumed);
        actions.apply(SessionEvent::Locked);
        actions.apply(SessionEvent::ShuttingDown);
        assert_eq!(
            counts.each_ref().map(|c| c.load(Ordering::Relaxed)),
            [1, 1, 1]
        );
    }
}
