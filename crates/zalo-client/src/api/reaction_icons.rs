//! Zalo's reaction icons (`rIcon`) and their numbers (`rType`), from the official PC bundle
//! (`docs/re/reactions-and-pins.md` §1).
//!
//! - [`PALETTE`]: the default hover palette, in PC's order (`reactionMsgInfo`; the server can
//!   replace it through `reaction_setting`).
//! - [`DEFAULT`]: zalor's quick reaction, a heart (PC's `default_reaction` is a like).
//! - [`ICONS`]: every icon PC knows (its `LiveEmoji` seed table). PC keys reactions by `rType`
//!   and learns pairs it has not seen from incoming reactions.
//! - [`Reaction::remove`]: `{rType: -1, rIcon: ""}` takes all of one's reactions back.

use super::unverified::Reaction;

/// `source` PC sends with a reaction.
pub const SOURCE: i64 = 6;
/// The `rType` that removes the sender's reactions.
pub const REMOVE_TYPE: i64 = -1;
/// PC rejects `rIcon` strings this long or longer (`R_ICON_MAX_LENGTH`).
pub const MAX_ICON_LEN: usize = 30;

/// The default hover palette (`rIcon`, `rType`), left to right: haha, angry, cry, like, wow,
/// heart.
pub const PALETTE: [(&str, i64); 6] = [
    (":>", 0),
    (":-h", 20),
    (":-((", 2),
    ("/-strong", 3),
    (":o", 32),
    ("/-heart", 5),
];

/// The quick reaction (heart).
pub const DEFAULT: (&str, i64) = ("/-heart", 5);

/// Every `(rIcon, rType)` pair of PC's seed table.
pub const ICONS: &[(&str, i64)] = &[
    (":>", 0),
    ("--b", 1),
    (":-((", 2),
    ("/-strong", 3),
    ("/-weak", 4),
    ("/-heart", 5),
    (":d", 6),
    (":')", 7),
    (":-*", 8),
    (":3", 9),
    (":b", 10),
    (";d", 11),
    (":~", 12),
    (";p", 13),
    (":*", 14),
    (";o", 15),
    (":((", 16),
    (":)", 17),
    (":p", 18),
    (":$", 19),
    (":-h", 20),
    ("x-)", 21),
    ("8-)", 22),
    (";-d", 23),
    (":q", 24),
    (":(", 25),
    ("b-)", 26),
    (";?", 27),
    (":|", 28),
    (";xx", 29),
    (":--|", 30),
    (";g", 31),
    (":o", 32),
    (":z", 33),
    (":l", 34),
    ("p-(", 35),
    (":-bye", 36),
    (":x", 37),
    ("|-)", 38),
    (":wipe", 39),
    (":!", 40),
    ("8*", 41),
    (":-dig", 42),
    (":t", 43),
    ("&-(", 44),
    (";-)", 45),
    (":handclap", 46),
    (">-|", 47),
    (":-f", 48),
    (":-l", 49),
    (":-r", 50),
    (";-/", 51),
    (";-x", 52),
    (":-o", 53),
    (";-s", 54),
    (";!", 56),
    (";f", 57),
    (":;", 58),
    (":v", 59),
    (";-a", 60),
    (":-<", 61),
    (":))", 62),
    ("$-)", 63),
    ("/-break", 65),
    ("/-shit", 66),
    ("/-li", 67),
    ("/-ok", 68),
    ("/-v", 69),
    ("/-thanks", 70),
    ("/-punch", 71),
    ("/-share", 72),
    ("_()_", 73),
    ("\u{1F384}", 84),
    ("\u{26C4}\u{FE0F}", 86),
    ("\u{1F381}", 95),
    ("/-rose", 120),
    ("/-fade", 121),
    ("/-bd", 126),
    ("/-bome", 127),
    ("/-no", 131),
    ("/-bad", 132),
    ("/-loveu", 133),
];

/// The `rType` of `icon`, if PC knows it.
pub fn r_type(icon: &str) -> Option<i64> {
    ICONS.iter().find(|(i, _)| *i == icon).map(|(_, t)| *t)
}

/// The `rIcon` of `r_type`, if PC knows it.
pub fn icon(r_type: i64) -> Option<&'static str> {
    ICONS.iter().find(|(_, t)| *t == r_type).map(|(i, _)| *i)
}

impl Reaction {
    /// The reaction for a known `rIcon` (source 6).
    pub fn from_icon(icon: &str) -> Option<Self> {
        if icon.is_empty() || icon.len() >= MAX_ICON_LEN {
            return None;
        }
        Some(Self {
            icon: icon.to_owned(),
            r_type: r_type(icon)?,
            source: SOURCE,
        })
    }

    /// `{rIcon: "", rType: -1}`: takes all of one's reactions on the message back.
    pub fn remove() -> Self {
        Self {
            icon: String::new(),
            r_type: REMOVE_TYPE,
            source: SOURCE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        for (icon_text, t) in PALETTE.iter().chain([&DEFAULT]) {
            assert_eq!(r_type(icon_text), Some(*t));
            assert_eq!(icon(*t), Some(*icon_text));
        }
        let mut types: Vec<i64> = ICONS.iter().map(|(_, t)| *t).collect();
        types.sort_unstable();
        types.dedup();
        assert_eq!(types.len(), ICONS.len(), "rType values are unique");
        assert_eq!(Reaction::from_icon("/-heart").unwrap().r_type, 5);
        assert!(Reaction::from_icon("nope").is_none());
        let r = Reaction::remove();
        assert_eq!((r.icon.as_str(), r.r_type, r.source), ("", -1, 6));
    }
}
