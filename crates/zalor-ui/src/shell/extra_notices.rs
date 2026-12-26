//! Desktop notices for things that are not messages, as Zalo Android has them: a reaction to the
//! account's message and a friend's birthday.

use zalor_model::contacts::{Birthday, Date};
use zalor_model::{ConvId, Conversation, MsgId, State, UserId};

use crate::i18n::{t, tf};
use crate::{MessageNotice, NoticeKind};

/// Someone else reacted with `emoji` to a message of ours. Asked **before** the event is
/// applied, so that another tap of the same reaction stays quiet.
pub(crate) fn reaction(
    state: &State,
    conv: &ConvId,
    msg: &MsgId,
    user: &UserId,
    emoji: &str,
) -> Option<MessageNotice> {
    if state.account().is_none_or(|a| &a.user_id == user) {
        return None;
    }
    let news = match state.messages(conv)?.by_server_id(msg) {
        Some(m) => m.outgoing && m.reactions.last_of(user) != Some(emoji),
        // Let go of to save memory: still ours.
        None => state.trimmed_reaction_is_news(conv, msg, user, emoji),
    };
    if !news {
        return None;
    }
    let c = state.conversation(conv);
    let sender_name = state.display_name(user).to_owned();
    Some(
        MessageNotice {
            conv: conv.clone(),
            conv_name: c.map_or_else(|| sender_name.clone(), |c| c.name.clone()),
            group: c.is_some_and(Conversation::is_group),
            sender_name,
            sender: Some(user.clone()),
            preview: tf("notify.reacted", &[("emoji", emoji)]),
            ts: crate::time_fmt::now(),
            request: false,
            mention: false,
            avatar_url: c.and_then(|c| c.avatar_url.clone()),
            kind: NoticeKind::Reaction,
            everyone: false,
            reminder: false,
            msg: None,
            expires_ms: None,
            private: false,
            picture: None,
        }
        .redacted_if_hidden(state),
    )
}

/// One notice for the friends in `list` whose birthday is `today`; it opens the first one's chat.
pub(crate) fn birthdays(
    state: &State,
    list: &[(UserId, Birthday)],
    today: Date,
) -> Option<MessageNotice> {
    state.account()?;
    let mut who: Vec<&UserId> = list
        .iter()
        .filter(|(_, b)| b.days_until(today) == 0)
        // One notice names everyone: friends whose chat is behind the PIN stay out of it.
        .filter(|(user, _)| !state.is_hidden(&zalor_model::direct_conv_id(user)))
        .map(|(user, _)| user)
        .collect();
    who.sort();
    let first = *who.first()?;
    let names: Vec<&str> = who.iter().map(|u| state.display_name(u)).collect();
    let conv = zalor_model::direct_conv_id(first);
    let avatar_url = state.conversation(&conv).and_then(|c| c.avatar_url.clone());
    let title = t("notify.birthday_title").to_owned();
    Some(MessageNotice {
        conv,
        conv_name: title.clone(),
        group: false,
        sender_name: title,
        sender: None,
        preview: tf("notify.birthday_today", &[("names", &names.join(", "))]),
        ts: crate::time_fmt::now(),
        request: false,
        mention: false,
        avatar_url,
        kind: NoticeKind::Birthday,
        everyone: false,
        reminder: false,
        msg: None,
        expires_ms: None,
        private: false,
        picture: None,
    })
}

/// One notice for the friends whose birthday is `days` days from `today`.
pub(crate) fn birthdays_ahead(state: &State, today: Date, days: u8) -> Option<MessageNotice> {
    let list: Vec<(UserId, Birthday)> = state
        .contacts()
        .upcoming_birthdays(today, u32::from(days))
        .into_iter()
        .filter(|e| e.days == u32::from(days))
        .map(|e| (e.user.clone(), e.birthday))
        .collect();
    let day = today_after(today, u32::from(days));
    let mut notice = birthdays(state, &list, day)?;
    let names: Vec<&str> = list
        .iter()
        .filter(|(user, _)| !state.is_hidden(&zalor_model::direct_conv_id(user)))
        .map(|(user, _)| state.display_name(user))
        .collect();
    notice.preview = tf(
        "notify.birthday_ahead",
        &[("n", &days.to_string()), ("names", &names.join(", "))],
    );
    Some(notice)
}

