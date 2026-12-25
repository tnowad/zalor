//! What the reminder thread says of the dated things ([`zalor_model::planner`]): the account's
//! own reminders and the chats' remembered ones, held back in the quiet hours, and the missed
//! ones told of together.

use chrono::Timelike as _;
use zalor_model::{ConvId, PlannerDue, Timestamp};

use super::{MessageNotice, ModelCore, NoticeKind};
use crate::app_prefs::DoNotDisturb;
use crate::i18n::{t, tf};

/// The conversation of a notification that belongs to none: clicking it only brings the window.
const NO_CHAT: &str = "zalor:planner";
/// A reminder this late was missed rather than merely due.
const MISSED: i64 = 10 * 60_000;
/// From this many missed reminders on, one notification tells of them all.
const FLOOD: usize = 3;

/// Minutes after local midnight.
fn minute_of(at: Timestamp) -> u16 {
    crate::time_fmt::local_naive(at)
        .map_or(0, |d| u16::try_from(d.hour() * 60 + d.minute()).unwrap_or(0))
}

/// `at`, or when the quiet hours it falls in end.
pub(super) fn after_quiet(quiet: DoNotDisturb, at: Timestamp) -> Timestamp {
    let minute = minute_of(at);
    if !quiet.active_at(minute) {
        return at;
    }
    let wait = (i64::from(quiet.end_minute) - i64::from(minute)).rem_euclid(1440);
    Timestamp(at.millis() - at.millis().rem_euclid(60_000) + wait * 60_000)
}

/// Of several that are late, one notice instead of each.
pub(super) fn gather(mut notices: Vec<MessageNotice>, now: Timestamp) -> Vec<MessageNotice> {
    let late = |n: &MessageNotice| n.ts.millis() < now.millis() - MISSED;
    let missed = notices.iter().filter(|n| late(n)).count();
    if missed >= FLOOD {
        notices.retain(|n| !late(n));
        let count = missed.to_string();
        notices.push(plain_notice(
            ConvId::new(NO_CHAT),
            tf("agenda.missed", &[("n", &count)]),
            now,
        ));
    }
    notices
}

fn plain_notice(conv: ConvId, text: String, at: Timestamp) -> MessageNotice {
    MessageNotice {
        conv,
        conv_name: "zalor".to_owned(),
        group: false,
        sender_name: t("model.reminder").to_owned(),
        preview: text,
        ts: at,
        request: false,
        mention: false,
        everyone: false,
        reminder: true,
        msg: None,
        expires_ms: None,
        avatar_url: None,
        // Asked for by the user: a muted chat's reaches them too.
        kind: NoticeKind::Snooze,
        private: false,
    }
}

impl ModelCore {
    /// The quiet hours of the settings: reminders wait for their end.
    pub fn set_quiet_hours(&mut self, quiet: DoNotDisturb) {
        if self.quiet != quiet {
            self.quiet = quiet;
            self.reschedule();
        }
    }

    pub(super) fn planner_notice(&self, due: &PlannerDue) -> MessageNotice {
        let title = if due.title.is_empty() {
            t("agenda.untitled").to_owned()
        } else {
            due.title.clone()
        };
        let preview = format!("\u{23f0} {title}");
        let conv = due.conv.clone().unwrap_or_else(|| ConvId::new(NO_CHAT));
        let mut notice = plain_notice(conv, preview, due.at);
        if let Some(c) = due.conv.as_ref().and_then(|c| self.state.conversation(c)) {
            notice.group = c.is_group();
            notice.conv_name.clone_from(&c.name);
            notice.sender_name = tf("model.reminder_in", &[("conv", &c.name)]);
            notice.avatar_url.clone_from(&c.avatar_url);
            notice.msg.clone_from(&due.msg);
        }
        notice.redacted_if_hidden(&self.state)
    }
}
