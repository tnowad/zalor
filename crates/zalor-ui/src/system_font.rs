//! Segoe UI from the system, when it is installed.
//!
//! The official client's text face is Segoe UI, which is proprietary: zalor does **not** bundle
//! it. On Windows it is a system font; on Linux and macOS a user may have installed it. When it
//! is found, it goes in front of the bundled Inter (which stays behind it for any glyph Segoe
//! lacks); when it is not, nothing changes. This needs no setting: the default prefers Segoe UI
//! whenever it is there.
//!
//! Discovery uses `fontdb` (MIT) behind the [`FontSource`] trait, so tests run it without
//! touching the machine's fonts. [`spawn_discovery`] runs it on a thread (scanning the system
//! font folders takes a moment) and installs the result when it is ready.

use egui::{Context, FontData, FontDefinitions, FontFamily};

use crate::fonts;

/// The family name Segoe UI is looked up by.
pub const FAMILY: &str = "Segoe UI";
/// The semibold face is a family of its own on Windows.
pub const SEMIBOLD_FAMILY_NAME: &str = "Segoe UI Semibold";
/// The font name of Segoe UI in [`definitions_with`].
pub const SEGOE: &str = "Segoe UI";
/// The font name of Segoe UI Semibold in [`definitions_with`].
pub const SEGOE_SEMIBOLD: &str = "Segoe UI Semibold";

/// The Segoe UI font files found on the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segoe {
    pub regular: Vec<u8>,
    /// The semibold face, when the system has one.
    pub semibold: Option<Vec<u8>>,
}

/// Where fonts come from: the system's, or a fake in tests.
pub trait FontSource {
    /// The bytes of the face of `family` closest to CSS `weight`, if the family exists.
    fn find(&self, family: &str, weight: u16) -> Option<Vec<u8>>;
}

/// The fonts installed on this machine.
pub struct SystemFonts(fontdb::Database);

impl SystemFonts {
    /// Scans the system's font folders.
    pub fn load() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self(db)
    }
}

impl FontSource for SystemFonts {
    fn find(&self, family: &str, weight: u16) -> Option<Vec<u8>> {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        let id = self.0.query(&query)?;
        // `query` falls back to the closest face; only take faces of the family asked for.
        let info = self.0.face(id)?;
        info.families
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(family))
            .then_some(())?;
        self.0.with_face_data(id, |data, _| data.to_vec())
    }
}

/// Looks for Segoe UI in `source`.
pub fn discover(source: &dyn FontSource) -> Option<Segoe> {
    let regular = source.find(FAMILY, 400)?;
    let semibold = source
        .find(FAMILY, 600)
        .filter(|bold| *bold != regular)
        .or_else(|| source.find(SEMIBOLD_FAMILY_NAME, 400))
        .filter(|bold| *bold != regular);
    Some(Segoe { regular, semibold })
}

/// [`fonts::definitions`] with `segoe` in front of Inter in the proportional family (and of
/// Inter-SemiBold in the semibold one); the plain definitions when there is none.
pub fn definitions_with(segoe: Option<&Segoe>) -> FontDefinitions {
    let mut defs = fonts::definitions();
    let Some(segoe) = segoe else {
        return defs;
    };
    defs.font_data.insert(
        SEGOE.to_owned(),
        FontData::from_owned(segoe.regular.clone()).into(),
    );
    if let Some(bold) = &segoe.semibold {
        defs.font_data.insert(
            SEGOE_SEMIBOLD.to_owned(),
            FontData::from_owned(bold.clone()).into(),
        );
    }
    if let Some(list) = defs.families.get_mut(&FontFamily::Proportional) {
        list.insert(0, SEGOE.to_owned());
    }
    if let Some(list) = defs
        .families
        .get_mut(&FontFamily::Name(fonts::SEMIBOLD_FAMILY.into()))
    {
        // Segoe's semibold (or its regular) leads the titles; Inter-SemiBold covers the rest.
        let lead = if segoe.semibold.is_some() {
            SEGOE_SEMIBOLD
        } else {
            SEGOE
        };
        list.insert(0, lead.to_owned());
    }
    defs
}

