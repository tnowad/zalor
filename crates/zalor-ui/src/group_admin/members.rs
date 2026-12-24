//! The member list: owner, deputies and members with badges, the join requests and the blocked
//! people, and what an owner or deputy may do to each.

use egui::{Align, Align2, Layout, Pos2, RichText, Sense, Ui, vec2};
use zalor_model::group_admin::{Action, Manage, Role};
use zalor_model::{AdminCommand, ConvId, State, UserId};

use super::confirm::Confirm;
use super::glyphs;
use super::{Dialog, Out, error_line};
use crate::avatar::{Avatar, Badge};
use crate::i18n::{t, tf};
use crate::{icons, modal, picker, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Members,
    /// The owner and deputies.
    Admins,
    Requests,
    Blocked,
}

pub struct MembersDialog {
    pub conv: ConvId,
    pub tab: Tab,
    search: String,
}

/// One row of the member list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRow {
    pub user: UserId,
    pub role: Role,
}

/// The rows of the member tab: the owner, then deputies, then members (each in roster order),
/// narrowed by `search` (a case-insensitive part of the name). When members may not see the
/// whole list (`lock_view_member`) and the account is one, only the admins and the account are
/// listed; the second value says so.
pub fn member_rows(state: &State, conv: &ConvId, search: &str) -> (Vec<MemberRow>, bool) {
    let Some(roster) = state.composer().members(conv) else {
        return (Vec::new(), false);
    };
    let me = state.account().map(|a| a.user_id.clone());
    let hidden = !state.may(conv, Action::ViewMembers);
    let needle = search.trim().to_lowercase();
    let mut rows: Vec<MemberRow> = roster
        .members
        .iter()
        .chain(roster.owner.iter().filter(|o| !roster.members.contains(o)))
        .map(|u| MemberRow {
            user: u.clone(),
            role: state.role_of(conv, u),
        })
        .filter(|r| !hidden || r.role.is_admin() || me.as_ref() == Some(&r.user))
        .filter(|r| {
            needle.is_empty() || state.display_name(&r.user).to_lowercase().contains(&needle)
        })
        .collect();
    // Stable: roster order inside a role.
    rows.sort_by_key(|r| r.role);
    (rows, hidden)
}

/// The badge an avatar of `role` wears.
pub fn badge_of(role: Role) -> Option<Badge> {
    match role {
        Role::Owner => Some(Badge::Owner),
        Role::Deputy => Some(Badge::Deputy),
        Role::Member => None,
    }
}

/// What the account may do to `target`, in menu order.
pub fn menu_actions(me: Role, target: Role) -> Vec<Manage> {
    [
        Manage::MakeDeputy,
        Manage::RemoveDeputy,
        Manage::TransferOwner,
        Manage::Remove,
    ]
    .into_iter()
    .filter(|m| me.may_manage(*m, target))
    .collect()
}

