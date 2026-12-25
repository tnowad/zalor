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
    let data = state.catch_up_data();
    let minute = data.summary_minute?;
    let today = Local::now().date_naive();
    let date = if data.summary_day >= day_number(today) {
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
    let muted = |conv: &ConvId| mutes.is_muted(conv.as_str(), now.millis());
    let offset = Local::now().offset().local_minus_utc();
    let summary = state.take_daily_summary(day, now, offset, &muted)?;
    let title = t("catchup.title").to_owned();
    Some(MessageNotice {
        conv: ConvId::new(CATCH_UP_NOTICE),
        conv_name: title.clone(),
        group: false,
        sender_name: title,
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
    })
}
