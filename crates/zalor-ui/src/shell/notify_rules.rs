//! The notification rules every platform follows: who may notify (mutes, do-not-disturb, the
//! switches), and what a notification says (previews off, hidden chats, app lock). The desktop
//! notifier (`apps/zalor`) and the Android app (`apps/zalor-android`) both use them.

use std::collections::BTreeSet;

use zalor_model::ConvId;

use crate::app_prefs::{AppPrefs, DoNotDisturb, NotifyPrefs};
use crate::i18n::{t, tf};
use crate::mute::{ExceptionList, MuteList, exceptions_of};
use crate::shell::{CallNotice, MessageNotice, NoticeKind, ShellStatus};

/// Whether a message's text may show: previews are on, and on for its kind of chat.
pub fn shows_preview(notify: &NotifyPrefs, group: bool) -> bool {
    notify.preview
        && if group {
            notify.preview_groups
        } else {
            notify.preview_direct
        }
}

/// The time the rules compare against: milliseconds since the epoch, and minutes since local
/// midnight.
pub fn local_now() -> (i64, u16) {
    use chrono::Timelike as _;
    let now = chrono::Local::now();
    let minute = u16::try_from(now.hour() * 60 + now.minute()).unwrap_or(0);
    (now.timestamp_millis(), minute)
}

/// Whether a notice should become a notification at all: notifications are on, the account is
/// not in busy mode (the official client skips both the notification and its sound then) and
/// nobody is looking at its conversation. A focused window with another conversation open still
/// notifies, as the official client does (it only skips the conversation that is open).
pub fn should_notify(enabled: bool, status: &ShellStatus, conv: &ConvId) -> bool {
    enabled && !status.busy && !status.attending(conv)
}

/// The settings the rules read, borrowed from wherever a platform keeps them.
#[derive(Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct Rules<'a> {
    pub enabled: bool,
    pub notify_calls: bool,
    pub muted_mentions: bool,
    pub direct: bool,
    pub groups: bool,
    pub reactions: bool,
    pub birthdays: bool,
    pub dnd: DoNotDisturb,
    pub mutes: &'a MuteList,
    pub exceptions: &'a ExceptionList,
    pub muted_callers: &'a BTreeSet<String>,
    /// A timed "do not disturb" is running.
    pub paused: bool,
}

impl<'a> Rules<'a> {
    /// The rules of the preferences the Settings dialog edits.
    pub fn from_prefs(prefs: &'a AppPrefs) -> Self {
        let NotifyPrefs {
            enabled,
            calls,
            muted_mentions,
            dnd,
            direct,
            groups,
            reactions,
            birthdays,
            ..
        } = prefs.notify;
        Self {
            enabled,
            notify_calls: calls,
            muted_mentions,
            direct,
            groups,
            reactions,
            birthdays,
            dnd,
            mutes: &prefs.mutes,
            exceptions: &prefs.mute_exceptions,
            muted_callers: &prefs.muted_callers,
            paused: false,
        }
    }

    /// Whether this particular message may notify: its conversation is not muted and it is not
    /// in the do-not-disturb hours or a timed do-not-disturb. Combine with [`should_notify`].
    ///
    /// A muted group still notifies for a message that mentions the account or everyone (the
    /// official client checks `isGroupMentionMeMuted` / `isGroupMentionAllMuted` for muted
    /// groups), unless that is switched off. A conversation with its own choice
    /// ([`crate::MuteExceptions`]) follows that instead, reminders included.
    pub fn notice_allowed(&self, notice: &MessageNotice, now_ms: i64, minute_of_day: u16) -> bool {
        // A phone's Quick Settings tile mutes everything for a while.
        if crate::home_view::snoozed(notice, now_ms) {
            return false;
        }
        let muted = self.mutes.is_muted(notice.conv.as_str(), now_ms);
        let through = exceptions_of(self.exceptions, notice.conv.as_str(), self.muted_mentions);
        let breaks_mute = (notice.mention
            && if notice.everyone {
                through.all
            } else {
                through.me
            })
            || (notice.reminder && through.reminders)
            || notice.kind == NoticeKind::Snooze;
        // The 1-1 and group switches; a friend request is neither.
        let reaction_ok = notice.kind != NoticeKind::Reaction || self.reactions;
        // What the account asked to be reminded of does not go by the message switches.
        let kind_on = if matches!(notice.kind, NoticeKind::CatchUp | NoticeKind::Snooze) {
            true
        } else if notice.kind == NoticeKind::Birthday {
            self.birthdays
        } else if notice.request {
            true
        } else if notice.group {
            self.groups && reaction_ok
        } else {
            self.direct && reaction_ok
        };
        kind_on && (!muted || breaks_mute) && !self.dnd.active_at(minute_of_day) && !self.paused
    }

    /// Whether a call notice may become a notification: notifications and call notifications
    /// are on, and for a group call its group is not muted. A 1-1 call rings even in a muted
    /// chat, and every call even in the do-not-disturb hours. "Stopped ringing" always passes
    /// (it only replaces a ringing notification that was shown).
    pub fn call_allowed(&self, notice: &CallNotice, now_ms: i64) -> bool {
        if !self.enabled || !self.notify_calls {
            return false;
        }
        match notice {
            CallNotice::Incoming {
                conv, group: true, ..
            } => !self.mutes.is_muted(conv.as_str(), now_ms),
            CallNotice::Incoming { conv, .. } => !self.muted_callers.contains(conv.as_str()),
            CallNotice::Over { .. } => true,
        }
    }
}

/// The conversation of a notification that belongs to no chat: a reminder made by itself.
pub const NO_CHAT: &str = "zalor:planner";