impl MembersDialog {
    pub fn new(conv: ConvId, tab: Tab) -> Self {
        Self {
            conv,
            tab,
            search: String::new(),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show(
            ctx,
            "group-admin-members",
            t("gadmin.members_title"),
            460.0,
            true,
            |ui| {
                self.body(ui, state, error, &mut out);
            },
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, error: Option<&str>, out: &mut Out) {
        let info = state.group_admin().info(&self.conv);
        let pending = info.map_or(0, |i| i.pending.len());
        let blocked = info.map_or(0, |i| i.blocked.len());
        let admin = state.may(&self.conv, Action::Manage);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.selectable_value(&mut self.tab, Tab::Members, t("gadmin.tab_members"));
            ui.selectable_value(&mut self.tab, Tab::Admins, t("gadmin.tab_admins"));
            if admin {
                let label = tf("gadmin.tab_requests", &[("n", &pending.to_string())]);
                ui.selectable_value(&mut self.tab, Tab::Requests, label);
                let label = tf("gadmin.tab_blocked", &[("n", &blocked.to_string())]);
                ui.selectable_value(&mut self.tab, Tab::Blocked, label);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        error_line(ui, error);
        let tab = match self.tab {
            Tab::Admins => Tab::Admins,
            tab if admin => tab,
            _ => Tab::Members,
        };
        match tab {
            Tab::Members | Tab::Admins => self.members_tab(ui, state, out),
            Tab::Requests => self.requests_tab(ui, state, out),
            Tab::Blocked => self.blocked_tab(ui, state, out),
        }
        ui.add_space(8.0);
    }

    fn members_tab(&mut self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        ui.add_space(6.0);
        picker::search_field(ui, &mut self.search, t("gadmin.search_members"));
        ui.add_space(6.0);
        let (mut rows, hidden) = member_rows(state, &self.conv, &self.search);
        if self.tab == Tab::Admins {
            rows.retain(|r| r.role.is_admin());
        }
        if state.composer().members(&self.conv).is_none() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.weak(t("common.loading")));
            return;
        }
        if hidden {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(RichText::new(t("gadmin.members_hidden")).color(p.text_secondary));
            });
        }
        if rows.is_empty() {
            ui.vertical_centered(|ui| ui.weak(t("common.no_matches")));
            return;
        }
        let me = state.my_role(&self.conv);
        let me_id = state.account().map(|a| a.user_id.clone());
        for row in rows {
            let is_me = me_id.as_ref() == Some(&row.user);
            let actions = if is_me {
                Vec::new()
            } else {
                menu_actions(me, row.role)
            };
            self.member_row(ui, state, &row, is_me, &actions, out);
        }
    }

    fn member_row(
        &self,
        ui: &mut Ui,
        state: &State,
        row: &MemberRow,
        is_me: bool,
        actions: &[Manage],
        out: &mut Out,
    ) {
        let p = theme::palette(ui);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, p.row_hover);
        }
        let center = Pos2::new(rect.min.x + 16.0 + 18.0, rect.center().y);
        Avatar::user(state, &row.user)
            .badge(badge_of(row.role))
            .paint(ui, state, center, 36.0);
        let name = state.display_name(&row.user);
        let name = if is_me {
            format!("{name} ({})", t("gadmin.you"))
        } else {
            name.to_owned()
        };
        let role = match row.role {
            Role::Owner => Some(t("gadmin.role_owner")),
            Role::Deputy => Some(t("gadmin.role_admin")),
            Role::Member => None,
        };
        let text_x = rect.min.x + 64.0;
        let name_y = if role.is_some() {
            rect.center().y - 8.0
        } else {
            rect.center().y
        };
        crate::emoji_art::text(
            ui.painter(),
            Pos2::new(text_x, name_y),
            Align2::LEFT_CENTER,
            &name,
            theme::regular(14.0),
            p.text,
        );
        if let Some(role) = role {
            ui.painter().text(
                Pos2::new(text_x, rect.center().y + 9.0),
                Align2::LEFT_CENTER,
                role,
                theme::regular(12.0),
                p.text_secondary,
            );
        }
        if actions.is_empty() {
            return;
        }
        let button = egui::Rect::from_center_size(
            Pos2::new(rect.max.x - 28.0, rect.center().y),
            vec2(32.0, 32.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        let more = crate::widgets::icon_button(
            &mut child,
            icons::DOTS_THREE,
            32.0,
            t("common.more"),
            true,
            false,
        );
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(200.0);
            for action in actions {
                if menu_item(ui, *action, row, &self.conv, out) {
                    ui.close();
                }
            }
        });
    }

    fn requests_tab(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        ui.add_space(6.0);
        let Some(info) = state.group_admin().info(&self.conv) else {
            ui.vertical_centered(|ui| ui.weak(t("common.loading")));
            return;
        };
        if info.pending.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.weak(t("gadmin.no_requests")));
            return;
        }
        for r in &info.pending {
            let name = if r.name.is_empty() {
                state.display_name(&r.user)
            } else {
                r.name.as_str()
            };
            person_row(ui, state, &r.user, name, |ui| {
                if ui.button(t("gadmin.reject")).clicked() {
                    out.admin.push(AdminCommand::Review {
                        conv: self.conv.clone(),
                        users: vec![r.user.clone()],
                        approve: false,
                    });
                }
                let p = theme::palette(ui);
                let approve =
                    egui::Button::new(RichText::new(t("gadmin.approve")).color(p.on_primary))
                        .fill(p.primary);
                if ui.add(approve).clicked() {
                    out.admin.push(AdminCommand::Review {
                        conv: self.conv.clone(),
                        users: vec![r.user.clone()],
                        approve: true,
                    });
                }
            });
        }
    }

    fn blocked_tab(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.set_max_width(ui.available_width() - 16.0);
            ui.label(RichText::new(t("gadmin.blocked_note")).color(p.text_secondary));
        });
        let Some(info) = state.group_admin().info(&self.conv) else {
            ui.vertical_centered(|ui| ui.weak(t("common.loading")));
            return;
        };
        if info.blocked.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.weak(t("gadmin.no_blocked")));
            return;
        }
        for b in &info.blocked {
            let name = if b.name.is_empty() {
                state.display_name(&b.user)
            } else {
                b.name.as_str()
            };
            person_row(ui, state, &b.user, name, |ui| {
                if ui.button(t("gadmin.unblock")).clicked() {
                    out.admin.push(AdminCommand::Unblock {
                        conv: self.conv.clone(),
                        users: vec![b.user.clone()],
                    });
                }
            });
        }
    }
}

