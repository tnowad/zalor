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
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{Align, Context, Layout, RichText, ScrollArea, Ui, vec2};
use zalor_model::group_create::MAX_NAME_CHARS;
use zalor_model::text::matches_search;
use zalor_model::{ConvId, ConversationKind, NewGroup, State, UserId};

use crate::attach::pick::{self, PickKind};
use crate::group_invite::PhoneFind;
use crate::{avatar, icons, modal, theme, widgets};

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
        let (create, closed) = modal::show(
            ctx,
            "zalor-new-group",
            t("chats.create_group"),
            420.0,
            true,
            |ui| self.body(ui, state),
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

    #[expect(clippy::too_many_lines, reason = "the dialog top to bottom")]
    fn body(&mut self, ui: &mut Ui, state: &State) -> bool {
        let p = theme::palette(ui);
        let mut create = false;
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let label = if self.photo.is_some() {
                icons::CHECK
            } else {
                icons::IMAGE
            };
            let hint = if self.photo.is_some() {
                t("newgroup.photo_chosen")
            } else {
                t("newgroup.choose_photo")
            };
            if widgets::icon_button(ui, label, 40.0, hint, self.pick.is_none(), false).clicked() {
                self.pick = Some(pick::spawn_dialog(PickKind::Photos));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text(t("newgroup.name_hint"))
                    .char_limit(MAX_NAME_CHARS)
                    .desired_width(ui.available_width() - 16.0),
            );
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text(format!(
                        "{} {}",
                        icons::MAGNIFYING_GLASS,
                        t("newgroup.search")
                    ))
                    .desired_width(ui.available_width() - 16.0),
            );
            crate::keyboard::set(&field, crate::keyboard::Kind::Search);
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
        // Picked people, as chips.
        if !self.picked.is_empty() {
            ui.add_space(6.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                ui.add_space(16.0);
                for (id, name) in &self.picked {
                    let chip = ui.add(
                        egui::Button::new(format!("{name}  {}", icons::X))
                            .corner_radius(12.0)
                            .fill(p.row_selected),
                    );
                    if chip.on_hover_text(t("common.remove")).clicked() {
                        remove = Some(id.clone());
                    }
                }
            });
            if let Some(id) = remove {
                self.picked.retain(|(p, _)| *p != id);
            }
        }
        ui.add_space(6.0);
        ui.separator();
        let people = candidates(state, &self.search);
        let mut toggle = None;
        ScrollArea::vertical()
            .id_salt("zalor-new-group-people")
            .max_height(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if people.is_empty() {
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| ui.weak(t("newgroup.nobody_found")));
                }
                for (id, name) in &people {
                    let picked = self.picked.iter().any(|(p, _)| p == id);
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 48.0),
                        egui::Sense::click(),
                    );
                    if response.hovered() {
                        ui.painter().rect_filled(rect, 6.0, p.row_hover);
                    }
                    let circle = egui::pos2(rect.min.x + 28.0, rect.center().y);
                    ui.painter().circle_stroke(
                        circle,
                        8.0,
                        egui::Stroke::new(1.5, if picked { p.primary } else { p.divider }),
                    );
                    if picked {
                        ui.painter().circle_filled(circle, 5.0, p.primary);
                    }
                    let url = state.profile(id).and_then(|pr| pr.avatar_url.as_deref());
                    avatar::show(
                        ui,
                        state,
                        egui::pos2(rect.min.x + 64.0, rect.center().y),
                        36.0,
                        (name, id.as_str()),
                        url,
                    );
                    ui.painter().text(
                        egui::pos2(rect.min.x + 92.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        theme::regular(14.0),
                        p.text,
                    );
                    if response.clicked() {
                        toggle = Some((id.clone(), name.clone()));
                    }
                }
            });
        if let Some((id, name)) = toggle {
            self.toggle(&id, &name);
            self.error = None;
        }
        ui.separator();
        let problem = self.request().problem();
        if let Some(e) = self
            .error
            .as_deref()
            .or(problem.filter(|_| !self.picked.is_empty()))
        {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(RichText::new(e).color(p.text_secondary).small());
            });
        }
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 44.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(16.0);
                let button =
                    egui::Button::new(RichText::new(t("chats.create_group")).color(p.on_primary))
                        .fill(p.primary);
                if ui.add_enabled(problem.is_none(), button).clicked() {
                    create = true;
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
        create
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