/// When the next reminder ahead of a birthday is to be looked for: the start of the day it is
/// given on (today's start when it is today and `announced` is another day). `None` without a
/// birthday to remind of.
pub(crate) fn next_birthday_ahead(
    state: &State,
    today: Date,
    days: u8,
    announced: Option<Date>,
) -> Option<zalor_model::Timestamp> {
    state.account()?;
    let days = u32::from(days);
    if days == 0 {
        return None;
    }
    // Asked after every batch of events: nothing is collected or sorted for it, and whether
    // someone is hidden is looked up only for one who would be the next.
    let mut soonest: Option<u32> = None;
    for (user, birthday) in state.contacts().birthdays() {
        let until = birthday.days_until(today);
        let wait = if until == days && announced == Some(today) {
            1
        } else if until >= days {
            until - days
        } else {
            // Past this year's reminder: look again the day after the birthday.
            until + 1
        };
        if soonest.is_none_or(|best| wait < best)
            && !state.is_hidden(&zalor_model::direct_conv_id(user))
        {
            soonest = Some(wait);
        }
    }
    let wait = soonest?;
    start_of(today_after(today, wait))
}

/// Midnight (local) at the start of `date`; an hour later where the clocks skip it.
fn start_of(date: Date) -> Option<zalor_model::Timestamp> {
    use chrono::TimeZone;
    let day = chrono::NaiveDate::from_ymd_opt(date.year, date.month.into(), date.day.into())?;
    (0..3).find_map(|hour| {
        let at = chrono::Local.from_local_datetime(&day.and_hms_opt(hour, 0, 0)?);
        at.earliest()
            .map(|t| zalor_model::Timestamp(t.timestamp_millis()))
    })
}

/// The date `days` days after `from`.
fn today_after(from: Date, days: u32) -> Date {
    use chrono::{Datelike, NaiveDate};
    NaiveDate::from_ymd_opt(from.year, u32::from(from.month), u32::from(from.day))
        .and_then(|d| d.checked_add_days(chrono::Days::new(u64::from(days))))
        .map_or(from, |d| {
            Date::new(
                d.year(),
                u8::try_from(d.month()).unwrap_or(1),
                u8::try_from(d.day()).unwrap_or(1),
            )
        })
}

