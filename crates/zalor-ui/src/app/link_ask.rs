//! A link from outside the app (another app, a web page, a command line) that would make zalor
//! ask Zalo about someone: it says so first and waits for a yes. A group link needs no question
//! here, as its dialog only fills the field and looks up when told to.

use std::collections::VecDeque;

use egui::Context;
use zalor_model::{ConvId, ConversationKind, State};

use crate::components::dialog::{Choice, ConfirmDialog};
use crate::i18n::{t, tf};

/// The most questions held; further links are dropped.
const MAX: usize = 4;

/// The numbers and usernames that links asked to look up, first come first asked.
#[derive(Default)]
pub(super) struct LinkAsk(VecDeque<String>);

impl LinkAsk {
    pub(super) fn push(&mut self, who: String) {
        if self.0.len() < MAX && !self.0.contains(&who) {
            self.0.push_back(who);
        }
    }

    /// Draws the question about the first one; returns it once confirmed.
    pub(super) fn show(&mut self, ctx: &Context) -> Option<String> {
        let who = self.0.front()?;
        let (choice, ()) =
            ConfirmDialog::new("zalor-link-ask", t("linkask.title"), t("linkask.confirm"))
                .width(360.0)
                .show(ctx, |ui| {
                    ui.label(tf("linkask.body", &[("who", who)]));
                });
        match choice? {
            Choice::Confirm => self.0.pop_front(),
            Choice::Cancel => {
                self.0.pop_front();
                None
            }
        }
    }
}

/// Whether a call shortcut to `conv` may be pinned or followed: a person's chat that is known
/// not to be hidden.
pub(crate) fn may_call(state: &State, conv: &ConvId) -> bool {
    state.account().is_some()
        && state.hidden_known()
        && !state.is_hidden(conv)
        && state
            .conversation(conv)
            .is_some_and(|c| matches!(c.kind, ConversationKind::Direct { .. }))
}

/// A phone's call shortcut was tapped. It only asks: any app can send what a shortcut sends.
#[derive(Default)]
pub(super) struct CallAsk(Option<ConvId>);

impl CallAsk {
    /// Ignored while a question is pending: the person asked about never changes under the
    /// user's finger.
    pub(super) fn ask(&mut self, conv: ConvId) {
        self.0.get_or_insert(conv);
    }

    pub(super) fn pending(&self) -> bool {
        self.0.is_some()
    }

    /// Draws the question; returns the chat to call once confirmed.
    /// `drawn` is set where the question is on screen, for what guards it.
    pub(super) fn show(
        &mut self,
        ctx: &Context,
        state: &State,
        drawn: &mut bool,
    ) -> Option<ConvId> {
        let conv = self.0.as_ref()?;
        // Kept until it is known whether the chat is hidden.
        if state.account().is_none() || !state.hidden_known() {
            return None;
        }
        let Some(name) = may_call(state, conv)
            .then(|| state.conversation(conv).map(|c| c.name.clone()))
            .flatten()
        else {
            self.0 = None;
            return None;
        };
        *drawn = true;
        let (choice, ()) = ConfirmDialog::new(
            "zalor-call-shortcut",
            t("phone.call_title"),
            t("phone.call_confirm"),
        )
        .width(360.0)
        .show(ctx, |ui| {
            ui.label(tf("phone.call_body", &[("name", &name)]));
        });
        match choice? {
            Choice::Confirm => self.0.take(),
            Choice::Cancel => {
                self.0 = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod call_tests {
    use zalor_model::{Account, ClientEvent, Conversation, ListEvent, UserId};

    use super::*;

    #[test]
    fn the_call_question_fits() {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let kind = ConversationKind::Direct {
            peer: UserId::new("2"),
        };
        let name = "A person with a rather long name indeed".to_owned();
        let chat = Conversation::new(ConvId::new("u:2"), kind, name);
        state.apply(ClientEvent::ConversationsDiscovered(vec![chat]));
        state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let mut ask = CallAsk::default();
        ask.ask(ConvId::new("u:2"));
        let mut drawn = false;
        crate::responsive_tests::fits_a_finger("call shortcut", |ui| {
            ask.show(ui.ctx(), &state, &mut drawn);
        });
        assert!(drawn, "what guards the question must be told of it");
    }

    #[test]
    fn a_second_call_link_does_not_change_who_is_asked_about() {
        let mut ask = CallAsk::default();
        ask.ask(ConvId::new("u:2"));
        ask.ask(ConvId::new("u:3"));
        assert_eq!(ask.0, Some(ConvId::new("u:2")));
    }

    #[test]
    fn a_call_shortcut_is_only_for_a_persons_chat_that_is_not_hidden() {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let person = |id: &str| ConversationKind::Direct {
            peer: UserId::new(id),
        };
        for (id, kind) in [
            ("u:2", person("2")),
            ("u:3", person("3")),
            ("g:4", ConversationKind::Group { member_count: 3 }),
        ] {
            let c = Conversation::new(ConvId::new(id), kind, id.to_owned());
            state.apply(ClientEvent::ConversationsDiscovered(vec![c]));
        }
        let conv = ConvId::new("u:2");
        assert!(!may_call(&state, &conv), "hidden chats not known yet");
        let hidden = vec![ConvId::new("u:3")];
        state.apply(ClientEvent::List(ListEvent::HiddenSet(hidden)));
        assert!(may_call(&state, &conv));
        assert!(!may_call(&state, &ConvId::new("u:3")), "hidden");
        assert!(!may_call(&state, &ConvId::new("g:4")), "a group");
        assert!(!may_call(&state, &ConvId::new("u:9")), "unknown");
        assert!(!may_call(&State::new(), &conv), "signed out");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_link_question_fits() {
        let mut ask = LinkAsk::default();
        ask.push("a.site.with.a.rather.long.name.example".into());
        fits_a_finger("zalor-link-ask", |ui| {
            ask.show(ui.ctx());
        });
    }
}
