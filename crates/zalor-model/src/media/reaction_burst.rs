//! The animations of a reaction being added, after the official clients
//! (docs/re/reactions-and-pins.md §1.5). Pure timing and positions; the UI draws them.
//!
//! - With a mouse, Zalo PC's: copies of the icon burst out above the react button
//!   ([`BurstArt`]). PC's is a Lottie animation whose one picture is swapped for the icon. It
//!   is VNG's artwork, so zalor ships none of it: `zalor icons extract` converts it from the
//!   user's own client into a [`BurstArt`] file. Without it [`BurstArt::stock`] draws zalor's
//!   own burst with the same length and phases.
//! - Under a finger, the Android app's ([`touch`]), which it computes in code.

pub mod touch;

use serde::{Deserialize, Serialize};

/// Most particles and keyframes accepted from a file.
const MAX_PARTICLES: usize = 64;
const MAX_KEYS: usize = 32;
/// Steps used to measure a curved path, so that a particle moves evenly along it.
const STEPS: usize = 24;

/// One keyframe. From it to the next the value moves at an even pace, along the curve given by
/// `out` and `into` (control points relative to this value and to the next one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub frame: f32,
    pub value: [f32; 2],
    #[serde(default)]
    pub out: [f32; 2],
    #[serde(default)]
    pub into: [f32; 2],
}

/// One copy of the icon. `scale` and `opacity` are fractions, in the first component.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Particle {
    /// The point of the picture slot that sits at the position.
    pub anchor: [f32; 2],
    pub position: Vec<Key>,
    pub scale: Vec<Key>,
    pub opacity: Vec<Key>,
}

/// The whole animation, in a square of `size` points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurstArt {
    pub fps: f32,
    /// Length in frames.
    pub frames: f32,
    pub size: f32,
    /// The picture's slot at scale 1; the icon is a square as wide, centred in it.
    pub picture: [f32; 2],
    /// The first is drawn on top.
    pub particles: Vec<Particle>,
}

/// Where and how to draw one copy of the icon at some moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    pub center: [f32; 2],
    pub side: f32,
    pub opacity: f32,
}

impl BurstArt {
    /// A file's art, or `None` when it is not one or holds numbers that cannot be drawn.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let art: Self = serde_json::from_slice(bytes).ok()?;
        art.is_sound().then_some(art)
    }

    /// Whether every number is one that can be drawn.
    pub fn is_sound(&self) -> bool {
        let sane = |v: f32| v.is_finite() && v.abs() <= 4096.0;
        let keys = |k: &[Key]| {
            !k.is_empty()
                && k.len() <= MAX_KEYS
                && k.iter().all(|k| {
                    [
                        k.frame, k.value[0], k.value[1], k.out[0], k.out[1], k.into[0], k.into[1],
                    ]
                    .into_iter()
                    .all(sane)
                })
                && k.windows(2).all(|w| w[0].frame <= w[1].frame)
        };
        (1.0..=120.0).contains(&self.fps)
            && (1.0..=240.0).contains(&self.frames)
            && (1.0..=1024.0).contains(&self.size)
            && self.picture.iter().all(|v| (1.0..=1024.0).contains(v))
            && self.particles.len() <= MAX_PARTICLES
            && self.particles.iter().all(|p| {
                p.anchor.into_iter().all(sane)
                    && keys(&p.position)
                    && keys(&p.scale)
                    && keys(&p.opacity)
            })
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        f64::from(self.frames / self.fps)
    }

    /// What shows `elapsed` seconds after the start, bottom copy first, in the burst's square;
    /// nothing once it is over.
    pub fn sprites(&self, elapsed: f64) -> Vec<Sprite> {
        if !(0.0..self.seconds()).contains(&elapsed) {
            return Vec::new();
        }
        #[expect(clippy::cast_possible_truncation, reason = "within the burst's frames")]
        let frame = (elapsed * f64::from(self.fps)) as f32;
        self.particles
            .iter()
            .rev()
            .filter_map(|p| {
                let scale = sample(&p.scale, frame)[0];
                let opacity = sample(&p.opacity, frame)[0].clamp(0.0, 1.0);
                if scale <= 0.0 || opacity <= 0.0 {
                    return None;
                }
                let at = sample(&p.position, frame);
                let center = [0, 1].map(|i| at[i] + (self.picture[i] / 2.0 - p.anchor[i]) * scale);
                Some(Sprite {
                    center,
                    side: self.picture[0] * scale,
                    opacity,
                })
            })
            .collect()
    }

    /// zalor's own burst: 14 copies thrown from the middle, at their largest a quarter of a
    /// second in, gone after three quarters of a second.
    pub fn stock() -> Self {
        const COUNT: u8 = 14;
        const ORIGIN: [f32; 2] = [50.0, 55.0];
        let key = |frame, value| Key {
            frame,
            value,
            ..Key::default()
        };
        let particles = (0..COUNT)
            .map(|i| {
                // The golden angle spreads them without a visible pattern.
                let angle = f32::from(i) * 2.399_963;
                let reach = 18.0 + f32::from((i * 5) % COUNT) * 2.0;
                let scale = 0.09 + f32::from((i * 3) % 7) * 0.03;
                let end = [
                    ORIGIN[0] + angle.cos() * reach,
                    ORIGIN[1] + angle.sin() * reach,
                ];
                Particle {
                    anchor: [32.0, 32.0],
                    position: vec![key(0.0, ORIGIN), key(9.0, end)],
                    scale: vec![
                        key(0.0, [0.0, 0.0]),
                        key(6.0, [scale, 0.0]),
                        key(15.0, [0.0, 0.0]),
                    ],
                    opacity: vec![key(11.0, [1.0, 0.0]), key(14.0, [0.0, 0.0])],
                }
            })
            .collect();
        Self {
            fps: 24.0,
            frames: 18.0,
            size: 100.0,
            picture: [64.0, 64.0],
            particles,
        }
    }
}

