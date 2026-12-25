//! "Waiting for my answer" and "Waiting for them": chats whose last message is an open
//! question.

use super::rules;
use super::{DAY_MS, State, waiting_key};
use crate::compose::MentionKind;
use crate::domain::{Conversation, ConversationKind, DeliveryStatus, MessageBody, SpecialChat};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::notices::{NoticeKind, mention_kind};

/// How long an unanswered question is still offered.
const OPEN_MS: i64 = 30 * DAY_MS;

#[derive(Clone, PartialEq, Eq)]
pub struct Waiting {
    pub conv: ConvId,
    pub msg: Option<MsgId>,
    pub text: String,
    pub ts: Timestamp,
}

zalo_redact::redacted_debug!(struct Waiting { conv, ts });

/// Both directions, longest waiting first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WaitingList {
    pub mine: Vec<Waiting>,
    pub theirs: Vec<Waiting>,
}

impl State {
    /// The open questions at `now`. A dismissed one stays away until another question comes;
    /// muted and snoozed chats are not listed.
    pub fn waiting(&self, now: Timestamp, muted: &dyn Fn(&ConvId) -> bool) -> WaitingList {
        let mut out = WaitingList::default();
        let Some(me) = self.my_id() else {
            return out;
        };
        if self.hidden_withheld() {
            return out;
        }
        for c in self.conversations() {
            if now.millis().saturating_sub(c.last_activity.millis()) > OPEN_MS
                || matches!(c.special, SpecialChat::Official { .. })
                || !self.catches_up(c)
                || muted(&c.id)
            {
                continue;
            }
            let Some((mine, w)) = self.open_question(c, me) else {
                continue;
            };
            if self
                .catch_up_data()
                .handled(&waiting_key(&c.id), w.ts.millis())
            {
                continue;
            }
            if mine {
                out.mine.push(w);
            } else {
                out.theirs.push(w);
            }
        }
        out.mine.sort_by_key(|w| w.ts);
        out.theirs.sort_by_key(|w| w.ts);
        out
    }

    /// The last message of `c` when it is an open question, and whether it asks the account.
    fn open_question(&self, c: &Conversation, me: &UserId) -> Option<(bool, Waiting)> {
        let direct = matches!(c.kind, ConversationKind::Direct { .. });
        let last = self
            .windows
            .get(&c.id)
            .and_then(|w| w.iter().rev().find(|m| !m.body.is_notice()));
        let preview = c.last_message.as_ref();
        // The chat row can be newer than what is loaded of it.
        let stale = last.is_none_or(|m| preview.is_some_and(|p| p.ts > m.ts));
        if stale {
            let p = preview.filter(|_| direct)?;
            return rules::is_question(&p.text).then(|| {
                let w = Waiting {
                    conv: c.id.clone(),
                    msg: None,
                    text: p.text.clone(),
                    ts: p.ts,
                };
                (&p.sender != me, w)
            });
        }
        let m = last?;
        if !rules::asks(&m.body) || matches!(m.status, DeliveryStatus::Failed { .. }) {
            return None;
        }
        // In a group a question is for whom it names or replies to.
        if !direct {
            let for_somebody = if m.outgoing {
                matches!(&m.body, MessageBody::RichText(r)
                    if r.quote.is_some() || r.mentions.iter().any(|x| x.kind == MentionKind::User))
            } else {
                mention_kind(&m.body, me) == Some(NoticeKind::Me) || rules::replies_to(&m.body, me)
            };
            if !for_somebody {
                return None;
            }
        }
        let w = Waiting {
            conv: c.id.clone(),
            msg: m.server_id.clone(),
            text: m.body.preview_text(),
            ts: m.ts,
        };
        Some((!m.outgoing, w))
    }
}
