//! How a download shows in the chat: a progress ring over the file tile, the voice button or a
//! photo placeholder, the "Downloading 45% · 1.20 MB / 2.66 MB" line of a file card and the
//! cancel button (`docs/re/media-viewer-downloads.md`).
//!
//! The decisions are plain functions of [`zalor_model::Transfer`], so they are tested without a
//! window; the painters are small.

use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2};
use zalor_model::{State, Transfer};

use crate::i18n::{t, tf};

/// Icons of the transfer and viewer controls (Phosphor regular code points).
pub(crate) mod icons {
    pub const ARROW_COUNTER_CLOCKWISE: &str = "\u{E038}";
    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub const COPY: &str = "\u{E1CA}";
    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub const FOLDER_OPEN: &str = "\u{E256}";

    /// Every icon above, for the coverage test.
    #[cfg(test)]
    pub const ALL: &[(&str, &str)] = &[
        ("ARROW_COUNTER_CLOCKWISE", ARROW_COUNTER_CLOCKWISE),
        ("COPY", COPY),
        ("FOLDER_OPEN", FOLDER_OPEN),
    ];
}

/// The points of an arc from 12 o'clock clockwise by `fraction` of a turn (0.0 to 1.0).
pub(crate) fn arc_points(center: Pos2, radius: f32, fraction: f32) -> Vec<Pos2> {
    let fraction = fraction.clamp(0.0, 1.0);
    let n = (1..=48u8)
        .find(|n| f32::from(*n) >= fraction * 48.0)
        .unwrap_or(48);
    let start = -std::f32::consts::FRAC_PI_2;
    let sweep = std::f32::consts::TAU * fraction;
    (0..=n)
        .map(|i| {
            let angle = start + sweep * (f32::from(i) / f32::from(n));
            center + Vec2::angled(angle) * radius
        })
        .collect()
}

/// The ring: a faint track and the received part on it, or a spinner while the size is unknown.
pub(crate) fn ring(ui: &Ui, center: Pos2, radius: f32, transfer: Option<Transfer>, color: Color32) {
    match transfer.and_then(|t| t.fraction()) {
        Some(fraction) => {
            let painter = ui.painter();
            painter.circle_stroke(center, radius, Stroke::new(2.0, color.gamma_multiply(0.3)));
            if fraction > 0.0 {
                painter.add(egui::Shape::line(
                    arc_points(center, radius, fraction),
                    Stroke::new(2.5, color),
                ));
            }
        }
        None => {
            egui::Spinner::new().color(color).paint_at(
                ui,
                Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
            );
        }
    }
}

/// The detail line of a file card while it downloads ("Downloading 45% · 1.20 MB / 2.66 MB"),
/// or "Cancelled" after the user stopped it. `None` for an idle file.
pub(crate) fn status_line(state: &State, url: &str) -> Option<String> {
    if state.is_transferring(url) {
        return Some(progress_text(state.transfer(url)));
    }
    state
        .download_cancelled(url)
        .then(|| t("transfer.cancelled").to_owned())
}

/// The text of [`status_line`] for a running download.
pub(crate) fn progress_text(transfer: Option<Transfer>) -> String {
    let Some(tr) = transfer else {
        return t("transfer.downloading").to_owned();
    };
    match (tr.percent(), tr.total) {
        (Some(pct), Some(total)) => tf(
            "transfer.progress",
            &[
                ("pct", &pct.to_string()),
                ("done", &crate::locale_fmt::size(tr.done)),
                ("total", &crate::locale_fmt::size(total)),
            ],
        ),
        _ => tf(
            "transfer.progress_bytes",
            &[("done", &crate::locale_fmt::size(tr.done))],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, UserId};

    #[test]
    fn the_arc_starts_at_the_top_and_ends_where_the_fraction_says() {
        let c = Pos2::new(10.0, 10.0);
        let quarter = arc_points(c, 5.0, 0.25);
        let first = quarter[0];
        assert!(
            (first.x - 10.0).abs() < 1e-3 && (first.y - 5.0).abs() < 1e-3,
            "{first:?}"
        );
        let last = *quarter.last().unwrap();
        // A quarter turn clockwise from 12 o'clock is 3 o'clock.
        assert!(
            (last.x - 15.0).abs() < 1e-3 && (last.y - 10.0).abs() < 1e-3,
            "{last:?}"
        );
        // Zero is a point, and values past the ends are clamped.
        assert_eq!(arc_points(c, 5.0, -1.0).len(), 2);
        let full = arc_points(c, 5.0, 3.0);
        let (a, b) = (full[0], *full.last().unwrap());
        assert!((a - b).length() < 1e-3);
    }

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        s
    }

    #[test]
    fn the_status_line_follows_the_download() {
        crate::i18n::with_lang(crate::i18n::Lang::En, status_line_case);
    }

    fn status_line_case() {
        let mut s = signed_in();
        let url = "https://f.test/a.zip";
        assert_eq!(status_line(&s, url), None);
        s.save_file(url, "a.zip");
        assert_eq!(status_line(&s, url).as_deref(), Some("Downloading…"));
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 1_200_000,
            total: Some(2_660_000),
        });
        assert_eq!(
            status_line(&s, url).as_deref(),
            Some("Downloading 45% · 1.20 MB / 2.66 MB")
        );
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 700,
            total: None,
        });
        assert_eq!(status_line(&s, url).as_deref(), Some("Downloading · 700 B"));
        s.cancel_download(url);
        assert_eq!(status_line(&s, url).as_deref(), Some("Cancelled"));
        s.save_file(url, "a.zip");
        assert_eq!(status_line(&s, url).as_deref(), Some("Downloading…"));
    }

    #[test]
    fn the_icons_are_in_the_font() {
        use egui::epaint::text::{Fonts, TextOptions};
        use egui::{FontFamily, FontId};
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        let icons_only = FontId::new(16.0, FontFamily::Name("icons".into()));
        for (name, icon) in icons::ALL {
            assert!(fonts.has_glyphs(&icons_only, icon), "Phosphor lacks {name}");
        }
    }
}
