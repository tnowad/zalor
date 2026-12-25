//! MPRIS (`org.mpris.MediaPlayer2` and `.Player` on the session bus), both directions.
//!
//! # zalor as a player ([`spawn`])
//!
//! While the UI has something on (a voice message, a video, or a connected call: see
//! `zalor_ui`'s `media_session` for the table of what each key does), zalor owns
//! `org.mpris.MediaPlayer2.zalor` (`...io.github.tnowad.Zalor` inside Flatpak, where only names
//! under the app id are allowed). Shells, `playerctl`, KDE's media widget and the headset and
//! media keys then see it: title, sender, length, position, and `Play`, `Pause`, `PlayPause`, `Stop`,
//! `Seek` and `SetPosition`. When nothing is on, the name is released again, so no idle "zalor"
//! player litters the media widgets or catches the keys of other players.
//!
//! Keys are turned into [`MediaControl`]s in the hub; the UI applies them on its next frame.
//! The same thread keeps the screen from sleeping while a video plays ([`crate::media::inhibit`]); it
//! lets go when the video pauses, ends, or stops reporting (a stuck UI).
//!
//! The other direction, zalor pausing and resuming other players, is in `players`.

// The `zbus::interface` methods are D-Bus entry points: most ignore `self` or their argument.
#![allow(clippy::unused_self, clippy::needless_pass_by_value)]

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use zalor_model::media_hub::{MediaControl, MediaHub, MediaKind, NowPlaying};
use zbus::blocking::{Connection, connection};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::media::inhibit;

pub(super) const PREFIX: &str = "org.mpris.MediaPlayer2.";
pub(super) const PATH: &str = "/org/mpris/MediaPlayer2";
pub(super) const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

/// The bus name zalor claims while something plays.
pub fn own_name() -> String {
    // Inside Flatpak only names under the app id may be owned.
    match std::env::var("FLATPAK_ID") {
        Ok(id) if !id.is_empty() => format!("{PREFIX}{id}"),
        _ => format!("{PREFIX}zalor"),
    }
}

// ---- the player zalor exposes -------------------------------------------------------------------

/// How far the clock can drift from a playing position before a `Seeked` signal is sent.
const SEEK_JUMP_US: i64 = 1_500_000;
/// A paused position that moved this far was a seek.
const PAUSED_JUMP_US: i64 = 250_000;
/// A playing video that has not reported for this long is taken for a stuck UI.
const VIDEO_STALE: Duration = Duration::from_secs(5);

/// What the bus shows, with the time it was taken.
#[derive(Clone, Debug)]
struct View {
    now: Option<NowPlaying>,
    at: Instant,
}

impl View {
    fn status(&self) -> &'static str {
        match &self.now {
            None => "Stopped",
            Some(n) if n.playing => "Playing",
            Some(_) => "Paused",
        }
    }

    /// The position in microseconds, running on while it plays.
    fn position_us(&self, at: Instant) -> i64 {
        let Some(n) = &self.now else { return 0 };
        let base = i64::try_from(n.position_ms.saturating_mul(1000)).unwrap_or(i64::MAX);
        if !n.playing {
            return base;
        }
        let ran =
            i64::try_from(at.saturating_duration_since(self.at).as_micros()).unwrap_or(i64::MAX);
        let end = i64::try_from(n.length_ms.saturating_mul(1000)).unwrap_or(i64::MAX);
        let pos = base.saturating_add(ran);
        if end > 0 { pos.min(end) } else { pos }
    }

    fn track_path(&self) -> String {
        self.now.as_ref().map_or_else(
            || "/org/mpris/MediaPlayer2/TrackList/NoTrack".to_owned(),
            |n| format!("/io/github/tnowad/Zalor/track/{:016x}", n.id),
        )
    }

    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        let Some(n) = &self.now else { return m };
        let mut put = |k: &str, v: Value<'_>| {
            if let Ok(v) = OwnedValue::try_from(v) {
                m.insert(k.to_owned(), v);
            }
        };
        if let Ok(path) = ObjectPath::try_from(self.track_path()) {
            put("mpris:trackid", Value::from(path));
        }
        if n.length_ms > 0 {
            let us = i64::try_from(n.length_ms.saturating_mul(1000)).unwrap_or(i64::MAX);
            put("mpris:length", Value::from(us));
        }
        put("xesam:title", Value::from(n.title.as_str()));
        if !n.artist.is_empty() {
            put("xesam:artist", Value::from(vec![n.artist.as_str()]));
        }
        put("xesam:album", Value::from("zalor"));
        m
    }

    fn can_seek(&self) -> bool {
        self.now.as_ref().is_some_and(|n| n.can_seek)
    }
}

