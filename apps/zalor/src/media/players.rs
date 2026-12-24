//! zalor as a controller of the other MPRIS players: when a call connects, those that are
//! `Playing` get `Pause`; when it ends, the ones zalor paused (and that still say `Paused`) get
//! `Play`. A player the user started or stopped meanwhile is left alone.
//!
//! See [`Players`], [`pause_others`] and [`resume`].

use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use super::mpris::{PATH, PLAYER_IFACE, PREFIX};

/// Talks to the other MPRIS players. The system's is [`SessionPlayers`]; tests use a mock.
pub trait Players {
    /// Bus names of the MPRIS players.
    fn names(&self) -> Vec<String>;
    /// `PlaybackStatus` of `name`, if it answers.
    fn status(&self, name: &str) -> Option<String>;
    /// Calls a no-argument method of `.Player` (`Pause`, `Play`).
    fn call(&self, name: &str, method: &str);
}

/// The players on the session bus.
pub struct SessionPlayers(Connection);

impl SessionPlayers {
    pub fn connect() -> Option<Self> {
        match Connection::session() {
            Ok(c) => Some(Self(c)),
            Err(e) => {
                log::debug!("mpris: no session bus to find players: {e}");
                None
            }
        }
    }
}

impl Players for SessionPlayers {
    fn names(&self) -> Vec<String> {
        let reply = self.0.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        );
        let names: Vec<String> = reply
            .ok()
            .and_then(|r| r.body().deserialize().ok())
            .unwrap_or_default();
        names
            .into_iter()
            .filter(|n| n.starts_with(PREFIX))
            .collect()
    }

    fn status(&self, name: &str) -> Option<String> {
        let reply = self
            .0
            .call_method(
                Some(name),
                PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(PLAYER_IFACE, "PlaybackStatus"),
            )
            .ok()?;
        let value: OwnedValue = reply.body().deserialize().ok()?;
        String::try_from(value).ok()
    }

    fn call(&self, name: &str, method: &str) {
        if let Err(e) = self
            .0
            .call_method(Some(name), PATH, Some(PLAYER_IFACE), method, &())
        {
            log::debug!("mpris: {name}.{method}: {e}");
        }
    }
}

/// The players [`pause_others`] paused.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Paused(Vec<String>);

impl Paused {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Pauses every player except zalor's own that is `Playing`.
pub fn pause_others(players: &dyn Players, own: &str) -> Paused {
    let mut paused = Vec::new();
    for name in players.names() {
        if name == own || name.starts_with(&format!("{own}.")) {
            continue;
        }
        if players.status(&name).as_deref() == Some("Playing") {
            players.call(&name, "Pause");
            paused.push(name);
        }
    }
    Paused(paused)
}

/// Resumes the players that are still paused (one the user started again or stopped is left).
pub fn resume(players: &dyn Players, paused: &Paused) {
    for name in &paused.0 {
        if players.status(name).as_deref() == Some("Paused") {
            players.call(name, "Play");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Mock {
        statuses: RefCell<Vec<(String, String)>>,
        calls: RefCell<Vec<(String, String)>>,
    }

    impl Mock {
        fn new(players: &[(&str, &str)]) -> Self {
            Self {
                statuses: RefCell::new(
                    players
                        .iter()
                        .map(|(n, s)| ((*n).to_owned(), (*s).to_owned()))
                        .collect(),
                ),
                calls: RefCell::default(),
            }
        }

        fn set(&self, name: &str, status: &str) {
            for (n, s) in self.statuses.borrow_mut().iter_mut() {
                if n == name {
                    status.clone_into(s);
                }
            }
        }
    }

    impl Players for Mock {
        fn names(&self) -> Vec<String> {
            self.statuses
                .borrow()
                .iter()
                .map(|(n, _)| n.clone())
                .collect()
        }

        fn status(&self, name: &str) -> Option<String> {
            self.statuses
                .borrow()
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, s)| s.clone())
        }

        fn call(&self, name: &str, method: &str) {
            self.calls
                .borrow_mut()
                .push((name.to_owned(), method.to_owned()));
        }
    }

    #[test]
    fn only_playing_players_are_paused_and_resumed() {
        let bus = Mock::new(&[
            ("org.mpris.MediaPlayer2.spotify", "Playing"),
            ("org.mpris.MediaPlayer2.mpv", "Paused"),
            ("org.mpris.MediaPlayer2.vlc", "Stopped"),
            ("org.mpris.MediaPlayer2.zalor", "Playing"),
        ]);
        let paused = pause_others(&bus, "org.mpris.MediaPlayer2.zalor");
        assert_eq!(
            *bus.calls.borrow(),
            [(
                "org.mpris.MediaPlayer2.spotify".to_owned(),
                "Pause".to_owned()
            )]
        );
        assert_eq!(paused.0, ["org.mpris.MediaPlayer2.spotify"]);
        bus.calls.borrow_mut().clear();
        // The player really paused; after the call it is resumed, and only it.
        bus.set("org.mpris.MediaPlayer2.spotify", "Paused");
        resume(&bus, &paused);
        assert_eq!(
            *bus.calls.borrow(),
            [(
                "org.mpris.MediaPlayer2.spotify".to_owned(),
                "Play".to_owned()
            )]
        );
    }

    #[test]
    fn a_player_the_user_changed_during_the_call_is_left_alone() {
        let bus = Mock::new(&[("org.mpris.MediaPlayer2.mpd", "Playing")]);
        let paused = pause_others(&bus, "org.mpris.MediaPlayer2.zalor");
        bus.calls.borrow_mut().clear();
        // The user stopped it by hand.
        bus.set("org.mpris.MediaPlayer2.mpd", "Stopped");
        resume(&bus, &paused);
        assert!(bus.calls.borrow().is_empty());
        // Nothing was playing: nothing to resume.
        let quiet = Mock::new(&[("org.mpris.MediaPlayer2.mpv", "Paused")]);
        let none = pause_others(&quiet, "org.mpris.MediaPlayer2.zalor");
        assert!(none.is_empty());
        assert!(quiet.calls.borrow().is_empty());
    }
}
