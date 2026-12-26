//! What the reminder thread says of the dated things ([`zalor_model::planner`]): the account's
//! own reminders and the chats' remembered ones, held back in the quiet hours, and the missed
//! ones told of together.

use chrono::Timelike as _;
use zalor_model::planner::Alarm;
use zalor_model::{ConvId, PlannerDue, Timestamp};

use super::{MessageNotice, ModelCore, NoticeKind};
use crate::app_prefs::DoNotDisturb;
use crate::i18n::{t, tf};
use crate::mute::{ExceptionList, MuteList, exceptions_of};
use crate::notify_rules::NO_CHAT;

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

/// Of several that are late, one notice instead of each. `muted`: whether a chat is muted.
pub(super) fn gather(
    mut notices: Vec<MessageNotice>,
    muted: impl Fn(&ConvId) -> bool,
    now: Timestamp,
) -> Vec<MessageNotice> {
    // A hidden chat's is in no count, and a muted chat's own rules decide by themselves.
    let late = |n: &MessageNotice| {
        !n.private
            && (n.kind == NoticeKind::Snooze || !muted(&n.conv))
            && n.ts.millis() < now.millis() - MISSED
    };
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
        sender: None,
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
        picture: None,
    }
}

/// Most alarms asked of a system.
const ALARMS: usize = 64;

/// Takes the times at which something is to be said, and whether zalor just said what was due.
type AlarmSink = Box<dyn FnMut(Vec<Alarm>, bool) + Send>;

/// The system's alarms, as last asked for.
#[derive(Default)]
pub(super) struct Alarms {
    sink: Option<AlarmSink>,
    last: Option<Vec<Alarm>>,
    /// It is known who is signed in, or that nobody is: an empty list means nothing is left.
    known: bool,
}

impl Alarms {
    /// The session is over, or the sign-in screen is up.
    pub(super) fn signed_out(&mut self) {
        self.known = true;
    }
}

impl ModelCore {
    /// Where the system can wake what is not running, it is given the times still to come,
    /// with the model locked: the sink only hands them on.
    pub fn set_alarms(&mut self, sink: impl FnMut(Vec<Alarm>, bool) + Send + 'static) {
        self.alarms.sink = Some(Box::new(sink));
        self.sync_alarms(false);
    }

    /// Gives the alarms anew when they changed. `said`: what was due has just been said.
    pub(super) fn sync_alarms(&mut self, said: bool) {
        if self.alarms.sink.is_none() {
            return;
        }
        let account = self.state.account().is_some();
        // While it is not known whether anybody is signed in, the last run's alarms stay.
        if !account && !self.alarms.known {
            return;
        }
        self.alarms.known |= account;
        let now = crate::time_fmt::now();
        let zone = &crate::time_fmt::offset_at;
        let mut times: Vec<Alarm> = self
            .state
            .upcoming_alarms(now, zone, ALARMS, &|conv, at| {
                let conv = conv.as_str();
                self.mutes.is_muted(conv, at)
                    && !exceptions_of(&self.mute_exceptions, conv, false).reminders
            })
            .into_iter()
            .map(|alarm| {
                let later = after_quiet(self.quiet, Timestamp(alarm.at)).millis();
                // The end of the quiet hours is a time of day.
                if later == alarm.at {
                    alarm
                } else {
                    Alarm::wall(later, zone)
                }
            })
            .collect();
        times.sort_unstable();
        // The same instant both ways stays twice: they part when the time zone changes.
        times.dedup();
        if (self.alarms.last.as_ref() != Some(&times) || said)
            && let Some(sink) = &mut self.alarms.sink
        {
            self.alarms.last = Some(times.clone());
            sink(times, said);
        }
    }

    /// The muted chats and what gets through, before there is a frame to say so.
    pub fn set_mutes(&mut self, mutes: MuteList, exceptions: ExceptionList) {
        (self.mutes, self.mute_exceptions) = (mutes, exceptions);
        self.sync_alarms(false);
    }

    /// [`Self::set_mutes`] each frame, when they changed.
    pub(crate) fn follow_mutes(&mut self, mutes: &MuteList, exceptions: &ExceptionList) {
        if self.mutes != *mutes || self.mute_exceptions != *exceptions {
            self.set_mutes(mutes.clone(), exceptions.clone());
        }
    }

    /// The quiet hours of the settings: reminders wait for their end.
    pub fn set_quiet_hours(&mut self, quiet: DoNotDisturb) {
        if self.quiet != quiet {
            self.quiet = quiet;
            self.reschedule();
        }
    }

    /// Asked before a reminder of the agenda is taken as said: whether notifications are held
    /// back now (switched off, or muted for a while). Held ones are said when let through.
    pub fn set_reminder_hold(&mut self, held: impl Fn(i64) -> bool + Send + 'static) {
        self.hold = Some(Box::new(held));
        self.reschedule();
    }

    /// Whether a reminder of the agenda has to wait at `now`: busy mode or the hold.
    pub(super) fn planner_held(&self, now: Timestamp) -> bool {
        self.state.user_mode().is_busy()
            || self.hold.as_ref().is_some_and(|held| held(now.millis()))
    }

