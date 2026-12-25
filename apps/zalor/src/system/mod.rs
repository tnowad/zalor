//! What the desktop says about itself, read from D-Bus and kept up to date on background threads:
//!
//! - The look: `org.freedesktop.appearance` `color-scheme` and `accent-color` from the
//!   xdg-desktop-portal Settings interface, followed live through its `SettingChanged` signal
//!   ([`SystemWatch::appearance`]). The window applies them when the theme setting is "System".
//! - The desktop's Do Not Disturb ([`dnd_active`]): GNOME's `show-banners` (read through the same
//!   portal), KDE's `org.freedesktop.Notifications` `Inhibited` property, and for mako (which has
//!   no standard property) `makoctl mode` containing `do-not-disturb`. Asked when there is something
//!   to notify, so nothing wakes up for it otherwise.
//!
//! Everything here is read-only and off the UI thread. Without D-Bus (or off Linux) nothing is
//! known and nothing is suppressed.

pub mod network;
pub mod session;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use zalor_ui::SystemAppearance;

/// Whether the desktop's Do Not Disturb was on at the last check.
static SYSTEM_DND: AtomicBool = AtomicBool::new(false);

/// How to ask the thread that knows.
static DND_ASK: OnceLock<Sender<Sender<bool>>> = OnceLock::new();
/// How long a notification waits for the desktop's answer before it takes the last one.
const DND_PATIENCE: Duration = Duration::from_millis(500);

/// The desktop's Do Not Disturb, asked now: nothing watches it while nothing is to be said.
pub fn dnd_active() -> bool {
    if let Some(ask) = DND_ASK.get() {
        let (reply, answer) = mpsc::channel();
        if ask.send(reply).is_ok()
            && let Ok(active) = answer.recv_timeout(DND_PATIENCE)
        {
            return active;
        }
    }
    SYSTEM_DND.load(Ordering::Relaxed)
}

