//! Pausing, resuming and seeking what a [`crate::Player`] holds from a thread that does not own
//! the player: Android draws no frames behind another app, and the player lives in them.
//!
//! The player's device closes a second after a pause, as ever. Going on after that takes an
//! output of its own, on a thread that lasts as long as it plays.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::player::{Feed, Output};

type Maker = Arc<dyn Fn() -> Box<dyn Output> + Send + Sync>;

/// How often the thread with an output looks whether it is still needed.
const LOOK: Duration = Duration::from_millis(100);
/// How long a device that is there takes, at most, to ask for samples.
const PULL: Duration = Duration::from_millis(150);
/// How long it keeps the output through a pause.
const PAUSED: Duration = Duration::from_secs(1);

/// The audio a [`crate::Player`] had loaded when this was made.
#[derive(Clone)]
pub struct Remote {
    feed: Arc<Feed>,
    output: Maker,
    /// Where it was at the last [`Remote::revive`].
    seen: Arc<Mutex<f64>>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

impl Remote {
    pub(crate) fn new(feed: Arc<Feed>) -> Self {
        Self::with_output(feed, Arc::new(crate::default_output))
    }

    pub(crate) fn with_output(feed: Arc<Feed>, output: Maker) -> Self {
        Self {
            feed,
            output,
            seen: Arc::new(Mutex::new(-1.0)),
        }
    }

    /// Audio of its own, stopped at the start: the message after the one that ended while no
    /// frame was drawn, which no [`crate::Player`] holds yet.
    pub fn of(pcm: crate::Pcm) -> Self {
        let mut player = crate::Player::new(Box::new(crate::player::NullOutput));
        player.load(pcm);
        // Loaded just now, and not a stream.
        let feed = player.take_feed().expect("loaded");
        Self::new(feed)
    }

    pub(crate) fn feed(&self) -> &Arc<Feed> {
        &self.feed
    }

    /// How fast it plays, the pitch kept.
    pub fn set_speed(&self, speed: f32) {
        self.feed.set_speed(speed);
    }

    /// The sample rate of the audio.
    pub fn rate(&self) -> u32 {
        self.feed.pcm.rate
    }

    /// Takes the samples for an output of the caller's own (the earpiece): whatever else is
    /// open on this audio hears silence until the tap is dropped.
    pub fn tap(&self) -> Tap {
        self.feed.tapped.store(true, Ordering::SeqCst);
        Tap(self.feed.clone())
    }

    /// Goes on. Where no device pulls it any more (closed after a pause, headphones pulled
    /// out), another is opened.
    pub fn play(&self) {
        self.feed.lock().playing = true;
        self.open_own();
    }

    /// Call every so often while it goes on alone: opens an output when it should be playing
    /// and did not move since the last call, as the player's device had closed by then.
    pub fn revive(&self) {
        let (playing, pos) = {
            let state = self.feed.lock();
            (state.playing, state.pos)
        };
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let stuck = playing && seen.to_bits() == pos.to_bits();
        *seen = if playing { pos } else { -1.0 };
        if stuck {
            self.open_own();
        }
    }