    pub(super) fn planner_notice(&self, due: &PlannerDue) -> MessageNotice {
        let title = if due.title.is_empty() {
            t("agenda.untitled").to_owned()
        } else {
            due.title.clone()
        };
        let preview = if due.poll {
            tf("agenda.poll_ended", &[("question", &title)])
        } else {
            format!("\u{23f0} {title}")
        };
        let conv = due.conv.clone().unwrap_or_else(|| ConvId::new(NO_CHAT));
        let mut notice = plain_notice(conv, preview, due.at);
        if !due.own {
            // A chat's reminder follows that chat's mute, as the service's own line does.
            notice.kind = NoticeKind::Message;
        }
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
            latest: Box::new(notice),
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

    #[test]
    fn a_reminder_waits_while_notifications_are_held_and_is_not_marked_said() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let now = crate::time_fmt::now();
        add(&mut core, "a", now, Timestamp(now.millis() - 60_000));
        core.set_reminder_hold(|_| true);
        assert!(core.due_notices(now).is_empty());
        let wake = core
            .next_reminder(now, crate::extra_notices::today())
            .unwrap();
        assert!(wake > now, "no spinning while held");
        core.set_reminder_hold(|_| false);
        assert_eq!(texts(&core.due_notices(now)).len(), 1);
    }

    #[test]
    fn only_the_accounts_own_reminder_gets_past_a_mute_and_the_message_switches() {
        let model = crate::snooze::tests::signed_in();
        let core = model.lock();
        let due = |own| PlannerDue {
            title: "x".into(),
            conv: Some(ConvId::new("u:an")),
            msg: None,
            at: Timestamp(0),
            own,
            poll: false,
        };
        // With no exception a muted chat's reminders stay muted.
        let prefs = crate::app_prefs::AppPrefs::default();
        let mut mutes = crate::mute::MuteList::default();
        mutes.mute("u:an", crate::mute::FOREVER);
        let mut rules = crate::notify_rules::Rules::from_prefs(&prefs);
        rules.mutes = &mutes;
        rules.direct = false;
        assert!(rules.notice_allowed(&core.planner_notice(&due(true)), 0, 600));
        let chats = core.planner_notice(&due(false));
        assert_eq!(chats.kind, NoticeKind::Message);
        rules.direct = true;
        assert!(!rules.notice_allowed(&chats, 0, 600));
    }

    #[test]
    fn a_reminder_is_told_over_its_open_chat_and_has_nothing_to_reply_to_without_one() {
        let model = crate::snooze::tests::signed_in();
        let core = model.lock();
        let notice = core.planner_notice(&PlannerDue {
            title: "x".into(),
            conv: None,
            msg: None,
            at: Timestamp(0),
            own: true,
            poll: false,
        });
        let status = crate::shell::ShellStatus {
            visible: true,
            focused: true,
            active: Some(notice.conv.clone()),
            ..Default::default()
        };
        assert!(crate::notify_rules::notice_wanted(true, &status, &notice));
        let toast = Toast::Conversation {
            latest: Box::new(notice),
            count: 1,
        };
        assert!(!toast.has_chat() && toast.conv().is_none());
    }

    #[test]
    fn the_systems_alarms_follow_the_reminders_and_go_at_sign_out() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let given = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&given);
        core.set_alarms(move |times, said| log.lock().unwrap().push((times, said)));
        let now = crate::time_fmt::now();
        let at = Timestamp(now.millis() + 3_600_000);
        add(&mut core, "secret", at, now);
        core.reschedule();
        core.reschedule();
        core.apply(ClientEvent::LoggedOut { reason: None });
        core.reschedule();
        let given = given.lock().unwrap();
        assert_eq!(
            *given,
            [
                (Vec::new(), false),
                (vec![Alarm::moment(at.millis())], false),
                (Vec::new(), false)
            ],
            "once per change, none left"
        );
    }

    #[test]
    fn an_alarm_held_to_the_end_of_the_quiet_hours_is_a_time_of_day() {
        let model = crate::snooze::tests::signed_in();
        let mut core = model.lock();
        let given = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&given);
        core.set_alarms(move |times, _| *log.lock().unwrap() = times);
        let now = crate::time_fmt::now();
        let at = Timestamp(now.millis() + 3_600_000);
        let minute = minute_of(at);
        core.set_quiet_hours(DoNotDisturb {
            enabled: true,
            start_minute: (minute + 1439) % 1440,
            end_minute: (minute + 60) % 1440,
        });
        add(&mut core, "a", at, now);
        core.reschedule();
        let end = after_quiet(core.quiet, at);
        let zone = &crate::time_fmt::offset_at;
        assert!(end > at);
        assert_eq!(*given.lock().unwrap(), [Alarm::wall(end.millis(), zone)]);
    }

    #[test]
    fn a_launch_that_finds_nobody_signed_in_takes_the_alarms_down() {
        let (tx, _commands) = std::sync::mpsc::channel();
        let options = crate::model::ModelOptions {
            auto_start_login: false,
            ..Default::default()
        };
        let model = crate::model::SharedModel::new(Box::new(tx), &options);
        let mut core = model.lock();
        let given = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&given);
        core.set_alarms(move |times, _| log.lock().unwrap().push(times));
        assert!(given.lock().unwrap().is_empty(), "not known yet");
        core.apply(ClientEvent::LoggedOut { reason: None });
        core.reschedule();
        assert_eq!(*given.lock().unwrap(), [Vec::<Alarm>::new()]);
    }
}
