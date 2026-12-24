//! The rows of the info panel that open the group dialogs.

use egui::{Align2, Color32, FontId, Pos2, Sense, Ui, vec2};
use zalor_model::group_admin::{Action, Role};
use zalor_model::{ConvId, State};

use super::glyphs;
use super::storage::Tab;
use super::{Request, request};
use crate::group_invite as invite;
use crate::i18n::{t, tf};
use crate::{icons, theme};

const ROW: f32 = 48.0;

/// One clickable row: an icon, a label and an optional note on the right.
fn row(ui: &mut Ui, icon: &str, label: &str, note: Option<&str>, tint: Option<Color32>) -> bool {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.row_hover);
    }
    let color = tint.unwrap_or(p.text);
    ui.painter().text(
        Pos2::new(rect.min.x + 29.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(24.0),
        tint.unwrap_or(p.text),
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 49.0, rect.center().y),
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
    if role.is_admin()
        && state.is_community(conv)
        && row(ui, icons::USERS, t("gadmin.analyzer"), None, None)
    {
        request(&ctx, Request::Analyzer(conv.clone()));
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
    if row(ui, icons::USERS, t("ginvite.copy_group"), None, None) {
        invite::request(&ctx, invite::Request::CopyGroup(conv.clone()));
    }
    let red = theme::palette(ui).error;
    if row(ui, icons::SIGN_OUT, t("gadmin.row_leave"), None, Some(red)) {
        request(&ctx, Request::Leave(conv.clone()));
    }
    if role == Role::Owner && row(ui, glyphs::TRASH, t("gadmin.row_disband"), None, Some(red)) {
        request(&ctx, Request::Disband(conv.clone()));
    }
}

/// A "View all" button under an info-panel section of shared items: a full-width grey 32 px
/// button with dark semibold text that opens the storage view.
pub fn storage_link(ui: &mut Ui, conv: &ConvId, tab: Tab) {
    let p = theme::palette(ui);
    ui.add_space(8.0);
    let width = (ui.available_width() - 32.0).max(0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let button = egui::Rect::from_center_size(rect.center(), vec2(width, 32.0));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(
        button,
        egui::CornerRadius::same(4),
        if response.hovered() {
            p.input_bg.lerp_to_gamma(p.text, 0.06)
        } else {
            p.input_bg
        },
    );
    ui.painter().text(
        button.center(),
        Align2::CENTER_CENTER,
        t("gadmin.view_all"),
        theme::semibold(14.0),
        p.text,
    );
    if response.clicked() {
        request(&ui.ctx().clone(), Request::Storage(conv.clone(), tab));
    }
}
