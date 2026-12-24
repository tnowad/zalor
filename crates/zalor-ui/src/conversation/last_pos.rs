//! "Pick up where you left off" (PC `ChatBoxLastPosition`, `conv_nav.enable_jump_last_pos`):
//! leaving a conversation scrolled more than two screens up remembers the place; opening it again
//! shows the newest messages and, for a while, a button that goes back there.

use crate::tokens::size;
use std::collections::HashMap;

use egui::{Align2, CornerRadius, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::ConvId;

use crate::i18n::t;
use crate::log_geometry::{Anchor, Geometry};
use crate::{input_mode, theme};

/// How long a place is remembered (`jump_last_pos_keep_for`, 9e5 ms).
pub(crate) const KEEP_SECS: f64 = 900.0;
/// How long the button shows after reopening (`jump_last_pos_hide_after`, 15e3 ms).
pub(crate) const HIDE_SECS: f64 = 15.0;
const HEIGHT: f32 = 32.0;

/// Whether a view `from_bottom` points above the newest message is worth remembering
/// (`shouldShowLastPosEntryPoint`).
pub(crate) fn is_far(from_bottom: f32, viewport_height: f32) -> bool {
    from_bottom > 2.0 * viewport_height
}

struct Saved {
    anchor: Anchor,
    left_at: f64,
    /// When the conversation was opened again and the button first showed.
    shown_at: Option<f64>,
}

#[derive(Default)]
pub(crate) struct LastPos {
    saved: HashMap<ConvId, Saved>,
}

impl LastPos {
    /// Remembers where the view of `conv` was when it was left.
    pub(crate) fn leave(&mut self, conv: ConvId, anchor: Anchor, now: f64) {
        self.saved.insert(
            conv,
            Saved {
                anchor,
                left_at: now,
                shown_at: None,
            },
        );
    }

    pub(crate) fn forget(&mut self, conv: &ConvId) {
        self.saved.remove(conv);
    }

    /// Whether to show the button for `conv`; the first such frame starts its time out. A place
    /// that is too old, or whose button has had its time, is dropped.
    pub(crate) fn offer(&mut self, conv: &ConvId, now: f64) -> bool {
        let Some(s) = self.saved.get_mut(conv) else {
            return false;
        };
        let expired = s
            .shown_at
            .map_or(now - s.left_at > KEEP_SECS, |at| now - at > HIDE_SECS);
        if expired {
            self.saved.remove(conv);
            return false;
        }
        s.shown_at.get_or_insert(now);
        true
    }

    /// The scroll offset of the remembered place, which is forgotten. `None` when its message is
    /// no longer in the window.
    pub(crate) fn take_offset(
        &mut self,
        conv: &ConvId,
        geometry: &Geometry,
        uids: &[u64],
    ) -> Option<f32> {
        let a = self.saved.remove(conv)?.anchor;
        let row = uids.iter().position(|u| *u == a.uid)?;
        Some((geometry.top(row) + a.delta).max(0.0))
    }
}

/// The button, centred at the top of `area`. Returns whether it was clicked.
pub(crate) fn button(ui: &Ui, area: Rect) -> bool {
    let p = theme::palette(ui);
    let galley = ui.painter().layout_no_wrap(
        format!("{} {}", crate::icons::CARET_DOUBLE_UP, t("chat.last_pos")),
        theme::regular(size::ICON_SMALL),
        p.primary,
    );
    let rect = Rect::from_center_size(
        Pos2::new(area.center().x, area.min.y + 8.0 + HEIGHT / 2.0),
        vec2(galley.size().x + 28.0, HEIGHT),
    );
    let hit = Rect::from_center_size(
        rect.center(),
        vec2(rect.width(), input_mode::target(ui.ctx(), HEIGHT)),
    );
    let response = ui
        .interact(hit, ui.scope_id().with("zalor-last-pos"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("chat.last_pos")));
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::from(HEIGHT / 2.0),
        if response.hovered() {
            p.row_hover
        } else {
            p.surface
        },
        egui::Stroke::new(1.0, p.divider),
        egui::StrokeKind::Inside,
    );
    let at = Align2::CENTER_CENTER.align_size_within_rect(galley.size(), rect);
    painter.galley(at.min, galley, p.primary);
    crate::components::focus_ring(ui, &response, rect, u8::MAX, p.primary);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor() -> Anchor {
        Anchor {
            uid: 7,
            top: 0.0,
            delta: 3.0,
        }
    }

    #[test]
    fn only_a_view_two_screens_up_is_remembered() {
        assert!(!is_far(1000.0, 600.0));
        assert!(is_far(1201.0, 600.0));
    }

    #[test]
    fn the_offer_ends_after_a_while() {
        let conv = ConvId::new("c");
        let mut l = LastPos::default();
        assert!(!l.offer(&conv, 0.0));
        l.leave(conv.clone(), anchor(), 10.0);
        assert!(l.offer(&conv, 500.0));
        assert!(l.offer(&conv, 500.0 + HIDE_SECS));
        assert!(!l.offer(&conv, 501.0 + HIDE_SECS));
        l.leave(conv.clone(), anchor(), 0.0);
        assert!(!l.offer(&conv, KEEP_SECS + 1.0));
    }
}
