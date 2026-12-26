//! D-Bus pieces notify-rust does not cover, kept off the UI thread.
//!
//! - [`Bus::notify`]: `Notify` itself. Servers send a notification's signals only to the
//!   connection that asked for it, so it is sent on the one that listens.
//! - [`capabilities`]: what the notification server supports (`GetCapabilities`), so the
//!   notifier only asks for actions, an inline reply field or a sound where they exist.
//! - [`Bus::close`]: `CloseNotification`, to take a notification away once its conversation is
//!   read.
//! - [`Bus::listen_replies`]: the `NotificationReplied` signal (KDE Plasma and other servers
//!   that advertise `inline-reply`), which carries what the user typed into the notification.
//! - [`Bus::listen_tokens`] and [`TokenBook`]: the `ActivationToken` signal a server emits just
//!   before `ActionInvoked`, the xdg-activation token that lets a clicked notification take
//!   focus on Wayland (notify-rust does not expose it).
//! - [`Badge`]: the unread count on the launcher icon through the
//!   `com.canonical.Unity.LauncherEntry` signal, which KDE Plasma's task manager and Dash to
//!   Dock show as a badge. A signal is heard only by who listens at that moment, so the count is
//!   sent again when a consumer takes the name `com.canonical.Unity` (a dock or Plasma that
//!   started or restarted after zalor).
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

/// How long a notification's activation token stays good. Tokens are single use and the
/// compositor drops them soon; one nobody clicked is forgotten.
pub const TOKEN_TTL: std::time::Duration = std::time::Duration::from_secs(10);

/// The activation tokens notification servers handed out, by notification id, until the click
/// they belong to arrives. The server emits `ActivationToken` right before `ActionInvoked`, on
/// another thread than the one waiting for the click, so [`TokenBook::take_wait`] waits briefly.
#[derive(Debug, Default)]
pub struct TokenBook {
    tokens: std::sync::Mutex<std::collections::HashMap<u32, (String, std::time::Instant)>>,
    arrived: std::sync::Condvar,
}

impl TokenBook {
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<u32, (String, std::time::Instant)>>
    {
        self.tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Remembers `token` for notification `id`, forgetting expired ones.
    pub fn put_at(&self, id: u32, token: String, now: std::time::Instant) {
        let mut tokens = self.lock();
        tokens.retain(|_, (_, at)| now.saturating_duration_since(*at) < TOKEN_TTL);
        tokens.insert(id, (token, now));
        drop(tokens);
        self.arrived.notify_all();
    }

    pub fn put(&self, id: u32, token: String) {
        self.put_at(id, token, std::time::Instant::now());
    }

    /// Takes the token of notification `id` if there is a fresh one. A token is used once.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_at(&self, id: u32, now: std::time::Instant) -> Option<String> {
        Self::pop(&mut self.lock(), id, now)
    }

    fn pop(
        tokens: &mut std::collections::HashMap<u32, (String, std::time::Instant)>,
        id: u32,
        now: std::time::Instant,
    ) -> Option<String> {
        let (token, at) = tokens.remove(&id)?;
        (now.saturating_duration_since(at) < TOKEN_TTL).then_some(token)
    }

    /// Like [`Self::take_at`], waiting up to `wait` for a token that is still on its way.
    pub fn take_wait(&self, id: u32, wait: std::time::Duration) -> Option<String> {
        let deadline = std::time::Instant::now() + wait;
        let mut tokens = self.lock();
        loop {
            if tokens.contains_key(&id) {
                return Self::pop(&mut tokens, id, std::time::Instant::now());
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return None;
            }
            tokens = self
                .arrived
                .wait_timeout(tokens, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

/// The application URI the launcher entry is keyed on: the desktop file's id.
pub fn launcher_uri(desktop_entry: &str) -> String {
    format!("application://{desktop_entry}.desktop")
}

/// What [`Bus::listen_actions`] reports for a notification the server has closed.
#[cfg(all(unix, not(target_os = "macos")))]
pub const CLOSED: &str = "__closed";

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, Sender};
    use std::thread;
    use std::time::Duration;

    use zbus::blocking::Connection;
    use zbus::zvariant::Value;

    use super::{Caps, launcher_uri};
    use crate::system::sent_by_owner_of;

    const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
    const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

    /// How long a call waits for a service that is there but does not answer: the notifier
    /// thread also rings, and must not hang with it.
    const METHOD_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 10 });

    fn session_with_timeout() -> zbus::Result<Connection> {
        zbus::blocking::connection::Builder::session()?
            .method_timeout(METHOD_TIMEOUT)
            .build()
    }