/// Whether `notice` should become a notification at all. A reminder is told although its chat
/// is the one being looked at: nothing there says it.
pub fn notice_wanted(enabled: bool, status: &ShellStatus, notice: &MessageNotice) -> bool {
    if notice.reminder {
        enabled && !status.busy
    } else {
        should_notify(enabled, status, &notice.conv)
    }
}

/// One notification to show.
#[derive(Clone, PartialEq, Eq)]
pub enum Toast {
    /// `count` messages in one conversation; `latest` is the newest.
    Conversation {
        latest: Box<MessageNotice>,
        count: u32,
    },
    /// Messages in several conversations, merged because of the rate limit.
    Summary { messages: u32, conversations: u32 },
}

zalo_redact::redacted_debug!(
    enum Toast {
        Conversation,
        Summary,
    }
);

impl Toast {
    /// The conversation a click should open.
    pub fn conv(&self) -> Option<&ConvId> {
        match self {
            Self::Conversation { latest, .. } => {
                Some(&latest.conv).filter(|c| c.as_str() != NO_CHAT)
            }
            Self::Summary { .. } => None,
        }
    }

    /// The picture to show: the group's or the sender's avatar (a URL).
    pub fn avatar_url(&self) -> Option<&str> {
        match self {
            Self::Conversation { latest, .. } => latest.avatar_url.as_deref(),
            Self::Summary { .. } => None,
        }
    }

    /// A friend request, which cannot be replied to or marked read.
    pub fn is_request(&self) -> bool {
        matches!(self, Self::Conversation { latest, .. } if latest.request)
    }

    /// About a hidden chat: no picture, mark-as-read or inline reply.
    pub fn is_private(&self) -> bool {
        matches!(self, Self::Conversation { latest, .. } if latest.private)
    }

    /// The daily summary: it is of no chat, so nothing to mark read or reply to.
    pub fn is_catch_up(&self) -> bool {
        matches!(self, Self::Conversation { latest, .. } if latest.kind == NoticeKind::CatchUp)
    }

    /// Whether there is a chat to answer or to mark read.
    pub fn has_chat(&self) -> bool {
        !self.is_catch_up() && self.conv().is_some()
    }

    /// Who a reply goes to: the group, or the person.
    pub fn reply_target(&self) -> Option<&str> {
        match self {
            Self::Conversation { latest, .. } => Some(&latest.conv_name),
            Self::Summary { .. } => None,
        }
    }

    /// `(summary, body)` of the notification.
    pub fn content(&self, show_preview: bool) -> (String, String) {
        // Locked: the original replaces title and text (`STR_PASS_CODE_NOTIFY_MESSAGE`).
        if crate::app_lock_ui::is_locked() {
            return ("Zalo".to_owned(), t("notify.locked").to_owned());
        }
        // A hidden chat: no sender, group or text, whatever the preview setting.
        if matches!(self, Self::Conversation { latest, .. } if latest.private) {
            return ("Zalo".to_owned(), t("notify.locked").to_owned());
        }
        match self {
            Self::Conversation { latest, count } if latest.request => {
                // A friend request: who asked, and the greeting when previews are on.
                let body = if show_preview && !latest.preview.is_empty() {
                    format!("{}: {}", latest.sender_name, latest.preview)
                } else if *count > 1 {
                    tf("notify.n_new", &[("n", &count.to_string())])
                } else {
                    latest.sender_name.clone()
                };
                (t("notify.friend_request").to_owned(), body)
            }
            Self::Conversation { latest, count } => {
                // "Sender (Group)" in a group, the sender in a 1-1 chat.
                let title = if latest.group && latest.conv_name != latest.sender_name {
                    format!("{} ({})", latest.sender_name, latest.conv_name)
                } else {
                    latest.sender_name.clone()
                };
                // Reactions and birthdays carry no message text.
                // A snooze or reminder does: it follows the previews setting.
                let show_preview = show_preview
                    || matches!(
                        latest.kind,
                        NoticeKind::Reaction | NoticeKind::Birthday | NoticeKind::CatchUp
                    );
                let text = if show_preview {
                    latest.preview.clone()
                } else if latest.reminder || latest.kind == NoticeKind::Snooze {
                    t("model.reminder").to_owned()
                } else if latest.mention {
                    t("notify.mentioned").to_owned()
                } else {
                    t("notify.new_message").to_owned()
                };
                let body = match (*count, show_preview) {
                    (1, _) => text,
                    (n, true) => {
                        format!("{}\n{text}", tf("notify.n_new", &[("n", &n.to_string())]))
                    }
                    (n, false) => tf("notify.n_new", &[("n", &n.to_string())]),
                };
                (title, body)
            }
            Self::Summary {
                messages,
                conversations,
            } => (
                "zalor".to_owned(),
                tf(
                    "notify.summary",
                    &[
                        ("messages", &messages.to_string()),
                        ("conversations", &conversations.to_string()),
                    ],
                ),
            ),
        }
    }
}

/// `(summary, body)` of a call notification.
pub fn call_content(notice: &CallNotice) -> (String, String) {
    match notice {
        CallNotice::Incoming {
            peer_name,
            video,
            group,
            ..
        } => {
            let what = match (*group, *video) {
                (true, true) => t("notify.incoming_group_video"),
                (true, false) => t("notify.incoming_group_call"),
                (false, true) => t("notify.incoming_video"),
                (false, false) => t("notify.incoming_call"),
            };
            (peer_name.clone(), format!("{what} · zalor"))
        }
        CallNotice::Over { text, .. } => ("zalor".to_owned(), text.clone()),
    }
}

/// The conversations in `before` that are not in `now` (both sorted): the ones that were read.
pub fn newly_read(before: &[ConvId], now: &[ConvId]) -> Vec<ConvId> {
    before
        .iter()
        .filter(|c| now.binary_search(c).is_err())
        .cloned()
        .collect()
}
