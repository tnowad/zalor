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
    crate::time_fmt::local_naive(at).map_or(0, |d| {
        u16::try_from(d.hour() * 60 + d.minute()).unwrap_or(0)
    })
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
    // A hidden chat's is in no count.
    let late = |n: &MessageNotice| !n.private && n.ts.millis() < now.millis() - MISSED;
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

#[cfg(test)]
mod tests {
    use zalor_model::planner::Own;
    use zalor_model::{Account, ClientEvent, Timestamp, UserId};

    use super::*;
    use crate::notify_rules::Toast;

    fn login(core: &mut ModelCore) {
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
    }

    fn add(core: &mut ModelCore, title: &str, at: Timestamp, set: Timestamp) {
        let own = Own {
            title: title.into(),
            at: at.millis(),
            ..Own::default()
        };
        core.state_mut().add_reminder(own, set).unwrap();
    }

    fn texts(notices: &[MessageNotice]) -> Vec<&str> {
        notices.iter().map(|n| n.preview.as_str()).collect()
    }

    #[test]
    fn missed_reminders_are_told_of_together() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let now = crate::time_fmt::now();
        let set = Timestamp(now.millis() - 7_200_000);
        for title in ["a", "b", "c", "d"] {
            add(&mut core, title, Timestamp(now.millis() - 3_600_000), set);
        }
        add(&mut core, "due", now, set);
        let notices = core.due_notices(now);
        assert_eq!(
            texts(&notices),
            [
                "\u{23f0} due".to_owned(),
                tf("agenda.missed", &[("n", "4")])
            ]
        );
        assert!(core.due_notices(Timestamp(now.millis() + 1)).is_empty());
    }

    #[test]
    fn the_quiet_hours_hold_a_reminder_back_until_they_end() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let now = crate::time_fmt::now();
        let minute = minute_of(now);
        let quiet = DoNotDisturb {
            enabled: true,
            start_minute: (minute + 1439) % 1440,
            end_minute: (minute + 60) % 1440,
        };
        core.set_quiet_hours(quiet);
        add(&mut core, "a", now, Timestamp(now.millis() - 60_000));
        assert!(core.due_notices(now).is_empty());
        let wake = core
            .next_reminder(now, crate::extra_notices::today())
            .unwrap();
        assert!(wake > now && !quiet.active_at(minute_of(wake)));
        assert_eq!(texts(&core.due_notices(wake)).len(), 1);
    }

    #[test]
    fn no_text_with_the_app_locked_previews_off_or_the_chat_hidden_and_none_after_sign_out() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let now = crate::time_fmt::now();
        let set = Timestamp(now.millis() - 60_000);
        let conv = ConvId::new("u:an");
        let own = Own {
            title: "secret".into(),
            at: now.millis(),
            conv: Some(conv.clone()),
            ..Own::default()
        };
        core.state_mut().add_reminder(own.clone(), set).unwrap();
        let notice = core.due_notices(now).remove(0);
        let toast = Toast::Conversation {
            latest: notice,
            count: 1,
        };
        assert!(toast.content(true).1.contains("secret"));
        assert!(!toast.content(false).1.contains("secret"));
        crate::app_lock_ui::set_test_locked(true);
        assert!(!toast.content(true).1.contains("secret"));
        crate::app_lock_ui::set_test_locked(false);

        core.state_mut().add_reminder(own.clone(), set).unwrap();
        let _ = core.state_mut().hide_conversation(&conv, true);
        let notice = core.due_notices(now).remove(0);
        assert!(notice.private);
        assert!(!format!("{}{}", notice.preview, notice.conv_name).contains("secret"));

        core.state_mut().add_reminder(own, set).unwrap();
        core.apply(ClientEvent::LoggedOut { reason: None });
        assert!(core.due_notices(now).is_empty());
        assert_eq!(core.next_reminder(now, crate::extra_notices::today()), None);
        login(&mut core);
        assert!(core.due_notices(now).is_empty());
    }
}
