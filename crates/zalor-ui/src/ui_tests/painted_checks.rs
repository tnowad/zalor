//! What a drawn frame must not do, read back from its shapes and its accessibility tree: two
//! controls on one another, words cut off at a side, words too faint for their ground. Run by
//! [`crate::responsive_tests::fits_a_finger`] on every screen it is given.

use egui::{Color32, LayerId, Pos2, Rect, Shape, epaint::ClippedShape};

/// Text against what is painted under it. Lower than the 4.5 of `theme`'s palette test, which
/// holds the pairs themselves: here a hint or a switched-off button must still be readable.
const MIN_CONTRAST: f32 = 3.0;

fn walk<'a>(shape: &'a Shape, clip: Rect, found: &mut Vec<(&'a Shape, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, clip, found)),
        _ => found.push((shape, clip)),
    }
}

fn flat(shapes: &[ClippedShape]) -> Vec<(&Shape, Rect)> {
    let mut found = Vec::new();
    for s in shapes {
        walk(&s.shape, s.clip_rect, &mut found);
    }
    found
}

/// Words that run past the side of the window or of what they are in. Those in one of the
/// `fields` (text inputs) scroll there, which is no fault.
pub(crate) fn cut_off(shapes: &[ClippedShape], window: Rect, fields: &[Rect]) -> Vec<String> {
    let mut found = Vec::new();
    for (shape, clip) in flat(shapes) {
        let Shape::Text(text) = shape else { continue };
        let at = text.visual_bounding_rect();
        let shown = clip.intersect(window);
        // Scrolled out of view altogether is not cut off.
        if text.galley.text().trim().is_empty()
            || !shown.intersects(at)
            || fields
                .iter()
                .any(|f| f.y_range().contains(at.center().y) && f.intersects(at))
        {
            continue;
        }
        if at.min.x < shown.min.x - 1.5 || at.max.x > shown.max.x + 1.5 {
            found.push(format!(
                "cut off {:?} at {:?} in {:?}",
                text.galley.text(),
                at.x_range(),
                shown.x_range()
            ));
        }
    }
    found
}

fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

fn ratio(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// Words whose colour is too near that of the last opaque box painted under their middle.
/// Where nothing opaque is under them (a picture, a gradient) they are left alone.
pub(crate) fn faint(shapes: &[ClippedShape]) -> Vec<String> {
    let flat = flat(shapes);
    let mut found = Vec::new();
    for (index, (shape, clip)) in flat.iter().enumerate() {
        let Shape::Text(text) = shape else { continue };
        let words = text.galley.text();
        // Icons are drawn with a font of their own, in the private-use area.
        if !words.chars().any(char::is_alphanumeric) {
            continue;
        }
        let at: Pos2 = text.visual_bounding_rect().center();
        if !clip.contains(at) {
            continue;
        }
        let ground = flat[..index].iter().rev().find_map(|(s, c)| match s {
            Shape::Rect(r) if r.rect.contains(at) && c.contains(at) && r.fill.a() == 255 => {
                Some(r.fill)
            }
            _ => None,
        });
        let Some(ground) = ground else { continue };
        let colour = text
            .override_text_color
            .or_else(|| {
                let section = text.galley.job.sections.first()?;
                Some(section.format.color)
            })
            .filter(|c| *c != Color32::PLACEHOLDER)
            .unwrap_or(text.fallback_color);
        if colour.a() < 255 {
            continue;
        }
        let ratio = ratio(colour, ground);
        if ratio < MIN_CONTRAST {
            found.push(format!(
                "faint {words:?}: {colour:?} on {ground:?} is {ratio:.1}"
            ));
        }
    }
    found
}

/// Controls of one layer that lie over one another, one not being inside the other.
pub(crate) fn overlapping(controls: &[(String, LayerId, Rect)]) -> Vec<String> {
    let mut found = Vec::new();
    for (index, (name, layer, a)) in controls.iter().enumerate() {
        for (other, above, b) in &controls[index + 1..] {
            let shared = a.intersect(*b);
            if layer == above
                && shared.width() > 2.0
                && shared.height() > 2.0
                && !a.expand(1.0).contains_rect(*b)
                && !b.expand(1.0).contains_rect(*a)
            {
                found.push(format!("overlap {name:?} {a:?} and {other:?} {b:?}"));
            }
        }
    }
    found
}
