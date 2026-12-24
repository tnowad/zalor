//! Keeping the machine awake during a call and while a video plays.
//!
//! [`hold`] returns a [`Guard`]. While it lives, the desktop is asked not to go idle (screen
//! saver, screen blanking) and not to suspend. Dropping it releases the request, on every path:
//! a hang-up, a failed call, a panic that unwinds the call task, the account signing out. If the
//! process dies instead, the D-Bus connection closes and the session bus ends the request
//! (both interfaces tie the request to the caller's connection), so nothing can leak a request
//! past the process.
//!
//! Two ways to ask, tried in this order:
//!
//! 1. The xdg-desktop-portal `org.freedesktop.portal.Inhibit` with flags suspend (4) and idle (8).
//!    It works inside a Flatpak sandbox and on every desktop that ships a portal backend.
//! 2. `org.freedesktop.ScreenSaver.Inhibit` (KDE Plasma, Cinnamon, XFCE and others), which only
//!    stops the screen saver; the idle part of the portal's request.
//!
//! The D-Bus calls run on a short-lived thread of their own, so neither acquiring nor dropping a
//! guard ever waits for the bus. Without a session bus, or on another OS, a guard does nothing.

use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

/// A request that is released when dropped.
pub trait Lease: Send {}

impl<T: Send> Lease for T {}

/// One way to ask the desktop to stay awake.
pub trait Backend: Send {
    fn name(&self) -> &'static str;
    /// Asks. The returned lease releases the request when dropped.
    fn inhibit(&mut self, why: &str) -> Result<Box<dyn Lease>, String>;
}

/// While alive, the desktop is kept awake. Dropping releases it.
#[derive(Debug)]
pub struct Guard {
    /// Dropping the sender wakes the thread, which then drops the lease.
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Guard {
    /// A guard that holds nothing.
    pub const fn none() -> Self {
        Self {
            stop: None,
            thread: None,
        }
    }

    /// Releases and waits until the lease is gone. Dropping does the same without waiting.
    #[cfg(test)]
    pub fn release(mut self) {
        self.stop = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // The thread notices the sender is gone and drops the lease; it is not waited for.
        drop(self.stop.take());
        drop(self.thread.take());
    }
}

/// Asks the system's backends (portal, then the `ScreenSaver` interface) to stay awake for `why`.
pub fn hold(why: &str) -> Guard {
    hold_with(why, system_backends())
}

/// [`hold`] with the backends given: the first one that accepts keeps the request.
pub fn hold_with(why: &str, backends: Vec<Box<dyn Backend>>) -> Guard {
    if backends.is_empty() {
        return Guard::none();
    }
    let (stop, wait) = mpsc::channel::<()>();
    let why = why.to_owned();
    let spawned = thread::Builder::new()
        .name("zalor-inhibit".into())
        .spawn(move || {
            let mut backends = backends;
            let mut lease = None;
            for backend in &mut backends {
                match backend.inhibit(&why) {
                    Ok(l) => {
                        log::info!("keeping the desktop awake ({}): {why}", backend.name());
                        lease = Some(l);
                        break;
                    }
                    Err(e) => log::debug!("{} cannot inhibit: {e}", backend.name()),
                }
            }
            if lease.is_none() {
                log::debug!("nothing could keep the desktop awake");
                return;
            }
            // Blocks until the guard is dropped (the sender goes away).
            let _ = wait.recv();
            drop(lease);
            log::info!("the desktop may sleep again: {why}");
        });
    match spawned {
        Ok(thread) => Guard {
            stop: Some(stop),
            thread: Some(thread),
        },
        Err(e) => {
            log::warn!("cannot start the inhibit thread: {e}");
            Guard::none()
        }
    }
}

#[cfg(target_os = "linux")]
fn system_backends() -> Vec<Box<dyn Backend>> {
    vec![Box::new(linux::Portal), Box::new(linux::ScreenSaver)]
}

#[cfg(not(target_os = "linux"))]
fn system_backends() -> Vec<Box<dyn Backend>> {
    Vec::new()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;

    use zbus::blocking::Connection;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

    use super::{Backend, Lease};

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    /// `Inhibit` flags: suspend (4) and idle (8).
    const SUSPEND_AND_IDLE: u32 = 4 | 8;

    fn session() -> Result<Connection, String> {
        Connection::session().map_err(|e| format!("no session bus: {e}"))
    }

    pub struct Portal;

    struct PortalLease {
        connection: Connection,
        request: OwnedObjectPath,
    }

    impl Drop for PortalLease {
        fn drop(&mut self) {
            let closed = self.connection.call_method(
                Some(PORTAL),
                &self.request,
                Some("org.freedesktop.portal.Request"),
                "Close",
                &(),
            );
            if let Err(e) = closed {
                // The request ends with the connection anyway.
                log::debug!("portal inhibit: Close failed: {e}");
            }
        }
    }

    impl Backend for Portal {
        fn name(&self) -> &'static str {
            "xdg-desktop-portal Inhibit"
        }

        fn inhibit(&mut self, why: &str) -> Result<Box<dyn Lease>, String> {
            let connection = session()?;
            let mut options: HashMap<&str, Value<'_>> = HashMap::new();
            options.insert("reason", Value::from(why));
            let reply = connection
                .call_method(
                    Some(PORTAL),
                    PORTAL_PATH,
                    Some("org.freedesktop.portal.Inhibit"),
                    "Inhibit",
                    &("", SUSPEND_AND_IDLE, options),
                )
                .map_err(|e| e.to_string())?;
            let request: OwnedObjectPath = reply.body().deserialize().map_err(|e| e.to_string())?;
            Ok(Box::new(PortalLease {
                connection,
                request,
            }))
        }
    }

