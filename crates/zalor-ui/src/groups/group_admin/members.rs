//! The member list: owner, deputies and members with badges, the join requests and the blocked
//! people, and what an owner or deputy may do to each.

use egui::{Id, Pos2, RichText, Ui};
use zalor_model::group_admin::{Action, Manage, Role};
use zalor_model::{AdminCommand, ConvId, State, UserId};

use super::confirm::Confirm;
use super::glyphs;
use super::{Dialog, Out, error_line, pad};
use crate::avatar::{Avatar, Badge};
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::{loading, menu_body, tabs};
use crate::i18n::{t, tf};
use crate::tokens::{size, space};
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
        ui.add_space(space::M);
        let requests = tf("gadmin.tab_requests", &[("n", &pending.to_string())]);
        let blocked = tf("gadmin.tab_blocked", &[("n", &blocked.to_string())]);
        let mut entries = vec![
            (Tab::Members, t("gadmin.tab_members")),
            (Tab::Admins, t("gadmin.tab_admins")),
        ];
        if admin {
            entries.push((Tab::Requests, requests.as_str()));
            entries.push((Tab::Blocked, blocked.as_str()));
        }
        pad(ui, |ui| {
            tabs::show_wrapped(ui, "group-admin-members-tabs", &entries, &mut self.tab);
        });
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
        ui.add_space(space::M);
    }

    fn members_tab(&mut self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        ui.add_space(space::S);
        picker::search_field(ui, &mut self.search, t("gadmin.search_members"));
        ui.add_space(space::S);
        let (mut rows, hidden) = member_rows(state, &self.conv, &self.search);
        if self.tab == Tab::Admins {
            rows.retain(|r| r.role.is_admin());
        }
        if state.composer().members(&self.conv).is_none() {
            loading::show(ui, Some(t("common.loading")));
            return;
        }
        if hidden {
            pad(ui, |ui| {
                ui.label(RichText::new(t("gadmin.members_hidden")).color(p.text_secondary));
            });
        }
        if rows.is_empty() {
            EmptyState::new(t("common.no_matches")).show(ui);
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
        let paint = |ui: &Ui, center: Pos2| {
            Avatar::user(state, &row.user)
                .badge(badge_of(row.role))
                .paint(ui, state, center, size::AVATAR);
        };
        let id = Id::unique(("gadmin-member", row.user.as_str()));
        let mut line = ListRow::new(id, &name).avatar(&paint).passive();
        if let Some(role) = role {
            line = line.subtitle(role);
        }
        line.show_with(ui, |ui| {
            if actions.is_empty() {
                return;
            }
            let more = IconButton::new(icons::DOTS_THREE, t("common.more")).show(ui);
            egui::Popup::menu(&more).show(|ui| {
                ui.set_min_width(200.0);
                menu_body(ui, |ui| {
                    for action in actions {
                        if menu_item(ui, *action, row, &self.conv, out) {
                            ui.close();
                        }
                    }
                });
            });
        });
    }

    fn requests_tab(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        ui.add_space(space::S);
        let Some(info) = state.group_admin().info(&self.conv) else {
            loading::show(ui, Some(t("common.loading")));
            return;
        };
        if info.pending.is_empty() {
            EmptyState::new(t("gadmin.no_requests")).show(ui);
            return;
        }
        for r in &info.pending {
            let name = if r.name.is_empty() {
                state.display_name(&r.user)
            } else {
                r.name.as_str()
            };
            let mut review = |approve| {
                out.admin.push(AdminCommand::Review {
                    conv: self.conv.clone(),
                    users: vec![r.user.clone()],
                    approve,
                });
            };
            person_row(ui, state, "request", &r.user, name, |ui| {
                if Button::secondary(t("gadmin.reject")).show(ui).clicked() {
                    review(false);
                }
                if Button::primary(t("gadmin.approve")).show(ui).clicked() {
                    review(true);
                }
            });
        }
    }

    fn blocked_tab(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        ui.add_space(space::S);
        pad(ui, |ui| {
            ui.label(RichText::new(t("gadmin.blocked_note")).color(p.text_secondary));
        });
        let Some(info) = state.group_admin().info(&self.conv) else {
            loading::show(ui, Some(t("common.loading")));
            return;
        };
        if info.blocked.is_empty() {
            EmptyState::new(t("gadmin.no_blocked")).show(ui);
            return;
        }
        for b in &info.blocked {
            let name = if b.name.is_empty() {
                state.display_name(&b.user)
            } else {
                b.name.as_str()
            };
            person_row(ui, state, "blocked", &b.user, name, |ui| {
                if Button::secondary(t("gadmin.unblock")).show(ui).clicked() {
                    out.admin.push(AdminCommand::Unblock {
                        conv: self.conv.clone(),
                        users: vec![b.user.clone()],
                    });
                }
            });
        }
    }
}

/// A person with buttons on the right (join requests, blocked people); on a narrow sheet the
/// buttons are under the name.
fn person_row(
    ui: &mut Ui,
    state: &State,
    list: &str,
    user: &UserId,
    name: &str,
    buttons: impl FnOnce(&mut Ui),
) {
    let paint = |ui: &Ui, center: Pos2| {
        Avatar::user(state, user).paint(ui, state, center, size::AVATAR);
    };
    ListRow::new(Id::unique(("gadmin-person", list, user.as_str())), name)
        .avatar(&paint)
        .passive()
        .stack_trailing()
        .show_with(ui, buttons);
}

/// One entry of a member's menu. Returns whether it was clicked.
fn menu_item(ui: &mut Ui, action: Manage, row: &MemberRow, conv: &ConvId, out: &mut Out) -> bool {
    let clicked = match action {
        Manage::MakeDeputy => {
            crate::components::menu::entry(ui, crate::icons::USER_PLUS, t("gadmin.make_admin"))
        }
        Manage::RemoveDeputy => {
            crate::components::menu::entry(ui, crate::icons::USER, t("gadmin.remove_admin"))
        }
        Manage::TransferOwner => {
            crate::components::menu::entry(ui, crate::icons::USERS, t("gadmin.transfer"))
        }
        Manage::Remove => {
            crate::components::menu::danger(ui, crate::icons::SIGN_OUT, t("gadmin.remove"))
        }
    }
    .clicked();
    if !clicked {
        // Blocking sits under "Remove": it is the same action with a harder edge.
        if action == Manage::Remove
            && crate::components::menu::danger(ui, glyphs::PROHIBIT, t("gadmin.block")).clicked()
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