/// The value of `keys` at `frame`: held before the first and after the last.
fn sample(keys: &[Key], frame: f32) -> [f32; 2] {
    let next = keys.partition_point(|k| k.frame <= frame);
    let Some(from) = keys.get(next.wrapping_sub(1)) else {
        return keys.first().map_or([0.0; 2], |k| k.value);
    };
    let Some(to) = keys.get(next) else {
        return from.value;
    };
    // `partition_point` puts `frame` before `to`, so the span is not empty.
    let t = (frame - from.frame) / (to.frame - from.frame);
    if from
        .out
        .iter()
        .chain(&from.into)
        .all(|v| v.abs() < f32::EPSILON)
    {
        return [0, 1].map(|i| from.value[i] + (to.value[i] - from.value[i]) * t);
    }
    along(
        [
            from.value,
            [0, 1].map(|i| from.value[i] + from.out[i]),
            [0, 1].map(|i| to.value[i] + from.into[i]),
            to.value,
        ],
        t,
    )
}

/// The point a fraction `t` of the way along the cubic curve `p`, by length.
fn along(p: [[f32; 2]; 4], t: f32) -> [f32; 2] {
    let at = |u: f32| {
        let v = 1.0 - u;
        let w = [v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u];
        [0, 1].map(|i| w[0] * p[0][i] + w[1] * p[1][i] + w[2] * p[2][i] + w[3] * p[3][i])
    };
    let mut points = [p[0]; STEPS + 1];
    let mut lengths = [0.0f32; STEPS + 1];
    for i in 1..=STEPS {
        #[expect(clippy::cast_precision_loss, reason = "a few steps")]
        let u = i as f32 / STEPS as f32;
        points[i] = at(u);
        let d = [0, 1].map(|k| points[i][k] - points[i - 1][k]);
        lengths[i] = lengths[i - 1] + d[0].hypot(d[1]);
    }
    let target = lengths[STEPS] * t.clamp(0.0, 1.0);
    let i = lengths.partition_point(|&l| l < target).clamp(1, STEPS);
    let span = lengths[i] - lengths[i - 1];
    let u = if span > 0.0 {
        (target - lengths[i - 1]) / span
    } else {
        0.0
    };
    [0, 1].map(|k| points[i - 1][k] + (points[i][k] - points[i - 1][k]) * u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(frame: f32, x: f32) -> Key {
        Key {
            frame,
            value: [x, 0.0],
            ..Key::default()
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn values_hold_outside_their_keys_and_move_evenly_between() {
        let keys = [key(2.0, 10.0), key(6.0, 30.0)];
        let cases = [
            (0.0, 10.0),
            (2.0, 10.0),
            (4.0, 20.0),
            (6.0, 30.0),
            (9.0, 30.0),
        ];
        for (frame, x) in cases {
            assert!(near(sample(&keys, frame)[0], x), "{frame}");
        }
        // Two keys on one frame: a jump.
        let jump = [key(0.0, 0.0), key(2.0, 4.0), key(2.0, 8.0), key(4.0, 8.0)];
        assert!(near(sample(&jump, 2.0)[0], 8.0));
    }

    #[test]
    fn a_curved_path_is_walked_by_length() {
        // A straight curve with bunched control points: still even.
        let keys = [
            Key {
                frame: 0.0,
                value: [0.0, 0.0],
                out: [1.0, 0.0],
                into: [-90.0, 0.0],
            },
            key(2.0, 100.0),
        ];
        assert!((sample(&keys, 1.0)[0] - 50.0).abs() < 1.0);
    }

    #[test]
    fn the_stock_burst_grows_shrinks_and_ends_after_three_quarters_of_a_second() {
        let art = BurstArt::stock();
        assert!(art.is_sound());
        assert!((art.seconds() - 0.75).abs() < 1e-6);
        // Nothing has a size yet at the start.
        assert!(art.sprites(0.0).is_empty());
        let widest = |t| art.sprites(t).iter().map(|s| s.side).fold(0.0, f32::max);
        assert!(widest(0.25) > widest(0.1) && widest(0.25) > widest(0.5));
        // Faded from frame 11, gone at frame 14.
        assert!(art.sprites(12.0 / 24.0).iter().all(|s| s.opacity < 1.0));
        assert!(art.sprites(14.5 / 24.0).is_empty());
        assert!(art.sprites(0.75).is_empty());
        assert!(art.sprites(-0.1).is_empty());
    }

    #[test]
    fn a_file_with_numbers_that_cannot_be_drawn_is_refused() {
        let good = serde_json::to_vec(&BurstArt::stock()).unwrap();
        assert_eq!(BurstArt::parse(&good), Some(BurstArt::stock()));
        assert_eq!(BurstArt::parse(b"{}"), None);
        let mut bad = BurstArt::stock();
        bad.fps = 0.0;
        assert!(!bad.is_sound());
        let mut bad = BurstArt::stock();
        bad.particles[0].position.clear();
        assert!(!bad.is_sound());
    }
}