    pub struct ScreenSaver;

    struct ScreenSaverLease {
        connection: Connection,
        path: &'static str,
        cookie: u32,
    }

    impl Drop for ScreenSaverLease {
        fn drop(&mut self) {
            let released = self.connection.call_method(
                Some("org.freedesktop.ScreenSaver"),
                ObjectPath::try_from(self.path).unwrap_or_default(),
                Some("org.freedesktop.ScreenSaver"),
                "UnInhibit",
                &(self.cookie,),
            );
            if let Err(e) = released {
                log::debug!("screensaver inhibit: UnInhibit failed: {e}");
            }
        }
    }

    impl Backend for ScreenSaver {
        fn name(&self) -> &'static str {
            "org.freedesktop.ScreenSaver"
        }

        fn inhibit(&mut self, why: &str) -> Result<Box<dyn Lease>, String> {
            let connection = session()?;
            let mut last = String::from("not tried");
            // Most implementations answer at /org/freedesktop/ScreenSaver; some only at /ScreenSaver.
            for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
                let reply = connection.call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    path,
                    Some("org.freedesktop.ScreenSaver"),
                    "Inhibit",
                    &("zalor", why),
                );
                match reply {
                    Ok(reply) => {
                        let cookie: u32 = reply.body().deserialize().map_err(|e| e.to_string())?;
                        return Ok(Box::new(ScreenSaverLease {
                            connection,
                            path,
                            cookie,
                        }));
                    }
                    Err(e) => last = e.to_string(),
                }
            }
            Err(last)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Counts requests and releases; `accept` decides whether it takes the request.
    struct Fake {
        name: &'static str,
        accept: bool,
        asked: Arc<AtomicUsize>,
        held: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
    }

    struct FakeLease(Arc<AtomicUsize>, Arc<AtomicUsize>);

    impl Drop for FakeLease {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Backend for Fake {
        fn name(&self) -> &'static str {
            self.name
        }

        fn inhibit(&mut self, _why: &str) -> Result<Box<dyn Lease>, String> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if !self.accept {
                return Err("no portal".into());
            }
            self.held.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeLease(
                self.held.clone(),
                self.released.clone(),
            )))
        }
    }

    #[derive(Default, Clone)]
    struct Counters {
        asked: Arc<AtomicUsize>,
        held: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
    }

    impl Counters {
        fn backend(&self, name: &'static str, accept: bool) -> Box<dyn Backend> {
            Box::new(Fake {
                name,
                accept,
                asked: self.asked.clone(),
                held: self.held.clone(),
                released: self.released.clone(),
            })
        }
    }

    #[test]
    fn dropping_the_guard_releases_the_request() {
        let c = Counters::default();
        let guard = hold_with("call", vec![c.backend("portal", true)]);
        // Wait for the thread to take the request.
        while c.held.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        guard.release();
        assert_eq!(c.held.load(Ordering::SeqCst), 0);
        assert_eq!(c.released.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_plain_drop_releases_too() {
        let c = Counters::default();
        let guard = hold_with("call", vec![c.backend("portal", true)]);
        while c.held.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        drop(guard);
        while c.released.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        assert_eq!(c.held.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_screensaver_is_the_fallback_and_only_one_request_is_held() {
        let c = Counters::default();
        let guard = hold_with(
            "call",
            vec![
                c.backend("portal", false),
                c.backend("screensaver", true),
                c.backend("unused", true),
            ],
        );
        while c.held.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        assert_eq!(
            c.asked.load(Ordering::SeqCst),
            2,
            "the third is never asked"
        );
        assert_eq!(c.held.load(Ordering::SeqCst), 1);
        guard.release();
        assert_eq!(c.released.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn nothing_available_is_not_an_error() {
        let c = Counters::default();
        hold_with("call", vec![c.backend("portal", false)]).release();
        assert_eq!(c.released.load(Ordering::SeqCst), 0);
        hold_with("call", Vec::new()).release();
    }

    #[test]
    fn a_panic_that_unwinds_the_owner_releases() {
        let c = Counters::default();
        let c2 = c.clone();
        let result = std::panic::catch_unwind(move || {
            let _guard = hold_with("call", vec![c2.backend("portal", true)]);
            while c2.held.load(Ordering::SeqCst) == 0 {
                thread::yield_now();
            }
            panic!("call task died");
        });
        assert!(result.is_err());
        while c.released.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        assert_eq!(c.held.load(Ordering::SeqCst), 0);
    }
}
