//! The profile dialog: picture, name, what the person shares (phone, birthday, status), the
//! groups in common and the actions (message, friend request, block, diary).

use crate::tokens::{pad, space, text};
use egui::{RichText, Sense, Ui, vec2};
use zalor_model::{ConvId, Gender, OfficialInfo, Relation, SpecialChat, State, UserId};

use super::ContactsAction;
use super::pages::{default_greeting, request_error_text};
use crate::components::button::Button;
use crate::components::loading;
use crate::components::text_area::TextArea;
use crate::i18n::{t, tf};
use crate::{avatar, modal, theme};

pub(super) struct ProfileDialog {
    user: UserId,
    greeting: Option<String>,
}

impl ProfileDialog {
    pub fn new(user: UserId) -> Self {
        Self {
            user,
            greeting: None,
        }
    }

    /// Draws the dialog. Returns what the user asked for and whether it was closed (also after
    /// an action that opens a chat).
    pub fn show(&mut self, ctx: &egui::Context, state: &State) -> (Vec<ContactsAction>, bool) {
        let mut actions = Vec::new();
        let mut done = false;
        let ((), closed) = modal::show(
            ctx,
            "zalor-profile",
            t("profile.title"),
            400.0,
            true,
            |ui| {
                done = self.body(ui, state, &mut actions);
            },
        );
        (actions, closed || done)
    }

    #[allow(clippy::too_many_lines)] // one dialog, top to bottom
    fn body(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) -> bool {
        let p = theme::palette(ui);
        let user = self.user.clone();
        let contacts = state.contacts();
        let details = contacts.details(&user);
        let card = details.and_then(|d| d.card.as_ref());
        let profile = state.profile(&user);
        let name = card
            .map(|c| c.name.as_str())
            .filter(|n| !n.is_empty())
            .or_else(|| profile.map(|p| p.display_name.as_str()))
            .or_else(|| {
                state
                    .direct_conversation(&user)
                    .and_then(|c| state.conversation(c))
                    .map(|c| c.name.as_str())
            })
            .or_else(|| {
                contacts
                    .suggestions()
                    .iter()
                    .find(|s| s.user == user)
                    .map(|s| s.name.as_str())
            })
            .unwrap_or_else(|| user.as_str())
            .to_owned();
        let avatar_url = card
            .and_then(|c| c.avatar_url.clone())
            .or_else(|| profile.and_then(|p| p.avatar_url.clone()));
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
            let (rect, response) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::click());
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
                if official.is_some() || matches!(special, Some(SpecialChat::Official { .. })) {
                    let verified =
                        matches!(special, Some(SpecialChat::Official { verified: true }));
                    return official_body(
                        ui, state, &user, &name, avatar_url, official, verified, actions,
                    );
                }
                ui.add_space(space::XL);
                let busy = contacts.is_busy(&user);
                let relation = if contacts.is_sent(&user) {
                    Relation::RequestSent
                } else if contacts.is_received(&user) {
                    Relation::RequestReceived
                } else {
                    details.map_or(Relation::Stranger, |d| d.relation)
                };
                let mut close = false;
                let blocked_now = contacts.is_blocked(&user);
                ui.horizontal_wrapped(|ui| {
                    if Button::primary(t("contacts.message")).show(ui).clicked() {
                        actions.push(ContactsAction::Message {
                            user: user.clone(),
                            name: name.clone(),
                            avatar: avatar_url.clone(),
                        });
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
                            if Button::secondary(t("contacts.decline"))
                                .enabled(!busy)
                                .show(ui)
                                .clicked()
                            {
                                actions.push(ContactsAction::Decline(user.clone()));
                            }
                            if Button::primary(t("contacts.accept"))
                                .enabled(!busy)
                                .show(ui)
                                .clicked()
                            {
                                actions.push(ContactsAction::Accept(user.clone()));
                            }
                        }
                    }
                });
                if let Some(code) = contacts.request_error(&user) {
                    ui.label(RichText::new(request_error_text(code)).color(p.error));
                }
                if relation == Relation::Stranger
                    && let Some(text) = &mut self.greeting
                {
                    ui.add_space(space::M);
                    let name = t("contacts.greeting");
                    TextArea::new("zalor-profile-greeting", name, text).show(ui);
                    crate::profile_media_ui::activities_box(ui, state, &user, actions);
                    let mut cancel = false;
                    ui.horizontal_wrapped(|ui| {
                        if Button::primary(t("contacts.send_request"))
                            .enabled(!busy)
                            .show(ui)
                            .clicked()
                        {
                            actions.push(ContactsAction::Send {
                                user: user.clone(),
                                message: text.clone(),
                            });
                        }
                        cancel = Button::secondary(t("common.cancel")).show(ui).clicked();
                    });
                    if cancel {
                        self.greeting = None;
                    }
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
                if let Some(conv) = state.direct_conversation(&user)
                    && Button::text(t("row.report")).show(ui).clicked()
                {
                    actions.push(ContactsAction::Report(conv.clone()));
                    close = true;
                }
                if blocked {
                    ui.add_space(space::XS);
                    ui.weak(t("profile.blocked_note"));
                }
                ui.add_space(space::L);
                close
            })
            .inner
    }
}

/// The Official Account half of the dialog: what it says about itself, Message and Block.
#[allow(clippy::too_many_arguments)] // one caller
fn official_body(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    name: &str,
    avatar: Option<String>,
    info: Option<&OfficialInfo>,
    verified: bool,
    actions: &mut Vec<ContactsAction>,
) -> bool {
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
    let mut close = false;
    ui.horizontal_wrapped(|ui| {
        if Button::primary(t("contacts.message")).show(ui).clicked() {
            actions.push(ContactsAction::Message {
                user: user.clone(),
                name: name.to_owned(),
                avatar,
            });
            close = true;
        }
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
        ui.weak(t("profile.oa_blocked_note"));
    }
    ui.add_space(space::L);
    close
}
