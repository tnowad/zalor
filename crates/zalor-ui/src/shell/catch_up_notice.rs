//! The optional daily summary: when it is due and what it says. Only counts: no message text
//! and no names, whatever the preview setting is.

use chrono::{Local, NaiveDate, TimeZone, Timelike};
use zalor_model::{ConvId, State, Summary, Timestamp};

use crate::i18n::{t, tf};
use crate::mute::MuteList;
use crate::{MessageNotice, NoticeKind};

/// The "conversation" of the summary's notification: a click on it opens the page.
pub(crate) const CATCH_UP_NOTICE: &str = "catchup:";

fn day_number(date: NaiveDate) -> i64 {
    date.signed_duration_since(NaiveDate::default()).num_days()
}

/// Today's day number and the minute of the day, local.
pub(crate) fn local_now() -> (i64, u16) {
    let now = Local::now();
    let minute = now.hour() * 60 + now.minute();
    (
        day_number(now.date_naive()),
        u16::try_from(minute).unwrap_or(0),
    )
}

/// When `minute` of the day `date` is, here.
fn at(date: NaiveDate, minute: u16) -> Option<Timestamp> {
    let time = date.and_hms_opt(u32::from(minute / 60), u32::from(minute % 60), 0)?;
    // A time the clocks skip is taken an hour later.
    let found = Local.from_local_datetime(&time).earliest().or_else(|| {
        Local
            .from_local_datetime(&(time + chrono::Duration::hours(1)))
            .earliest()
    })?;
    Some(Timestamp(found.timestamp_millis()))
}

/// When the next summary is to be given (in the past when today's is overdue).
pub(crate) fn next(state: &State) -> Option<Timestamp> {
    state.account()?;
    let kept = state.catch_up_data();
    let minute = kept.summary_minute?;
    let today = Local::now().date_naive();
    let date = if kept.summary_day >= day_number(today) {
        today.succ_opt()?
    } else {
        today
    };
    at(date, minute)
}

fn words(summary: &Summary) -> String {
    [
        (summary.mentions, "catchup.sum_mentions"),
        (summary.questions, "catchup.sum_questions"),
        (summary.calls, "catchup.sum_calls"),
        (summary.tasks, "catchup.sum_tasks"),
        (summary.polls, "catchup.sum_polls"),
        (summary.chats, "catchup.sum_chats"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, key)| tf(key, &[("n", &n.to_string())]))
    .collect::<Vec<_>>()
    .join(" · ")
}

/// The notice of a summary that is due now, once a day.
pub(crate) fn due(state: &mut State, mutes: &MuteList, now: Timestamp) -> Option<MessageNotice> {
    let minute = state.catch_up_data().summary_minute?;
    let (day, at_minute) = local_now();
    if at_minute < minute {
        return None;
    }
    let quiet = |conv: &ConvId| mutes.is_muted(conv.as_str(), now.millis());
    let offset = Local::now().offset().local_minus_utc();
    let summary = state.take_daily_summary(day, now, offset, &quiet)?;
    let title = t("catchup.title").to_owned();
    Some(MessageNotice {
        conv: ConvId::new(CATCH_UP_NOTICE),
        conv_name: title.clone(),
        group: false,
        sender_name: title,
        sender: None,
        preview: words(&summary),
        ts: now,
        request: false,
        mention: false,
        everyone: false,
        reminder: false,
        msg: None,
        expires_ms: None,
        avatar_url: None,
        kind: NoticeKind::CatchUp,
        private: false,
        picture: None,
    })
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
        Reactions, UserId,
    };

    use super::*;

    #[test]
    fn the_summary_counts_only_and_comes_once() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("lan"),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan Phương",
        )]));
        let now = crate::time_fmt::now();
        s.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("lan"),
            message: IncomingMessage {
                server_id: MsgId::new("1"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: now,
                body: MessageBody::Text("bí mật?".into()),
                reactions: Reactions::default(),
            },
        });
        let mutes = MuteList::default();
        assert!(due(&mut s, &mutes, now).is_none(), "off by default");
        assert!(next(&s).is_none());
        let (day, _) = local_now();
        s.set_daily_summary(Some(0), day - 1);
        assert!(next(&s).is_some_and(|at| at <= now));
        let notice = due(&mut s, &mutes, now).expect("due since midnight");
        let all = format!(
            "{} {} {}",
            notice.conv_name, notice.sender_name, notice.preview
        );
        assert!(!all.contains("bí mật") && !all.contains("Lan"), "{all}");
        assert!(due(&mut s, &mutes, now).is_none());
        assert!(next(&s).is_some_and(|at| at > now));
        // Signed out: nothing is announced.
        s.apply(ClientEvent::LoggedOut { reason: None });
        assert!(next(&s).is_none());
        assert!(due(&mut s, &mutes, now).is_none());
    }
}
