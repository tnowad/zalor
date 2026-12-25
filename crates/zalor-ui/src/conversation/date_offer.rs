//! A quiet offer under the pinned messages: a recent message names a time to come ("mai 3h
//! chiều", "tomorrow 5pm"), and one press keeps a reminder of it on this device. Read here, sent
//! nowhere, never done by itself ([`zalor_model::planner::phrase`]).

use egui::{Context, Id, RichText, Ui};
use zalor_model::planner::{civil, phrase};
use zalor_model::{ConvId, State, Timestamp};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::touch_rows;
use crate::group_tools::time::when;
use crate::i18n::{t, tf};
use crate::tokens::size;
use crate::{icons, theme, time_fmt};

/// How many of the newest messages are looked at, and how old one may be.
const LOOKED_AT: usize = 15;
const RECENT: i64 = 2 * 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    /// The message's row.
    pub uid: u64,
    /// The time it names, Unix milliseconds.
    pub at: i64,
}

fn dismissed_id(conv: &ConvId, uid: u64) -> Id {
    Id::unique(("date-offer", conv.as_str(), uid))
}

/// The time to come that the message `uid` of `conv` names, read as of when it was written.
/// None of a disappearing message or of a hidden chat.
pub(crate) fn named_in(state: &State, conv: &ConvId, uid: u64, now: Timestamp) -> Option<i64> {
    if state.is_hidden(conv) {
        return None;
    }
    let m = state.messages(conv)?.by_uid(uid)?;
    if state.message_ttl(m) != 0 {
        return None;
    }
    let text = m.body.text()?;
    let zone = &time_fmt::offset_at;
    let found = phrase::in_message(text, civil::to_local(m.ts.millis(), zone))?;
    let at = civil::to_utc(found.when, zone);
    (at > now.millis()).then_some(at)
}

/// The newest recent message with a time to come that has no reminder yet.
pub(crate) fn find(state: &State, conv: &ConvId, now: Timestamp) -> Option<Offer> {
    let window = state.messages(conv)?;
    let newest = window.iter().rev().take(LOOKED_AT);
    newest
        .filter(|m| m.ts.millis() > now.millis() - RECENT)
        .find_map(|m| {
            let at = named_in(state, conv, m.uid, now)?;
            let kept = m.server_id.as_ref().is_some_and(|id| {
                let own = &state.organizer().planner.own;
                own.iter()
                    .any(|o| o.conv.as_ref() == Some(conv) && o.msg.as_ref() == Some(id))
            });
            (!kept).then_some(Offer { uid: m.uid, at })
        })
}

/// What was pressed on the offer.
pub(crate) enum Pressed {
    Keep(Offer),
    Nothing,
}

/// The offer to show for `conv`, unless it was waved away.
pub(crate) fn wanted(ctx: &Context, state: &State, conv: &ConvId) -> Option<Offer> {
    find(state, conv, time_fmt::now()).filter(|offer| {
        !ctx.data(|d| {
            d.get_temp(dismissed_id(conv, offer.uid))
                .unwrap_or(false)
        })
    })
}

pub(crate) fn show(ui: &mut Ui, conv: &ConvId, offer: Offer) -> Pressed {
    let mut pressed = Pressed::Nothing;
    ui.horizontal_wrapped(|ui| {
        touch_rows(ui);
        let color = theme::palette(ui).text_secondary;
        let words = tf("agenda.offer", &[("when", &when(Timestamp(offer.at)))]);
        ui.label(RichText::new(words).small().color(color));
        if Button::text(t("agenda.offer.keep")).show(ui).clicked() {
            pressed = Pressed::Keep(offer);
        }
        if IconButton::new(icons::X, t("agenda.offer.dismiss"))
            .size(size::ICON_LARGE)
            .show(ui)
            .clicked()
        {
            ui.ctx()
                .data_mut(|d| d.insert_temp(dismissed_id(conv, offer.uid), true));
        }
    });
    pressed
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
        Reactions, UserId, vanish::VanishEvent,
    };

    use super::*;

    fn state(text: &str, now: i64) -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        let kind = ConversationKind::Direct {
            peer: UserId::new("bob"),
        };
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            kind,
            "Bob",
        )]));
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp(now - 60_000),
                body: MessageBody::Text(text.into()),
                reactions: Reactions::default(),
            }],
            has_older: false,
        });
        (s, conv)
    }

    #[test]
    fn a_date_is_offered_until_it_is_kept_and_not_from_a_disappearing_or_hidden_one() {
        let now = time_fmt::now();
        let (mut s, conv) = state("Mai 3h chiều họp nhé", now.millis());
        let offer = find(&s, &conv, now).expect("an offer");
        assert!(offer.at > now.millis());
        s.add_message_reminder(&conv, offer.uid, offer.at, 0, now)
            .unwrap();
        assert_eq!(find(&s, &conv, now), None);

        let (mut s, conv) = state("see you tomorrow 5pm", now.millis());
        s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
            MsgId::new("m1"),
            86_400_000,
        )])));
        assert_eq!(find(&s, &conv, now), None);

        let (mut s, conv) = state("see you tomorrow 5pm", now.millis());
        let _ = s.hide_conversation(&conv, true);
        assert_eq!(find(&s, &conv, now), None);

        let (s, conv) = state("chạy 3h liền", now.millis());
        assert_eq!(find(&s, &conv, now), None);
    }
}
