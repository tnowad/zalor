//! Whether a message or call may notify, or ring, at a given time.

#[cfg(test)]
use zalor_model::ConvId;
#[cfg(test)]
use zalor_ui::ShellStatus;
use zalor_ui::notify_rules::Rules;
use zalor_ui::{CallNotice, CallTone, MessageNotice};

use super::sound::Tone;
use crate::settings::Settings;

/// Whether a notice should become a notification at all (as the shared rules).
#[cfg(test)]
pub fn should_notify(settings: &Settings, status: &ShellStatus, conv: &ConvId) -> bool {
    zalor_ui::notify_rules::should_notify(settings.notifications, status, conv)
}

/// The time of day the per-message decisions need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// Milliseconds since the epoch.
    pub now_ms: i64,
    /// Minutes since local midnight.
    pub minute_of_day: u16,
}

impl Clock {
    pub fn now() -> Self {
        use chrono::Timelike;
        let now = chrono::Local::now();
        Self {
            now_ms: now.timestamp_millis(),
            // At most 23 * 60 + 59.
            minute_of_day: u16::try_from(now.hour() * 60 + now.minute()).unwrap_or(0),
        }
    }
}

/// The stored settings as the shared rules read them.
fn rules(settings: &Settings, clock: Clock) -> Rules<'_> {
    Rules {
        enabled: settings.notifications,
        notify_calls: settings.notify_calls,
        muted_mentions: settings.notify_muted_mentions,
        direct: settings.notify_direct,
        groups: settings.notify_groups,
        reactions: settings.notify_reactions,
        birthdays: settings.notify_birthdays,
        dnd: settings.dnd,
        mutes: &settings.mutes,
        exceptions: &settings.mute_exceptions,
        muted_callers: &settings.muted_callers,
        // "Mute notifications for 1 hour" and the tray's timed do-not-disturb.
        paused: settings.paused_at(clock.now_ms) || settings.dnd_until_ms > clock.now_ms,
    }
}

/// Whether this particular message may notify: its conversation is not muted and it is not in
/// the do-not-disturb hours or a timed do-not-disturb ([`Rules::notice_allowed`]). Combine with
/// `should_notify`.
pub fn notice_allowed(settings: &Settings, notice: &MessageNotice, clock: Clock) -> bool {
    rules(settings, clock).notice_allowed(notice, clock.now_ms, clock.minute_of_day)
}

/// The desktop's own Do Not Disturb is on and the user follows it. Messages only: calls ring.
pub fn silenced_by_system(settings: &Settings) -> bool {
    settings.follow_system_dnd && crate::system::dnd_active()
}

/// Whether a call notice may become a notification ([`Rules::call_allowed`]).
pub fn call_allowed(settings: &Settings, notice: &CallNotice, clock: Clock) -> bool {
    rules(settings, clock).call_allowed(notice, clock.now_ms)
}

/// Whether the gallery's daily note may show now: notifications on, not busy, no do not
/// disturb of any kind, and in the day, not as soon as the date turns.
pub fn on_this_day_allowed(settings: &Settings, busy: bool, clock: Clock) -> bool {
    let rules = rules(settings, clock);
    rules.enabled
        && !busy
        && !rules.paused
        && !rules.dnd.active_at(clock.minute_of_day)
        && (9 * 60..21 * 60).contains(&clock.minute_of_day)
}