/// What changed between two views, to announce.
#[derive(Debug, Default, PartialEq, Eq)]
struct Changes {
    status: bool,
    metadata: bool,
    can_seek: bool,
    /// The new position, when the jump was a seek.
    seeked_us: Option<i64>,
}

impl Changes {
    const fn any(&self) -> bool {
        self.status || self.metadata || self.can_seek || self.seeked_us.is_some()
    }
}

fn diff(old: &View, new: &View) -> Changes {
    let same_track = match (&old.now, &new.now) {
        (Some(a), Some(b)) => a.id == b.id && a.kind == b.kind,
        _ => false,
    };
    let metadata = old
        .now
        .as_ref()
        .map(|n| (n.id, &n.title, &n.artist, n.length_ms))
        != new
            .now
            .as_ref()
            .map(|n| (n.id, &n.title, &n.artist, n.length_ms));
    let seeked_us = if same_track {
        let expected = old.position_us(new.at);
        let actual = new.position_us(new.at);
        let limit = if old.now.as_ref().is_some_and(|n| n.playing) {
            SEEK_JUMP_US
        } else {
            PAUSED_JUMP_US
        };
        ((actual - expected).abs() > limit).then_some(actual)
    } else {
        None
    };
    Changes {
        status: old.status() != new.status(),
        metadata,
        can_seek: old.can_seek() != new.can_seek(),
        seeked_us,
    }
}

type Shared = Arc<Mutex<View>>;

