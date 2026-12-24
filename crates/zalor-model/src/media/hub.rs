//! The meeting point between what the UI plays and the desktop's media controls.
//!
//! The UI owns the voice-message player, the video player and the call state. The desktop side
//! (MPRIS on the session bus, `apps/zalor/src/media/mpris.rs`) must tell the shell what is playing and
//! must carry the headset and media keys back. Neither side can call the other directly (the UI
//! crate also builds for the web, the D-Bus code is Linux only), so they share a [`MediaHub`]:
//!
//! - the UI [`publishes`](MediaHub::publish) a [`NowPlaying`] snapshot once per frame (`None`
//!   when nothing plays), and
//! - the desktop side [`pushes`](MediaHub::push_control) [`MediaControl`]s (play, pause, seek)
//!   that the UI [`takes`](MediaHub::take_controls) on its next frame and applies to the player
//!   that is on, or to the call.
//!
//! A [listener](MediaHub::set_listener) tells the desktop side that the snapshot changed. The hub
//! is plain data behind a mutex; there is one process-wide instance, [`hub`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// What is playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// A voice message.
    Voice,
    /// A video from the chat, in the in-app player.
    Video,
    /// A running call: "playing" is the open microphone, "paused" is muted.
    Call,
}

/// A snapshot of the thing the user would control with a media key.
#[derive(Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub kind: MediaKind,
    /// Identifies the item (a hash of its URL, or the call id); changes with the track.
    pub id: u64,
    pub title: String,
    /// The sender of a voice message or video, the peer of a call.
    pub artist: String,
    /// 0 for a call.
    pub length_ms: u64,
    pub position_ms: u64,
    /// Playing (or, in a call, the microphone is open), as opposed to paused.
    pub playing: bool,
    pub can_seek: bool,
}

zalo_redact::redacted_debug!(struct NowPlaying { id, length_ms, position_ms, playing, can_seek });

/// A request from a media key or a remote controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaControl {
    Play,
    Pause,
    PlayPause,
    /// Stops a voice message or video; hangs up a call.
    Stop,
    /// Seeks by a signed offset.
    SeekBy(i64),
    /// Seeks to an absolute position.
    SeekTo(u64),
}

/// How many unprocessed controls are kept (a key held down must not pile up).
const MAX_QUEUED: usize = 16;

type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Inner {
    now: Option<NowPlaying>,
    controls: VecDeque<MediaControl>,
    /// The desktop side: told when the snapshot changes.
    on_change: Option<Listener>,
    /// The UI side: told when a control arrives (a repaint, so a hidden window still reacts).
    on_control: Option<Listener>,
    pause_in_calls: Option<bool>,
}

/// See the [module](self).
#[derive(Default)]
pub struct MediaHub {
    inner: Mutex<Inner>,
}

impl MediaHub {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The UI's snapshot for this frame. The change listener runs (outside the lock) when it
    /// differs from the last one.
    pub fn publish(&self, now: Option<NowPlaying>) {
        let listener = {
            let mut inner = self.lock();
            if inner.now == now {
                return;
            }
            inner.now = now;
            inner.on_change.clone()
        };
        if let Some(f) = listener {
            f();
        }
    }

    /// The last snapshot.
    pub fn now(&self) -> Option<NowPlaying> {
        self.lock().now.clone()
    }

    /// Queues a control from the desktop side and wakes the UI.
    pub fn push_control(&self, control: MediaControl) {
        let listener = {
            let mut inner = self.lock();
            if inner.controls.len() >= MAX_QUEUED {
                inner.controls.pop_front();
            }
            inner.controls.push_back(control);
            inner.on_control.clone()
        };
        if let Some(f) = listener {
            f();
        }
    }

    /// Takes the queued controls, oldest first.
    pub fn take_controls(&self) -> Vec<MediaControl> {
        self.lock().controls.drain(..).collect()
    }

    /// Registers the desktop side's change callback (replaces an earlier one).
    pub fn set_listener(&self, f: impl Fn() + Send + Sync + 'static) {
        self.lock().on_change = Some(Arc::new(f));
    }

    /// Registers the UI's wake-up for incoming controls.
    pub fn set_control_waker(&self, f: impl Fn() + Send + Sync + 'static) {
        self.lock().on_control = Some(Arc::new(f));
    }

    /// The "Pause media during calls" setting, as the UI last reported it (default on).
    pub fn pause_in_calls(&self) -> bool {
        self.lock().pause_in_calls.unwrap_or(true)
    }

    pub fn set_pause_in_calls(&self, on: bool) {
        self.lock().pause_in_calls = Some(on);
    }
}

/// The process-wide hub.
pub fn hub() -> &'static MediaHub {
    static HUB: OnceLock<MediaHub> = OnceLock::new();
    HUB.get_or_init(MediaHub::new)
}

/// A stable id for a URL or other key (FNV-1a), for [`NowPlaying::id`].
pub fn id_of(key: &str) -> u64 {
    key.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn voice(position_ms: u64, playing: bool) -> NowPlaying {
        NowPlaying {
            kind: MediaKind::Voice,
            id: id_of("u"),
            title: "Voice message".into(),
            artist: "An".into(),
            length_ms: 5000,
            position_ms,
            playing,
            can_seek: true,
        }
    }

    #[test]
    fn listener_runs_only_on_change() {
        let hub = MediaHub::new();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        hub.set_listener(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        hub.publish(None);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        hub.publish(Some(voice(0, true)));
        hub.publish(Some(voice(0, true)));
        hub.publish(Some(voice(40, true)));
        hub.publish(None);
        assert_eq!(n.load(Ordering::SeqCst), 3);
        assert_eq!(hub.now(), None);
    }

    #[test]
    fn controls_queue_in_order_and_are_bounded() {
        let hub = MediaHub::new();
        let woke = Arc::new(AtomicUsize::new(0));
        let w = woke.clone();
        hub.set_control_waker(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        hub.push_control(MediaControl::Pause);
        hub.push_control(MediaControl::Play);
        assert_eq!(
            hub.take_controls(),
            [MediaControl::Pause, MediaControl::Play]
        );
        assert!(hub.take_controls().is_empty());
        for i in 0..40 {
            hub.push_control(MediaControl::SeekBy(i));
        }
        let kept = hub.take_controls();
        assert_eq!(kept.len(), MAX_QUEUED);
        assert_eq!(kept.last(), Some(&MediaControl::SeekBy(39)));
        assert_eq!(woke.load(Ordering::SeqCst), 42);
    }

    #[test]
    fn pause_in_calls_defaults_on() {
        let hub = MediaHub::new();
        assert!(hub.pause_in_calls());
        hub.set_pause_in_calls(false);
        assert!(!hub.pause_in_calls());
    }

    #[test]
    fn ids_differ_per_key() {
        assert_ne!(id_of("a"), id_of("b"));
        assert_eq!(id_of("a"), id_of("a"));
    }
}
