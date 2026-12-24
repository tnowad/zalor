//! A message that is stored fine but makes its row panic would take the app down each time its
//! chat is opened. The panic is caught and the row says that it cannot be shown.

use std::panic::AssertUnwindSafe;

use egui::{Rect, Ui};
use zalor_model::{ConvId, Message, State};

use super::LogAction;
use super::hover::ReactButton;
use super::layout::{RowLayout, layout_group};
use super::paint::paint_row;
use super::rows::RowSpec;
use crate::i18n::t;
use crate::theme;
use crate::tokens::{space, text};

/// The height of a row that cannot be shown.
pub(super) const BROKEN_HEIGHT: f32 = text::CAPTION + 2.0 * space::M;

/// The test texts that make a row panic while it is measured, and while it is painted.
#[cfg(test)]
pub(super) const PANIC_IN_LAYOUT: &str = "zalor-test: panic in layout";
#[cfg(test)]
pub(super) const PANIC_IN_PAINT: &str = "zalor-test: panic in paint";

fn broken_id(m: &Message) -> egui::Id {
    egui::Id::unique("zalor-broken-row").with((m.uid, m.rev))
}

fn is_broken(ui: &Ui, m: &Message) -> bool {
    ui.data(|d| d.get_temp::<bool>(broken_id(m)).is_some())
}

fn mark_broken(ui: &Ui, m: &Message) {
    // Once: it is not tried again every frame.
    log::warn!("a message cannot be drawn");
    ui.data_mut(|d| d.insert_temp(broken_id(m), true));
}

#[cfg(test)]
fn panic_seam(m: &Message, at: &str) {
    assert!(
        !matches!(&m.body, zalor_model::MessageBody::Text(t) if t == at),
        "the panic a test asked for"
    );
}

/// [`layout_group`]; `None` for a row that cannot be laid out.
pub(super) fn try_layout(
    ui: &Ui,
    state: &State,
    group: &[&Message],
    spec: RowSpec,
    width: f32,
) -> Option<RowLayout> {
    let m = group[0];
    if is_broken(ui, m) {
        return None;
    }
    // Only this row's shapes are being built, and they are given up with it.
    let layout = zalo_redact::catching(AssertUnwindSafe(|| {
        #[cfg(test)]
        panic_seam(m, PANIC_IN_LAYOUT);
        layout_group(ui, state, group, spec, width)
    }));
    if layout.is_err() {
        mark_broken(ui, m);
    }
    layout.ok()
}

/// The height of the row, whether it can be laid out or not.
pub(super) fn row_height(
    ui: &Ui,
    state: &State,
    group: &[&Message],
    spec: RowSpec,
    width: f32,
) -> f32 {
    try_layout(ui, state, group, spec, width).map_or(BROKEN_HEIGHT, |l| l.height())
}

/// [`paint_row`], or the line that stands for a row that cannot be shown.
#[expect(clippy::too_many_arguments, reason = "those of `paint_row`")]
pub(super) fn paint_guarded(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    spec: RowSpec,
    layout: Option<&RowLayout>,
    rect: Rect,
    buttons: &mut Vec<ReactButton>,
) -> Vec<LogAction> {
    let m = group[0];
    if let Some(layout) = layout.filter(|_| !is_broken(ui, m)) {
        let had = buttons.len();
        let painted = zalo_redact::catching(AssertUnwindSafe(|| {
            #[cfg(test)]
            panic_seam(m, PANIC_IN_PAINT);
            paint_row(ui, state, conv, group, spec, layout, rect, buttons)
        }));
        if let Ok(actions) = painted {
            return actions;
        }
        mark_broken(ui, m);
        buttons.truncate(had);
    }
    // Over whatever was painted before the panic.
    let p = theme::palette(ui);
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, ui.visuals().panel_fill);
    let line = ui.painter().layout(
        t("msg.cannot_show").to_owned(),
        egui::FontId::proportional(text::CAPTION),
        p.text_secondary,
        rect.width() - 2.0 * space::M,
    );
    let at = rect.center_top() + egui::vec2(-line.size().x / 2.0, space::M);
    ui.painter().galley(at, line, p.text_secondary);
    Vec::new()
}
