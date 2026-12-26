//! The Android app's two reaction animations (26.12.01), which it computes in code.
//!
//! - [`explosion`]: small copies of the icon fly out of the middle of the bubble. For a
//!   reaction picked here and for somebody else's.
//! - [`counter`] and [`rise`]: a tap on the react button raises a bubble counting the own
//!   reactions above it, with a flash behind, and one copy of the icon floats from there off
//!   the top of the screen.
//!
//! Positions are offsets from where each starts, in points, y downwards. The app moves its
//! particles once every [`TICK`] seconds; distances are fractions of the screen.

use super::Sprite;

/// Seconds between two steps of the particles.
pub const TICK: f64 = 0.016;
/// Copies in one explosion.
pub const PIECES: u32 = 30;
/// An explosion's longest possible length: the last copy ends at tick 68.
pub const EXPLOSION_SECS: f64 = 68.0 * TICK;
/// The most explosions at once; a further one ends the oldest.
pub const MAX_EXPLOSIONS: usize = 6;

/// A repeatable random number in `0.0..1.0` for draw `n` of `seed`.
fn chance(seed: u64, n: u64) -> f32 {
    // SplitMix64.
    let mut z = seed.wrapping_add(n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    #[expect(clippy::cast_precision_loss, reason = "24 bits fit a float")]
    let fraction = (z >> 40) as f32 / (1u64 << 24) as f32;
    fraction
}

/// The explosion `elapsed` seconds in, on a screen `width` points wide: 30 copies 3 % of the
/// width, each thrown its own way, slowing by 15 % a step, shrinking and fading at the end.
pub fn explosion(seed: u64, elapsed: f64, width: f32) -> Vec<Sprite> {
    if !(0.0..EXPLOSION_SECS).contains(&elapsed) {
        return Vec::new();
    }
    #[expect(clippy::cast_possible_truncation, reason = "at most 68 ticks")]
    let ticks = (elapsed / TICK) as f32;
    let step = std::f32::consts::TAU / 30.0;
    // The square the copies are thrown in: half the screen's width.
    let reach = width / 2.0;
    let side = width * 0.03;
    // How far a copy thrown at speed 1 has come.
    let travelled = 0.85 * (1.0 - 0.85f32.powf(ticks)) / 0.15;
    let shared = chance(seed, 0) * step;
    (0..PIECES)
        .filter_map(|i| {
            let draw = |n: u64| chance(seed, u64::from(i) * 4 + n + 1);
            #[expect(clippy::cast_precision_loss, reason = "under 30")]
            let angle = shared + (i + 1) as f32 * step;
            // Every other one is thrown far.
            let thrown = if i % 2 == 0 {
                draw(0) * reach / 50.0 + reach / 30.0
            } else {
                draw(0) * reach / 45.0 + reach / 200.0
            };
            let first = (draw(1) * 10.0).floor();
            let fade_from = first + 25.0;
            let end = first + 45.0 + (draw(2) * 15.0).floor();
            if ticks >= end {
                return None;
            }
            let left = if ticks > fade_from {
                (end - ticks) / (end - fade_from)
            } else {
                1.0
            };
            let far = thrown * travelled;
            Some(Sprite {
                center: [angle.cos() * far, angle.sin() * far],
                side: side * left,
                opacity: left,
            })
        })
        .collect()
}

/// The floating copy `elapsed` seconds after its start `from_bottom` points above the bottom of
/// a `width` by `height` screen: 6 % of the width once grown, fast at first, swaying higher up.
/// `None` once it has left the top.
pub fn rise(seed: u64, elapsed: f64, from_bottom: f32, width: f32, height: f32) -> Option<Sprite> {
    let draw = |n: u64| chance(seed, n);
    let pace = draw(0) * height / 1000.0 + height / 300.0;
    let boost = height / 80.0;
    let sway_at = height / 2.5 + draw(1) * height / 5.0;
    let grown_at = height / 12.0 + draw(2) * height / 20.0;
    let drift = draw(3) * width / 200.0 - width / 1000.0;
    let sway_step = draw(4) * std::f32::consts::PI / 150.0;
    let sway = width / 12.0;
    // Off the top: 72 pixels past it in the app.
    let top = height + 36.0;
    let mut phase = std::f32::consts::FRAC_PI_2;
    let (mut x, mut climbed, mut up) = (0.0f32, 0.0f32, 0.0f32);
    if elapsed.is_nan() || elapsed < 0.0 || height <= 0.0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "not negative, and the loop below ends at the top"
    )]
    let ticks = (elapsed / TICK).min(2_000.0) as u32;
    let mut side_x = 0.0;
    for _ in 0..ticks {
        climbed += pace;
        up = climbed;
        x -= drift;
        side_x = x + phase.cos() * sway;
        if up < sway_at {
            climbed += (sway_at - up) / sway_at * boost;
        } else {
            phase += sway_step;
        }
        if from_bottom + up > top {
            return None;
        }
    }
    let grown = (up / grown_at).clamp(0.0, 1.0);
    Some(Sprite {
        center: [side_x, -up],
        side: width * 0.06 * grown,
        opacity: 1.0,
    })
}

/// How the counting bubble looks at some moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CounterPose {
    /// How far above the react button's centre, in points.
    pub lift: f32,
    pub opacity: f32,
    /// The bubble's size against its 45 pt.
    pub scale: f32,
    /// The flash behind: its size against 78.75 pt, and its opacity.
    pub flash_scale: f32,
    pub flash_opacity: f32,
}

