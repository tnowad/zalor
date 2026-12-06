//! The rows of the info panel that open the group dialogs.

use egui::{Align2, Color32, FontId, Pos2, Sense, Ui, vec2};
use zalor_model::group_admin::{Action, Role};
use zalor_model::{ConvId, State};

use super::glyphs;
use super::storage::Tab;
use super::{Request, request};
use crate::i18n::{t, tf};
use crate::{icons, theme};

const ROW: f32 = 38.0;

/// One clickable row: an icon, a label and an optional note on the right.
fn row(ui: &mut Ui, icon: &str, label: &str, note: Option<&str>, tint: Option<Color32>) -> bool {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.row_hover);
    }
    let color = tint.unwrap_or(p.text);
    ui.painter().text(
        Pos2::new(rect.min.x + 26.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(18.0),
        tint.unwrap_or(p.text_secondary),
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::regular(14.0),
        color,
    );
    if let Some(note) = note {
        ui.painter().text(
            Pos2::new(rect.max.x - 16.0, rect.center().y),
            Align2::RIGHT_CENTER,
            note,
            theme::regular(13.0),
            p.text_secondary,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The group-management rows: members, settings, link, join by link, leave and (for the owner)
/// disband. Clicks go to [`request`].
pub fn rows(ui: &mut Ui, state: &State, conv: &ConvId) {
    let role = state.my_role(conv);
    let members = match state.conversation(conv).map(|c| c.kind.clone()) {
        Some(zalor_model::ConversationKind::Group { member_count }) => Some(member_count),
        _ => None,
    };
    let pending = state
        .group_admin()
        .info(conv)
        .map_or(0, |i| i.pending.len());
    let ctx = ui.ctx().clone();
    let count = members.map(|n| n.to_string());
    if row(
        ui,
        icons::USERS,
        t("gadmin.row_members"),
        count.as_deref(),
        None,
    ) {
        request(&ctx, Request::Members(conv.clone()));
    }
    if role.may(Action::Manage, &state.group_settings(conv)) && pending > 0 {
        let note = tf("gadmin.requests_n", &[("n", &pending.to_string())]);
        if row(
            ui,
            icons::USER_PLUS,
            t("gadmin.row_requests"),
            Some(&note),
            None,
        ) {
            request(&ctx, Request::Requests(conv.clone()));
        }
    }
    if row(ui, icons::GEAR_SIX, t("gadmin.row_settings"), None, None) {
        request(&ctx, Request::Settings(conv.clone()));
    }
    if row(ui, icons::LINK, t("gadmin.row_link"), None, None) {
        request(&ctx, Request::Link(conv.clone()));
    }
    if row(
        ui,
        icons::ARROW_SQUARE_OUT,
        t("gadmin.row_join"),
        None,
        None,
    ) {
        request(&ctx, Request::JoinLink(None));
    }
    let red = theme::palette(ui).error;
    if row(ui, icons::SIGN_OUT, t("gadmin.row_leave"), None, Some(red)) {
        request(&ctx, Request::Leave(conv.clone()));
    }
    if role == Role::Owner && row(ui, glyphs::TRASH, t("gadmin.row_disband"), None, Some(red)) {
        request(&ctx, Request::Disband(conv.clone()));
    }
}

/// A "View all" link under an info-panel section of shared items: opens the storage view.
pub fn storage_link(ui: &mut Ui, conv: &ConvId, tab: Tab) {
    ui.add_space(4.0);
    ui.vertical_centered(|ui| {
        if ui
            .link(t("gadmin.view_all"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            request(&ui.ctx().clone(), Request::Storage(conv.clone(), tab));
        }
    });
}
