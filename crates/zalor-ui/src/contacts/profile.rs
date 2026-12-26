//! The profile dialog: picture, name, what the person shares (phone, birthday, status), the
//! groups in common and the actions (message, friend request, block, diary).

use crate::tokens::{pad, space, text};
use egui::{RichText, Sense, Ui, vec2};
use zalor_model::{ConvId, Gender, OfficialInfo, Relation, SpecialChat, State, UserId};

use super::ContactsAction;
use super::pages::{default_greeting, request_error_text};
use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::loading;
use crate::components::text_area::TextArea;
use crate::i18n::{t, tf};
use crate::{avatar, modal, theme};

pub(super) struct ProfileDialog {
    user: UserId,
    greeting: Option<String>,
    /// The note about the person as edited; `None` until first drawn.
    note: Option<String>,
}

impl ProfileDialog {
    pub fn new(user: UserId) -> Self {
        Self {
            user,
            greeting: None,
            note: None,
        }
    }

    /// Draws the dialog. Returns what the user asked for and whether it was closed (also after
    /// an action that opens a chat).
    pub fn show(&mut self, ctx: &egui::Context, state: &State) -> (Vec<ContactsAction>, bool) {
        let mut actions = Vec::new();
        let mut done = false;
        let (pressed, closed) = modal::show_form(
            ctx,
            "zalor-profile",
            t("profile.title"),
            400.0,
            true,
            &mut (&mut *self, &mut actions),
            |ui, (this, actions)| done = this.body(ui, state, actions),
            |ui, (this, actions)| this.footer(ui, state, actions),
        );
        (actions, closed || done || pressed)
    }

    /// The note about the person, kept on this device.
    fn note_field(
        &mut self,
        ui: &mut Ui,
        state: &State,
        user: &UserId,
        actions: &mut Vec<ContactsAction>,
    ) {
        let kept = state.organizer().note(user).unwrap_or_default();
        let draft = self.note.get_or_insert_with(|| kept.to_owned());
        ui.add_space(space::M);
        ui.label(RichText::new(t("profile.note")).font(theme::semibold(text::BODY)));
        ui.add(egui::Label::new(RichText::new(t("profile.note_local")).small()).wrap());
        TextArea::new("zalor-profile-note", t("profile.note"), draft)
            .char_limit(zalor_model::organizer::MAX_NOTE)
            .show(ui);
        if draft.trim() != kept && Button::secondary(t("common.save")).show(ui).clicked() {
            actions.push(ContactsAction::Note {
                user: user.clone(),
                text: draft.clone(),
            });
        }
    }

    fn relation(&self, state: &State) -> Relation {
        let contacts = state.contacts();
        if contacts.is_sent(&self.user) {
            Relation::RequestSent
        } else if contacts.is_received(&self.user) {
            Relation::RequestReceived
        } else {
            contacts
                .details(&self.user)
                .map_or(Relation::Stranger, |d| d.relation)
        }
    }

    /// The card's main action, which stays in view: sending the request being written,
    /// answering the one received, or else a message. Returns whether the dialog is done.
    fn footer(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) -> bool {
        let user = self.user.clone();
        if state.account().is_some_and(|a| a.user_id == user) {
            return false;
        }
        let contacts = state.contacts();
        let busy = contacts.is_busy(&user);
        let relation = self.relation(state);
        if !self.official(state) {
            if relation == Relation::Stranger
                && let Some(text) = &self.greeting
            {
                let choice = Footer::new(t("contacts.send_request"))
                    .enabled(!busy)
                    .show(ui);
                match choice {
                    Some(Choice::Confirm) => actions.push(ContactsAction::Send {
                        user,
                        message: text.clone(),
                    }),
                    Some(Choice::Cancel) => self.greeting = None,
                    None => {}
                }
                return false;
            }
            if relation == Relation::RequestReceived {
                let choice = Footer::new(t("contacts.accept"))
                    .cancel_label(t("contacts.decline"))
                    .enabled(!busy)
                    .show(ui);
                match choice {
                    Some(Choice::Confirm) => actions.push(ContactsAction::Accept(user)),
                    Some(Choice::Cancel) => actions.push(ContactsAction::Decline(user)),
                    None => {}
                }
                return false;
            }
        }
        let message = Footer::new(t("contacts.message"))
            .without_cancel()
            .show(ui)
            .is_some();
        if message {
            actions.push(self.message(state));
        }
        message
    }