/// Today, local time.
pub(crate) fn today() -> Date {
    use chrono::Datelike;
    let d = chrono::Local::now().date_naive();
    Date::new(
        d.year(),
        u8::try_from(d.month()).unwrap_or(1),
        u8::try_from(d.day()).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, ClientEvent, ConversationKind, IncomingMessage, MessageBody, Reactions, Timestamp,
    };

    use super::*;

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("u:2"),
            ConversationKind::Direct {
                peer: UserId::new("2"),
            },
            "Lan",
        )]));
        for (id, sender) in [("mine", "me"), ("theirs", "2")] {
            s.apply(ClientEvent::MessageReceived {
                conv: ConvId::new("u:2"),
                message: IncomingMessage {
                    server_id: MsgId::new(id),
                    local_id: None,
                    sender: UserId::new(sender),
                    ts: Timestamp(1),
                    body: MessageBody::Text("x".into()),
                    reactions: Reactions::default(),
                },
            });
        }
        s
    }

    #[test]
    fn only_a_new_reaction_from_someone_else_to_my_message_notifies() {
        let mut s = state();
        let conv = ConvId::new("u:2");
        let (mine, theirs) = (MsgId::new("mine"), MsgId::new("theirs"));
        let (me, other) = (UserId::new("me"), UserId::new("2"));
        let notice = reaction(&s, &conv, &mine, &other, "👍").unwrap();
        assert_eq!(notice.kind, NoticeKind::Reaction);
        assert!(notice.preview.contains("👍"));
        assert!(reaction(&s, &conv, &theirs, &other, "👍").is_none());
        assert!(reaction(&s, &conv, &mine, &me, "👍").is_none());
        s.apply(ClientEvent::ReactionChanged {
            conv: conv.clone(),
            msg: mine.clone(),
            user: other.clone(),
            emoji: Some("👍".into()),
            action: None,
        });
        assert!(reaction(&s, &conv, &mine, &other, "👍").is_none());
    }

    #[test]
    fn a_hidden_chat_gives_nothing_away_in_either_notice() {
        let mut s = state();
        let conv = ConvId::new("u:2");
        let other = UserId::new("2");
        s.apply(ClientEvent::List(zalor_model::ListEvent::HiddenSet(vec![
            conv.clone(),
        ])));
        assert!(s.is_hidden(&conv));
        let notice = reaction(&s, &conv, &MsgId::new("mine"), &other, "👍").unwrap();
        assert!(notice.private);
        assert!(notice.preview.is_empty() && notice.conv_name.is_empty());
        assert!(notice.sender_name.is_empty());
        let born = Birthday {
            day: 5,
            month: 3,
            year: None,
        };
        assert!(birthdays(&s, &[(other, born)], Date::new(2027, 3, 5)).is_none());
    }

    #[test]
    fn a_birthday_days_ahead_is_announced() {
        let mut s = state();
        s.apply(ClientEvent::Contacts(
            zalor_model::ContactsEvent::BirthdaysLoaded(vec![(
                UserId::new("2"),
                Birthday {
                    day: 2,
                    month: 1,
                    year: None,
                },
            )]),
        ));
        let notice = birthdays_ahead(&s, Date::new(2026, 12, 30), 3).unwrap();
        assert!(notice.preview.contains('3'));
        assert!(birthdays_ahead(&s, Date::new(2026, 12, 30), 1).is_none());
    }

    #[test]
    fn the_wake_for_a_birthday_is_the_day_it_is_announced_on() {
        let mut s = state();
        let today = Date::new(2026, 12, 30);
        assert_eq!(next_birthday_ahead(&s, today, 3, None), None);
        s.apply(ClientEvent::Contacts(
            zalor_model::ContactsEvent::BirthdaysLoaded(vec![(
                UserId::new("2"),
                Birthday {
                    day: 9,
                    month: 1,
                    year: None,
                },
            )]),
        ));
        let wake = |today, announced| next_birthday_ahead(&s, today, 3, announced);
        // Ten days off: announced on 6 January, three days ahead.
        assert_eq!(wake(today, None), start_of(Date::new(2027, 1, 6)));
        let due = Date::new(2027, 1, 6);
        assert_eq!(wake(due, None), start_of(due));
        assert_eq!(wake(due, Some(due)), start_of(Date::new(2027, 1, 7)));
        // Past the reminder: look again after the birthday.
        assert_eq!(
            wake(Date::new(2027, 1, 8), None),
            start_of(Date::new(2027, 1, 10))
        );
        assert_eq!(next_birthday_ahead(&s, today, 0, None), None);
    }

    #[test]
    fn todays_birthdays_make_one_notice() {
        let s = state();
        let born = |day| Birthday {
            day,
            month: 3,
            year: None,
        };
        let list = [(UserId::new("2"), born(5)), (UserId::new("3"), born(6))];
        let notice = birthdays(&s, &list, Date::new(2027, 3, 5)).unwrap();
        assert_eq!(notice.conv, zalor_model::direct_conv_id(&UserId::new("2")));
        assert_eq!(notice.kind, NoticeKind::Birthday);
        assert!(birthdays(&s, &list, Date::new(2027, 3, 7)).is_none());
    }
}
