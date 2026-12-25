//! Which animations keep their frames. Those on the screen come first, from the middle of the
//! view outwards, then the ones shown lately, as far as there is room. One that loses its
//! frames shows its still picture and is decoded again as soon as it fits.

use std::collections::{HashMap, HashSet};

/// What the choice needs to know of one animation.
pub(super) struct Candidate {
    pub(super) url: String,
    /// What its frames take.
    pub(super) bytes: usize,
    /// The frame it was last painted in.
    pub(super) used: u64,
    /// How far from the middle of the view it was painted.
    pub(super) off: f32,
    /// Its frames are in memory.
    pub(super) held: bool,
}

/// An animation that has its frames counts as this much nearer the middle, so that two about
/// equally far do not take each other's place as the view moves.
const HELD_BONUS: f32 = 48.0;

/// The urls of `all` that are to have frames. `frame` is the one about to be drawn; the
/// nearest on screen has them however large it is.
pub(super) fn choose(
    mut all: Vec<Candidate>,
    frame: u64,
    max_bytes: usize,
    max_count: usize,
) -> HashSet<String> {
    let shown = |c: &Candidate| c.used + 1 >= frame;
    let off = |c: &Candidate| c.off - if c.held { HELD_BONUS } else { 0.0 };
    all.sort_by(|a, b| {
        shown(b)
            .cmp(&shown(a))
            .then_with(|| {
                if shown(a) && shown(b) {
                    off(a).total_cmp(&off(b))
                } else {
                    b.used.cmp(&a.used)
                }
            })
            .then_with(|| a.url.cmp(&b.url))
    });
    let mut kept = HashSet::new();
    let mut total = 0;
    let mut full = false;
    for c in all {
        // Off screen nothing is decoded ahead: only what is there already stays.
        if !shown(&c) && !c.held {
            continue;
        }
        full |= !kept.is_empty() && (total + c.bytes > max_bytes || kept.len() >= max_count);
        if full {
            break;
        }
        total += c.bytes;
        kept.insert(c.url);
    }
    kept
}

/// An animation without its frames: what they took, and where it was painted last.
#[derive(Clone, Copy)]
pub(super) struct Dropped {
    pub(super) bytes: usize,
    pub(super) used: u64,
    pub(super) off: f32,
}

/// The most remembered; past this the ones not on screen are forgotten.
pub(super) const MAX_DROPPED: usize = 4096;

pub(super) fn bound(dropped: &mut HashMap<String, Dropped>, frame: u64) {
    if dropped.len() > MAX_DROPPED {
        dropped.retain(|_, d| d.used + 1 >= frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(url: &str, used: u64, off: f32, held: bool) -> Candidate {
        Candidate {
            url: url.into(),
            bytes: 10,
            used,
            off,
            held,
        }
    }

    fn chosen(all: Vec<Candidate>, max: usize) -> Vec<String> {
        let mut urls: Vec<String> = choose(all, 100, max, 24).into_iter().collect();
        urls.sort();
        urls
    }

    #[test]
    fn what_is_on_screen_comes_before_what_was_shown_lately() {
        let all = vec![
            one("old", 98, 0.0, true),
            one("far", 99, 300.0, false),
            one("near", 99, 10.0, false),
        ];
        assert_eq!(chosen(all, 20), ["far", "near"]);
    }

    #[test]
    fn with_too_many_the_furthest_stand_still() {
        let all = || {
            vec![
                one("a", 99, 400.0, false),
                one("b", 99, 100.0, false),
                one("c", 99, 200.0, false),
            ]
        };
        assert_eq!(chosen(all(), 20), ["b", "c"]);
        // One alone is never too large.
        assert_eq!(chosen(all(), 5), ["b"]);
    }

    #[test]
    fn two_about_as_far_do_not_swap() {
        let all = vec![one("held", 99, 120.0, true), one("other", 99, 100.0, false)];
        assert_eq!(chosen(all, 10), ["held"]);
    }

    #[test]
    fn nothing_off_screen_is_decoded_ahead() {
        let all = vec![one("gone", 5, 0.0, false), one("kept", 5, 0.0, true)];
        assert_eq!(chosen(all, 100), ["kept"]);
    }
}