    /// Whether this is an Official Account, which has no friendship.
    fn official(&self, state: &State) -> bool {
        let details = state.contacts().details(&self.user);
        let special = state
            .direct_conversation(&self.user)
            .and_then(|c| state.conversation(c))
            .map(|c| c.special);
        details.and_then(|d| d.official.as_ref()).is_some()
            || matches!(special, Some(SpecialChat::Official { .. }))
    }

    fn message(&self, state: &State) -> ContactsAction {
        ContactsAction::Message {
            user: self.user.clone(),
            name: name_of(state, &self.user),
            avatar: avatar_of(state, &self.user),
        }
    }

    #[allow(clippy::too_many_lines)] // one dialog, top to bottom
    fn body(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) -> bool {
        let p = theme::palette(ui);
        let user = self.user.clone();
        let contacts = state.contacts();
        let details = contacts.details(&user);
        let card = details.and_then(|d| d.card.as_ref());
        let name = name_of(state, &user);
        let avatar_url = avatar_of(state, &user);
        let is_me = state.account().is_some_and(|a| a.user_id == user);

        if let Some(url) = details.and_then(|d| d.cover_url.as_deref())
            && crate::profile_media_ui::cover_banner(ui, state, url).clicked()
        {
            crate::profile_media_ui::view(ui.ctx(), url, "zalo-cover.jpg");
            return true;
        }
        let full = details
            .and_then(|d| d.full_avatar.clone())
            .or_else(|| avatar_url.clone());
        let mut view_picture = false;
        ui.add_space(space::XL);
        ui.vertical_centered(|ui| {
            let sense = if full.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, response) = ui.allocate_exact_size(vec2(88.0, 88.0), sense);
            if full.is_some() {
                crate::components::named(&response, || t("myprofile.view_picture").to_owned());
            }
            if full.is_some() {
                view_picture = response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(t("myprofile.view_picture"))
                    .clicked();
            }
            avatar::show(
                ui,
                state,
                rect.center(),
                88.0,
                (&name, user.as_str()),
                avatar_url.as_deref(),
            );
            ui.add_space(space::M);
            ui.label(
                RichText::new(&name)
                    .font(theme::semibold(text::HEADLINE))
                    .color(p.text),
            );
            if let Some(status) = card.map(|c| c.status.as_str()).filter(|s| !s.is_empty()) {
                ui.label(RichText::new(status).color(p.text_secondary));
            }
        });
        if view_picture && let Some(url) = &full {
            crate::profile_media_ui::view(ui.ctx(), url, "zalo-avatar.jpg");
            return true;
        }
        ui.add_space(space::L);

        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::XL, 0))
            .show(ui, |ui| {
                // The cover above spans the card; what follows keeps a gutter.
                ui.set_width(ui.available_width());
                // What the person shares.
                let birthday = contacts
                    .birthday(&user)
                    .or_else(|| card.and_then(|c| c.birthday));
                let username = details
                    .map(|d| d.username.clone())
                    .filter(|u| !u.is_empty());
                let rows = [
                    (t("profile.username"), username),
                    (t("account.phone"), card.and_then(|c| c.phone.clone())),
                    (t("profile.birthday"), birthday.map(|b| b.text())),
                    (
                        t("profile.gender"),
                        card.and_then(|c| c.gender).map(|g| {
                            match g {
                                Gender::Male => t("profile.male"),
                                Gender::Female => t("profile.female"),
                            }
                            .to_owned()
                        }),
                    ),
                ];
                for (label, value) in rows {
                    let Some(value) = value else { continue };
                    ui.horizontal_top(|ui| {
                        ui.add_sized(
                            [100.0, 20.0],
                            egui::Label::new(RichText::new(label).color(p.text_secondary)),
                        );
                        ui.add(egui::Label::new(RichText::new(value).color(p.text)).wrap());
                    });
                }
                if details.is_none_or(|d| !d.loaded) {
                    loading::show(ui, Some(t("common.loading")));
                }

                if !is_me {
                    self.note_field(ui, state, &user, actions);
                }

                // Groups in common.
                let mutual: Vec<(&ConvId, &str)> = details
                    .map(|d| {
                        d.mutual_groups
                            .iter()
                            .filter(|g| !state.is_hidden(g))
                            .filter_map(|g| Some((g, state.conversation(g)?.name.as_str())))
                            .collect()
                    })
                    .unwrap_or_default();
                if !mutual.is_empty() {
                    ui.add_space(space::M);
                    ui.label(
                        RichText::new(tf(
                            "profile.mutual_groups_n",
                            &[("count", &mutual.len().to_string())],
                        ))
                        .font(theme::semibold(text::BODY))
                        .color(p.text),
                    );
                    for (conv, group) in mutual.iter().take(8) {
                        if Button::text(group).show(ui).clicked() {
                            actions.push(ContactsAction::Open((*conv).clone()));
                            return true;
                        }
                    }
                }

                if is_me {
                    return false;
                }
                let special = state
                    .direct_conversation(&user)
                    .and_then(|c| state.conversation(c))
                    .map(|c| c.special);
                let official = details.and_then(|d| d.official.as_ref());
                if self.official(state) {
                    let verified =
                        matches!(special, Some(SpecialChat::Official { verified: true }));
                    official_body(ui, state, &user, official, verified, actions);
                    return false;
                }
                ui.add_space(space::XL);
                let busy = contacts.is_busy(&user);
                let relation = self.relation(state);
                let mut close = false;
                let blocked_now = contacts.is_blocked(&user);
                ui.horizontal_wrapped(|ui| {
                    // The footer has the main action; a message is here when that is another.
                    let elsewhere = relation == Relation::RequestReceived
                        || relation == Relation::Stranger && self.greeting.is_some();
                    if elsewhere && Button::secondary(t("contacts.message")).show(ui).clicked() {
                        actions.push(self.message(state));
                        close = true;
                    }
                    if Button::secondary(t("ginvite.add_to_group"))
                        .enabled(!blocked_now)
                        .show(ui)
                        .clicked()
                    {
                        crate::group_invite::request(
                            ui.ctx(),
                            crate::group_invite::Request::AddToGroups(user.clone()),
                        );
                        close = true;
                    }
                    if Button::secondary(t("ginvite.create_with"))
                        .enabled(!blocked_now)
                        .show(ui)
                        .clicked()
                    {
                        crate::group_invite::request(
                            ui.ctx(),
                            crate::group_invite::Request::CreateWith(user.clone()),
                        );
                        close = true;
                    }
                    match relation {
                        Relation::Stranger if self.greeting.is_none() => {
                            if Button::secondary(t("contacts.add_friend"))
                                .enabled(!busy)
                                .show(ui)
                                .clicked()
                            {
                                self.greeting = Some(default_greeting(state));
                            }
                        }
                        Relation::Friend | Relation::Stranger => {}
                        Relation::RequestSent => {
                            if Button::secondary(t("contacts.cancel_request"))
                                .enabled(!busy)
                                .show(ui)
                                .clicked()
                            {
                                actions.push(ContactsAction::Undo(user.clone()));
                            }
                        }
                        Relation::RequestReceived => {
                            crate::profile_media_ui::activities_box(ui, state, &user, actions);
                        }
                    }
                });
                if let Some(code) = contacts.request_error(&user) {
                    crate::components::note::error(ui, request_error_text(code));
                }
                if relation == Relation::Stranger
                    && let Some(text) = &mut self.greeting
                {
                    ui.add_space(space::M);
                    let name = t("contacts.greeting");
                    TextArea::new("zalor-profile-greeting", name, text).show(ui);
                    crate::profile_media_ui::activities_box(ui, state, &user, actions);
                } else if relation != Relation::Stranger {
                    self.greeting = None;
                }

                // Privacy: block messages and calls; hide the diary.
                ui.add_space(space::XL);
                ui.separator();
                ui.add_space(space::M);
                let blocked = contacts.is_blocked(&user);
                let feed = contacts.is_feed_blocked(&user);
                ui.horizontal_wrapped(|ui| {
                    if blocked {
                        if Button::secondary(t("contacts.unblock"))
                            .enabled(!busy)
                            .show(ui)
                            .clicked()
                        {
                            actions.push(ContactsAction::Unblock(user.clone()));
                        }
                    } else if Button::secondary(t("profile.block"))
                        .enabled(!busy)
                        .show(ui)
                        .clicked()
                    {
                        actions.push(ContactsAction::Block(user.clone()));
                    }
                    let label = if feed {
                        t("profile.show_diary")
                    } else {
                        t("profile.hide_diary")
                    };
                    if Button::secondary(label).enabled(!busy).show(ui).clicked() {
                        actions.push(ContactsAction::FeedBlock {
                            user: user.clone(),
                            blocked: !feed,
                        });
                    }
                });
                #[cfg(any(target_os = "android", test))]
                crate::shell::phone::screens::profile_buttons(
                    ui,
                    state,
                    &user,
                    &name,
                    card.and_then(|c| c.phone.as_deref()),
                );
                if let Some(conv) = state.direct_conversation(&user)
                    && Button::text(t("row.report")).show(ui).clicked()
                {
                    actions.push(ContactsAction::Report(conv.clone()));
                    close = true;
                }
                if blocked {
                    ui.add_space(space::XS);
                    crate::components::note::muted(ui, t("profile.blocked_note"));
                }
                ui.add_space(space::L);
                close
            })
            .inner
    }
}