/// A person with buttons on the right (join requests, blocked people).
fn person_row(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    name: &str,
    buttons: impl FnOnce(&mut Ui),
) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    let center = Pos2::new(rect.min.x + 34.0, rect.center().y);
    Avatar::user(state, user).paint(ui, state, center, 36.0);
    ui.painter().text(
        Pos2::new(rect.min.x + 64.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        theme::regular(14.0),
        p.text,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 10.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    buttons(&mut child);
}

/// One entry of a member's menu. Returns whether it was clicked.
fn menu_item(ui: &mut Ui, action: Manage, row: &MemberRow, conv: &ConvId, out: &mut Out) -> bool {
    let red = theme::palette(ui).error;
    let (label, color) = match action {
        Manage::MakeDeputy => (t("gadmin.make_admin"), None),
        Manage::RemoveDeputy => (t("gadmin.remove_admin"), None),
        Manage::TransferOwner => (t("gadmin.transfer"), None),
        Manage::Remove => (t("gadmin.remove"), Some(red)),
    };
    let text = RichText::new(label);
    let text = color.map_or(text.clone(), |c| text.color(c));
    if !ui.button(text).clicked() {
        // Blocking sits under "Remove": it is the same action with a harder edge.
        if action == Manage::Remove
            && ui
                .button(
                    RichText::new(format!("{} {}", glyphs::PROHIBIT, t("gadmin.block"))).color(red),
                )
                .clicked()
        {
            out.open = Some(Dialog::Confirm(Confirm::Block {
                conv: conv.clone(),
                user: row.user.clone(),
            }));
            return true;
        }
        return false;
    }
    match action {
        Manage::MakeDeputy => out.admin.push(AdminCommand::SetDeputy {
            conv: conv.clone(),
            user: row.user.clone(),
            deputy: true,
        }),
        Manage::RemoveDeputy => {
            out.open = Some(Dialog::Confirm(Confirm::Demote {
                conv: conv.clone(),
                user: row.user.clone(),
            }));
        }
        Manage::TransferOwner => {
            out.open = Some(Dialog::Confirm(Confirm::Transfer {
                conv: conv.clone(),
                user: row.user.clone(),
            }));
        }
        Manage::Remove => {
            out.open = Some(Dialog::Confirm(Confirm::Remove {
                conv: conv.clone(),
                user: row.user.clone(),
            }));
        }
    }
    true
}
