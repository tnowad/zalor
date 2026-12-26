//! Zalo PC's reaction burst: a Lottie animation written into its main bundle as a JavaScript
//! object, converted to [`BurstArt`] (docs/re/reactions-and-pins.md §1.5). Its picture is not
//! taken: PC puts the reacted icon in its place, and so does zalor.
//!
//! The bundle is only read. Anything unexpected (another layer type, another easing) means
//! `None`, and zalor draws its own burst.

use serde_json::Value;
use zalor_model::reaction_burst::{BurstArt, Key, Particle};

/// The animation's name in the bundle, and how its object starts.
const NAME: &str = "nm:\"heart-emoji-3\"";
const START: &str = "{v:\"";
/// The most its object may be long (20 kB in 26.x).
const MAX_LITERAL: usize = 256 * 1024;

/// The burst found in `bundle`.
pub(super) fn from_bundle(bundle: &str) -> Option<BurstArt> {
    let name = bundle.find(NAME)?;
    let start = bundle.get(..name)?.rfind(START)?;
    let lottie: Value = serde_json::from_str(&to_json(object_at(bundle.get(start..)?)?)).ok()?;
    let art = convert(&lottie)?;
    art.is_sound().then_some(art)
}

/// The object literal `text` starts with, to its closing brace.
fn object_at(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (i, b) in text.bytes().enumerate().take(MAX_LITERAL) {
        if quoted {
            quoted = escaped || b != b'"';
            escaped = !escaped && b == b'\\';
            continue;
        }
        match b {
            b'"' => quoted = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return text.get(..=i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A minified object literal as JSON: keys get quotes and `.5` its zero.
fn to_json(js: &str) -> String {
    let mut out = String::with_capacity(js.len() * 2);
    let mut chars = js.chars().peekable();
    let mut last = ' ';
    while let Some(c) = chars.next() {
        if c == '"' {
            out.push(c);
            while let Some(c) = chars.next() {
                out.push(c);
                if c == '\\' {
                    out.extend(chars.next());
                } else if c == '"' {
                    break;
                }
            }
        } else if matches!(last, '{' | ',') && c.is_ascii_alphabetic() {
            let mut word = String::from(c);
            while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                word.push(c);
            }
            // In an array, a word after a comma is a value.
            if chars.peek() == Some(&':') {
                out.push('"');
                out.push_str(&word);
                out.push('"');
            } else {
                out.push_str(&word);
            }
        } else {
            if c == '.' && !last.is_ascii_digit() {
                out.push('0');
            }
            out.push(c);
        }
        last = out.chars().next_back().unwrap_or(' ');
    }
    out
}

#[expect(clippy::cast_possible_truncation, reason = "small numbers")]
fn number(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32)
}

/// The first two numbers of an array (or a lone number twice over), times `unit`.
fn pair(v: &Value, unit: f32) -> Option<[f32; 2]> {
    let (x, y) = match v.as_array() {
        Some(a) => (a.first()?, a.get(1).unwrap_or(a.first()?)),
        None => (v, v),
    };
    Some([number(x)? * unit, number(y)? * unit])
}

/// Whether the handle `v` of a keyframe's easing is at `at` in every dimension.
fn linear(v: &Value, at: f32) -> bool {
    ["x", "y"].into_iter().all(|axis| {
        let part = &v[axis];
        part.as_array()
            .map_or_else(|| vec![part], |a| a.iter().collect())
            .into_iter()
            .all(|n| number(n).is_some_and(|n| (n - at).abs() < 0.001))
    })
}

/// A Lottie property as keyframes, its values times `unit`. A keyframe holds its own end value
/// (`e`); the last one holds only its time.
fn keys(property: &Value, unit: f32) -> Option<Vec<Key>> {
    let key = |frame, value| Key {
        frame,
        value,
        ..Key::default()
    };
    if property["a"] == 0 {
        return Some(vec![key(0.0, pair(&property["k"], unit)?)]);
    }
    let frames = property["k"].as_array()?;
    let mut out = Vec::new();
    for (i, from) in frames.iter().enumerate() {
        if from.get("s").is_none() {
            continue;
        }
        if !(linear(&from["o"], 0.167) && linear(&from["i"], 0.833)) {
            return None;
        }
        let mut start = key(number(&from["t"])?, pair(&from["s"], unit)?);
        if let Some(to) = from.get("to") {
            start.out = pair(to, unit)?;
        }
        if let Some(ti) = from.get("ti") {
            start.into = pair(ti, unit)?;
        }
        out.push(start);
        let next = frames.get(i + 1)?;
        let end = pair(&from["e"], unit)?;
        if next.get("s").is_none_or(|s| pair(s, unit) != Some(end)) {
            out.push(key(number(&next["t"])?, end));
        }
    }
    Some(out)
}

/// The composition's image layers as particles.
fn convert(lottie: &Value) -> Option<BurstArt> {
    let picture = lottie["assets"].as_array()?.first()?;
    let particles = lottie["layers"]
        .as_array()?
        .iter()
        .map(|layer| {
            if layer["ty"] != 2 || layer.get("parent").is_some() {
                return None;
            }
            let ks = &layer["ks"];
            Some(Particle {
                anchor: pair(&ks["a"]["k"], 1.0)?,
                position: keys(&ks["p"], 1.0)?,
                scale: keys(&ks["s"], 0.01)?,
                opacity: keys(&ks["o"], 0.01)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(BurstArt {
        fps: number(&lottie["fr"])?,
        frames: number(&lottie["op"])? - number(&lottie["ip"])?,
        size: number(&lottie["w"])?,
        picture: [number(&picture["w"])?, number(&picture["h"])?],
        particles,
    })
}
