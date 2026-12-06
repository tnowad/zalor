//! The strip above a 1-1 chat: "Today is X's birthday" (the official client's e-card line) and
//! "You blocked this person" with an Unblock button.

use egui::{RichText, Ui};
use zalor_model::{Conversation, ConversationKind, SpecialChat, State, UserId};

use super::ContactsAction;
use super::pages::{button as action_button, today};
use crate::i18n::{t, tf};
use crate::theme;

/// What the strip shows for `c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lines {
    pub peer: UserId,
    pub birthday: Option<String>,
    pub blocked: bool,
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
    (birthday.is_some() || blocked).then(|| Lines {
        peer: peer.clone(),
        birthday,
        blocked,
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
                .inner_margin(egui::Margin::symmetric(16, 6)),
        )
        .show(ui, |ui| {
            if let Some(text) = &lines.birthday {
                ui.label(RichText::new(text).color(p.text));
            }
            if lines.blocked {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("contacts.you_blocked")).color(p.text));
                    let busy = state.contacts().is_busy(&lines.peer);
                    if action_button(ui, t("contacts.unblock"), false, !busy).clicked() {
                        actions.push(ContactsAction::Unblock(lines.peer.clone()));
                    }
                });
            }
        });
    actions
}