    /// Asks the notification server what it supports. `None` when there is no server or bus.
    pub fn capabilities() -> Option<Caps> {
        let names = session_with_timeout().and_then(|conn| {
            conn.call_method(
                Some(NOTIFICATIONS),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS),
                "GetCapabilities",
                &(),
            )?
            .body()
            .deserialize::<Vec<String>>()
        });
        match names {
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
            match session_with_timeout() {
                Ok(c) => Some(Self(c)),
                Err(e) => {
                    log::debug!("no session bus for notification extras: {e}");
                    None
                }
            }
        }

        /// Shows `n`, replacing notification `replaces` (0: a new one), and returns its id.
        /// Its clicks and replies come back to this connection. `custom` repeats the hints
        /// `n` was given as [`notify_rust::Hint::Custom`], which cannot be read back from it.
        pub fn notify(
            &self,
            n: &notify_rust::Notification,
            replaces: u32,
            custom: &[(&str, String)],
        ) -> Result<u32, String> {
            let mut hints: HashMap<&str, Value<'_>> = n.hints.iter().map(Into::into).collect();
            for (key, value) in custom {
                hints.insert(key, Value::from(value.as_str()));
            }
            self.0
                .call_method(
                    Some(NOTIFICATIONS),
                    NOTIFICATIONS_PATH,
                    Some(NOTIFICATIONS),
                    "Notify",
                    &(
                        &n.appname,
                        replaces,
                        &n.icon,
                        &n.summary,
                        &n.body,
                        &n.actions,
                        hints,
                        i32::from(n.timeout),
                    ),
                )
                .and_then(|reply| reply.body().deserialize())
                .map_err(|e| e.to_string())
        }

        /// The connection that provides notifications now. It changes when the service is
        /// restarted, and then every id it gave out means nothing.
        pub fn server(&self) -> Option<String> {
            self.0
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetNameOwner",
                    &(NOTIFICATIONS,),
                )
                .and_then(|reply| reply.body().deserialize())
                .ok()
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

        /// Calls `on_action(id, key)` for every button or click the notification server reports
        /// (`ActionInvoked`), and with [`super::CLOSED`] when it closes one, on its own thread.
        /// notify-rust takes these signals from anybody on the session bus, who could then
        /// answer a call or mark a chat read. Listening has begun when this returns.
        pub fn listen_actions(&self, on_action: impl FnMut(u32, &str) + Send + 'static) {
            let signals = match notification_signals(&self.0) {
                Ok(signals) => signals,
                Err(e) => {
                    log::debug!("not listening for notification clicks: {e}");
                    return;
                }
            };
            let spawned = thread::Builder::new()
                .name("zalor-notify-action".into())
                .spawn(move || {
                    if let Err(e) = action_loop(signals, on_action) {
                        log::debug!("stopped listening for notification clicks: {e}");
                    }
                });
            if let Err(e) = spawned {
                log::debug!("cannot start the notification click listener: {e}");
            }
        }

        /// Collects every `ActivationToken` signal into `tokens`, on its own thread. Listening
        /// has begun when this returns.
        pub fn listen_tokens(&self, tokens: std::sync::Arc<super::TokenBook>) {
            let signals = match signals_named(&self.0, "ActivationToken") {
                Ok(signals) => signals,
                Err(e) => {
                    log::debug!("not listening for activation tokens: {e}");
                    return;
                }
            };
            let spawned = thread::Builder::new()
                .name("zalor-notify-token".into())
                .spawn(move || {
                    if let Err(e) = token_loop(signals, &tokens) {
                        log::debug!("not listening for activation tokens: {e}");
                    }
                });
            if let Err(e) = spawned {
                log::debug!("cannot start the activation token listener: {e}");
            }
        }

