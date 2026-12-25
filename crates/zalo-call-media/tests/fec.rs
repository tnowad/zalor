//! In-band FEC at the settings the sender moves through: a lost frame rebuilt from the next
//! packet is closer to what was said than concealment.

use zalo_call_media::adapt::AudioAdapter;
use zalo_call_media::codec::{Decoder, Encoder, EncoderConfig, FRAME_SAMPLES, Frame};

/// Something like speech: a buzz with formant-like harmonics that wanders in pitch and level.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn voice(i: usize, phase: &mut f64) -> Frame {
    let mut f = [0i16; FRAME_SAMPLES];
    for (k, s) in f.iter_mut().enumerate() {
        let t = (i * FRAME_SAMPLES + k) as f64 / 16_000.0;
        let pitch = 120.0 + 40.0 * (t * 2.1).sin();
        *phase += std::f64::consts::TAU * pitch / 16_000.0;
        let level = 0.55 + 0.45 * (t * 9.0).sin();
        let v: f64 = (1..12)
            .map(|h| (*phase * f64::from(h)).sin() / f64::from(h))
            .sum();
        *s = (v * level * 5000.0) as i16;
    }
    f
}

/// The error energy of the frames rebuilt, when every tenth packet is lost.
fn error(cfg: EncoderConfig, fec: bool) -> f64 {
    let mut enc = Encoder::new(cfg).unwrap();
    let mut phase = 0.0;
    let packets: Vec<Vec<u8>> = (0..300)
        .map(|i| enc.encode(&voice(i, &mut phase)).unwrap())
        .collect();
    let mut clean = Decoder::new().unwrap();
    let mut lossy = Decoder::new().unwrap();
    let mut sum = 0.0;
    for i in 0..299 {
        let want = clean.decode(&packets[i]).unwrap().to_vec();
        let got = if i % 10 == 5 {
            if fec {
                lossy.decode_fec(&packets[i + 1]).unwrap().to_vec()
            } else {
                lossy.conceal().unwrap().to_vec()
            }
        } else {
            lossy.decode(&packets[i]).unwrap().to_vec()
        };
        if i % 10 == 5 {
            sum += want
                .iter()
                .zip(&got)
                .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
                .sum::<f64>();
        }
    }
    sum
}

#[test]
fn a_lost_frame_is_rebuilt_at_every_level() {
    for cfg in AudioAdapter::levels() {
        let ratio = error(cfg, true) / error(cfg, false);
        println!(
            "{} kb/s for {}%: fec/conceal error {ratio:.3}",
            cfg.bitrate_bps / 1000,
            cfg.loss_percent
        );
        assert!(ratio < 0.75, "{cfg:?}: {ratio}");
    }
}
