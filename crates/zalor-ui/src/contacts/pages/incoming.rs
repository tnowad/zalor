//! The friend requests, suggestions and group invitations pages.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

/// "From phone number" and the like.
pub(in crate::contacts) fn source_text(source: RequestSource) -> &'static str {
    match source {
        RequestSource::Phone => t("contacts.src_phone"),
        RequestSource::Username => t("contacts.src_username"),
        RequestSource::Group => t("contacts.src_group"),
        RequestSource::NameCard => t("contacts.src_namecard"),
        RequestSource::Chat => t("contacts.src_chat"),
        RequestSource::Suggestion => t("contacts.src_suggestion"),
        RequestSource::Qr => t("contacts.src_qr"),
    }
}

/// A request row's second line: where it came from, then the greeting (or `empty`).
pub(in crate::contacts) fn request_line(r: &FriendRequest, empty: &'static str) -> String {
    let message = if r.message.is_empty() {
        t(empty)
    } else {
        r.message.as_str()
    };
    match r.source {
        Some(source) => format!("{} \u{b7} {message}", source_text(source)),
        None => message.to_owned(),
    }
}

/// What a refused friend request's `error_code` means.
pub(in crate::contacts) fn request_error_text(code: i64) -> String {
    let key = match code {
        210 => "contacts.fr_fail_210",
        215 => "contacts.fr_fail_215",
        216 => "contacts.fr_fail_216",
        221 => "contacts.fr_fail_221",
        222 => "contacts.fr_fail_222",
        223 => "contacts.fr_fail_223",
        224 => "contacts.fr_fail_224",
        225 => "contacts.fr_fail_225",
        231..=235 => "contacts.fr_fail_privacy",
        251 => "contacts.fr_fail_251",
        _ => return tf("contacts.fr_fail_other", &[("code", &code.to_string())]),
    };
    t(key).to_owned()
}

pub(in crate::contacts) fn requests(ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
    let title = t("contacts.requests");
    page(ui, icons::USER_PLUS, title, |ui, _| {
        let contacts = state.contacts();
        section::page_card(ui, |ui| {
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(code) = contacts.last_request_error() {
                    let color = theme::palette(ui).badge;
                    ui.label(RichText::new(request_error_text(code)).color(color));
                }
                section::title(
                    ui,
                    &tf(
                        "contacts.received_n",
                        &[("count", &contacts.received().len().to_string())],
                    ),
                );
                if contacts.received().is_empty() {
                    EmptyState::new(t("contacts.no_received")).show(ui);
                }
                for r in contacts.received() {
                    let busy = contacts.is_busy(&r.user);
                    let line = request_line(r, "contacts.wants_friend");
                    let paint = person_avatar(state, &r.name, &r.user, r.avatar_url.as_deref());
                    let response = ListRow::new(row_id("received", &r.user), &r.name)
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            if action(ui, t("contacts.accept"), true, !busy) {
                                actions.push(ContactsAction::Accept(r.user.clone()));
                            }
                            if action(ui, t("contacts.decline"), false, !busy) {
                                actions.push(ContactsAction::Decline(r.user.clone()));
                            }
                        });
                    if response.clicked() {
                        actions.push(ContactsAction::Profile(r.user.clone()));
                    }
                    crate::profile_media_ui::activities_box(ui, state, &r.user, actions);
                }
                ui.add_space(space::XL);
                section::title(
                    ui,
                    &tf(
                        "contacts.sent_n",
                        &[("count", &contacts.sent().len().to_string())],
                    ),
                );
                if contacts.sent().is_empty() {
                    EmptyState::new(t("contacts.no_sent")).show(ui);
                }
                for r in contacts.sent() {
                    let busy = contacts.is_busy(&r.user);
                    let line = request_line(r, "contacts.invitation_sent");
                    let paint = person_avatar(state, &r.name, &r.user, r.avatar_url.as_deref());
                    let response = ListRow::new(row_id("sent", &r.user), &r.name)
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            if action(ui, t("contacts.cancel_request"), false, !busy) {
                                actions.push(ContactsAction::Undo(r.user.clone()));
                            }
                        });
                    if response.clicked() {
                        actions.push(ContactsAction::Profile(r.user.clone()));
                    }
                }
                suggestions(ui, state, actions);
            });
            finger_scroll(ui, &scrolled);
        });
    });
}

