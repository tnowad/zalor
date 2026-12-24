//! The "Urgent" / "Important" label over a marked message (PC `.msg-urgency-indicator`: red icon
//! and word, 24 px high, above the text).

use egui::{Align2, Painter, Pos2, Ui, vec2};
use zalor_model::Urgency;

use crate::i18n::t;
use crate::{icons, theme};

pub(crate) const HEIGHT: f32 = 24.0;
pub(crate) const GAP: f32 = 6.0;
const ICON: f32 = 16.0;
const ICON_GAP: f32 = 8.0;
const TEXT: f32 = crate::tokens::text::BODY;

fn label(u: Urgency) -> &'static str {
    match u {
        Urgency::Urgent => t("urgency.urgent"),
        Urgency::Important => t("urgency.important"),
    }
}

pub(crate) fn width(painter: &Painter, u: Urgency) -> f32 {
    ICON + ICON_GAP
        + painter
            .layout_no_wrap(
                label(u).to_owned(),
                theme::semibold(TEXT),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x
}

pub(crate) fn paint(ui: &Ui, at: Pos2, u: Urgency) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let y = at.y + HEIGHT / 2.0;
    painter.text(
        Pos2::new(at.x, y),
        Align2::LEFT_CENTER,
        match u {
            Urgency::Urgent => icons::WARNING_CIRCLE,
            Urgency::Important => icons::STAR,
        },
        egui::FontId::proportional(ICON),
        p.error,
    );
    painter.text(
        at + vec2(ICON + ICON_GAP, HEIGHT / 2.0),
        Align2::LEFT_CENTER,
        label(u),
        theme::semibold(TEXT),
        p.error,
    );
}
