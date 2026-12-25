//! The "Create group" dialog, opened from the chat list header (docs/re/group-create.md §5), as
//! in Zalo PC:
//!
//! - a photo picker;
//! - the name ("Enter group name...", at most 50 characters, no `` ` ~ ! @ # % * ^ $ ``);
//! - a search over friends and recent chats;
//! - the picked people as removable chips;
//! - Create, enabled from 2 picked people (3 with the account).
//!
//! An empty name lets the client name the group after its members.

use crate::i18n::{t, tf};
use crate::tokens::radius;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{Context, RichText, Ui};
use zalor_model::group_create::MAX_NAME_CHARS;
use zalor_model::text::matches_search;
use zalor_model::{ConvId, ConversationKind, NewGroup, State, UserId};

use crate::attach::pick::{self, PickKind};
use crate::components::dialog::Footer;
use crate::components::icon_button::IconButton;
use crate::components::text_field::TextField;
use crate::components::touch_rows;
use crate::group_admin::pad;
use crate::group_invite::PhoneFind;
use crate::picker::{self, PickAvatar, PickRow};
use crate::tokens::{size, space, text};
use crate::{icons, modal, theme};

/// The dialog's state while it is open.
#[derive(Default)]
pub struct NewGroupDialog {
    name: String,
    search: String,
    picked: Vec<(UserId, String)>,
    photo: Option<PathBuf>,
    pick: Option<Receiver<Vec<PathBuf>>>,
    error: Option<String>,
    phones: PhoneFind,
    /// "Copy group": whose members to pick, until the list has loaded.
    copy_of: Option<ConvId>,
}

/// People to offer: recent 1-1 chats first (newest first), then the other known profiles.
pub(crate) fn candidates(state: &State, search: &str) -> Vec<(UserId, String)> {
    let me = state.account().map(|a| a.user_id.clone());
    let mut out: Vec<(UserId, String)> = Vec::new();
    let mut recent: Vec<_> = state
        .conversations()
        .filter(|c| !state.is_hidden(&c.id))
        .filter_map(|c| match &c.kind {
            ConversationKind::Direct { peer } if c.special == zalor_model::SpecialChat::None => {
                Some((c.last_activity, peer.clone(), c.name.clone()))
            }
            _ => None,
        })
        .collect();
    recent.sort_by_key(|r| std::cmp::Reverse(r.0));
    for (_, peer, name) in recent {
        out.push((peer, name));
    }
    let mut known: Vec<_> = state
        .profiles()
        .map(|p| (p.user_id.clone(), p.display_name.clone()))
        .collect();
    known.sort_by(|a, b| a.1.cmp(&b.1));
    out.extend(known);
    let mut seen = std::collections::HashSet::new();
    out.retain(|(id, name)| {
        Some(id) != me.as_ref()
            && !name.is_empty()
            && seen.insert(id.clone())
            && (search.trim().is_empty() || matches_search(name, search))
    });
    out
}

impl NewGroupDialog {
    /// The dialog for a copy of group `conv`.
    pub fn copy_of(conv: ConvId) -> Self {
        Self {
            copy_of: Some(conv),
            ..Self::default()
        }
    }

    /// The dialog with `user` picked already.
    pub fn with_member(user: UserId, name: String) -> Self {
        Self {
            picked: vec![(user, name)],
            ..Self::default()
        }
    }

    /// Phone numbers to look up.
    pub fn take_lookup(&mut self) -> Option<Vec<String>> {
        self.phones.take()
    }

    /// Picks the copied group's members once they are known.
    fn seed(&mut self, state: &State) {
        let Some(members) = self
            .copy_of
            .as_ref()
            .and_then(|c| state.composer().members(c))
        else {
            return;
        };
        let me = state.account().map(|a| &a.user_id);
        let names = candidates(state, "");
        for id in &members.members {
            if Some(id) == me || self.picked.iter().any(|(p, _)| p == id) {
                continue;
            }
            let name = names
                .iter()
                .find(|(n, _)| n == id)
                .map_or_else(|| id.to_string(), |(_, n)| n.clone());
            self.picked.push((id.clone(), name));
        }
        self.copy_of = None;
    }

