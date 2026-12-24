//! The rows of the info panel that open the group dialogs.

use egui::{Color32, Id, Ui};
use zalor_model::group_admin::{Action, Role};
use zalor_model::{ConvId, State};

use super::glyphs;
use super::storage::Tab;
use super::{Request, pad, request};
use crate::components::button::Button;
use crate::components::list_row::ListRow;
use crate::group_invite as invite;
use crate::i18n::{t, tf};
use crate::tokens::space;
use crate::{icons, theme};

/// One clickable row: an icon, a label and an optional note on the right.
fn row(ui: &mut Ui, icon: &str, label: &str, note: Option<&str>, tint: Option<Color32>) -> bool {
    ListRow::new(Id::unique(("gadmin-row", label)), label)
        .icon(icon)
        .note(note)
        .tint(tint)
        .show(ui)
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

/// A "View all" button under an info-panel section of shared items, the width of the section,
/// that opens the storage view.
pub fn storage_link(ui: &mut Ui, conv: &ConvId, tab: Tab) {
    ui.add_space(space::M);
    let clicked = pad(ui, |ui| {
        ui.push_id(tab.label(), |ui| {
            Button::secondary(t("gadmin.view_all"))
                .full_width()
                .show(ui)
                .clicked()
        })
        .inner
    });
    if clicked {
        request(&ui.ctx().clone(), Request::Storage(conv.clone(), tab));
    }
}
