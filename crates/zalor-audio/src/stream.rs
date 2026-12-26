//! A [`Feed`] fed while it plays: a video's soundtrack, decoded a little ahead of the picture.
//! It is also the audio clock: the video follows [`Feed::clock_ms`], which only advances while
//! samples reach the device (an underrun stalls it instead of letting the picture run away).

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::player::Feed;

#[derive(Debug, Default)]
struct Buf {
    /// Interleaved source samples not played yet.
    queue: VecDeque<f32>,
    /// Fraction of the front frame already played (linear resampling).
    frac: f64,
    /// Whole source frames played since the last restart.
    consumed: u64,
    /// The media time the last restart began at.
    base_ms: u64,
    /// Nothing more will be pushed.
    ended: bool,
    /// How much faster than recorded the samples are played; `None` is as recorded.
    speed: Option<f32>,
}

#[derive(Debug, Default)]
pub struct Stream {
    buf: Mutex<Buf>,
}

impl Stream {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Buf> {
        self.buf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The stream's part of [`Feed::fill`].
    pub(crate) fn fill(&self, feed: &Feed, out: &mut [f32], out_rate: u32, out_channels: usize) {
        let src_ch = usize::from(feed.pcm.channels.max(1));
        if out_channels == 0 || out_rate == 0 || feed.pcm.rate == 0 || !feed.lock().playing {
            return;
        }
        let mut b = self.lock();
        let speed = f64::from(b.speed.unwrap_or(1.0));
        let step = f64::from(feed.pcm.rate) / f64::from(out_rate) * speed;
        for chunk in out.chunks_exact_mut(out_channels) {
            let have = b.queue.len() / src_ch;
            // Two frames to interpolate; the last frame of a finished stream stands alone.
            if have == 0 || (have == 1 && !b.ended) {
                break;
            }
            let next = usize::from(have > 1);
            #[expect(clippy::cast_possible_truncation, reason = "a fraction")]
            let frac = b.frac as f32;
            for (c, slot) in chunk.iter_mut().enumerate() {
                let at = |frame: usize| -> f32 {
                    if out_channels == 1 && src_ch > 1 {
                        let sum: f32 = (0..src_ch).map(|k| b.queue[frame * src_ch + k]).sum();
                        #[expect(clippy::cast_precision_loss, reason = "1 or 2")]
                        let n = src_ch as f32;
                        sum / n
                    } else {
                        b.queue[frame * src_ch + c % src_ch]
                    }
                };
                let (a, z) = (at(0), at(next));
                *slot = a + (z - a) * frac;
            }
            b.frac += step;
            while b.frac >= 1.0 && b.queue.len() >= src_ch {
                b.queue.drain(..src_ch);
                b.consumed += 1;
                b.frac -= 1.0;
            }
            if b.queue.len() < src_ch {
                b.frac = 0.0;
            }
        }
    }
}

impl Feed {
    fn stream_buf(&self) -> Option<MutexGuard<'_, Buf>> {
        self.stream.as_ref().map(Stream::lock)
    }

    /// Whether this feed is a stream ([`crate::Player::load_stream`]).
    pub fn is_stream(&self) -> bool {
        self.stream.is_some()
    }

    /// Appends interleaved samples (in the stream's rate and channels).
    pub fn push(&self, samples: &[f32]) {
        if let Some(mut b) = self.stream_buf() {
            b.queue.extend(samples.iter().copied());
        }
    }

    /// Marks the end: what is queued plays out, then [`Self::drained`] is true.
    pub fn finish(&self) {
        if let Some(mut b) = self.stream_buf() {
            b.ended = true;
        }
    }

    /// Drops what is queued and makes `media_ms` the clock's time (a seek).
    pub fn restart(&self, media_ms: u64) {
        if let Some(mut b) = self.stream_buf() {
            let speed = b.speed;
            *b = Buf {
                speed,
                base_ms: media_ms,
                ..Buf::default()
            };
        }
    }