/// The card's name, else what else is known of the person.
fn name_of(state: &State, user: &UserId) -> String {
    let contacts = state.contacts();
    let card = contacts.details(user).and_then(|d| d.card.as_ref());
    let profile = state.profile(user);
    card.map(|c| c.name.as_str())
        .filter(|n| !n.is_empty())
        .or_else(|| profile.map(|p| p.display_name.as_str()))
        .or_else(|| {
            state
                .direct_conversation(user)
                .and_then(|c| state.conversation(c))
                .map(|c| c.name.as_str())
        })
        .or_else(|| {
            contacts
                .suggestions()
                .iter()
                .find(|s| s.user == *user)
                .map(|s| s.name.as_str())
        })
        .unwrap_or_else(|| user.as_str())
        .to_owned()
}

fn avatar_of(state: &State, user: &UserId) -> Option<String> {
    let card = state.contacts().details(user).and_then(|d| d.card.as_ref());
    card.and_then(|c| c.avatar_url.clone())
        .or_else(|| state.profile(user).and_then(|p| p.avatar_url.clone()))
}

/// The Official Account half of the dialog: what it says about itself, and Block.
fn official_body(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    info: Option<&OfficialInfo>,
    verified: bool,
    actions: &mut Vec<ContactsAction>,
) {
    let p = theme::palette(ui);
    if verified {
        ui.label(RichText::new(t("profile.oa_verified")).color(p.text_secondary));
    }
    if let Some(info) = info {
        for (label, value) in [
            ("profile.oa_description", &info.description),
            ("profile.oa_category", &info.category),
            ("profile.oa_website", &info.website),
            ("profile.oa_hotline", &info.hotline),
            ("profile.oa_address", &info.address),
            ("profile.oa_open_time", &info.open_time),
        ] {
            if value.is_empty() {
                continue;
            }
            ui.label(RichText::new(t(label)).color(p.text_secondary));
            ui.label(RichText::new(value).color(p.text));
            ui.add_space(space::XS);
        }
    }
    ui.add_space(space::L);
    let contacts = state.contacts();
    let blocked = contacts.is_oa_blocked(user);
    ui.horizontal_wrapped(|ui| {
        let label = if blocked {
            t("contacts.unblock")
        } else {
            t("profile.oa_block")
        };
        if Button::secondary(label)
            .enabled(!contacts.is_busy(user))
            .show(ui)
            .clicked()
        {
            actions.push(ContactsAction::BlockOa {
                user: user.clone(),
                blocked: !blocked,
            });
        }
    });
    if blocked {
        ui.add_space(space::XS);
        crate::components::note::muted(ui, t("profile.oa_blocked_note"));
    }
    ui.add_space(space::L);
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn the_profile_keeps_its_buttons_in_view() {
        let state = crate::responsive_tests::signed_in_state();
        let mut dialog = ProfileDialog::new(UserId::new("u1"));
        crate::responsive_tests::fits_a_finger("a stranger's profile", |ui| {
            dialog.show(ui.ctx(), &state);
        });
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    #[test]
    fn a_profile_with_its_note_fits_a_finger() {
        let mut state = crate::responsive_tests::signed_in_state();
        let user = UserId::new("2");
        state.organize(|o| o.set_note(&user, &"Ghi chú dài. ".repeat(40)));
        let mut dialog = ProfileDialog::new(user);
        crate::responsive_tests::fits_a_finger("profile note", |ui| {
            dialog.show(ui.ctx(), &state);
        });
    }
}