/// `org.freedesktop.appearance` `color-scheme`: 1 prefers dark, 2 prefers light, 0 no preference.
pub fn scheme_is_dark(value: u32) -> Option<bool> {
    match value {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// `org.freedesktop.appearance` `contrast` and `reduced-motion`: 1 asks for it, 0 no
/// preference.
pub fn asks(value: u32) -> Option<bool> {
    (value == 1).then_some(true)
}

/// `org.freedesktop.appearance` `accent-color`: three doubles in 0..=1. Out of range (the
/// portal's "no accent") gives `None`.
pub fn accent_rgb(rgb: [f64; 3]) -> Option<[u8; 3]> {
    if rgb.iter().any(|c| !(0.0..=1.0).contains(c)) {
        return None;
    }
    // In range, so the cast cannot truncate or wrap.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(rgb.map(|c| (c * 255.0).round() as u8))
}

/// Whether `makoctl mode` output lists the `do-not-disturb` mode (one mode per line).
#[cfg(any(target_os = "linux", test))]
pub fn mako_mode_is_dnd(output: &str) -> bool {
    output.lines().any(|l| l.trim() == "do-not-disturb")
}

/// Whether a signal comes from whoever owns `name` now. A match rule cannot promise that: a
/// signal sent straight to our connection arrives whatever the rules say, from any user on the
/// system bus and any program on the session bus.
///
/// `conn` must not be the connection the signal is being read from: a reply can wait behind that
/// one's full signal queue, and then neither moves.
#[cfg(target_os = "linux")]
pub fn sent_by_owner_of(
    conn: &zbus::blocking::Connection,
    header: &zbus::message::Header<'_>,
    name: &str,
) -> bool {
    let owner = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(name,),
        )
        .ok()
        .and_then(|r| r.body().deserialize::<String>().ok());
    matches!((header.sender(), owner), (Some(sender), Some(owner)) if sender.as_str() == owner)
}

/// The portal's latest word on the look, shared with the window through the desktop hooks.
#[derive(Clone, Debug, Default)]
pub struct SystemWatch {
    appearance: Arc<Mutex<SystemAppearance>>,
}

impl SystemWatch {
    pub fn appearance(&self) -> SystemAppearance {
        *self
            .appearance
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Edits the appearance; `true` when it changed.
    #[cfg(any(target_os = "linux", test))]
    fn update(&self, f: impl FnOnce(&mut SystemAppearance)) -> bool {
        let mut guard = self
            .appearance
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = *guard;
        f(&mut guard);
        *guard != before
    }
}

/// Starts watching the desktop. `waker` is rung when the look changes.
pub fn spawn(waker: &zalor_ui::Waker) -> SystemWatch {
    let watch = SystemWatch::default();
    #[cfg(target_os = "linux")]
    linux::spawn(&watch, waker);
    #[cfg(not(target_os = "linux"))]
    let _ = waker;
    watch
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::Command;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;
    use std::time::{Duration, Instant};

    use zbus::blocking::Connection;
    use zbus::zvariant::{OwnedValue, Value};

    use super::{
        DND_ASK, SYSTEM_DND, SystemWatch, accent_rgb, asks, mako_mode_is_dnd, scheme_is_dark,
    };

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    const APPEARANCE: &str = "org.freedesktop.appearance";
    /// An answer this fresh is given again: a burst of messages asks once.
    const DND_FRESH: Duration = Duration::from_secs(1);

    /// Strips the variant layers `Read` (and some portals) wrap values in.
    fn unwrap(value: &Value<'_>) -> Value<'static> {
        match value {
            Value::Value(inner) => unwrap(inner),
            other => other.try_to_owned().map_or(Value::U32(0), Value::from),
        }
    }

    fn read(conn: &Connection, ns: &str, key: &str) -> Option<Value<'static>> {
        let call = |method: &str| {
            conn.call_method(
                Some(PORTAL),
                PORTAL_PATH,
                Some(SETTINGS),
                method,
                &(ns, key),
            )
        };
        let reply = call("ReadOne").or_else(|_| call("Read")).ok()?;
        let value: OwnedValue = reply.body().deserialize().ok()?;
        Some(unwrap(&value))
    }

    fn scheme(value: &Value<'_>) -> Option<bool> {
        match unwrap(value) {
            Value::U32(n) => scheme_is_dark(n),
            _ => None,
        }
    }

    fn flag(value: &Value<'_>) -> Option<bool> {
        match unwrap(value) {
            Value::U32(n) => asks(n),
            _ => None,
        }
    }

    fn accent(value: &Value<'_>) -> Option<[u8; 3]> {
        let Value::Structure(s) = unwrap(value) else {
            return None;
        };
        let fields = s.fields();
        if fields.len() != 3 {
            return None;
        }
        let mut rgb = [0.0; 3];
        for (slot, field) in rgb.iter_mut().zip(fields) {
            let Value::F64(f) = unwrap(field) else {
                return None;
            };
            *slot = f;
        }
        accent_rgb(rgb)
    }

    pub(super) fn spawn(watch: &SystemWatch, waker: &zalor_ui::Waker) {
        let (watch, waker) = (watch.clone(), waker.clone());
        let started = thread::Builder::new()
            .name("zalor-portal".into())
            .spawn(move || {
                if let Err(e) = appearance_loop(&watch, &waker) {
                    log::debug!("not following the desktop's appearance: {e}");
                }
            });
        if let Err(e) = started {
            log::debug!("cannot start the appearance watcher: {e}");
        }
        let (ask, asked) = mpsc::channel();
        DND_ASK.set(ask).ok();
        let started = thread::Builder::new()
            .name("zalor-dnd".into())
            .spawn(move || dnd_loop(&asked));
        if let Err(e) = started {
            log::debug!("cannot start the Do Not Disturb watcher: {e}");
        }
    }

    fn appearance_loop(
        watch: &SystemWatch,
        waker: &zalor_ui::Waker,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let conn = Connection::session()?;
        // Subscribe before the first read so no change slips between the two.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(SETTINGS)?
            .member("SettingChanged")?
            .build();
        let changes = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, None)?;
        let dark = read(&conn, APPEARANCE, "color-scheme").and_then(|v| scheme(&v));
        let accent_now = read(&conn, APPEARANCE, "accent-color").and_then(|v| accent(&v));
        let contrast = read(&conn, APPEARANCE, "contrast").and_then(|v| flag(&v));
        let motion = read(&conn, APPEARANCE, "reduced-motion").and_then(|v| flag(&v));
        log::debug!("desktop appearance: dark={dark:?} accent={accent_now:?}");
        if watch.update(|a| {
            a.dark = dark;
            a.accent = accent_now;
            a.high_contrast = contrast;
            a.reduced_motion = motion;
        }) {
            waker.wake();
        }
        for message in changes {
            let message = message?;
            let Ok((ns, key, value)) = message.body().deserialize::<(String, String, OwnedValue)>()
            else {
                continue;
            };
            if ns != APPEARANCE {
                continue;
            }
            let updated = match key.as_str() {
                "color-scheme" => watch.update(|a| a.dark = scheme(&value)),
                "accent-color" => watch.update(|a| a.accent = accent(&value)),
                "contrast" => watch.update(|a| a.high_contrast = flag(&value)),
                "reduced-motion" => watch.update(|a| a.reduced_motion = flag(&value)),
                _ => false,
            };
            if updated {
                log::debug!("desktop appearance changed: {key}");
                waker.wake();
            }
        }
        Ok(())
    }

    /// One place the desktop might keep Do Not Disturb. A source whose read fails does not exist
    /// on this desktop and is not asked again.
    #[derive(Default)]
    struct Source {
        dead: bool,
    }

    impl Source {
        fn check(&mut self, f: impl FnOnce() -> Option<bool>) -> bool {
            if self.dead {
                return false;
            }
            let answer = f();
            self.dead = answer.is_none();
            answer.unwrap_or(false)
        }
    }

    fn dnd_loop(asked: &Receiver<Sender<bool>>) {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let mako = notify_rust::get_server_information()
            .is_ok_and(|i| i.name.to_lowercase().contains("mako"));
        let (mut gnome, mut kde) = (Source::default(), Source::default());
        let mut checked: Option<Instant> = None;
        for reply in asked {
            if checked.is_none_or(|at| at.elapsed() >= DND_FRESH) {
                // `show-banners` off is GNOME's Do Not Disturb.
                let gnome_dnd = gnome.check(|| {
                    match read(&conn, "org.gnome.desktop.notifications", "show-banners") {
                        Some(Value::Bool(show)) => Some(!show),
                        _ => None,
                    }
                });
                let kde_dnd = kde.check(|| kde_inhibited(&conn));
                let active = gnome_dnd || kde_dnd || (mako && mako_dnd());
                if SYSTEM_DND.swap(active, Ordering::Relaxed) != active {
                    log::info!(
                        "system Do Not Disturb is now {}",
                        if active { "on" } else { "off" }
                    );
                }
                checked = Some(Instant::now());
            }
            reply.send(SYSTEM_DND.load(Ordering::Relaxed)).ok();
        }
    }

    fn kde_inhibited(conn: &Connection) -> Option<bool> {
        let reply = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.freedesktop.Notifications", "Inhibited"),
            )
            .ok()?;
        let value: OwnedValue = reply.body().deserialize().ok()?;
        match unwrap(&value) {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn mako_dnd() -> bool {
        Command::new("makoctl")
            .arg("mode")
            .output()
            .is_ok_and(|o| mako_mode_is_dnd(&String::from_utf8_lossy(&o.stdout)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portal_scheme_maps_to_dark_or_light() {
        assert_eq!(scheme_is_dark(0), None);
        assert_eq!(scheme_is_dark(1), Some(true));
        assert_eq!(scheme_is_dark(2), Some(false));
        assert_eq!(scheme_is_dark(7), None);
    }

    #[test]
    fn the_accent_is_scaled_and_range_checked() {
        assert_eq!(accent_rgb([1.0, 0.0, 0.5]), Some([255, 0, 128]));
        assert_eq!(accent_rgb([-1.0, 0.0, 0.0]), None);
        assert_eq!(accent_rgb([0.2, 1.5, 0.0]), None);
        assert_eq!(accent_rgb([f64::NAN, 0.0, 0.0]), None);
    }

    #[test]
    fn mako_modes_are_read_line_by_line() {
        assert!(mako_mode_is_dnd("default\ndo-not-disturb\n"));
        assert!(mako_mode_is_dnd("do-not-disturb"));
        assert!(!mako_mode_is_dnd("default\n"));
        assert!(!mako_mode_is_dnd(""));
        assert!(!mako_mode_is_dnd("not-do-not-disturb-really"));
    }

    #[test]
    fn the_watch_reports_only_real_changes() {
        let watch = SystemWatch::default();
        assert_eq!(watch.appearance(), SystemAppearance::default());
        assert!(watch.update(|a| a.dark = Some(true)));
        assert!(!watch.update(|a| a.dark = Some(true)));
        assert_eq!(watch.appearance().dark, Some(true));
    }
}
