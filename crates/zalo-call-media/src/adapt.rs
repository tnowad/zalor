//! What our microphone is encoded at follows the network: with loss, a lower bitrate and more of
//! it spent on in-band FEC (a lost frame is then rebuilt from the next one). The wire format
//! stays as it is; only Opus' own settings move.

use std::cmp::Ordering;

use crate::codec::EncoderConfig;

/// Samples (one a second) below the level's limit before going back up.
const CALM: u8 = 8;

/// (loss at or above which the level applies, bitrate, loss the FEC is sized for).
const LEVELS: [(f32, i32, i32); 3] = [(0.0, 32_000, 5), (0.03, 24_000, 20), (0.15, 20_000, 25)];

/// Picks the encoder's settings from the loss seen, one sample a second.
#[derive(Debug, Default)]
pub struct AudioAdapter {
    level: usize,
    calm: u8,
}

fn config(level: usize) -> EncoderConfig {
    let (_, bitrate_bps, loss_percent) = LEVELS[level];
    EncoderConfig {
        bitrate_bps,
        loss_percent,
        ..EncoderConfig::default()
    }
}

impl AudioAdapter {
    /// Every setting it moves through, best first.
    pub fn levels() -> impl Iterator<Item = EncoderConfig> {
        (0..LEVELS.len()).map(config)
    }

    /// `loss`: the share of packets lost on the way (0 to 1). The new settings when they
    /// change: worse at once, better one step after a calm while.
    pub fn sample(&mut self, loss: f32) -> Option<EncoderConfig> {
        let wanted = LEVELS.iter().rposition(|l| loss >= l.0).unwrap_or(0);
        match wanted.cmp(&self.level) {
            Ordering::Greater => {
                self.level = wanted;
                self.calm = 0;
            }
            Ordering::Less => {
                self.calm += 1;
                if self.calm < CALM {
                    return None;
                }
                self.level -= 1;
                self.calm = 0;
            }
            Ordering::Equal => {
                self.calm = 0;
                return None;
            }
        }
        Some(config(self.level))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worse_at_once_better_slowly() {
        let mut a = AudioAdapter::default();
        assert_eq!(a.sample(0.01), None);
        assert_eq!(a.sample(0.2).map(|c| c.bitrate_bps), Some(20_000));
        for _ in 0..7 {
            assert_eq!(a.sample(0.0), None);
        }
        assert_eq!(a.sample(0.0).map(|c| c.bitrate_bps), Some(24_000));
        // A bad sample starts the count again.
        for _ in 0..7 {
            assert_eq!(a.sample(0.0), None);
        }
        assert_eq!(a.sample(0.05), None);
        for _ in 0..7 {
            assert_eq!(a.sample(0.0), None);
        }
        assert_eq!(a.sample(0.0), Some(EncoderConfig::default()));
    }
}
