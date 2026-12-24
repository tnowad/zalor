//! The "Add members" dialog of a group: pick friends who are not in it yet.

use egui::{Align, Context, Layout, RichText, Ui, vec2};
use zalor_model::{ConvId, State, UserId};

use crate::group_invite::PhoneFind;
use crate::i18n::{t, tf};
use crate::picker::{self, PickAvatar, PickRow};
use crate::{modal, theme};

/// The dialog's state while it is open.
pub struct AddMemberDialog {
    conv: ConvId,
    search: String,
    picked: Vec<String>,
    phones: PhoneFind,
}

/// The people the dialog offers for group `conv`: friends and recent chats
/// ([`crate::new_group::candidates`]) that are not members yet, narrowed by `search`. Everyone
/// is offered while the member list is not loaded.
pub fn candidates(state: &State, conv: &ConvId, search: &str) -> Vec<PickRow> {
    let members = state.composer().members(conv);
    crate::new_group::candidates(state, search)
        .into_iter()
        .filter(|(id, _)| !members.is_some_and(|m| m.members.contains(id)))
        .map(|(id, name)| PickRow {
            key: id.as_str().to_owned(),
            name,
            avatar: PickAvatar::User(id),
            detail: String::new(),
        })
        .collect()
}

impl AddMemberDialog {
    pub fn new(conv: ConvId) -> Self {
        Self {
            conv,
            search: String::new(),
            picked: Vec::new(),
            phones: PhoneFind::default(),
        }
    }

    pub fn is_for(&self, conv: &ConvId) -> bool {
        &self.conv == conv
    }

    /// The people picked so far.
    pub fn picked(&self) -> Vec<UserId> {
        self.picked.iter().map(UserId::new).collect()
    }

    /// Phone numbers to look up.
    pub fn take_lookup(&mut self) -> Option<Vec<String>> {
        self.phones.take()
    }

    /// Shows the dialog. Returns the people to add when Add was clicked, and whether the dialog
    /// is done.
    pub fn show(&mut self, ctx: &Context, state: &State) -> (Option<Vec<UserId>>, bool) {
        let (add, closed) = modal::show(
            ctx,
            "zalor-add-members",
            t("info.add_members"),
            420.0,
            true,
            |ui| self.body(ui, state),
        );
        if add {
            (Some(self.picked()), true)
        } else {
            (None, closed)
        }
    }

    fn body(&mut self, ui: &mut Ui, state: &State) -> bool {
        let p = theme::palette(ui);
        let mut add = false;
        ui.add_space(12.0);
        picker::search_field(ui, &mut self.search, t("chat.add_members_search"));
        if let Some(found) = self.phones.answer(state) {
            let members = state.composer().members(&self.conv);
            for (id, _) in found {
                if !members.is_some_and(|m| m.members.contains(&id))
                    && !self.picked.iter().any(|p| p == id.as_str())
                {
                    self.picked.push(id.as_str().to_owned());
                }
            }
            self.search.clear();
        }
        self.phones.ui(ui, &self.search);
        ui.add_space(6.0);
        ui.separator();
        let rows = candidates(state, &self.conv, &self.search);
        picker::list(
            ui,
            state,
            &rows,
            &mut self.picked,
            "zalor-add-members-list",
            320.0,
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 44.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(16.0);
                let button = egui::Button::new(RichText::new(t("common.add")).color(p.on_primary))
                    .fill(p.primary);
                if ui.add_enabled(!self.picked.is_empty(), button).clicked() {
                    add = true;
                }
                ui.label(
                    RichText::new(tf(
                        "newgroup.selected",
                        &[("n", &self.picked.len().to_string())],
                    ))
                    .color(p.text_secondary),
                );
            },
        );
        add
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{
        Account, ClientEvent, Command, Conversation, ConversationKind, GroupMembers, Profile,
        Timestamp,
    };

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut a = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "An",
        );
        a.last_activity = Timestamp(5);
        let g = Conversation::new(
            ConvId::new("g:9"),
            ConversationKind::Group { member_count: 2 },
            "Nhóm",
        );
        s.apply(ClientEvent::ConversationsLoaded(vec![a, g]));
        s.apply(ClientEvent::ProfilesLoaded(vec![
            Profile {
                user_id: UserId::new("2"),
                display_name: "Bình".into(),
                avatar_url: None,
            },
            Profile {
                user_id: UserId::new("3"),
                display_name: "Chi".into(),
                avatar_url: None,
            },
        ]));
        s
    }

    #[test]
    fn members_are_not_offered_again() {
        let mut s = state();
        let g = ConvId::new("g:9");
        let all: Vec<String> = candidates(&s, &g, "").into_iter().map(|r| r.name).collect();
        assert_eq!(all, ["An", "Bình", "Chi"]);
        s.apply(ClientEvent::GroupMembersLoaded {
            conv: g.clone(),
            members: GroupMembers {
                members: vec![UserId::new("me"), UserId::new("1")],
                admins: vec![],
                owner: None,
            },
            profiles: vec![],
        });
        let rest: Vec<String> = candidates(&s, &g, "").into_iter().map(|r| r.name).collect();
        assert_eq!(rest, ["Bình", "Chi"]);
        let found = candidates(&s, &g, "binh");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "2");
    }

    #[test]
    fn the_flow_ends_in_one_command_and_a_new_member() {
        let mut s = state();
        let g = ConvId::new("g:9");
        let mut d = AddMemberDialog::new(g.clone());
        picker::toggle(&mut d.picked, "2");
        picker::toggle(&mut d.picked, "3");
        assert_eq!(d.picked(), vec![UserId::new("2"), UserId::new("3")]);
        let cmd = s.add_members(&g, &d.picked()).unwrap();
        assert_eq!(
            cmd,
            Command::AddMembers {
                conv: g.clone(),
                users: vec![UserId::new("2"), UserId::new("3")],
            }
        );
        s.apply(ClientEvent::MembersAdded {
            conv: g.clone(),
            added: vec![UserId::new("2"), UserId::new("3")],
            refused: vec![],
        });
        assert!(matches!(
            s.conversation(&g).unwrap().kind,
            ConversationKind::Group { member_count: 4 }
        ));
    }
}