    /// Plays faster or slower. The pitch of a stream follows, and its clock stays in media time;
    /// a decoded file (speech) keeps its pitch.
    pub fn set_speed(&self, speed: f32) {
        if let Some(mut b) = self.stream_buf() {
            b.speed = Some(speed.clamp(0.25, 4.0));
        } else {
            let speed = speed.clamp(0.5, 3.0).to_bits();
            self.speed
                .store(speed, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Milliseconds of audio queued and not played.
    pub fn buffered_ms(&self) -> u64 {
        let (rate, ch) = (
            u64::from(self.pcm.rate),
            usize::from(self.pcm.channels.max(1)),
        );
        match self.stream_buf() {
            Some(b) if rate > 0 => (b.queue.len() / ch) as u64 * 1000 / rate,
            _ => 0,
        }
    }

    /// Everything pushed was played (the stream was finished and ran dry).
    pub fn drained(&self) -> bool {
        let ch = usize::from(self.pcm.channels.max(1));
        self.stream_buf()
            .is_some_and(|b| b.ended && b.queue.len() < ch)
    }

    /// The media time the speaker is at, in milliseconds: where the last restart began plus the
    /// audio played since.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "frame counts are far below 2^52 and the time is never negative"
    )]
    pub fn clock_ms(&self) -> u64 {
        if self.pcm.rate == 0 {
            return 0;
        }
        match self.stream_buf() {
            Some(b) => {
                b.base_ms
                    + ((b.consumed as f64 + b.frac) * 1000.0 / f64::from(self.pcm.rate)) as u64
            }
            None => (self.lock().pos * 1000.0 / f64::from(self.pcm.rate)) as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::player::{FakeOutput, Player};

    fn player() -> (Player, FakeOutput) {
        let out = FakeOutput::default();
        (Player::new(Box::new(out.clone())), out)
    }

    #[test]
    fn the_clock_follows_what_was_played_and_stalls_on_underrun() {
        let (mut p, out) = player();
        let feed = p.load_stream(1000, 1);
        assert!(feed.is_stream());
        feed.restart(5000);
        p.play().unwrap();
        // 100 ms queued, nothing played yet.
        feed.push(&[0.5; 100]);
        assert_eq!(feed.buffered_ms(), 100);
        assert_eq!(feed.clock_ms(), 5000);
        // Pull 40 ms at the same rate: the clock moves 40 ms.
        let heard = out.pull(40, 1000, 1);
        assert!(heard.iter().all(|s| (s - 0.5).abs() < 1e-6));
        assert_eq!(feed.clock_ms(), 5040);
        assert_eq!(feed.buffered_ms(), 60);
        // Asking for more than is queued gives silence for the rest and the clock stops there
        // (one frame is held back to interpolate with).
        let heard = out.pull(100, 1000, 1);
        assert!(heard[..59].iter().all(|s| (s - 0.5).abs() < 1e-6));
        assert!(heard[70..].iter().all(|s| s.abs() < 1e-6));
        let stalled = feed.clock_ms();
        assert!((5098..=5100).contains(&stalled), "{stalled}");
        out.pull(100, 1000, 1);
        assert_eq!(feed.clock_ms(), stalled);
        // More audio resumes it.
        feed.push(&[0.5; 50]);
        out.pull(20, 1000, 1);
        assert!(feed.clock_ms() >= stalled + 19);
    }

    #[test]
    fn pausing_stops_the_clock_and_restart_moves_it() {
        let (mut p, out) = player();
        let feed = p.load_stream(1000, 2);
        feed.push(&[0.1; 400]);
        // Not playing: silence, the clock stays.
        assert!(out.pull(10, 1000, 2).iter().all(|s| s.abs() < 1e-6));
        p.play().unwrap();
        out.pull(50, 1000, 2);
        assert_eq!(feed.clock_ms(), 50);
        p.pause();
        out.pull(50, 1000, 2);
        assert_eq!(feed.clock_ms(), 50);
        feed.restart(9000);
        assert_eq!((feed.clock_ms(), feed.buffered_ms()), (9000, 0));
    }

    #[test]
    fn a_finished_stream_plays_out_and_drains() {
        let (mut p, out) = player();
        let feed = p.load_stream(1000, 1);
        p.play().unwrap();
        feed.push(&[0.25; 10]);
        assert!(!feed.drained());
        feed.finish();
        let heard = out.pull(20, 1000, 1);
        assert!(heard[..10].iter().all(|s| (s - 0.25).abs() < 1e-6));
        assert!(heard[10..].iter().all(|s| s.abs() < 1e-6));
        assert!(feed.drained());
        assert_eq!(feed.clock_ms(), 10);
    }

    #[test]
    fn volume_scales_streams_and_files() {
        let (mut p, out) = player();
        let feed = p.load_stream(1000, 1);
        p.set_volume(0.5);
        assert!((feed.volume() - 0.5).abs() < 1e-6);
        p.play().unwrap();
        feed.push(&[0.8; 20]);
        let heard = out.pull(5, 1000, 1);
        assert!(heard.iter().all(|s| (s - 0.4).abs() < 1e-6));
        // A file loaded later keeps the player's volume.
        p.load(crate::Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.8; 20],
        });
        p.play().unwrap();
        let heard = out.pull(5, 1000, 1);
        assert!(heard.iter().all(|s| (s - 0.4).abs() < 1e-6));
        p.set_volume(0.0);
        assert!(out.pull(5, 1000, 1).iter().all(|s| s.abs() < 1e-6));
    }

    #[test]
    fn resamples_a_stream_to_the_device() {
        let (mut p, out) = player();
        let feed = p.load_stream(1000, 1);
        p.play().unwrap();
        feed.push(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
        // A device at twice the rate: linear interpolation between neighbours.
        let heard = out.pull(4, 2000, 1);
        assert!((heard[0] - 0.0).abs() < 1e-6);
        assert!((heard[1] - 0.5).abs() < 1e-6);
        assert!((heard[2] - 1.0).abs() < 1e-6);
        assert!((heard[3] - 0.5).abs() < 1e-6);
        assert_eq!(feed.clock_ms(), 2);
    }

    #[test]
    fn a_faster_stream_moves_the_clock_faster_and_keeps_its_speed_after_a_seek() {
        let (mut player, out) = player();
        let feed = player.load_stream(1000, 1);
        player.play().unwrap();
        feed.set_speed(2.0);
        feed.restart(100);
        feed.push(&[0.0; 1000]);
        out.pull(100, 1000, 1);
        assert_eq!(feed.clock_ms(), 300);
    }
}