/// "Recommended friends": people you may know, with "Not interested" and "Add friend".
pub(in crate::contacts) fn suggestions(
    ui: &mut Ui,
    state: &State,
    actions: &mut Vec<ContactsAction>,
) {
    let contacts = state.contacts();
    if contacts.suggestions().is_empty() {
        return;
    }
    ui.add_space(space::XL);
    let count = contacts.suggestions().len().to_string();
    section::title(ui, &tf("contacts.suggested_n", &[("count", &count)]));
    for s in contacts.suggestions() {
        let busy = contacts.is_busy(&s.user);
        let paint = person_avatar(state, &s.name, &s.user, s.avatar_url.as_deref());
        // "Add friend" opens the profile dialog, which has the greeting to edit first.
        let mut open = false;
        let response = ListRow::new(row_id("suggested", &s.user), &s.name)
            .subtitle(t("contacts.src_suggestion"))
            .avatar(&paint)
            .stack_trailing()
            .show_with(ui, |ui| {
                open = action(ui, t("contacts.add_friend"), true, !busy);
                if action(ui, t("contacts.not_interested"), false, !busy) {
                    actions.push(ContactsAction::DismissSuggestion(s.user.clone()));
                }
            });
        if open || response.clicked() {
            actions.push(ContactsAction::Profile(s.user.clone()));
        }
    }
}

/// The group invitations page: who invited the account where, with Decline and Join.
pub(in crate::contacts) fn invitations(
    ui: &mut Ui,
    state: &State,
    actions: &mut Vec<ContactsAction>,
) {
    let title = t("contacts.invitations");
    page(ui, icons::IDENTIFICATION_CARD, title, |ui, p| {
        let contacts = state.contacts();
        ui.label(
            RichText::new(tf(
                "contacts.invites_n",
                &[("count", &contacts.invites().len().to_string())],
            ))
            .font(theme::semibold(text::BODY))
            .color(p.text),
        );
        ui.add_space(space::L);
        section::page_card(ui, |ui| {
            if contacts.invites().is_empty() {
                if contacts.invites_loaded() {
                    EmptyState::new(t("contacts.no_invites")).show(ui);
                } else {
                    loading::show(ui, Some(t("common.loading")));
                }
                return;
            }
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for i in contacts.invites() {
                    let busy = contacts.is_invite_busy(&i.group);
                    let by = if i.inviter.is_empty() {
                        t("contacts.invited").to_owned()
                    } else {
                        tf("contacts.invited_by", &[("name", &i.inviter)])
                    };
                    let line = format!("{by} - {}", members_text(i.members));
                    let paint = |ui: &Ui, center: Pos2| {
                        avatar::show(
                            ui,
                            state,
                            center,
                            size::AVATAR,
                            (&i.name, &i.group),
                            i.avatar_url.as_deref(),
                        );
                    };
                    ListRow::new(Id::unique(("contacts-invite", &i.group)), &i.name)
                        .passive()
                        .subtitle(&line)
                        .avatar(&paint)
                        .stack_trailing()
                        .show_with(ui, |ui| {
                            let block = [(t("contacts.decline_block"), true)];
                            if !busy && more_menu(ui, &block).is_some() {
                                actions.push(ContactsAction::BlockInvite(i.group.clone()));
                            }
                            if action(ui, t("contacts.join"), true, !busy) {
                                actions.push(ContactsAction::AcceptInvite(i.group.clone()));
                            }
                            if action(ui, t("contacts.decline"), false, !busy) {
                                actions.push(ContactsAction::DeclineInvite(i.group.clone()));
                            }
                        });
                }
            });
            finger_scroll(ui, &scrolled);
        });
    });
}
