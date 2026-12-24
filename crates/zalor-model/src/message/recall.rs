//! Recalling ("delete for everyone") your own messages, and the limits of the multi-message
//! selection (`docs/re/message-actions.md` section 7). Rules read in the official PC bundle
//! (`compact-app-pc.6ed8ac72dac5ca3df561.js`, offsets below are into that file):
//!
//! - `canRecall` (3320649): the message is the account's own, is not a call, not already recalled
//!   or deleted for everyone, did not fail and is not still local (no server id), and is younger
//!   than `recallMessageMaxTime`.
//! - `recallMessageMaxTime` (8503759): 5 minutes by default; the server's settings
//!   `chat.time_undomsg` (seconds, 86400 in the captured `getServerInfo`) replace it (8528669).
//!   zalor has no server-settings plumbing yet, so it uses the captured 24 hours.
//! - `canRecallMulti` (3320976): every selected message passes `canRecall`.
//! - `max_msg_per_recall` = 50 and `max_msg_per_del` = 50 (server overridable),
//!   `limit_selected_item` = 100 (8320236).
//! - Groups have no extra rule for recalling your own message. An admin removing somebody
//!   else's message is a different action ([`admin_deletable`]: `canDFE`, 21949873, delete for
//!   everyone through `deletemsg` with `onlyMe` 0). The official client also hides it unless the
//!   server flag `enable_DFE_admin` is on; zalor has no server settings and leaves that refusal
//!   to the server. `expire_time_DFE_admin` is 1800 s by default.

use crate::domain::{DeliveryStatus, Message, MessageBody};
use crate::group_admin::Role;
use crate::ids::Timestamp;

/// How old an own message may be to be recalled, in milliseconds.
pub const RECALL_MAX_MS: i64 = 86_400_000;
/// Most messages one recall may take (`max_msg_per_recall`).
pub const MAX_PER_RECALL: usize = 50;
/// Most messages one delete may take (`max_msg_per_del`).
pub const MAX_PER_DELETE: usize = 50;
/// Most messages that can be selected at once (`limit_selected_item`).
pub const MAX_SELECTED: usize = 100;

/// Why a recall was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecallRefusal {
    /// A message is older than [`RECALL_MAX_MS`] (`STR_RECALL_MSG_TOAST_EXPIRED_TIME`).
    Expired,
    /// More than [`MAX_PER_RECALL`] messages (`STR_NOT_RECALL_MULTIPLE_MSG`).
    TooMany,
    /// Not the account's own, not on the server, a call, already recalled, or nothing selected.
    Unavailable,
}

/// The original's `canRecall` for `m` at `now_ms`.
pub fn recallable(m: &Message, now_ms: i64) -> bool {
    m.outgoing
        && m.server_id.is_some()
        && !matches!(
            m.status,
            DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
        )
        && !matches!(m.body, MessageBody::Call(_) | MessageBody::Recalled)
        && now_ms.saturating_sub(m.ts.millis()) < RECALL_MAX_MS
}

/// How old another member's message may be for an admin to delete it, in milliseconds.
pub const ADMIN_DELETE_MAX_MS: i64 = 1_800_000;

/// The original's `canDFE` for somebody else's group message `m` at `now_ms`: the owner may
/// delete anybody's, a deputy only a plain member's.
pub fn admin_deletable(m: &Message, mine: Role, sender: Role, now_ms: i64) -> bool {
    let ranked = match mine {
        Role::Owner => true,
        Role::Deputy => sender == Role::Member,
        Role::Member => false,
    };
    ranked
        && !m.outgoing
        && m.server_id.is_some()
        && !m.body.is_notice()
        && !matches!(m.body, MessageBody::Call(_) | MessageBody::Recalled)
        && now_ms.saturating_sub(m.ts.millis()) < ADMIN_DELETE_MAX_MS
}

/// Why `m` cannot be recalled, or `None` when it can: [`RecallRefusal::Expired`] when only the
/// age is wrong.
pub fn refusal(m: &Message, now_ms: i64) -> Option<RecallRefusal> {
    if recallable(m, now_ms) {
        return None;
    }
    let mut young = m.clone();
    young.ts = Timestamp::from_millis(now_ms);
    Some(if recallable(&young, now_ms) {
        RecallRefusal::Expired
    } else {
        RecallRefusal::Unavailable
    })
}

/// The original's `getStringTime` (`_convertTimeToString`): the largest units of `secs`
/// ("24 hours"). A unit is used only when the remainder is strictly larger than it (`>`), so
/// 86400 reads as 24 hours, not 1 day. `vi` picks the Vietnamese unit words.
pub fn window_text(secs: i64, vi: bool) -> String {
    let mut rest = secs;
    let mut parts = Vec::new();
    for (size, en, vi_word) in [
        (86_400, "day", "ngày"),
        (3_600, "hour", "giờ"),
        (60, "minute", "phút"),
    ] {
        let n = if rest > size { rest / size } else { 0 };
        rest -= n * size;
        if n > 0 {
            parts.push(if vi {
                format!("{n} {vi_word}")
            } else {
                format!("{n} {en}{}", if n > 1 { "s" } else { "" })
            });
        }
    }
    if rest > 0 {
        parts.push(if vi {
            format!("{rest} giây")
        } else {
            format!("{rest} second{}", if rest > 1 { "s" } else { "" })
        });
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{MsgId, UserId};

    fn own(ts: i64) -> Message {
        Message {
            uid: 1,
            local_id: None,
            server_id: Some(MsgId::new("10")),
            sender: UserId::new("me"),
            outgoing: true,
            ts: Timestamp::from_millis(ts),
            body: MessageBody::Text("hi".into()),
            status: DeliveryStatus::Sent,
            reactions: crate::Reactions::default(),
            rev: 0,
        }
    }

    #[test]
    fn only_young_sent_own_messages_can_be_recalled() {
        let now = 100_000_000;
        assert!(recallable(&own(now - 1000), now));
        assert!(!recallable(&own(now - RECALL_MAX_MS), now));
        let mut m = own(now);
        m.outgoing = false;
        assert!(!recallable(&m, now));
        let mut m = own(now);
        m.server_id = None;
        assert!(!recallable(&m, now));
        let mut m = own(now);
        m.status = DeliveryStatus::Failed { reason: "x".into() };
        assert!(!recallable(&m, now));
        let mut m = own(now);
        m.status = DeliveryStatus::Pending;
        assert!(!recallable(&m, now));
        let mut m = own(now);
        m.body = MessageBody::Recalled;
        assert!(!recallable(&m, now));
    }

    #[test]
    fn an_old_message_is_expired_not_unavailable() {
        let now = 200_000_000;
        assert_eq!(
            refusal(&own(now - RECALL_MAX_MS - 1), now),
            Some(RecallRefusal::Expired)
        );
        assert_eq!(refusal(&own(now), now), None);
        let mut m = own(now - RECALL_MAX_MS - 1);
        m.outgoing = false;
        assert_eq!(refusal(&m, now), Some(RecallRefusal::Unavailable));
    }

    #[test]
    fn the_window_reads_like_get_string_time() {
        assert_eq!(window_text(86_400, false), "24 hours");
        assert_eq!(window_text(86_400, true), "24 giờ");
        assert_eq!(window_text(300, false), "5 minutes");
        assert_eq!(window_text(61, false), "1 minute 1 second");
    }
}

#[cfg(test)]
mod scenario_tests;