    fn open_own(&self) {
        if self.feed.borrowed.swap(true, Ordering::SeqCst) {
            return;
        }
        let (feed, make) = (self.feed.clone(), self.output.clone());
        let spawned = std::thread::Builder::new()
            .name("zalor-audio-alone".into())
            .spawn(move || {
                loop {
                    let went = carry(&feed, &make);
                    feed.borrowed.store(false, Ordering::SeqCst);
                    // Told to go on while this one was closing: the player, seeing it
                    // borrowed, opened nothing.
                    if !went || !feed.playing() || feed.borrowed.swap(true, Ordering::SeqCst) {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            self.feed.borrowed.store(false, Ordering::SeqCst);
            self.feed.lock().playing = false;
        }
    }

    pub fn pause(&self) {
        self.feed.lock().playing = false;
    }

    /// Stops and goes back to the start.
    pub fn stop(&self) {
        let mut st = self.feed.lock();
        st.playing = false;
        st.pos = 0.0;
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    pub fn seek_ms(&self, ms: u64) {
        let pcm = &self.feed.pcm;
        let last = pcm.frames().saturating_sub(1) as f64;
        self.feed.lock().pos = (ms as f64 * f64::from(pcm.rate) / 1000.0).min(last);
    }

    pub fn is_playing(&self) -> bool {
        self.feed.lock().playing
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is never negative"
    )]
    pub fn position_ms(&self) -> u64 {
        let rate = self.feed.pcm.rate;
        if rate == 0 {
            return 0;
        }
        (self.feed.lock().pos * 1000.0 / f64::from(rate)) as u64
    }

    pub fn duration_ms(&self) -> u64 {
        self.feed.pcm.duration_ms()
    }
}

/// See [`Remote::tap`].
#[derive(Debug)]
pub struct Tap(Arc<Feed>);

impl Tap {
    /// The next samples, mono, at the audio's own rate; silence while paused.
    pub fn fill(&self, out: &mut [f32]) {
        out.fill(0.0);
        self.0.render(out, self.0.pcm.rate, 1);
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.0.tapped.store(false, Ordering::SeqCst);
    }
}

/// Pulls `feed` through an output of its own until it has been paused for a while, unless a
/// device already does. `false` when there is nothing to go round again for.
fn carry(feed: &Arc<Feed>, make: &Maker) -> bool {
    let before = feed.pulls.load(Ordering::SeqCst);
    std::thread::sleep(PULL);
    if feed.pulls.load(Ordering::SeqCst) != before {
        return false;
    }
    let losses = feed.losses.load(Ordering::SeqCst);
    let mut output = make();
    if let Err(e) = output.open(feed.clone()) {
        log::warn!("cannot go on with the voice message: {e}");
        feed.lock().playing = false;
        return false;
    }
    let mut heard = Instant::now();
    while heard.elapsed() < PAUSED
        && output.holds_device()
        && feed.losses.load(Ordering::SeqCst) == losses
    {
        std::thread::sleep(LOOK);
        if feed.playing() {
            heard = Instant::now();
        }
    }
    output.close();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Pcm;
    use crate::player::{FakeOutput, Player};

    fn loaded(out: &FakeOutput) -> Player {
        let mut player = Player::new(Box::new(out.clone()));
        player.load(Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.5; 2000],
        });
        player
    }

    fn until(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn another_thread_pauses_goes_on_and_seeks_what_plays() {
        let out = FakeOutput::default();
        let mut player = loaded(&out);
        player.play().expect("an output");
        let made = FakeOutput::default();
        let remote = Remote::with_output(
            player.feed().expect("loaded"),
            Arc::new(move || Box::new(made.clone())),
        );
        std::thread::spawn({
            let remote = remote.clone();
            move || remote.pause()
        })
        .join()
        .expect("joined");
        assert!(!player.is_playing());
        remote.seek_ms(500);
        assert_eq!(player.position_ms(), 500);
        remote.play();
        assert!(player.is_playing());
        remote.seek_ms(u64::MAX);
        assert_eq!(remote.position_ms(), 1999);
        remote.stop();
        assert_eq!((remote.position_ms(), remote.duration_ms()), (0, 2000));
    }

    #[test]
    fn a_tap_takes_the_samples_from_the_output() {
        let out = FakeOutput::default();
        let mut player = loaded(&out);
        player.play().expect("an output");
        let tap = player.remote().expect("loaded").tap();
        assert!(out.pull(100, 1000, 1).iter().all(|s| *s == 0.0));
        assert_eq!(player.position_ms(), 0);
        let mut heard = [0.0; 100];
        tap.fill(&mut heard);
        assert!(heard.iter().all(|s| *s > 0.0));
        assert_eq!(player.position_ms(), 100);
        // The routing changed under the output: what is heard is not it.
        player.feed().expect("loaded").lose_output();
        assert!(player.is_playing());
        drop(tap);
        assert!(out.pull(100, 1000, 1).iter().all(|s| *s > 0.0));
    }

    #[test]
    fn a_player_takes_up_what_was_carried_on_without_it() {
        let remote = Remote::of(Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.5; 2000],
        });
        remote.seek_ms(700);
        let out = FakeOutput::default();
        let mut player = loaded(&out);
        player.play().expect("an output");
        player.adopt(&remote);
        assert_eq!(player.position_ms(), 700);
        assert!(!player.is_playing() && !out.is_open());
        remote.set_speed(2.0);
        player.play().expect("an output");
        out.pull(100, 1000, 1);
        assert_eq!(remote.position_ms(), 900);
    }

    #[test]
    fn going_on_opens_an_output_where_there_is_none_and_closes_it_after_a_pause() {
        let held = FakeOutput::default();
        let own = FakeOutput::default();
        let mut player = loaded(&held);
        player.play().expect("an output");
        let made = own.clone();
        let remote = Remote::with_output(
            player.feed().expect("loaded"),
            Arc::new(move || Box::new(made.clone())),
        );
        // The headphones are pulled: only a new output can go on.
        player.feed().expect("loaded").lose_output();
        assert!(!remote.is_playing());
        remote.play();
        until(|| own.is_open());
        own.pull(100, 1000, 1);
        assert_eq!(remote.position_ms(), 100);
        remote.pause();
        until(|| !own.is_open());
        // Nothing pulls now, as after the player's device closed: it is noticed.
        remote.feed.lock().playing = true;
        remote.revive();
        remote.revive();
        until(|| own.is_open());
        // The player, back, adds no second output beside this one.
        let opens = held.opens();
        player.pause();
        remote.feed.lock().playing = true;
        player.play().expect("borrowed");
        assert_eq!(held.opens(), opens, "no second output beside the one going");
        remote.stop();
        until(|| !own.is_open());
    }
}