/// Looks for Segoe UI on a thread and, when it is installed, installs the definitions that
/// prefer it. Does nothing visible when it is not.
pub fn spawn_discovery(ctx: &Context) {
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("zalor-fonts".into())
        .spawn(move || {
            if let Some(segoe) = discover(&SystemFonts::load()) {
                log::info!("using the system's {FAMILY}");
                let mut fonts = definitions_with(Some(&segoe));
                crate::zalo_icons::add_font(&ctx, &mut fonts);
                ctx.set_fonts(fonts);
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot look for the system fonts: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct Fake(HashMap<(String, u16), Vec<u8>>);

    impl FontSource for Fake {
        fn find(&self, family: &str, weight: u16) -> Option<Vec<u8>> {
            self.0.get(&(family.to_owned(), weight)).cloned()
        }
    }

    #[test]
    fn nothing_changes_without_segoe() {
        assert_eq!(discover(&Fake::default()), None);
        let plain = definitions_with(None);
        let base = fonts::definitions();
        assert_eq!(
            plain.families[&FontFamily::Proportional],
            base.families[&FontFamily::Proportional]
        );
        assert_eq!(
            plain.families[&FontFamily::Proportional]
                .first()
                .map(String::as_str),
            Some(fonts::INTER)
        );
        assert!(!plain.font_data.contains_key(SEGOE));
    }

    #[test]
    fn segoe_leads_inter_when_present() {
        let mut fake = Fake::default();
        fake.0
            .insert((FAMILY.into(), 400), fonts::INTER_REGULAR.to_vec());
        fake.0
            .insert((FAMILY.into(), 600), fonts::INTER_SEMIBOLD.to_vec());
        let segoe = discover(&fake).unwrap();
        assert!(segoe.semibold.is_some());
        let defs = definitions_with(Some(&segoe));
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], SEGOE);
        assert_eq!(
            prop[1],
            fonts::INTER,
            "Inter stays behind it for missing glyphs"
        );
        assert_eq!(prop.last().map(String::as_str), Some(fonts::PHOSPHOR_NAME));
        let semi = &defs.families[&FontFamily::Name(fonts::SEMIBOLD_FAMILY.into())];
        assert_eq!(semi[0], SEGOE_SEMIBOLD);
        assert_eq!(semi[1], fonts::INTER_SEMIBOLD_NAME);
        assert!(defs.font_data.contains_key(SEGOE_SEMIBOLD));
    }

    #[test]
    fn a_family_with_one_face_has_no_semibold_of_its_own() {
        let mut fake = Fake::default();
        // The weight query falls back to the same face: that is not a semibold.
        fake.0.insert((FAMILY.into(), 400), vec![1, 2, 3]);
        fake.0.insert((FAMILY.into(), 600), vec![1, 2, 3]);
        let segoe = discover(&fake).unwrap();
        assert_eq!(segoe.semibold, None);
        let defs = definitions_with(Some(&segoe));
        let semi = &defs.families[&FontFamily::Name(fonts::SEMIBOLD_FAMILY.into())];
        assert_eq!(semi[0], SEGOE);
        // The separate "Segoe UI Semibold" family is the second place to look.
        fake.0
            .insert((SEMIBOLD_FAMILY_NAME.into(), 400), vec![9, 9]);
        assert_eq!(discover(&fake).unwrap().semibold, Some(vec![9, 9]));
    }

    #[test]
    fn the_system_lookup_runs_and_never_panics() {
        // Whatever fonts this machine has: either Segoe UI or nothing, and Inter is the default.
        let found = discover(&SystemFonts::load());
        let defs = definitions_with(found.as_ref());
        let first = defs.families[&FontFamily::Proportional][0].as_str();
        assert!(first == SEGOE || first == fonts::INTER);
        assert_eq!(first == SEGOE, found.is_some());
    }
}