/// The sound to loop for a call. The ringtone follows the call notifications and the sound
/// switch (and a muted group stays silent); the ringback of our own call always plays.
pub fn tone_allowed(settings: &Settings, tone: &CallTone, clock: Clock) -> Option<Tone> {
    match tone {
        CallTone::Ringback => Some(Tone::Ringback),
        CallTone::Ringtone { conv, group } => {
            let muted = if *group {
                settings.mutes.is_muted(conv.as_str(), clock.now_ms)
            } else {
                settings.muted_callers.contains(conv.as_str())
            };
            (settings.notifications && settings.notify_calls && settings.notify_sound && !muted)
                .then_some(Tone::Ringtone)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_daily_note_waits_for_the_day_and_for_quiet_to_end() {
        let mut settings = Settings {
            notifications: true,
            ..Settings::default()
        };
        settings.dnd.enabled = false;
        let noon = Clock {
            now_ms: 1_000,
            minute_of_day: 12 * 60,
        };
        assert!(on_this_day_allowed(&settings, false, noon));
        assert!(!on_this_day_allowed(&settings, true, noon), "busy");
        let night = Clock {
            minute_of_day: 1,
            ..noon
        };
        assert!(!on_this_day_allowed(&settings, false, night));
        settings.dnd_until_ms = 2_000;
        assert!(!on_this_day_allowed(&settings, false, noon));
    }

    use zalor_ui::{CallNotice, CallTone, NoticeKind, ShellStatus};

    use super::*;
    use crate::notify::testing::{at, notice};
    use crate::notify::{Toast, call_content, preview_for};

    #[test]
    fn a_muted_chat_lets_through_only_its_chosen_exceptions() {
        let mut settings = Settings::default();
        settings.mutes.mute("g1", i64::MAX);
        let clock = Clock {
            now_ms: 0,
            minute_of_day: 0,
        };
        let me = MessageNotice {
            mention: true,
            ..notice("g1", "@me")
        };
        let all = MessageNotice {
            everyone: true,
            ..me.clone()
        };
        let reminder = MessageNotice {
            reminder: true,
            msg: None,
            expires_ms: None,
            ..notice("g1", "họp")
        };
        let allowed = |s: &Settings| [&me, &all, &reminder].map(|n| notice_allowed(s, n, clock));
        assert_eq!(allowed(&settings), [true, true, false]);
        settings.mute_exceptions.insert(
            "g1".into(),
            zalor_ui::MuteExceptions {
                me: true,
                all: false,
                reminders: true,
            },
        );
        assert_eq!(allowed(&settings), [true, false, true]);
    }

    #[test]
    fn direct_and_group_chats_have_their_own_switches() {
        let direct = notice("d", "hi");
        let group = MessageNotice {
            group: true,
            ..notice("g", "hi")
        };
        let toast = |n: &MessageNotice| Toast::Conversation {
            latest: Box::new(n.clone()),
            count: 1,
        };
        let mut s = Settings {
            preview_groups: false,
            ..Settings::default()
        };
        assert!(preview_for(&s, &toast(&direct)) && !preview_for(&s, &toast(&group)));
        s.show_preview = false;
        assert!(!preview_for(&s, &toast(&direct)));
        s.notify_groups = false;
        assert!(notice_allowed(&s, &direct, NOON) && !notice_allowed(&s, &group, NOON));
        s.notify_direct = false;
        assert!(!notice_allowed(&s, &direct, NOON));
        let request = MessageNotice {
            request: true,
            ..direct
        };
        assert!(notice_allowed(&s, &request, NOON));
    }

    #[test]
    fn reactions_and_birthdays_have_switches_and_need_no_preview() {
        let reaction = MessageNotice {
            kind: NoticeKind::Reaction,
            ..notice("d", "reacted 👍 to your message")
        };
        let birthday = MessageNotice {
            kind: NoticeKind::Birthday,
            ..notice("d", "Lan")
        };
        let mut s = Settings::default();
        assert!(notice_allowed(&s, &reaction, NOON) && notice_allowed(&s, &birthday, NOON));
        let toast = Toast::Conversation {
            latest: Box::new(reaction.clone()),
            count: 1,
        };
        assert_eq!(toast.content(false).1, "reacted 👍 to your message");
        s.notify_reactions = false;
        s.notify_direct = false;
        assert!(!notice_allowed(&s, &reaction, NOON) && notice_allowed(&s, &birthday, NOON));
        s.notify_birthdays = false;
        assert!(!notice_allowed(&s, &birthday, NOON));
    }

    #[test]
    fn notify_only_when_unattended_and_enabled() {
        let on = Settings::default();
        let off = Settings {
            notifications: false,
            ..Settings::default()
        };
        let conv = ConvId::new("u1");
        let mut status = ShellStatus {
            visible: true,
            focused: true,
            active: Some(conv.clone()),
            ..ShellStatus::default()
        };
        assert!(!should_notify(&on, &status, &conv), "looking at it");
        status.focused = false;
        assert!(should_notify(&on, &status, &conv));
        assert!(!should_notify(&off, &status, &conv));
        status.focused = true;
        status.visible = false;
        assert!(should_notify(&on, &status, &conv));
    }

    #[test]
    fn only_the_open_focused_conversation_is_suppressed() {
        let on = Settings::default();
        let open = ConvId::new("u1");
        let other = ConvId::new("u2");
        let status = ShellStatus {
            visible: true,
            focused: true,
            active: Some(open.clone()),
            ..ShellStatus::default()
        };
        assert!(!should_notify(&on, &status, &open));
        // The official client still notifies for another chat while its window has focus.
        assert!(should_notify(&on, &status, &other));
        // Open but the window is not focused: notify.
        let blurred = ShellStatus {
            focused: false,
            ..status
        };
        assert!(should_notify(&on, &blurred, &open));
    }

    fn muted(conv: &str) -> Settings {
        let mut settings = Settings::default();
        settings.mutes.mute(conv, zalor_ui::mute::FOREVER);
        settings
    }

    const NOON: Clock = Clock {
        now_ms: 1_000,
        minute_of_day: 12 * 60,
    };

    #[test]
    fn a_muted_conversation_is_silent_until_the_mute_ends() {
        let mut n = notice("g1", "hi");
        let mut settings = Settings::default();
        settings.mutes.mute("g1", 5_000);
        assert!(!notice_allowed(&settings, &n, NOON));
        let later = Clock {
            now_ms: 5_000,
            ..NOON
        };
        assert!(notice_allowed(&settings, &n, later), "mute-until passed");
        n.conv = ConvId::new("g2");
        assert!(notice_allowed(&settings, &n, NOON), "another chat");
    }

    #[test]
    fn a_timed_do_not_disturb_silences_messages_but_not_calls() {
        let clock = Clock {
            now_ms: 1_000,
            minute_of_day: 12 * 60,
        };
        let mut settings = Settings::default();
        assert!(notice_allowed(&settings, &notice("c", "hi"), clock));
        settings.dnd_until_ms = 2_000;
        assert!(!notice_allowed(&settings, &notice("c", "hi"), clock));
        let later = Clock {
            now_ms: 2_000,
            ..clock
        };
        assert!(
            notice_allowed(&settings, &notice("c", "hi"), later),
            "it ended"
        );
        settings.dnd_until_ms = zalor_ui::mute::FOREVER;
        assert!(!notice_allowed(&settings, &notice("c", "hi"), later));
        let ring = CallNotice::Incoming {
            call_id: 1,
            conv: ConvId::new("u:1"),
            peer_name: "x".into(),
            video: false,
            group: false,
        };
        assert!(call_allowed(&settings, &ring, clock), "calls keep ringing");
    }

    #[test]
    fn busy_mode_silences_message_notifications() {
        // `getCurrentMode() !== USER_MODE.BUSY` guards both the notification and its sound in
        // the official client.
        let conv = ConvId::new("u:1");
        let settings = Settings::default();
        let status = ShellStatus::default();
        assert!(should_notify(&settings, &status, &conv));
        let busy = ShellStatus {
            busy: true,
            ..ShellStatus::default()
        };
        assert!(!should_notify(&settings, &busy, &conv));
    }

    #[test]
    fn the_system_dnd_only_counts_when_followed() {
        let mut settings = Settings::default();
        assert!(settings.follow_system_dnd, "on by default");
        // The desktop's state is process-wide and false in tests.
        assert!(!silenced_by_system(&settings));
        settings.follow_system_dnd = false;
        assert!(!silenced_by_system(&settings));
    }

    #[test]
    fn a_mention_breaks_a_mute_unless_switched_off() {
        let mut n = notice("g1", "@Tôi hi");
        let settings = muted("g1");
        assert!(!notice_allowed(&settings, &n, NOON));
        n.mention = true;
        assert!(notice_allowed(&settings, &n, NOON));
        let strict = Settings {
            notify_muted_mentions: false,
            ..settings
        };
        assert!(!notice_allowed(&strict, &n, NOON));
        // Do-not-disturb still wins over a mention.
        let quiet = Settings {
            dnd: zalor_ui::DoNotDisturb {
                enabled: true,
                start_minute: 11 * 60,
                end_minute: 13 * 60,
            },
            ..muted("g1")
        };
        assert!(!notice_allowed(&quiet, &n, NOON));
    }

    #[test]
    fn a_muted_caller_neither_rings_nor_notifies() {
        let clock = Clock::now();
        let mut settings = Settings::default();
        settings.muted_callers.insert("u:7".to_owned());
        for (conv, allowed) in [("u:7", false), ("u:8", true)] {
            let conv = ConvId::new(conv);
            let notice = CallNotice::Incoming {
                call_id: 1,
                conv: conv.clone(),
                peer_name: "A".to_owned(),
                video: false,
                group: false,
            };
            assert_eq!(call_allowed(&settings, &notice, clock), allowed);
            let tone = CallTone::Ringtone { conv, group: false };
            assert_eq!(tone_allowed(&settings, &tone, clock).is_some(), allowed);
        }
    }

    #[test]
    fn call_tones_follow_the_settings() {
        let clock = Clock::now();
        let ring = CallTone::Ringtone {
            conv: ConvId::new("g1"),
            group: true,
        };
        let mut settings = Settings::default();
        assert_eq!(tone_allowed(&settings, &ring, clock), Some(Tone::Ringtone));
        settings.notify_sound = false;
        assert_eq!(tone_allowed(&settings, &ring, clock), None);
        // Our own call's ringback is call audio, not a notification.
        assert_eq!(
            tone_allowed(&settings, &CallTone::Ringback, clock),
            Some(Tone::Ringback)
        );
    }

    #[test]
    fn a_muted_conversation_does_not_notify_until_the_mute_ends() {
        let mut settings = Settings::default();
        let n = notice("g1", "hi");
        assert!(notice_allowed(&settings, &n, at(12, 0)));
        settings.mutes.mute("g1", 1_000_001);
        assert!(!notice_allowed(&settings, &n, at(12, 0)));
        // Only that conversation.
        assert!(notice_allowed(&settings, &notice("g2", "hi"), at(12, 0)));
        // After the end time it notifies again.
        let later = Clock {
            now_ms: 1_000_001,
            ..at(12, 0)
        };
        assert!(notice_allowed(&settings, &n, later));
        settings.mutes.mute("g1", zalor_ui::mute::FOREVER);
        assert!(!notice_allowed(&settings, &n, later));
    }

    #[test]
    fn do_not_disturb_hours_silence_messages() {
        let mut settings = Settings::default();
        let n = notice("d1", "hi");
        settings.dnd = zalor_ui::DoNotDisturb {
            enabled: true,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        };
        assert!(!notice_allowed(&settings, &n, at(23, 30)));
        assert!(!notice_allowed(&settings, &n, at(3, 0)));
        assert!(notice_allowed(&settings, &n, at(7, 0)));
        assert!(notice_allowed(&settings, &n, at(15, 0)));
        settings.dnd.enabled = false;
        assert!(notice_allowed(&settings, &n, at(23, 30)));
    }

    /// A group call follows the call switch and its group's mute; a 1-1 call rings in a muted
    /// chat.
    #[test]
    fn group_calls_follow_the_call_switch_and_the_mute() {
        let clock = Clock {
            now_ms: 1_000,
            minute_of_day: 23 * 60,
        };
        let ring = |conv: &str, group| CallNotice::Incoming {
            call_id: 1,
            conv: ConvId::new(conv),
            peer_name: "Nhóm".into(),
            video: false,
            group,
        };
        let mut settings = Settings::default();
        settings.mutes.mute("g:muted", zalor_ui::mute::FOREVER);
        settings.mutes.mute("u:muted", zalor_ui::mute::FOREVER);
        settings.dnd.enabled = true;
        assert!(call_allowed(&settings, &ring("g:open", true), clock));
        assert!(!call_allowed(&settings, &ring("g:muted", true), clock));
        assert!(call_allowed(&settings, &ring("u:muted", false), clock));
        // A mute that ended no longer counts.
        settings.mutes.mute("g:was", 500);
        assert!(call_allowed(&settings, &ring("g:was", true), clock));
        let over = CallNotice::Over {
            call_id: 1,
            text: "x".into(),
        };
        assert!(call_allowed(&settings, &over, clock));
        settings.notify_calls = false;
        assert!(!call_allowed(&settings, &ring("g:open", true), clock));
        settings.notify_calls = true;
        settings.notifications = false;
        assert!(!call_allowed(&settings, &ring("g:open", true), clock));
        assert_eq!(
            zalor_ui::i18n::with_lang(zalor_ui::i18n::Lang::En, || call_content(&ring(
                "g:open", true
            ))),
            ("Nhóm".to_owned(), "Incoming group call · zalor".to_owned())
        );
    }
}
