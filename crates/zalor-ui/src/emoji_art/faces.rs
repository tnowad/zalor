//! zalor's own emoji art, drawn in the style of Zalo's cartoon faces: a round yellow face with a
//! soft gradient, a thin darker rim, a glossy highlight and dark brown features.
//!
//! Nothing here is traced from or copied out of Zalo's sprite sheet. Every picture is built from
//! a handful of procedural shapes ([`super::raster`]) as a [`Face`] recipe (eyes, brows, mouth,
//! extras), so a new emoji is one line in [`face_of`].
//!
//! The art is display only: text, copy and send keep the real Unicode emoji.

#![allow(
    clippy::unreadable_literal,
    clippy::many_single_char_names,
    clippy::struct_excessive_bools,
    reason = "colour constants as 0xRRGGBB, geometry in x/y/t, one flag per feature of a face"
)]

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use egui::ColorImage;

use super::raster::{Canvas, P, Paint, Rgba, arc, quad};

/// Pixels per side of one picture.
pub const CELL: usize = 64;

const INK: u32 = 0x5A2A0C;
const MOUTH: u32 = 0x6A2410;
const RADIUS: f32 = 0.452;
const LEFT: f32 = 0.335;
const RIGHT: f32 = 0.665;
const EYE_Y: f32 = 0.435;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skin {
    Yellow,
    Orange,
    Red,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Eyes {
    /// White eyes with brown pupils.
    Normal,
    Wide,
    Happy,
    Squint,
    Closed,
    Wink,
    Hearts,
    Stars,
    Shades,
    Cross,
    Flat,
    HalfLid,
    Up,
    Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Brows {
    None,
    Angry,
    Worry,
    Raised,
    Skew,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mouth {
    None,
    Smile,
    Slight,
    Grin,
    Open,
    OpenBig,
    Frown,
    Flat,
    Small,
    Wavy,
    Tongue,
    TongueSide,
    Kiss,
    Smirk,
    Pout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tears {
    None,
    Joy,
    One,
    Streams,
}

/// How one face is drawn.
#[derive(Clone, Copy, Debug)]
struct Face {
    skin: Skin,
    eyes: Eyes,
    brows: Brows,
    mouth: Mouth,
    blush: bool,
    sweat: bool,
    tears: Tears,
    zzz: bool,
    halo: bool,
    hearts: bool,
}

impl Face {
    const fn new(eyes: Eyes, mouth: Mouth) -> Self {
        Self {
            skin: Skin::Yellow,
            eyes,
            brows: Brows::None,
            mouth,
            blush: false,
            sweat: false,
            tears: Tears::None,
            zzz: false,
            halo: false,
            hearts: false,
        }
    }
    const fn brows(mut self, b: Brows) -> Self {
        self.brows = b;
        self
    }
    const fn blush(mut self) -> Self {
        self.blush = true;
        self
    }
    const fn sweat(mut self) -> Self {
        self.sweat = true;
        self
    }
    const fn tears(mut self, t: Tears) -> Self {
        self.tears = t;
        self
    }
    const fn skin(mut self, s: Skin) -> Self {
        self.skin = s;
        self
    }
}

use Brows as B;
use Eyes as E;
use Mouth as M;

/// The recipe for a face emoji.
fn face_of(c: char) -> Option<Face> {
    let f = Face::new;
    Some(match c {
        '\u{1F600}' => f(E::Normal, M::Open),
        '\u{1F601}' => f(E::Happy, M::Grin).blush(),
        '\u{1F602}' | '\u{1F923}' => f(E::Happy, M::OpenBig).tears(Tears::Joy),
        '\u{1F603}' => f(E::Wide, M::Open),
        '\u{1F604}' => f(E::Happy, M::Open),
        '\u{1F605}' => f(E::Normal, M::Open).sweat(),
        '\u{1F606}' => f(E::Squint, M::OpenBig),
        '\u{1F607}' => Face {
            halo: true,
            ..f(E::Normal, M::Smile)
        },
        '\u{1F609}' => f(E::Wink, M::Smile),
        '\u{1F60A}' | '\u{263A}' => f(E::Happy, M::Smile).blush(),
        '\u{1F60B}' => f(E::Normal, M::TongueSide),
        '\u{1F60C}' => f(E::Closed, M::Smile),
        '\u{1F60D}' => f(E::Hearts, M::Open),
        '\u{1F60E}' => f(E::Shades, M::Smile),
        '\u{1F60F}' => f(E::HalfLid, M::Smirk),
        '\u{1F610}' => f(E::Normal, M::Flat),
        '\u{1F611}' => f(E::Flat, M::Flat),
        '\u{1F612}' => f(E::HalfLid, M::Frown).brows(B::Skew),
        '\u{1F613}' => f(E::Normal, M::Frown).sweat(),
        '\u{1F614}' => f(E::Closed, M::Frown).brows(B::Worry),
        '\u{1F615}' => f(E::Normal, M::Wavy).brows(B::Skew),
        '\u{1F616}' | '\u{1F623}' => f(E::Squint, M::Wavy),
        '\u{1F617}' | '\u{1F619}' => f(E::Normal, M::Kiss),
        '\u{1F618}' | '\u{1F61A}' => f(E::Wink, M::Kiss).blush(),
        '\u{1F61B}' => f(E::Normal, M::Tongue),
        '\u{1F61C}' => f(E::Wink, M::Tongue),
        '\u{1F61D}' => f(E::Squint, M::Tongue),
        '\u{1F61E}' => f(E::Normal, M::Frown).brows(B::Worry),
        '\u{1F61F}' | '\u{1F627}' => f(E::Normal, M::Wavy).brows(B::Worry),
        '\u{1F620}' => f(E::Normal, M::Frown).brows(B::Angry).skin(Skin::Orange),
        '\u{1F621}' => f(E::Normal, M::Frown).brows(B::Angry).skin(Skin::Red),
        '\u{1F622}' | '\u{1F625}' => f(E::Normal, M::Frown).brows(B::Worry).tears(Tears::One),
        '\u{1F624}' => f(E::Squint, M::Pout).brows(B::Angry),
        '\u{1F626}' | '\u{1F62E}' | '\u{1F62F}' => f(E::Wide, M::Small).brows(B::Raised),
        '\u{1F628}' | '\u{1F630}' => f(E::Wide, M::Wavy).brows(B::Worry).sweat(),
        '\u{1F629}' | '\u{1F62B}' => f(E::Squint, M::Open).brows(B::Worry),
        '\u{1F62A}' => f(E::Closed, M::Small).tears(Tears::One),
        '\u{1F62D}' => f(E::Closed, M::Open).tears(Tears::Streams),
        '\u{1F631}' => f(E::Wide, M::OpenBig).brows(B::Raised),
        '\u{1F632}' => f(E::Wide, M::Open).brows(B::Raised),
        '\u{1F633}' => f(E::Wide, M::Flat).blush(),
        '\u{1F634}' => Face {
            zzz: true,
            ..f(E::Closed, M::Small)
        },
        '\u{1F635}' => f(E::Cross, M::Wavy),
        '\u{1F636}' => f(E::Normal, M::None),
        '\u{1F641}' | '\u{2639}' => f(E::Normal, M::Frown),
        '\u{1F642}' => f(E::Normal, M::Slight),
        '\u{1F644}' => f(E::Up, M::Flat),
        '\u{1F914}' => f(E::Side, M::Flat).brows(B::Skew),
        '\u{1F970}' => Face {
            hearts: true,
            ..f(E::Happy, M::Smile).blush()
        },
        '\u{1F929}' => f(E::Stars, M::Open),
        '\u{1F97A}' => f(E::Wide, M::Small).brows(B::Worry).blush(),
        '\u{1F62C}' => f(E::Normal, M::Grin),
        '\u{1F917}' => f(E::Happy, M::Open).blush(),
        _ => return None,
    })
}

/// Non-face pictures.
#[derive(Clone, Copy, Debug)]
enum Thing {
    Like,
    Dislike,
    Heart,
    Broken,
}

fn thing_of(c: char) -> Option<Thing> {
    Some(match c {
        '\u{1F44D}' => Thing::Like,
        '\u{1F44E}' => Thing::Dislike,
        '\u{2764}' | '\u{1F9E1}' | '\u{1F495}' => Thing::Heart,
        '\u{1F494}' => Thing::Broken,
        _ => return None,
    })
}

/// Every emoji that has art, in atlas order.
pub const KEYS: &[char] = &[
    '\u{1F642}',
    '\u{1F627}',
    '\u{1F60D}',
    '\u{1F602}',
    '\u{1F60E}',
    '\u{1F62D}',
    '\u{1F60A}',
    '\u{263A}',
    '\u{1F634}',
    '\u{1F62B}',
    '\u{1F605}',
    '\u{1F621}',
    '\u{1F61C}',
    '\u{1F601}',
    '\u{1F633}',
    '\u{2639}',
    '\u{1F60C}',
    '\u{1F630}',
    '\u{1F603}',
    '\u{1F618}',
    '\u{1F914}',
    '\u{1F60F}',
    '\u{1F62A}',
    '\u{1F636}',
    '\u{1F612}',
    '\u{1F61D}',
    '\u{1F611}',
    '\u{1F631}',
    '\u{1F623}',
    '\u{1F600}',
    '\u{1F609}',
    '\u{1F970}',
    '\u{1F614}',
    '\u{1F62E}',
    '\u{1F624}',
    '\u{1F61E}',
    '\u{1F644}',
    '\u{1F622}',
    '\u{1F635}',
    '\u{1F620}',
    '\u{1F607}',
    '\u{1F60B}',
    '\u{1F604}',
    '\u{1F606}',
    '\u{1F61B}',
    '\u{1F929}',
    '\u{1F97A}',
    '\u{1F62C}',
    '\u{1F44D}',
    '\u{1F44E}',
    '\u{2764}',
    '\u{1F494}',
    '\u{1F610}',
    '\u{1F613}',
    '\u{1F615}',
    '\u{1F616}',
    '\u{1F617}',
    '\u{1F619}',
    '\u{1F61A}',
    '\u{1F61F}',
    '\u{1F625}',
    '\u{1F626}',
    '\u{1F628}',
    '\u{1F629}',
    '\u{1F62F}',
    '\u{1F632}',
    '\u{1F641}',
    '\u{1F917}',
    '\u{1F923}',
    '\u{1F9E1}',
    '\u{1F495}',
];

/// The key's single code point, without variation selectors, if it is one picture.
pub fn base_char(key: &str) -> Option<char> {
    let mut chars = key
        .chars()
        .filter(|c| !matches!(c, '\u{FE0E}' | '\u{FE0F}'));
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// Whether there is art for `c`.
pub fn has(c: char) -> bool {
    face_of(c).is_some() || thing_of(c).is_some()
}

/// The picture of `c`, `CELL` x `CELL`.
pub fn render(c: char) -> Option<ColorImage> {
    let mut canvas = Canvas::new(CELL);
    if let Some(face) = face_of(c) {
        draw_face(&mut canvas, &face);
    } else {
        match thing_of(c)? {
            Thing::Like => draw_like(&mut canvas, false),
            Thing::Dislike => draw_like(&mut canvas, true),
            Thing::Heart => draw_heart(&mut canvas, false),
            Thing::Broken => draw_heart(&mut canvas, true),
        }
    }
    Some(canvas.image())
}

// ---- building blocks --------------------------------------------------------------------------

fn ink() -> Paint {
    Paint::solid(INK)
}

fn white() -> Paint {
    Paint::solid(0xFFFFFF)
}

fn alpha_radial(c: P, r: f32, stops: &[(f32, u32, f32)]) -> Paint {
    Paint::Radial {
        c,
        r,
        stops: stops
            .iter()
            .map(|&(t, rgb, a)| (t, Rgba::hexa(rgb, a)))
            .collect(),
    }
}

fn alpha_linear(a: P, b: P, stops: &[(f32, u32, f32)]) -> Paint {
    Paint::Linear {
        a,
        b,
        stops: stops
            .iter()
            .map(|&(t, rgb, al)| (t, Rgba::hexa(rgb, al)))
            .collect(),
    }
}

/// A heart outline centred at `c` with half width `r` (the unit curve: 16 sin^3 t, ...).
fn heart_points(c: P, r: f32) -> Vec<P> {
    (0..48)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
            let t = i as f32 / 48.0 * TAU;
            let x = 16.0 * t.sin().powi(3);
            let y =
                13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            P(c.0 + x / 16.0 * r, c.1 - (y + 2.5) / 16.0 * r)
        })
        .collect()
}

fn red_heart(cv: &mut Canvas, c: P, r: f32) {
    let top = P(c.0, c.1 - r);
    let bottom = P(c.0, c.1 + r);
    cv.poly(heart_points(c, r + 0.012), &Paint::solid(0xB5142B));
    cv.poly(
        heart_points(c, r),
        &Paint::linear(
            top,
            bottom,
            &[(0.0, 0xFF7A8C), (0.45, 0xF0294B), (1.0, 0xC9102F)],
        ),
    );
    cv.ellipse(
        P(c.0 - r * 0.42, c.1 - r * 0.46),
        r * 0.26,
        r * 0.14,
        -0.5,
        &Paint::solida(0xFFFFFF, 0.7),
    );
}

fn teardrop(cv: &mut Canvas, tip: P, size: f32, tilt: f32) {
    // A drop hanging from `tip`, rotated by `tilt` radians.
    let (s, co) = tilt.sin_cos();
    let at = |x: f32, y: f32| P(tip.0 + x * co - y * s, tip.1 + x * s + y * co);
    let body = at(0.0, size * 1.45);
    let paint = Paint::linear(
        at(0.0, 0.0),
        at(0.0, size * 2.4),
        &[(0.0, 0x8FE2FF), (0.5, 0x3DB6EE), (1.0, 0x1F8FD6)],
    );
    cv.poly(
        vec![
            at(0.0, 0.0),
            at(-size * 0.78, size * 1.1),
            at(size * 0.78, size * 1.1),
        ],
        &paint,
    );
    cv.circle(body, size * 0.95, &paint);
    cv.ellipse(
        at(-size * 0.3, size * 1.35),
        size * 0.17,
        size * 0.3,
        tilt,
        &Paint::solida(0xFFFFFF, 0.8),
    );
}

// ---- faces ------------------------------------------------------------------------------------

fn skin_paint(skin: Skin) -> (Paint, u32) {
    let c = P(0.46, 0.34);
    match skin {
        Skin::Yellow => (
            Paint::radial(
                c,
                0.78,
                &[
                    (0.0, 0xFFEE7E),
                    (0.4, 0xFFD43B),
                    (0.75, 0xFAB415),
                    (1.0, 0xF29A05),
                ],
            ),
            0xC4760C,
        ),
        Skin::Orange => (
            Paint::radial(
                c,
                0.78,
                &[
                    (0.0, 0xFFCF52),
                    (0.45, 0xFFA623),
                    (0.8, 0xF2741B),
                    (1.0, 0xE05A12),
                ],
            ),
            0xB44A0E,
        ),
        Skin::Red => (
            Paint::radial(
                c,
                0.78,
                &[
                    (0.0, 0xFF8A62),
                    (0.4, 0xF04A2B),
                    (0.8, 0xD52A18),
                    (1.0, 0xB81A10),
                ],
            ),
            0x9A140C,
        ),
    }
}

fn draw_face(cv: &mut Canvas, face: &Face) {
    let centre = P(0.5, 0.5);
    let (paint, rim) = skin_paint(face.skin);
    cv.circle(centre, RADIUS + 0.012, &Paint::solida(rim, 0.85));
    cv.circle(centre, RADIUS - 0.004, &paint);
    cv.clip(Some((centre, RADIUS - 0.004)));
    // A soft inner shade along the lower rim, then the gloss at the top.
    cv.circle(
        P(0.5, 0.2),
        0.62,
        &alpha_radial(
            P(0.5, 0.2),
            0.62,
            &[(0.8, 0xFFFFFF, 0.0), (1.0, 0xC96A00, 0.0)],
        ),
    );
    cv.ellipse(
        P(0.5, 0.2),
        0.27,
        0.115,
        0.0,
        &alpha_linear(
            P(0.5, 0.09),
            P(0.5, 0.3),
            &[(0.0, 0xFFFFFF, 0.62), (1.0, 0xFFFFFF, 0.05)],
        ),
    );
    if face.blush {
        for x in [0.19, 0.81] {
            cv.ellipse(
                P(x, 0.6),
                0.095,
                0.065,
                0.0,
                &alpha_radial(
                    P(x, 0.6),
                    0.095,
                    &[(0.0, 0xFF5A3C, 0.62), (1.0, 0xFF5A3C, 0.0)],
                ),
            );
        }
    }
    if face.tears == Tears::Streams {
        streams(cv);
    }
    cv.clip(None);
    brows(cv, face.brows);
    eyes(cv, face.eyes);
    mouth(cv, face.mouth);
    if face.sweat {
        teardrop(cv, P(0.8, 0.16), 0.055, 0.35);
    }
    match face.tears {
        Tears::Joy => {
            teardrop(cv, P(0.13, 0.5), 0.05, 1.15);
            teardrop(cv, P(0.87, 0.5), 0.05, -1.15);
        }
        Tears::One => teardrop(cv, P(0.7, 0.55), 0.05, -0.1),
        Tears::None | Tears::Streams => {}
    }
    if face.zzz {
        zzz(cv);
    }
    if face.halo {
        cv.stroke(
            arc(P(0.5, 0.075), 0.2, 0.0, TAU),
            0.035,
            &Paint::solid(0xFFB800),
        );
    }
    if face.hearts {
        red_heart(cv, P(0.13, 0.2), 0.075);
        red_heart(cv, P(0.88, 0.3), 0.055);
        red_heart(cv, P(0.3, 0.07), 0.04);
    }
}

fn streams(cv: &mut Canvas) {
    let paint = |x: f32| {
        Paint::linear(
            P(x - 0.08, 0.5),
            P(x + 0.08, 0.5),
            &[(0.0, 0x35B9EE), (0.5, 0x7FE0FF), (1.0, 0x1E9AE0)],
        )
    };
    for (x0, x1) in [(0.27, 0.23), (0.73, 0.77)] {
        cv.stroke(vec![P(x0, 0.46), P(x1, 1.0)], 0.2, &paint(x0));
    }
    // Wet shine.
    for x in [0.19, 0.69] {
        cv.stroke(
            vec![P(x, 0.58), P(x - 0.01, 0.9)],
            0.025,
            &Paint::solida(0xFFFFFF, 0.55),
        );
    }
}

fn zzz(cv: &mut Canvas) {
    let blue = Paint::solid(0x3E86DA);
    for (x, y, s) in [(0.7, 0.2, 0.09), (0.83, 0.08, 0.06)] {
        cv.stroke(
            vec![P(x, y), P(x + s, y), P(x, y + s), P(x + s, y + s)],
            0.03,
            &blue,
        );
    }
}

fn brows(cv: &mut Canvas, kind: Brows) {
    let (l, r): (Vec<P>, Vec<P>) = match kind {
        Brows::None => return,
        Brows::Angry => {
            let w = 0.058;
            let (l, r) = (
                vec![P(0.2, 0.275), P(0.41, 0.36)],
                vec![P(0.8, 0.275), P(0.59, 0.36)],
            );
            cv.stroke(l, w, &ink());
            cv.stroke(r, w, &ink());
            return;
        }
        Brows::Worry => (
            vec![P(0.2, 0.355), P(0.41, 0.285)],
            vec![P(0.8, 0.355), P(0.59, 0.285)],
        ),
        Brows::Raised => (
            quad(P(0.22, 0.29), P(0.335, 0.22), P(0.45, 0.29)),
            quad(P(0.55, 0.29), P(0.665, 0.22), P(0.78, 0.29)),
        ),
        Brows::Skew => (
            quad(P(0.22, 0.3), P(0.32, 0.25), P(0.45, 0.285)),
            vec![P(0.56, 0.32), P(0.78, 0.31)],
        ),
    };
    cv.stroke(l, 0.034, &ink());
    cv.stroke(r, 0.034, &ink());
}

/// One eye: dark rim, white, pupil looking by `(dx, dy)`, a glint.
fn eye(cv: &mut Canvas, c: P, rx: f32, ry: f32, pupil: f32, look: (f32, f32)) {
    cv.ellipse(c, rx + 0.012, ry + 0.012, 0.0, &Paint::solid(0x8A4A12));
    cv.ellipse(
        c,
        rx,
        ry,
        0.0,
        &Paint::linear(
            P(c.0, c.1 - ry),
            P(c.0, c.1 + ry),
            &[(0.0, 0xFFFFFF), (1.0, 0xF1E6D2)],
        ),
    );
    let p = P(c.0 + look.0 * rx, c.1 + look.1 * ry);
    cv.circle(
        p,
        pupil,
        &Paint::radial(p, pupil, &[(0.0, 0x7A3B12), (1.0, 0x3E1B07)]),
    );
    cv.circle(
        P(p.0 - pupil * 0.35, p.1 - pupil * 0.4),
        pupil * 0.34,
        &white(),
    );
}

#[expect(clippy::too_many_lines, reason = "one arm per kind of eyes")]
fn eyes(cv: &mut Canvas, kind: Eyes) {
    let xs = [LEFT, RIGHT];
    match kind {
        Eyes::Normal => {
            for x in xs {
                eye(cv, P(x, EYE_Y), 0.068, 0.082, 0.042, (0.0, 0.1));
            }
        }
        Eyes::Wide => {
            for x in xs {
                eye(cv, P(x, EYE_Y), 0.088, 0.1, 0.034, (0.0, 0.0));
            }
        }
        Eyes::Side => {
            for x in xs {
                eye(cv, P(x, EYE_Y), 0.068, 0.082, 0.042, (0.5, -0.45));
            }
        }
        Eyes::Up => {
            for x in xs {
                eye(cv, P(x, EYE_Y), 0.075, 0.09, 0.04, (0.0, -0.55));
            }
        }
        Eyes::Happy => {
            for x in xs {
                cv.stroke(arc(P(x, EYE_Y + 0.045), 0.065, PI, TAU), 0.036, &ink());
            }
        }
        Eyes::Closed => {
            for x in xs {
                cv.stroke(arc(P(x, EYE_Y - 0.02), 0.065, 0.1, PI - 0.1), 0.032, &ink());
            }
        }
        Eyes::Squint => {
            let w = 0.04;
            cv.stroke(
                vec![
                    P(0.28, EYE_Y - 0.065),
                    P(0.38, EYE_Y),
                    P(0.28, EYE_Y + 0.065),
                ],
                w,
                &ink(),
            );
            cv.stroke(
                vec![
                    P(0.72, EYE_Y - 0.065),
                    P(0.62, EYE_Y),
                    P(0.72, EYE_Y + 0.065),
                ],
                w,
                &ink(),
            );
        }
        Eyes::Wink => {
            eye(cv, P(LEFT, EYE_Y), 0.068, 0.082, 0.042, (0.0, 0.1));
            cv.stroke(arc(P(RIGHT, EYE_Y + 0.045), 0.065, PI, TAU), 0.036, &ink());
        }
        Eyes::Hearts => {
            for x in xs {
                red_heart(cv, P(x, EYE_Y), 0.105);
            }
        }
        Eyes::Stars => {
            for x in xs {
                let c = P(x, EYE_Y);
                let pts: Vec<P> = (0..10)
                    .map(|i| {
                        #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
                        let a = -FRAC_PI_2 + i as f32 * PI / 5.0;
                        let r = if i % 2 == 0 { 0.115 } else { 0.05 };
                        P(c.0 + r * a.cos(), c.1 + r * a.sin())
                    })
                    .collect();
                cv.poly(
                    pts,
                    &Paint::radial(c, 0.115, &[(0.0, 0xFF8A3D), (1.0, 0xE8431F)]),
                );
            }
        }
        Eyes::Shades => shades(cv),
        Eyes::Cross => {
            for x in xs {
                cv.stroke(
                    vec![P(x - 0.05, EYE_Y - 0.05), P(x + 0.05, EYE_Y + 0.05)],
                    0.036,
                    &ink(),
                );
                cv.stroke(
                    vec![P(x + 0.05, EYE_Y - 0.05), P(x - 0.05, EYE_Y + 0.05)],
                    0.036,
                    &ink(),
                );
            }
        }
        Eyes::Flat => {
            for x in xs {
                cv.stroke(vec![P(x - 0.06, EYE_Y), P(x + 0.06, EYE_Y)], 0.034, &ink());
            }
        }
        Eyes::HalfLid => {
            for x in xs {
                let c = P(x, EYE_Y + 0.02);
                cv.ellipse(c, 0.075, 0.05, 0.0, &Paint::solid(0xFFFFFF));
                cv.circle(P(x, c.1 + 0.006), 0.036, &Paint::solid(0x4A2008));
                cv.stroke(
                    vec![P(x - 0.085, c.1 - 0.03), P(x + 0.085, c.1 - 0.03)],
                    0.034,
                    &ink(),
                );
            }
        }
    }
}

fn rounded_lens(c: P, hw: f32, hh: f32) -> Vec<P> {
    // A rounded trapezoid: wide at the top, narrower at the bottom.
    let mut pts = Vec::new();
    let r = hh * 0.9;
    pts.extend(arc(P(c.0 + hw - r, c.1 + hh - r), r, 0.0, FRAC_PI_2));
    pts.extend(arc(P(c.0 - hw + r, c.1 + hh - r), r, FRAC_PI_2, PI));
    pts.push(P(c.0 - hw, c.1 - hh));
    pts.push(P(c.0 + hw, c.1 - hh));
    pts
}

fn shades(cv: &mut Canvas) {
    let dark = Paint::linear(
        P(0.5, 0.34),
        P(0.5, 0.52),
        &[(0.0, 0x3A3A40), (0.5, 0x121214), (1.0, 0x050506)],
    );
    cv.stroke(
        vec![P(0.1, 0.37), P(0.9, 0.37)],
        0.026,
        &Paint::solid(0x111113),
    );
    cv.stroke(
        vec![P(0.44, 0.4), P(0.56, 0.4)],
        0.03,
        &Paint::solid(0x111113),
    );
    for x in [0.31, 0.69] {
        cv.poly(rounded_lens(P(x, 0.43), 0.17, 0.085), &dark);
        cv.stroke(
            vec![P(x - 0.1, 0.41), P(x - 0.04, 0.37)],
            0.022,
            &Paint::solida(0xFFFFFF, 0.55),
        );
    }
    // A sparkle on one lens.
    let s = P(0.76, 0.42);
    cv.stroke(
        vec![P(s.0 - 0.04, s.1), P(s.0 + 0.04, s.1)],
        0.016,
        &white(),
    );
    cv.stroke(
        vec![P(s.0, s.1 - 0.04), P(s.0, s.1 + 0.04)],
        0.016,
        &white(),
    );
}

/// A D-shaped mouth: flat top at `top`, a half ellipse below, `w` wide, `depth` deep, cut off at
/// `upto` (0..1) of the depth.
fn d_shape(cx: f32, w: f32, top: f32, depth: f32, upto: f32) -> Vec<P> {
    let a_max = upto.clamp(0.0, 1.0).asin();
    let mut pts = vec![P(cx + w / 2.0, top)];
    for i in 0..=12 {
        #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
        let a = a_max * i as f32 / 12.0;
        pts.push(P(cx + w / 2.0 * a.cos(), top + depth * a.sin()));
    }
    for i in (0..=12).rev() {
        #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
        let a = PI - a_max * i as f32 / 12.0;
        pts.push(P(cx + w / 2.0 * a.cos(), top + depth * a.sin()));
    }
    pts.push(P(cx - w / 2.0, top));
    pts
}

fn open_mouth(cv: &mut Canvas, w: f32, top: f32, depth: f32) {
    cv.poly(
        d_shape(0.5, w + 0.03, top - 0.012, depth + 0.026, 1.0),
        &Paint::solid(0x7A3414),
    );
    cv.poly(
        d_shape(0.5, w, top, depth, 1.0),
        &Paint::linear(
            P(0.5, top),
            P(0.5, top + depth),
            &[(0.0, 0x74260F), (1.0, 0x4A1408)],
        ),
    );
    // Teeth along the top.
    cv.poly(
        d_shape(0.5, w - 0.02, top + 0.004, depth, 0.2),
        &Paint::solid(0xFFFFFF),
    );
    // The tongue.
    cv.ellipse(
        P(0.5, top + depth * 0.9),
        w * 0.3,
        depth * 0.34,
        0.0,
        &Paint::linear(
            P(0.5, top + depth * 0.5),
            P(0.5, top + depth),
            &[(0.0, 0xFF8A80), (1.0, 0xE8504E)],
        ),
    );
}

fn grin(cv: &mut Canvas) {
    let (w, top, depth) = (0.52, 0.58, 0.25);
    cv.poly(
        d_shape(0.5, w + 0.03, top - 0.012, depth + 0.03, 1.0),
        &Paint::solid(0x9A4A12),
    );
    cv.poly(
        d_shape(0.5, w, top, depth, 1.0),
        &Paint::linear(
            P(0.5, top),
            P(0.5, top + depth),
            &[(0.0, 0xFFFFFF), (1.0, 0xE9E2DA)],
        ),
    );
    for i in 1..5 {
        #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
        let x = 0.5 - w / 2.0 + w * i as f32 / 5.0;
        cv.stroke(
            vec![P(x, top + 0.02), P(x, top + depth * 0.82)],
            0.012,
            &Paint::solida(0x8A5A30, 0.6),
        );
    }
    cv.stroke(
        vec![
            P(0.5 - w / 2.0 + 0.02, top + depth * 0.42),
            P(0.5 + w / 2.0 - 0.02, top + depth * 0.42),
        ],
        0.012,
        &Paint::solida(0x8A5A30, 0.6),
    );
}

fn tongue_shape(cv: &mut Canvas, c: P, rx: f32, ry: f32, rot: f32) {
    cv.ellipse(c, rx + 0.01, ry + 0.01, rot, &Paint::solid(0xB02F30));
    cv.ellipse(
        c,
        rx,
        ry,
        rot,
        &Paint::linear(
            P(c.0, c.1 - ry),
            P(c.0, c.1 + ry),
            &[(0.0, 0xFF8F86), (1.0, 0xEA4F4F)],
        ),
    );
    cv.stroke(
        vec![P(c.0, c.1 - ry * 0.3), P(c.0, c.1 + ry * 0.5)],
        0.012,
        &Paint::solid(0xB02F30),
    );
}

fn mouth(cv: &mut Canvas, kind: Mouth) {
    let line = |cv: &mut Canvas, pts: Vec<P>, w: f32| cv.stroke(pts, w, &Paint::solid(INK));
    match kind {
        Mouth::None => {}
        Mouth::Smile => line(cv, quad(P(0.33, 0.62), P(0.5, 0.8), P(0.67, 0.62)), 0.036),
        Mouth::Slight => line(cv, quad(P(0.38, 0.65), P(0.5, 0.74), P(0.62, 0.65)), 0.032),
        Mouth::Grin => grin(cv),
        Mouth::Open => open_mouth(cv, 0.36, 0.58, 0.25),
        Mouth::OpenBig => open_mouth(cv, 0.5, 0.57, 0.3),
        Mouth::Frown => line(cv, quad(P(0.36, 0.73), P(0.5, 0.59), P(0.64, 0.73)), 0.034),
        Mouth::Flat => line(cv, vec![P(0.39, 0.7), P(0.61, 0.7)], 0.034),
        Mouth::Small => {
            cv.ellipse(P(0.5, 0.7), 0.05, 0.06, 0.0, &Paint::solid(MOUTH));
            cv.ellipse(
                P(0.5, 0.72),
                0.025,
                0.025,
                0.0,
                &Paint::solida(0xE8504E, 0.8),
            );
        }
        Mouth::Wavy => line(
            cv,
            vec![
                P(0.35, 0.71),
                P(0.42, 0.66),
                P(0.5, 0.71),
                P(0.58, 0.66),
                P(0.65, 0.71),
            ],
            0.032,
        ),
        Mouth::Tongue => {
            tongue_shape(cv, P(0.5, 0.74), 0.065, 0.09, 0.0);
            line(cv, quad(P(0.33, 0.63), P(0.5, 0.76), P(0.67, 0.63)), 0.034);
        }
        Mouth::TongueSide => {
            tongue_shape(cv, P(0.6, 0.73), 0.06, 0.08, -0.5);
            line(cv, quad(P(0.34, 0.63), P(0.5, 0.74), P(0.68, 0.63)), 0.034);
        }
        Mouth::Kiss => {
            cv.ellipse(P(0.52, 0.68), 0.045, 0.055, 0.0, &Paint::solid(MOUTH));
            red_heart(cv, P(0.72, 0.6), 0.06);
        }
        Mouth::Smirk => line(cv, quad(P(0.36, 0.68), P(0.55, 0.74), P(0.66, 0.6)), 0.034),
        Mouth::Pout => {
            line(cv, quad(P(0.4, 0.74), P(0.5, 0.64), P(0.6, 0.74)), 0.034);
            // Puffs of steam.
            for (x, s) in [(0.2, 0.05), (0.8, 0.05)] {
                cv.circle(P(x, 0.7), s, &Paint::solida(0xFFFFFF, 0.8));
            }
        }
    }
}

// ---- things -----------------------------------------------------------------------------------

fn draw_heart(cv: &mut Canvas, broken: bool) {
    red_heart(cv, P(0.5, 0.5), 0.43);
    if broken {
        cv.stroke(
            vec![
                P(0.52, 0.2),
                P(0.45, 0.4),
                P(0.58, 0.5),
                P(0.47, 0.65),
                P(0.55, 0.9),
            ],
            0.04,
            &Paint::solid(0x6A0719),
        );
    }
}

fn capsule(cv: &mut Canvas, a: P, b: P, w: f32, paint: &Paint) {
    cv.stroke(vec![a, b], w, paint);
}

/// A thumbs up (or down: the same turned over), yellow like the faces.
fn draw_like(cv: &mut Canvas, down: bool) {
    let flip = |p: P| if down { P(p.0, 1.0 - p.1) } else { p };
    let outline = Paint::solid(0xC4760C);
    let skin = Paint::linear(
        flip(P(0.3, 0.1)),
        flip(P(0.75, 0.95)),
        &[(0.0, 0xFFE66B), (0.5, 0xFFC926), (1.0, 0xF29A05)],
    );
    let body = |dx: f32| {
        vec![
            flip(P(0.14 - dx, 0.46 - dx)),
            flip(P(0.52, 0.46 - dx)),
            flip(P(0.62, 0.38 - dx)),
            flip(P(0.84 + dx, 0.46 - dx)),
            flip(P(0.88 + dx, 0.84 + dx)),
            flip(P(0.14 - dx, 0.9 + dx)),
        ]
    };
    for (dx, paint) in [(0.025, &outline), (0.0, &skin)] {
        cv.poly(body(dx), paint);
        capsule(
            cv,
            flip(P(0.4, 0.5)),
            flip(P(0.43, 0.2)),
            0.19 + dx * 2.0,
            paint,
        );
    }
    // Finger creases and a bright edge.
    for y in [0.58, 0.67, 0.76] {
        cv.stroke(
            vec![flip(P(0.62, y)), flip(P(0.84, y + 0.01))],
            0.02,
            &Paint::solida(0xB8640A, 0.55),
        );
    }
    cv.stroke(
        vec![flip(P(0.37, 0.17)), flip(P(0.35, 0.4))],
        0.03,
        &Paint::solida(0xFFFFFF, 0.55),
    );
}