    /// The request the dialog makes now.
    fn request(&self) -> NewGroup {
        NewGroup {
            name: self.name.trim().to_owned(),
            members: self.picked.iter().map(|(id, _)| id.clone()).collect(),
            member_names: self.picked.iter().map(|(_, n)| n.clone()).collect(),
            avatar: None,
        }
    }

    fn toggle(&mut self, id: &UserId, name: &str) {
        if let Some(at) = self.picked.iter().position(|(p, _)| p == id) {
            self.picked.remove(at);
        } else {
            self.picked.push((id.clone(), name.to_owned()));
        }
    }

    /// Shows the dialog. Returns `(group, closed)`: the group to create when Create was
    /// clicked, and whether the dialog is done.
    pub fn show(&mut self, ctx: &Context, state: &State) -> (Option<NewGroup>, bool) {
        if let Some(rx) = &self.pick
            && let Ok(paths) = rx.try_recv()
        {
            self.pick = None;
            if let Some(path) = paths.into_iter().next() {
                self.photo = Some(path);
            }
        }
        self.seed(state);
        let (create, closed) = modal::show_form(
            ctx,
            "zalor-new-group",
            t("chats.create_group"),
            420.0,
            true,
            self,
            |ui, this| this.body(ui, state),
            |ui, this| this.footer(ui),
        );
        if !create {
            return (None, closed);
        }
        let mut group = self.request();
        if let Some(path) = &self.photo {
            match std::fs::read(path) {
                Ok(bytes) => group.avatar = Some(bytes),
                Err(e) => {
                    self.error = Some(tf("newgroup.err_photo", &[("e", &e.to_string())]));
                    return (None, false);
                }
            }
        }
        (Some(group), true)
    }

