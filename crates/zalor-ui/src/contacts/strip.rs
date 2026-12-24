//! The strip above a 1-1 chat: "Today is X's birthday" (the official client's e-card line) and
//! "You blocked this person" with an Unblock button, and the stranger warning (PC
//! `STR_STRANGER_*`): add or accept the person, block, report, delete the chat.

use egui::{RichText, Ui};
use zalor_model::{Conversation, ConversationKind, SpecialChat, State, UserId};

use super::ContactsAction;
use super::pages::today;
use crate::components::button::{Button, ButtonKind};
use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::theme;
use crate::tokens::{size, space, text};

/// What the strip shows for `c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lines {
    pub peer: UserId,
    pub birthday: Option<String>,
    pub blocked: bool,
    /// The person is a stranger (never a friend, never written to).
    pub stranger: bool,
}

/// The lines for the 1-1 conversation `c`; `None` when there is nothing to say.
pub(crate) fn lines(state: &State, c: &Conversation, today: zalor_model::Date) -> Option<Lines> {
    let ConversationKind::Direct { peer } = &c.kind else {
        return None;
    };
    if c.special != SpecialChat::None {
        return None;
    }
    let birthday = state
        .contacts()
        .birthday(peer)
        .filter(|b| b.days_until(today) == 0)
        .map(|_| tf("contacts.birthday_today", &[("name", &c.name)]));
    let blocked = state.contacts().is_blocked(peer);
    // A blocked person already has its own line.
    let stranger = c.stranger && !blocked;
    (birthday.is_some() || blocked || stranger).then(|| Lines {
        peer: peer.clone(),
        birthday,
        blocked,
        stranger,
    })
}

/// Draws the strip (nothing when there are no lines). Returns the actions.
pub(crate) fn show(ui: &mut Ui, state: &State, c: &Conversation) -> Vec<ContactsAction> {
    let mut actions = Vec::new();
    let Some(lines) = lines(state, c, today()) else {
        return actions;
    };
    let p = theme::palette(ui);
    egui::Panel::top("zalor-contact-strip")
        .frame(
            egui::Frame::new()
                .fill(p.notice_bg)
                .inner_margin(egui::Margin::symmetric(space::XL as i8, space::S as i8)),
        )
        .show(ui, |ui| {
            // In a short window the warning scrolls, so the log and the input keep their room.
            let room = (ui.ctx().content_rect().height() * 0.3).max(size::ROW_TWO_LINE);
            let scrolled = egui::ScrollArea::vertical()
                .id_salt("zalor-contact-strip-scroll")
                .max_height(room)
                // A panel offers only its last height: without this it stays at the least.
                .min_scrolled_height(room)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(text) = &lines.birthday {
                        ui.label(RichText::new(text).color(p.text));
                    }
                    if lines.stranger {
                        stranger(ui, state, c, &lines.peer, &mut actions);
                    }
                    if lines.blocked {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(t("contacts.you_blocked")).color(p.text));
                            let busy = state.contacts().is_busy(&lines.peer);
                            if action(ui, "contacts.unblock", ButtonKind::Secondary, !busy) {
                                actions.push(ContactsAction::Unblock(lines.peer.clone()));
                            }
                        });
                    }
                });
            finger_scroll(ui, &scrolled);
        });
    actions
}

/// One of the strip's buttons; whether it was clicked.
fn action(ui: &mut Ui, key: &'static str, kind: ButtonKind, enabled: bool) -> bool {
    Button::new(kind, t(key))
        .enabled(enabled)
        .show(ui)
        .clicked()
}

/// The warning above a chat with a stranger.
fn stranger(
    ui: &mut Ui,
    state: &State,
    c: &Conversation,
    peer: &UserId,
    actions: &mut Vec<ContactsAction>,
) {
    let p = theme::palette(ui);
    let contacts = state.contacts();
    let busy = contacts.is_busy(peer);
    ui.label(
        RichText::new(t("contacts.stranger_title"))
            .font(theme::semibold(text::BODY))
            .color(p.text),
    );
    ui.label(RichText::new(t("contacts.stranger_warning")).color(p.text_secondary));
    ui.horizontal_wrapped(|ui| {
        if contacts.is_received(peer) {
            if action(ui, "contacts.accept", ButtonKind::Primary, !busy) {
                actions.push(ContactsAction::Accept(peer.clone()));
            }
        } else if contacts.is_sent(peer) {
            if action(ui, "contacts.cancel_request", ButtonKind::Secondary, !busy) {
                actions.push(ContactsAction::Undo(peer.clone()));
            }
        } else if action(ui, "contacts.add_friend", ButtonKind::Primary, !busy) {
            // The profile dialog has the greeting to edit before anything is sent.
            actions.push(ContactsAction::Profile(peer.clone()));
        }
        if action(ui, "contacts.stranger_block", ButtonKind::Secondary, !busy) {
            actions.push(ContactsAction::Block(peer.clone()));
        }
        if action(ui, "contacts.stranger_report", ButtonKind::Secondary, true) {
            actions.push(ContactsAction::Report(c.id.clone()));
        }
        if c.last_message.is_some()
            && action(ui, "contacts.stranger_delete", ButtonKind::Secondary, true)
        {
            actions.push(ContactsAction::DeleteChat(c.id.clone()));
        }
    });
}