fn view(shared: &Shared) -> MutexGuard<'_, View> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Root;

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {}

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &'static str {
        "zalor"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        crate::notify::DESKTOP_ENTRY
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    shared: Shared,
    hub: &'static MediaHub,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {}

    fn previous(&self) {}

    fn pause(&self) {
        self.hub.push_control(MediaControl::Pause);
    }

    fn play_pause(&self) {
        self.hub.push_control(MediaControl::PlayPause);
    }

    fn stop(&self) {
        self.hub.push_control(MediaControl::Stop);
    }

    fn play(&self) {
        self.hub.push_control(MediaControl::Play);
    }

    /// `offset` is in microseconds.
    fn seek(&self, offset: i64) {
        if view(&self.shared).can_seek() {
            self.hub.push_control(MediaControl::SeekBy(offset / 1000));
        }
    }

    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let v = view(&self.shared);
        if v.can_seek() && v.track_path() == track_id.as_str() {
            let ms = u64::try_from(position / 1000).unwrap_or(0);
            self.hub.push_control(MediaControl::SeekTo(ms));
        }
    }

    fn open_uri(&self, uri: &str) {
        let _ = uri;
        log::debug!("mpris: OpenUri ignored");
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        view(&self.shared).status().to_owned()
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        view(&self.shared).metadata()
    }

    #[zbus(property)]
    fn position(&self) -> i64 {
        view(&self.shared).position_us(Instant::now())
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        view(&self.shared).can_seek()
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

/// The service thread's state: the bus connection while something is on.
struct Service {
    hub: &'static MediaHub,
    shared: Shared,
    connection: Option<Connection>,
    /// The name could not be claimed: not tried again until something new plays.
    refused: bool,
    /// A refusal was logged as a warning already.
    warned: bool,
    /// Keeps the screen awake while a video plays.
    awake: Option<inhibit::Guard>,
    /// When the snapshot last changed (a playing video changes every frame).
    changed_at: Instant,
}

impl Service {
    fn new(hub: &'static MediaHub) -> Self {
        let at = Instant::now();
        Self {
            hub,
            shared: Arc::new(Mutex::new(View { now: None, at })),
            connection: None,
            refused: false,
            warned: false,
            awake: None,
            changed_at: at,
        }
    }

    /// Brings the bus and the sleep inhibitor in line with the hub's snapshot.
    /// Nothing is on and nothing is held for it: no time passing changes that.
    fn idle(&self) -> bool {
        self.connection.is_none() && self.awake.is_none() && self.hub.now().is_none()
    }

    fn step(&mut self, at: Instant) {
        let now = self.hub.now();
        let new = View { now, at };
        let old = view(&self.shared).clone();
        if old.now != new.now {
            self.changed_at = at;
        }
        let changes = diff(&old, &new);
        let on = new.now.is_some();
        // The view first: the interface's getters read it while the signals go out.
        *view(&self.shared) = if old.now == new.now {
            old.clone()
        } else {
            new.clone()
        };
        if on && self.connection.is_none() {
            if !self.refused {
                self.connect();
            }
        } else if !on {
            self.refused = false;
            if self.connection.take().is_some() {
                log::debug!("mpris: nothing on, releasing {}", own_name());
            }
        } else if changes.any()
            && let Some(c) = &self.connection
        {
            announce(c, &new, &changes);
        }
        self.keep_awake(&new, at);
    }

    fn connect(&mut self) {
        let name = own_name();
        let built = connection::Builder::session()
            .and_then(|b| b.name(name.as_str()))
            .and_then(|b| b.serve_at(PATH, Root))
            .and_then(|b| {
                b.serve_at(
                    PATH,
                    Player {
                        shared: self.shared.clone(),
                        hub: self.hub,
                    },
                )
            })
            .and_then(connection::Builder::build);
        match built {
            Ok(c) => {
                log::info!("mpris: {name} is on the bus");
                self.connection = Some(c);
            }
            Err(e) => {
                let level = if self.warned {
                    log::Level::Debug
                } else {
                    log::Level::Warn
                };
                log::log!(level, "mpris: cannot own {name}: {e}");
                self.refused = true;
                self.warned = true;
            }
        }
    }

    fn keep_awake(&mut self, new: &View, at: Instant) {
        let watching = new.now.as_ref().is_some_and(|n| {
            n.kind == MediaKind::Video
                && n.playing
                && at.saturating_duration_since(self.changed_at) < VIDEO_STALE
        });
        match (watching, self.awake.is_some()) {
            (true, false) => {
                self.awake = Some(inhibit::hold(zalor_ui::i18n::t("system.playing_video")));
            }
            (false, true) => self.awake = None,
            _ => {}
        }
    }
}

fn announce(c: &Connection, new: &View, changes: &Changes) {
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    if changes.status {
        props.insert("PlaybackStatus", Value::from(new.status()));
    }
    if changes.metadata {
        let meta: HashMap<String, Value<'_>> = new
            .metadata()
            .into_iter()
            .map(|(k, v)| (k, Value::from(v)))
            .collect();
        props.insert("Metadata", Value::from(meta));
    }
    if changes.can_seek {
        props.insert("CanSeek", Value::from(new.can_seek()));
    }
    if !props.is_empty() {
        let sent = c.emit_signal(
            None::<&str>,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(PLAYER_IFACE, props, Vec::<&str>::new()),
        );
        if let Err(e) = sent {
            log::debug!("mpris: PropertiesChanged: {e}");
        }
    }
    if let Some(us) = changes.seeked_us
        && let Err(e) = c.emit_signal(None::<&str>, PATH, PLAYER_IFACE, "Seeked", &(us,))
    {
        log::debug!("mpris: Seeked: {e}");
    }
}

/// Starts the service thread: it watches `hub` and shows its snapshot on the session bus.
pub fn spawn(hub: &'static MediaHub) -> std::io::Result<()> {
    let (poke, pokes) = mpsc::channel::<()>();
    hub.set_listener(move || {
        let _ = poke.send(());
    });
    thread::Builder::new()
        .name("zalor-mpris".into())
        .spawn(move || {
            let mut service = Service::new(hub);
            loop {
                // With something on, also once a second so a stuck video's inhibitor times
                // out; else only the hub's word wakes it.
                let woken = if service.idle() {
                    pokes.recv().map_err(|_| RecvTimeoutError::Disconnected)
                } else {
                    pokes.recv_timeout(Duration::from_secs(1))
                };
                if woken == Err(RecvTimeoutError::Disconnected) {
                    break;
                }
                while pokes.try_recv().is_ok() {}
                service.step(Instant::now());
            }
        })
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::players::{Players, SessionPlayers, pause_others, resume};

    fn video(position_ms: u64, playing: bool, id: u64) -> NowPlaying {
        NowPlaying {
            kind: MediaKind::Video,
            id,
            title: "clip.mp4".into(),
            artist: "An".into(),
            length_ms: 60_000,
            position_ms,
            playing,
            can_seek: true,
        }
    }

    fn view_of(now: Option<NowPlaying>, at: Instant) -> View {
        View { now, at }
    }

    #[test]
    fn status_and_position_follow_the_snapshot() {
        let t0 = Instant::now();
        let v = view_of(Some(video(1000, true, 1)), t0);
        assert_eq!(v.status(), "Playing");
        assert_eq!(v.position_us(t0), 1_000_000);
        // A playing position runs on between snapshots.
        assert_eq!(v.position_us(t0 + Duration::from_secs(2)), 3_000_000);
        let p = view_of(Some(video(1000, false, 1)), t0);
        assert_eq!(p.status(), "Paused");
        assert_eq!(p.position_us(t0 + Duration::from_secs(2)), 1_000_000);
        assert_eq!(view_of(None, t0).status(), "Stopped");
    }

    #[test]
    fn metadata_carries_title_sender_and_length() {
        let v = view_of(Some(video(0, true, 7)), Instant::now());
        let m = v.metadata();
        assert_eq!(
            String::try_from(m["xesam:title"].try_clone().unwrap()).unwrap(),
            "clip.mp4"
        );
        assert_eq!(
            i64::try_from(m["mpris:length"].try_clone().unwrap()).unwrap(),
            60_000_000
        );
        assert!(m.contains_key("xesam:artist"));
        let id = ObjectPath::try_from(m["mpris:trackid"].try_clone().unwrap()).unwrap();
        assert_eq!(id.as_str(), v.track_path());
        assert!(view_of(None, Instant::now()).metadata().is_empty());
    }

    #[test]
    fn a_call_has_no_length() {
        let call = NowPlaying {
            kind: MediaKind::Call,
            id: 1,
            title: "Call with An".into(),
            artist: "zalor call".into(),
            length_ms: 0,
            position_ms: 0,
            playing: true,
            can_seek: false,
        };
        let m = view_of(Some(call), Instant::now()).metadata();
        assert!(!m.contains_key("mpris:length"));
    }

    #[test]
    fn diff_reports_what_changed() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(33);
        let on = view_of(Some(video(0, true, 1)), t0);
        // Time passing is not a change.
        let later = view_of(Some(video(33, true, 1)), t1);
        assert_eq!(diff(&on, &later), Changes::default());
        // Pausing.
        let paused = view_of(Some(video(33, false, 1)), t1);
        assert!(diff(&later, &paused).status);
        // A jump of ten seconds is a seek.
        let jumped = view_of(Some(video(10_033, true, 1)), t1);
        assert_eq!(diff(&on, &jumped).seeked_us, Some(10_033_000));
        // A new track is new metadata, not a seek.
        let other = view_of(Some(video(0, true, 2)), t1);
        let c = diff(&on, &other);
        assert!(c.metadata);
        assert_eq!(c.seeked_us, None);
        // Appearing and going away.
        assert!(diff(&view_of(None, t0), &on).status);
        assert!(diff(&on, &view_of(None, t1)).metadata);
    }

    #[test]
    fn own_name_depends_on_the_sandbox() {
        // The default; Flatpak's is covered by reading FLATPAK_ID at run time.
        if std::env::var_os("FLATPAK_ID").is_none() {
            assert_eq!(own_name(), "org.mpris.MediaPlayer2.zalor");
        }
    }

    // ---- on a real (private) session bus -----------------------------------------------------
    //
    // Run with `dbus-run-session -- cargo test -p zalor mpris -- --ignored --test-threads=1`: they
    // need a session bus of their own, never the user's (they must not pause real players).

    struct Throwaway {
        status: Arc<Mutex<String>>,
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Throwaway {
        fn pause(&self) {
            "Paused".clone_into(&mut self.status.lock().unwrap());
        }

        fn play(&self) {
            "Playing".clone_into(&mut self.status.lock().unwrap());
        }

        #[zbus(property)]
        fn playback_status(&self) -> String {
            self.status.lock().unwrap().clone()
        }
    }

    fn private_bus() -> bool {
        // dbus-run-session makes its socket under /tmp; a user's own bus lives under /run/user.
        std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-"))
    }

    fn poll(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..100 {
            if ok() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for {what}");
    }

    fn get(c: &Connection, name: &str, prop: &str) -> Option<OwnedValue> {
        c.call_method(
            Some(name),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(PLAYER_IFACE, prop),
        )
        .ok()?
        .body()
        .deserialize()
        .ok()
    }

    fn status_of(c: &Connection, name: &str) -> Option<String> {
        String::try_from(get(c, name, "PlaybackStatus")?).ok()
    }

    #[test]
    #[ignore = "needs a private session bus: dbus-run-session"]
    fn the_service_shows_the_hub_on_the_bus_and_takes_keys() {
        assert!(
            private_bus(),
            "refusing to run on a session bus that is not private"
        );
        let hub: &'static MediaHub = Box::leak(Box::new(MediaHub::new()));
        let mut service = Service::new(hub);
        let client = Connection::session().unwrap();
        let name = own_name();
        assert!(status_of(&client, &name).is_none(), "no name while idle");

        hub.publish(Some(video(1000, true, 1)));
        service.step(Instant::now());
        poll("the name", || status_of(&client, &name).is_some());
        assert_eq!(status_of(&client, &name).as_deref(), Some("Playing"));
        let meta = get(&client, &name, "Metadata").unwrap();
        assert!(format!("{meta:?}").contains("clip.mp4"));

        // The media keys reach the hub.
        for method in ["PlayPause", "Pause", "Play", "Stop"] {
            client
                .call_method(Some(name.as_str()), PATH, Some(PLAYER_IFACE), method, &())
                .unwrap();
        }
        client
            .call_method(
                Some(name.as_str()),
                PATH,
                Some(PLAYER_IFACE),
                "Seek",
                &(5_000_000_i64,),
            )
            .unwrap();
        assert_eq!(
            hub.take_controls(),
            [
                MediaControl::PlayPause,
                MediaControl::Pause,
                MediaControl::Play,
                MediaControl::Stop,
                MediaControl::SeekBy(5000),
            ]
        );

        // Pausing shows; nothing on gives the name up.
        hub.publish(Some(video(1000, false, 1)));
        service.step(Instant::now());
        assert_eq!(status_of(&client, &name).as_deref(), Some("Paused"));
        hub.publish(None);
        service.step(Instant::now());
        poll("the name to go", || status_of(&client, &name).is_none());
    }

    #[test]
    #[ignore = "needs a private session bus: dbus-run-session"]
    fn a_taken_name_is_not_asked_for_again_every_second() {
        assert!(
            private_bus(),
            "refusing to run on a session bus that is not private"
        );
        let hub: &'static MediaHub = Box::leak(Box::new(MediaHub::new()));
        let mut service = Service::new(hub);
        let holder = Connection::session().unwrap();
        holder
            .request_name_with_flags(
                own_name().as_str(),
                zbus::fdo::RequestNameFlags::DoNotQueue.into(),
            )
            .unwrap();

        hub.publish(Some(video(1000, true, 1)));
        service.step(Instant::now());
        assert!(service.connection.is_none() && service.refused);
        // The name is free again, but the next ticks do not ask.
        holder.release_name(own_name().as_str()).unwrap();
        service.step(Instant::now());
        assert!(service.connection.is_none());
        // What plays next does.
        hub.publish(None);
        service.step(Instant::now());
        hub.publish(Some(video(0, true, 2)));
        service.step(Instant::now());
        assert!(service.connection.is_some());
    }

    #[test]
    #[ignore = "needs a private session bus: dbus-run-session"]
    fn other_players_are_paused_and_resumed_over_the_bus() {
        assert!(
            private_bus(),
            "refusing to run on a session bus that is not private"
        );
        let status = Arc::new(Mutex::new("Playing".to_owned()));
        let _mock = connection::Builder::session()
            .unwrap()
            .name("org.mpris.MediaPlayer2.throwaway")
            .unwrap()
            .serve_at(
                PATH,
                Throwaway {
                    status: status.clone(),
                },
            )
            .unwrap()
            .build()
            .unwrap();
        let bus = SessionPlayers::connect().unwrap();
        poll("the mock player", || {
            bus.names().iter().any(|n| n.ends_with(".throwaway"))
        });
        let paused = pause_others(&bus, &own_name());
        assert_eq!(*status.lock().unwrap(), "Paused");
        assert!(!paused.is_empty());
        resume(&bus, &paused);
        assert_eq!(*status.lock().unwrap(), "Playing");
        // Stopped by the user in between: the call's end does not restart it.
        let paused = pause_others(&bus, &own_name());
        assert!(!paused.is_empty());
        "Stopped".clone_into(&mut status.lock().unwrap());
        resume(&bus, &paused);
        assert_eq!(*status.lock().unwrap(), "Stopped");
    }
}
