//! Pausing, resuming and seeking what a [`crate::Player`] holds from a thread that does not own
//! the player: Android draws no frames behind another app, and the player lives in them.

use std::sync::Arc;

use crate::player::Feed;

/// The audio a [`crate::Player`] had loaded when this was made. It cannot open a device: going
/// on works while the output still holds the one it had ([`Remote::keep`]).
#[derive(Clone, Debug)]
pub struct Remote(Arc<Feed>);

impl Remote {
    pub(crate) fn new(feed: Arc<Feed>) -> Self {
        Self(feed)
    }

    /// Keeps the output from letting go of its device while paused, or stops doing so.
    pub fn keep(&self, on: bool) {
        self.0.keep(on);
    }

    /// Goes on. `false` when the device went away (headphones pulled out): only the player can
    /// open another.
    pub fn play(&self) -> bool {
        if self.0.output_lost() {
            return false;
        }
        self.0.lock().playing = true;
        true
    }

    pub fn pause(&self) {
        self.0.lock().playing = false;
    }

    /// Stops and goes back to the start.
    pub fn stop(&self) {
        let mut st = self.0.lock();
        st.playing = false;
        st.pos = 0.0;
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    pub fn seek_ms(&self, ms: u64) {
        let pcm = &self.0.pcm;
        let last = pcm.frames().saturating_sub(1) as f64;
        self.0.lock().pos = (ms as f64 * f64::from(pcm.rate) / 1000.0).min(last);
    }

    pub fn is_playing(&self) -> bool {
        self.0.lock().playing
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is never negative"
    )]
    pub fn position_ms(&self) -> u64 {
        let rate = self.0.pcm.rate;
        if rate == 0 {
            return 0;
        }
        (self.0.lock().pos * 1000.0 / f64::from(rate)) as u64
    }

    pub fn duration_ms(&self) -> u64 {
        self.0.pcm.duration_ms()
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::Pcm;
    use crate::player::{FakeOutput, Player};

    #[test]
    fn another_thread_pauses_goes_on_and_seeks_what_plays() {
        let out = FakeOutput::default();
        let mut player = Player::new(Box::new(out.clone()));
        player.load(Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.5; 2000],
        });
        player.play().expect("an output");
        let remote = player.remote().expect("loaded");
        remote.keep(true);
        std::thread::spawn({
            let remote = remote.clone();
            move || remote.pause()
        })
        .join()
        .expect("joined");
        assert!(!player.is_playing());
        remote.seek_ms(500);
        assert_eq!(player.position_ms(), 500);
        assert!(remote.play());
        assert!(player.is_playing());
        remote.seek_ms(u64::MAX);
        assert_eq!(remote.position_ms(), 1999);
        remote.stop();
        assert_eq!((remote.position_ms(), remote.duration_ms()), (0, 2000));
    }
}