        /// Calls `on_reply(id, text)` for every `NotificationReplied` signal, on its own thread.
        /// Listening has begun when this returns.
        pub fn listen_replies(&self, on_reply: impl Fn(u32, String) + Send + 'static) {
            let signals = match signals_named(&self.0, "NotificationReplied") {
                Ok(signals) => signals,
                Err(e) => {
                    log::debug!("not listening for inline replies: {e}");
                    return;
                }
            };
            let spawned = thread::Builder::new()
                .name("zalor-notify-reply".into())
                .spawn(move || {
                    if let Err(e) = reply_loop(signals, &on_reply) {
                        log::debug!("not listening for inline replies: {e}");
                    }
                });
            if let Err(e) = spawned {
                log::debug!("cannot start the inline reply listener: {e}");
            }
        }
    }

    fn notification_signals(conn: &Connection) -> zbus::Result<zbus::blocking::MessageIterator> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NOTIFICATIONS)?
            .path(NOTIFICATIONS_PATH)?
            .build();
        zbus::blocking::MessageIterator::for_match_rule(rule, conn, None)
    }

    fn signals_named(
        conn: &Connection,
        member: &'static str,
    ) -> zbus::Result<zbus::blocking::MessageIterator> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NOTIFICATIONS)?
            .member(member)?
            .build();
        zbus::blocking::MessageIterator::for_match_rule(rule, conn, None)
    }

    fn action_loop(
        signals: zbus::blocking::MessageIterator,
        mut on_action: impl FnMut(u32, &str),
    ) -> Result<(), Box<dyn std::error::Error>> {
        let queries = Connection::session()?;
        for message in signals {
            let message = message?;
            let header = message.header();
            let member = header.member().map(zbus::names::MemberName::as_str);
            if !matches!(member, Some("ActionInvoked" | "NotificationClosed")) {
                continue;
            }
            if !sent_by_owner_of(&queries, &header, NOTIFICATIONS) {
                log::debug!("ignoring a signal that is not the notification server's");
                continue;
            }
            if member == Some("ActionInvoked") {
                match message.body().deserialize::<(u32, String)>() {
                    Ok((id, key)) => on_action(id, &key),
                    Err(e) => log::debug!("odd ActionInvoked signal: {e}"),
                }
            } else {
                match message.body().deserialize::<(u32, u32)>() {
                    Ok((id, _reason)) => on_action(id, super::CLOSED),
                    Err(e) => log::debug!("odd NotificationClosed signal: {e}"),
                }
            }
        }
        Ok(())
    }

    fn token_loop(
        signals: zbus::blocking::MessageIterator,
        tokens: &std::sync::Arc<super::TokenBook>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let queries = Connection::session()?;
        for message in signals {
            let message = message?;
            if !sent_by_owner_of(&queries, &message.header(), NOTIFICATIONS) {
                log::debug!("ignoring a signal that is not the notification server's");
                continue;
            }
            match message.body().deserialize::<(u32, String)>() {
                Ok((id, token)) => tokens.put(id, token),
                Err(e) => log::debug!("odd ActivationToken signal: {e}"),
            }
        }
        Ok(())
    }

    fn reply_loop(
        signals: zbus::blocking::MessageIterator,
        on_reply: &impl Fn(u32, String),
    ) -> Result<(), Box<dyn std::error::Error>> {
        let queries = Connection::session()?;
        for message in signals {
            let message = message?;
            if !sent_by_owner_of(&queries, &message.header(), NOTIFICATIONS) {
                log::debug!("ignoring a signal that is not the notification server's");
                continue;
            }
            match message.body().deserialize::<(u32, String)>() {
                Ok((id, text)) => on_reply(id, text),
                Err(e) => log::debug!("odd NotificationReplied signal: {e}"),
            }
        }
        Ok(())
    }

    /// The name a launcher that shows badges owns (Plasma, Dash to Dock, Plank): libunity's
    /// senders wait for it too.
    const CONSUMER: &str = "com.canonical.Unity";

    enum BadgeMsg {
        Count(u32),
        /// A consumer took [`CONSUMER`]; it knows no count yet.
        Appeared,
    }

    /// The launcher icon's unread badge. Sending happens on a thread of its own.
    pub struct Badge {
        tx: Sender<BadgeMsg>,
    }

    impl Badge {
        pub fn spawn(desktop_entry: &str) -> Option<Self> {
            let uri = launcher_uri(desktop_entry);
            let (tx, rx) = mpsc::channel();
            let watcher = tx.clone();
            thread::Builder::new()
                .name("zalor-badge".into())
                .spawn(move || {
                    let conn = match Connection::session() {
                        Ok(conn) => conn,
                        Err(e) => {
                            log::debug!("no launcher badge: {e}");
                            return;
                        }
                    };
                    if let Err(e) = watch_consumer(&conn, watcher) {
                        log::debug!("the badge is not sent again to a restarted launcher: {e}");
                    }
                    badge_loop(&conn, &uri, &rx);
                })
                .ok()?;
            Some(Self { tx })
        }

        pub fn set(&self, count: u32) {
            let _ = self.tx.send(BadgeMsg::Count(count));
        }
    }

    fn badge_loop(conn: &Connection, uri: &str, rx: &mpsc::Receiver<BadgeMsg>) {
        // Nothing to say again before the first count.
        let mut count = None;
        while let Ok(first) = rx.recv() {
            // Only the latest count matters.
            for msg in std::iter::once(first).chain(rx.try_iter()) {
                if let BadgeMsg::Count(newer) = msg {
                    count = Some(newer);
                }
            }
            let Some(count) = count else {
                continue;
            };
            let mut props: HashMap<&str, Value<'_>> = HashMap::new();
            props.insert("count", Value::from(i64::from(count)));
            props.insert("count-visible", Value::from(count > 0));
            if let Err(e) = conn.emit_signal(
                None::<&str>,
                "/com/canonical/unity/launcherentry/zalor",
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(uri, props),
            ) {
                log::debug!("cannot update the launcher badge: {e}");
            }
        }
    }

    /// Tells the badge thread each time [`CONSUMER`] gets an owner, on its own thread. Listening
    /// has begun when this returns.
    fn watch_consumer(conn: &Connection, tx: Sender<BadgeMsg>) -> zbus::Result<()> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, CONSUMER)?
            .build();
        let signals = zbus::blocking::MessageIterator::for_match_rule(rule, conn, None)?;
        thread::Builder::new()
            .name("zalor-badge-watch".into())
            .spawn(move || {
                for message in signals.map_while(Result::ok) {
                    let owned = message
                        .body()
                        .deserialize::<(String, String, String)>()
                        .is_ok_and(|(_, _, new)| !new.is_empty());
                    if owned && tx.send(BadgeMsg::Appeared).is_err() {
                        break;
                    }
                }
            })?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use std::sync::mpsc;
        use std::time::Duration;

        use super::*;

        /// A dock that starts, or restarts, after the count was sent still gets it.
        #[test]
        #[ignore = "needs a private session bus: dbus-run-session"]
        fn a_launcher_that_appears_is_told_the_count() {
            assert!(
                std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
                "refusing to run on a session bus that is not private"
            );
            let dock = Connection::session().unwrap();
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("com.canonical.Unity.LauncherEntry")
                .unwrap()
                .build();
            let signals =
                zbus::blocking::MessageIterator::for_match_rule(rule, &dock, None).unwrap();
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                for message in signals {
                    let body = message.unwrap().body();
                    let (_, props): (String, HashMap<String, zbus::zvariant::OwnedValue>) =
                        body.deserialize().unwrap();
                    let _ = tx.send(i64::try_from(&props["count"]).unwrap());
                }
            });
            let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();

            let badge = Badge::spawn("zalor.test").unwrap();
            badge.set(3);
            assert_eq!(next(), 3);
            for _ in 0..2 {
                dock.request_name(CONSUMER).unwrap();
                assert_eq!(next(), 3);
                dock.release_name(CONSUMER).unwrap();
            }
            // Leaving is no reason to send.
            assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        }

        /// Whoever can reach the session bus must not be able to make zalor send a message by
        /// faking a reply typed into a notification.
        #[test]
        #[ignore = "needs a private session bus: dbus-run-session"]
        fn only_the_notification_server_can_reply() {
            // dbus-run-session makes its socket under /tmp; a user's own bus does not.
            assert!(
                std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
                "refusing to run on a session bus that is not private"
            );
            let server = Connection::session().unwrap();
            server.request_name(NOTIFICATIONS).unwrap();
            let ours = Connection::session().unwrap();
            let name = ours.unique_name().unwrap().to_owned();
            let (tx, rx) = mpsc::channel();
            Bus(ours).listen_replies(move |_, text| {
                let _ = tx.send(text);
            });
            thread::sleep(Duration::from_millis(500));

            let forger = Connection::session().unwrap();
            let reply = |conn: &Connection, to: Option<&zbus::names::OwnedUniqueName>, text| {
                conn.emit_signal(
                    to,
                    NOTIFICATIONS_PATH,
                    NOTIFICATIONS,
                    "NotificationReplied",
                    &(1u32, text),
                )
                .unwrap();
            };
            reply(&forger, None, "forged, to everyone");
            reply(&forger, Some(&name), "forged, to us");
            // More than the listener's queue holds, all while it asks who owns the name.
            for _ in 0..500 {
                reply(&forger, Some(&name), "forged, a flood");
            }
            thread::sleep(Duration::from_millis(200));
            reply(&server, None, "typed");
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "typed");
        }

        /// Nor answer a call or mark a chat read by faking a click.
        #[test]
        #[ignore = "needs a private session bus: dbus-run-session"]
        fn only_the_notification_server_can_click() {
            assert!(
                std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
                "refusing to run on a session bus that is not private"
            );
            let server = Connection::session().unwrap();
            server.request_name(NOTIFICATIONS).unwrap();
            let ours = Connection::session().unwrap();
            let name = ours.unique_name().unwrap().to_owned();
            let (tx, rx) = mpsc::channel();
            Bus(ours).listen_actions(move |id, key| {
                let _ = tx.send((id, key.to_owned()));
            });

            let forger = Connection::session().unwrap();
            for to in [None, Some(&name)] {
                forger
                    .emit_signal(
                        to,
                        NOTIFICATIONS_PATH,
                        NOTIFICATIONS,
                        "ActionInvoked",
                        &(1u32, "accept"),
                    )
                    .unwrap();
            }
            thread::sleep(Duration::from_millis(200));
            let emit = |member: &str, body: (u32, &str)| {
                server
                    .emit_signal(
                        None::<&str>,
                        NOTIFICATIONS_PATH,
                        NOTIFICATIONS,
                        member,
                        &body,
                    )
                    .unwrap();
            };
            emit("ActionInvoked", (2, "decline"));
            server
                .emit_signal(
                    None::<&str>,
                    NOTIFICATIONS_PATH,
                    NOTIFICATIONS,
                    "NotificationClosed",
                    &(2u32, 2u32),
                )
                .unwrap();
            let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(next(), (2, "decline".to_owned()));
            assert_eq!(next(), (2, super::super::CLOSED.to_owned()));
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    #[cfg(all(unix, not(target_os = "macos")))]
    use super::Caps;

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn capabilities() -> Option<Caps> {
        None
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[derive(Clone)]
    pub struct Bus;

    #[cfg(all(unix, not(target_os = "macos")))]
    impl Bus {
        pub fn session() -> Option<Self> {
            None
        }
        pub fn notify(
            &self,
            _n: &notify_rust::Notification,
            _replaces: u32,
            _custom: &[(&str, String)],
        ) -> Result<u32, String> {
            Err("no D-Bus here".into())
        }
        pub fn server(&self) -> Option<String> {
            None
        }
        pub fn close(&self, _id: u32) {}
        pub fn listen_replies(&self, _on_reply: impl Fn(u32, String) + Send + 'static) {}
        pub fn listen_actions(&self, _on_action: impl FnMut(u32, &str) + Send + 'static) {}
        pub fn listen_tokens(&self, _tokens: std::sync::Arc<super::TokenBook>) {}
    }

    pub struct Badge;

    impl Badge {
        pub fn spawn(_desktop_entry: &str) -> Option<Self> {
            None
        }
        pub fn set(&self, _count: u32) {}
    }
}

pub use imp::Badge;
#[cfg(all(unix, not(target_os = "macos")))]
pub use imp::{Bus, capabilities};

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
    fn a_notification_token_is_used_once_and_expires() {
        use std::time::{Duration, Instant};
        let book = TokenBook::default();
        let t0 = Instant::now();
        book.put_at(7, "tok7".into(), t0);
        book.put_at(8, "tok8".into(), t0);
        assert_eq!(book.take_at(9, t0), None, "another notification's click");
        assert_eq!(
            book.take_at(7, t0 + Duration::from_secs(1)),
            Some("tok7".into())
        );
        assert_eq!(book.take_at(7, t0), None, "single use");
        assert_eq!(book.take_at(8, t0 + TOKEN_TTL), None, "expired");
        // A newer token for the same notification wins; old ones are pruned on insert.
        book.put_at(8, "old".into(), t0);
        book.put_at(8, "new".into(), t0 + Duration::from_secs(1));
        book.put_at(1, "x".into(), t0 + TOKEN_TTL + Duration::from_secs(5));
        assert_eq!(book.lock().len(), 1);
    }

    #[test]
    fn a_click_waits_for_the_token_signal_that_is_a_moment_behind() {
        use std::sync::Arc;
        use std::time::Duration;
        let book = Arc::new(TokenBook::default());
        assert_eq!(book.take_wait(3, Duration::from_millis(20)), None);
        let late = Arc::clone(&book);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            late.put(3, "tok3".into());
        });
        assert_eq!(
            book.take_wait(3, Duration::from_secs(5)),
            Some("tok3".into())
        );
        t.join().unwrap();
    }

    #[test]
    fn launcher_uri_names_the_desktop_file() {
        assert_eq!(
            launcher_uri("io.github.tnowad.Zalor"),
            "application://io.github.tnowad.Zalor.desktop"
        );
    }
}