/// The bubble's diameter, the flash's, and how high the bubble stands over the button.
pub const COUNTER_SIDE: f32 = 45.0;
pub const FLASH_SIDE: f32 = 78.75;
pub const COUNTER_LIFT: f32 = 75.0;

/// Rising in.
const IN_SECS: f64 = 0.1;
/// The flash after each tap.
const FLASH_SECS: f64 = 0.3;
/// How long after the last tap the bubble leaves, and how long leaving takes.
pub const HOLD_SECS: f64 = 0.6;
const OUT_SECS: f64 = 0.2;

/// The bubble `since_first` seconds after the tap that raised it and `since_last` after the
/// latest tap; `None` once it is gone.
pub fn counter(since_first: f64, since_last: f64) -> Option<CounterPose> {
    if since_last >= HOLD_SECS + OUT_SECS || since_first < 0.0 || since_last < 0.0 {
        return None;
    }
    let fraction = |t: f64, secs: f64| {
        #[expect(clippy::cast_possible_truncation, reason = "0..=1")]
        let f = (t / secs).clamp(0.0, 1.0) as f32;
        f
    };
    // Android's Overshoot and Anticipate interpolators with tension 0.1.
    let overshoot = |t: f32| {
        let t = t - 1.0;
        t * t * (1.1 * t + 0.1) + 1.0
    };
    let anticipate = |t: f32| t * t * (1.1 * t - 0.1);
    let (lift, opacity) = if since_last > HOLD_SECS {
        let left = 1.0 - anticipate(fraction(since_last - HOLD_SECS, OUT_SECS));
        (left, left)
    } else {
        let shown = overshoot(fraction(since_first, IN_SECS));
        (shown, shown)
    };
    // The flash starts with each tap, after the rise on the first one.
    let started = since_last.min(since_first - IN_SECS);
    let (scale, flash_scale, flash_opacity) = if (0.0..FLASH_SECS).contains(&started) {
        // The app eases this with a table close to a sine-squared S-curve.
        let t = fraction(started, FLASH_SECS);
        let eased = t * t * (3.0 - 2.0 * t);
        let through = |a: f32, b: f32, c: f32| {
            if eased < 0.5 {
                a + (b - a) * eased * 2.0
            } else {
                b + (c - b) * (eased - 0.5) * 2.0
            }
        };
        (
            through(1.0, 1.15, 1.0),
            through(0.0, 1.25, 1.55),
            through(0.0, 1.0, 0.0),
        )
    } else {
        (1.0, 0.0, 0.0)
    };
    Some(CounterPose {
        lift: COUNTER_LIFT * lift,
        opacity: opacity.clamp(0.0, 1.0),
        scale,
        flash_scale,
        flash_opacity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn far(s: &Sprite) -> f32 {
        s.center[0].hypot(s.center[1])
    }

    #[test]
    fn an_explosion_throws_thirty_copies_that_slow_shrink_and_end() {
        let start = explosion(7, 0.0, 360.0);
        assert_eq!(start.len(), 30);
        assert!(start.iter().all(|s| far(s) < 1e-3));
        let early = explosion(7, 5.0 * TICK, 360.0);
        let later = explosion(7, 20.0 * TICK, 360.0);
        let reach = |s: &[Sprite]| s.iter().map(far).fold(0.0, f32::max);
        assert!(reach(&later) > reach(&early));
        // No farther than the fastest throw can ever come: p0 * 0.85 / 0.15.
        assert!(reach(&later) <= (180.0 / 50.0 + 180.0 / 30.0) * 0.85 / 0.15);
        // 3 % of the width until the fade, from tick 25 at the earliest.
        assert!(later.iter().all(|s| (s.side - 10.8).abs() < 1e-3));
        assert!(
            explosion(7, 40.0 * TICK, 360.0)
                .iter()
                .any(|s| s.opacity < 1.0)
        );
        assert!(explosion(7, EXPLOSION_SECS, 360.0).is_empty());
        // The same seed, the same picture.
        assert_eq!(explosion(7, 0.1, 360.0), explosion(7, 0.1, 360.0));
        assert_ne!(explosion(7, 0.1, 360.0), explosion(8, 0.1, 360.0));
    }

    #[test]
    fn the_floating_copy_grows_climbs_and_leaves_the_screen() {
        let at = |t| rise(3, t, 100.0, 360.0, 800.0);
        assert_eq!(at(0.0).map(|s| s.side), Some(0.0));
        let low = at(0.1).unwrap();
        let high = at(1.0).unwrap();
        assert!(high.center[1] < low.center[1] && low.center[1] < 0.0);
        assert!((high.side - 21.6).abs() < 1e-3);
        assert_eq!(at(10.0), None);
        assert_eq!(at(f64::NAN), None);
    }

    #[test]
    fn the_counter_rises_flashes_and_sinks_after_the_last_tap() {
        assert_eq!(counter(0.0, 0.0).unwrap().opacity, 0.0);
        let up = counter(0.1, 0.1).unwrap();
        assert!((up.lift - 75.0).abs() < 0.1 && up.opacity >= 0.999);
        let flash = counter(0.25, 0.25).unwrap();
        assert!(flash.flash_opacity > 0.9 && flash.scale > 1.1);
        assert_eq!(counter(0.5, 0.5).unwrap().flash_opacity, 0.0);
        // A second tap flashes at once and puts the leaving off.
        assert!(counter(1.0, 0.15).unwrap().flash_opacity > 0.9);
        assert!(counter(0.7, 0.7).unwrap().opacity < 1.0);
        assert_eq!(counter(0.81, 0.81), None);
        assert!(counter(5.0, 0.3).is_some());
    }
}