    fn body(&mut self, ui: &mut Ui, state: &State) {
        ui.add_space(space::L);
        pad(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon, hint) = if self.photo.is_some() {
                    (icons::CHECK, t("newgroup.photo_chosen"))
                } else {
                    (icons::IMAGE, t("newgroup.choose_photo"))
                };
                if IconButton::new(icon, hint)
                    .size(size::AVATAR_SMALL)
                    .enabled(self.pick.is_none())
                    .show(ui)
                    .clicked()
                {
                    self.pick = Some(pick::spawn_dialog(PickKind::Photos));
                }
                TextField::new("zalor-new-group-name", &mut self.name)
                    .submits()
                    .hint(t("newgroup.name_hint"))
                    .char_limit(MAX_NAME_CHARS)
                    .show(ui);
            });
        });
        ui.add_space(space::M);
        pad(ui, |ui| {
            TextField::search("zalor-new-group-search", &mut self.search)
                .hint(t("newgroup.search"))
                .show(ui);
        });
        if let Some(found) = self.phones.answer(state) {
            for (id, name) in found {
                if !self.picked.iter().any(|(p, _)| *p == id) {
                    self.picked.push((id, name));
                }
            }
            self.search.clear();
        }
        self.phones.ui(ui, &self.search);
        self.chips(ui);
        ui.add_space(space::S);
        ui.separator();
        self.people(ui, state);
    }

    fn footer(&self, ui: &mut Ui) -> bool {
        let p = theme::palette(ui);
        ui.separator();
        let problem = self.request().problem();
        if let Some(e) = self
            .error
            .as_deref()
            .or(problem.filter(|_| !self.picked.is_empty()))
            .map(crate::system_line::sentence)
        {
            pad(ui, |ui| {
                let error = RichText::new(e)
                    .font(theme::regular(text::CAPTION))
                    .color(p.text_secondary);
                ui.label(error);
            });
        }
        let note = tf(
            "newgroup.selected",
            &[("n", &self.picked.len().to_string())],
        );
        Footer::new(t("chats.create_group"))
            .without_cancel()
            .note(&note)
            .enabled(problem.is_none())
            .show(ui)
            .is_some()
    }

    /// The picked people, each removable.
    fn chips(&mut self, ui: &mut Ui) {
        if self.picked.is_empty() {
            return;
        }
        let p = theme::palette(ui);
        ui.add_space(space::S);
        let mut remove = None;
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                touch_rows(ui);
                for (id, name) in &self.picked {
                    let chip = ui.add(
                        egui::Button::new(format!("{name}  {}", icons::X))
                            .corner_radius(radius::LARGE)
                            .fill(p.row_selected),
                    );
                    if chip.on_hover_text(t("common.remove")).clicked() {
                        remove = Some(id.clone());
                    }
                }
            });
        });
        if let Some(id) = remove {
            self.picked.retain(|(p, _)| *p != id);
        }
    }

    /// The checklist of the people to pick from.
    fn people(&mut self, ui: &mut Ui, state: &State) {
        let mut rows: Vec<PickRow> = candidates(state, &self.search)
            .into_iter()
            .map(|(id, name)| PickRow {
                key: id.as_str().to_owned(),
                name,
                avatar: PickAvatar::User(id),
                detail: String::new(),
            })
            .collect();
        if self.search.trim().is_empty() {
            picker::suggest_first(state, &mut rows, |r| {
                state.direct_conversation(&UserId::new(&r.key)).cloned()
            });
        }
        let mut picked: Vec<String> = self
            .picked
            .iter()
            .map(|(id, _)| id.as_str().to_owned())
            .collect();
        let height = picker::list_height(ui, 72.0, 300.0);
        if !picker::list(
            ui,
            state,
            &rows,
            &mut picked,
            "zalor-new-group-people",
            height,
        ) {
            return;
        }
        for row in &rows {
            let was = self.picked.iter().any(|(id, _)| id.as_str() == row.key);
            if was != picked.contains(&row.key) {
                self.toggle(&UserId::new(&row.key), &row.name);
                self.error = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{ClientEvent, ConvId, Conversation, Profile, Timestamp};

    fn state() -> State {
        let mut s = State::new();
        let mut a = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "An",
        );
        a.last_activity = Timestamp(5);
        let mut b = Conversation::new(
            ConvId::new("u:2"),
            ConversationKind::Direct {
                peer: UserId::new("2"),
            },
            "Bình",
        );
        b.last_activity = Timestamp(9);
        let g = Conversation::new(
            ConvId::new("g:9"),
            ConversationKind::Group { member_count: 3 },
            "Nhóm",
        );
        s.apply(ClientEvent::ConversationsLoaded(vec![a, b, g]));
        s.apply(ClientEvent::ProfilesLoaded(vec![
            Profile {
                user_id: UserId::new("3"),
                display_name: "Chi".into(),
                avatar_url: None,
            },
            Profile {
                user_id: UserId::new("1"),
                display_name: "An".into(),
                avatar_url: None,
            },
        ]));
        s
    }

    #[test]
    fn recent_chats_first_then_friends_without_groups_or_duplicates() {
        let s = state();
        let names: Vec<String> = candidates(&s, "").into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["Bình", "An", "Chi"]);
        let found: Vec<String> = candidates(&s, "binh").into_iter().map(|(_, n)| n).collect();
        assert_eq!(found, ["Bình"]);
    }

    #[test]
    fn create_needs_two_people() {
        let mut d = NewGroupDialog::default();
        d.toggle(&UserId::new("1"), "An");
        assert!(d.request().problem().is_some());
        d.toggle(&UserId::new("2"), "Bình");
        let g = d.request();
        assert_eq!(g.problem(), None);
        assert_eq!(g.member_names, ["An", "Bình"]);
        d.toggle(&UserId::new("1"), "An");
        assert_eq!(d.request().members, [UserId::new("2")]);
    }

    #[test]
    fn draws_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let s = state();
        let mut d = NewGroupDialog::default();
        d.toggle(&UserId::new("1"), "An");
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let (group, closed) = d.show(ui.ctx(), &s);
                assert!(group.is_none() && !closed);
            });
            out.textures_delta.clear();
        }
    }
}
