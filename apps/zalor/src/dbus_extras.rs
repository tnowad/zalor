//! D-Bus pieces notify-rust does not cover, kept off the UI thread.
//!
//! - [`capabilities`]: what the notification server supports (`GetCapabilities`), so the
//!   notifier only asks for actions, an inline reply field or a sound where they exist.
//! - [`Bus::close`]: `CloseNotification`, to take a notification away once its conversation is
//!   read.
//! - [`Bus::listen_replies`]: the `NotificationReplied` signal (KDE Plasma and other servers
//!   that advertise `inline-reply`), which carries what the user typed into the notification.
//! - [`Badge`]: the unread count on the launcher icon through the
//!   `com.canonical.Unity.LauncherEntry` signal, which KDE Plasma's task manager and Dash to
//!   Dock show as a badge.
//!
//! On platforms without D-Bus everything here compiles to nothing.

/// What a notification server advertises that zalor uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per capability")]
pub struct Caps {
    /// Buttons (`actions`). Without them a click may still raise the default action.
    pub actions: bool,
    /// A reply field in the notification (`inline-reply`).
    pub inline_reply: bool,
    /// The server plays the `sound-name` hint itself (`sound`).
    pub sound: bool,
    /// The body is rendered as markup (`body-markup`), so `<`, `>` and `&` must be escaped.
    pub markup: bool,
}

impl Caps {
    /// Parses the strings `GetCapabilities` returns.
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> Self {
        let has = |name: &str| names.iter().any(|n| n.as_ref() == name);
        Self {
            actions: has("actions"),
            inline_reply: has("inline-reply"),
            sound: has("sound"),
            markup: has("body-markup"),
        }
    }

    /// What to assume when the server cannot be asked: the default action only.
    pub const fn unknown() -> Self {
        Self {
            actions: true,
            inline_reply: false,
            sound: false,
            markup: false,
        }
    }
}

/// The application URI the launcher entry is keyed on: the desktop file's id.
pub fn launcher_uri(desktop_entry: &str) -> String {
    format!("application://{desktop_entry}.desktop")
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    use zbus::blocking::Connection;
    use zbus::zvariant::Value;

    use super::{Caps, launcher_uri};

    const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
    const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

    /// Asks the notification server what it supports. `None` when there is no server or bus.
    pub fn capabilities() -> Option<Caps> {
        match notify_rust::get_capabilities() {
            Ok(names) => Some(Caps::from_names(&names)),
            Err(e) => {
                log::debug!("cannot read the notification server's capabilities: {e}");
                None
            }
        }
    }

    /// A session bus connection for the calls and signals below.
    #[derive(Clone)]
    pub struct Bus(Connection);

    impl Bus {
        pub fn session() -> Option<Self> {
            match Connection::session() {
                Ok(c) => Some(Self(c)),
                Err(e) => {
                    log::debug!("no session bus for notification extras: {e}");
                    None
                }
            }
        }

        /// Closes notification `id`. A notification already gone is not an error.
        pub fn close(&self, id: u32) {
            if let Err(e) = self.0.call_method(
                Some(NOTIFICATIONS),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            ) {
                log::debug!("CloseNotification({id}): {e}");
            }
        }

        /// Calls `on_reply(id, text)` for every `NotificationReplied` signal, on its own thread.
        pub fn listen_replies(&self, on_reply: impl Fn(u32, String) + Send + 'static) {
            let conn = self.0.clone();
            let spawned = thread::Builder::new()
                .name("zalor-notify-reply".into())
                .spawn(move || {
                    if let Err(e) = reply_loop(&conn, &on_reply) {
                        log::debug!("not listening for inline replies: {e}");
                    }
                });
            if let Err(e) = spawned {
                log::debug!("cannot start the inline reply listener: {e}");
            }
        }
    }

    fn reply_loop(
        conn: &Connection,
        on_reply: &impl Fn(u32, String),
    ) -> Result<(), Box<dyn std::error::Error>> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NOTIFICATIONS)?
            .member("NotificationReplied")?
            .build();
        for message in zbus::blocking::MessageIterator::for_match_rule(rule, conn, None)? {
            let message = message?;
            match message.body().deserialize::<(u32, String)>() {
                Ok((id, text)) => on_reply(id, text),
                Err(e) => log::debug!("odd NotificationReplied signal: {e}"),
            }
        }
        Ok(())
    }

    /// The launcher icon's unread badge. Sending happens on a thread of its own.
    pub struct Badge {
        tx: Sender<u32>,
    }

    impl Badge {
        pub fn spawn(desktop_entry: &str) -> Option<Self> {
            let uri = launcher_uri(desktop_entry);
            let (tx, rx) = mpsc::channel::<u32>();
            thread::Builder::new()
                .name("zalor-badge".into())
                .spawn(move || {
                    let Ok(conn) = Connection::session() else {
                        return;
                    };
                    while let Ok(mut count) = rx.recv() {
                        // Only the latest count matters.
                        while let Ok(newer) = rx.try_recv() {
                            count = newer;
                        }
                        let mut props: HashMap<&str, Value<'_>> = HashMap::new();
                        props.insert("count", Value::from(i64::from(count)));
                        props.insert("count-visible", Value::from(count > 0));
                        if let Err(e) = conn.emit_signal(
                            None::<&str>,
                            "/com/canonical/unity/launcherentry/zalor",
                            "com.canonical.Unity.LauncherEntry",
                            "Update",
                            &(uri.as_str(), props),
                        ) {
                            log::debug!("cannot update the launcher badge: {e}");
                        }
                    }
                })
                .ok()?;
            Some(Self { tx })
        }

        pub fn set(&self, count: u32) {
            let _ = self.tx.send(count);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::Caps;

    pub fn capabilities() -> Option<Caps> {
        None
    }

    #[derive(Clone)]
    pub struct Bus;

    impl Bus {
        pub fn session() -> Option<Self> {
            None
        }
        pub fn close(&self, _id: u32) {}
        pub fn listen_replies(&self, _on_reply: impl Fn(u32, String) + Send + 'static) {}
    }

    pub struct Badge;

    impl Badge {
        pub fn spawn(_desktop_entry: &str) -> Option<Self> {
            None
        }
        pub fn set(&self, _count: u32) {}
    }
}

pub use imp::{Badge, Bus, capabilities};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_are_read_from_names() {
        let kde = Caps::from_names(&["actions", "body", "inline-reply", "persistence"]);
        assert_eq!(
            kde,
            Caps {
                actions: true,
                inline_reply: true,
                sound: false,
                markup: false
            }
        );
        let none = Caps::from_names::<&str>(&[]);
        assert_eq!(none, Caps::default());
        assert!(Caps::from_names(&["sound"]).sound);
    }

    #[test]
    fn launcher_uri_names_the_desktop_file() {
        assert_eq!(
            launcher_uri("io.github.tnowad.Zalor"),
            "application://io.github.tnowad.Zalor.desktop"
        );
    }
}
