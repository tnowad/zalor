//! The round buttons above "scroll to bottom" that jump to the first unread message, to unread
//! mentions and to new reactions on the account's messages (Zalo Android's chat jump buttons).

use std::collections::HashSet;

use egui::{Align2, Color32, CornerRadius, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::{ConvId, JumpTargets, MsgId};

use crate::i18n::t;
use crate::log_extras::{SCROLL_BUTTON, badge_text};
use crate::theme;

/// What this frame's view tells the buttons.
pub(crate) struct View<'a> {
    pub conv: &'a ConvId,
    pub targets: JumpTargets,
    /// The row under the "new messages" divider, and whether it is above the view.
    pub divider: Option<(u64, bool)>,
    /// Rows on screen.
    pub visible: &'a [u64],
    /// Whether the scroll-to-bottom button takes the lowest place.
    pub above_scroll_button: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Outcome {
    /// The row to jump to.
    pub jump: Option<u64>,
    /// Mentions and reacted messages that just came into view.
    pub seen_mentions: Vec<u64>,
    pub seen_reactions: Vec<MsgId>,
}

#[derive(Default)]
pub(crate) struct JumpButtons {
    conv: Option<ConvId>,
    seen: HashSet<u64>,
}

impl JumpButtons {
    /// Notes what is on screen and returns the targets still to be seen.
    fn update(&mut self, view: &View<'_>, out: &mut Outcome) -> (Option<u64>, Vec<u64>, Vec<u64>) {
        if self.conv.as_ref() != Some(view.conv) {
            self.conv = Some(view.conv.clone());
            self.seen.clear();
        }
        let on_screen: HashSet<u64> = view.visible.iter().copied().collect();
        for uid in &view.targets.mentions {
            if on_screen.contains(uid) && self.seen.insert(*uid) {
                out.seen_mentions.push(*uid);
            }
        }
        for (uid, msg) in &view.targets.reactions {
            // Not remembered: a later reaction to the same message is offered again.
            if on_screen.contains(uid) {
                out.seen_reactions.push(msg.clone());
            }
        }
        if let Some((uid, above)) = view.divider
            && (!above || on_screen.contains(&uid))
        {
            self.seen.insert(uid | DIVIDER_BIT);
        }
        let divider = view
            .divider
            .map(|(uid, _)| uid)
            .filter(|uid| !self.seen.contains(&(uid | DIVIDER_BIT)));
        let mentions = view
            .targets
            .mentions
            .iter()
            .copied()
            .filter(|u| !self.seen.contains(u))
            .collect();
        let reactions = view
            .targets
            .reactions
            .iter()
            .map(|(u, _)| *u)
            .filter(|u| !on_screen.contains(u))
            .collect();
        (divider, mentions, reactions)
    }

    pub(crate) fn show(&mut self, ui: &Ui, area: Rect, view: &View<'_>) -> Outcome {
        let mut out = Outcome::default();
        let (divider, mentions, reactions) = self.update(view, &mut out);
        let mut slot = u8::from(view.above_scroll_button);
        let mut draw = |id: &str, glyph: &str, hint: &str, targets: &[u64], count: usize| {
            let Some(&first) = targets.first() else {
                return;
            };
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            if button(ui, area, f32::from(slot), id, glyph, hint, count) {
                out.jump = Some(first);
            }
            slot += 1;
        };
        draw(
            "zalor-jump-unread",
            crate::icons::CARET_DOUBLE_UP,
            t("chat.jump_unread"),
            divider.as_slice(),
            0,
        );
        draw(
            "zalor-jump-mention",
            "@",
            t("chat.jump_mention"),
            &mentions,
            mentions.len(),
        );
        draw(
            "zalor-jump-reaction",
            "\u{2764}",
            t("chat.jump_reaction"),
            &reactions,
            reactions.len(),
        );
        out
    }
}

/// Keeps the divider's own "reached" note apart from a mention in the same row.
const DIVIDER_BIT: u64 = 1 << 63;
const GAP: f32 = 12.0;

fn button(ui: &Ui, area: Rect, slot: f32, id: &str, glyph: &str, hint: &str, count: u32) -> bool {
    let p = theme::palette(ui);
    let center = Pos2::new(
        area.max.x - 16.0 - SCROLL_BUTTON / 2.0,
        area.max.y - 16.0 - SCROLL_BUTTON / 2.0 - slot * (SCROLL_BUTTON + GAP),
    );
    let rect = Rect::from_center_size(center, vec2(SCROLL_BUTTON, SCROLL_BUTTON));
    let response = ui
        .interact(rect, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let painter = ui.painter();
    let radius = SCROLL_BUTTON / 2.0;
    painter.circle_filled(center + vec2(0.0, 1.0), radius, p.bubble_shadow);
    let fill = if response.hovered() {
        p.row_hover
    } else {
        p.surface
    };
    painter.circle_filled(center, radius, fill);
    painter.circle_stroke(center, radius, egui::Stroke::new(1.0, p.divider));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        theme::regular(20.0),
        p.primary,
    );
    if count > 0 {
        let galley =
            painter.layout_no_wrap(badge_text(count), theme::semibold(11.0), Color32::WHITE);
        let size = vec2((galley.size().x + 10.0).max(18.0), 18.0);
        let badge = Rect::from_center_size(Pos2::new(rect.min.x + 4.0, rect.min.y + 2.0), size);
        painter.rect_filled(badge, CornerRadius::from(9.0), p.badge);
        painter.galley(
            badge.center() - galley.size() / 2.0,
            galley,
            Color32::PLACEHOLDER,
        );
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_offered_until_it_has_been_on_screen() {
        let conv = ConvId::new("g");
        let targets = JumpTargets {
            mentions: vec![1, 2],
            reactions: vec![(3, MsgId::new("m3"))],
        };
        let mut buttons = JumpButtons::default();
        let view = |visible: &'static [u64]| View {
            conv: &conv,
            targets: targets.clone(),
            divider: Some((1, true)),
            visible,
            above_scroll_button: false,
        };
        let mut out = Outcome::default();
        assert_eq!(
            buttons.update(&view(&[9]), &mut out),
            (Some(1), vec![1, 2], vec![3])
        );
        assert!(out.seen_mentions.is_empty());
        assert_eq!(
            buttons.update(&view(&[1, 3]), &mut out),
            (None, vec![2], vec![])
        );
        assert_eq!(out.seen_mentions, [1]);
        assert_eq!(out.seen_reactions, [MsgId::new("m3")]);
        // Scrolled away again: the mention and the divider stay reached.
        assert_eq!(
            buttons.update(&view(&[9]), &mut out),
            (None, vec![2], vec![3])
        );
    }
}
