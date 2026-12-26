//! Turning bursts of notices into few notifications.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};

use zalor_model::{ConvId, MsgId};
use zalor_ui::MessageNotice;
use zalor_ui::notify_rules::Toast;

/// Limits for [`Coalescer`].
#[derive(Clone, Copy, Debug)]
pub struct CoalesceLimits {
    /// After a conversation's notification, further messages in it wait this long and are then
    /// shown as one.
    pub per_conversation: Duration,
    /// At most `burst` notifications in any `window`. Beyond that, everything due is merged into
    /// one summary.
    pub burst: usize,
    pub window: Duration,
}

impl Default for CoalesceLimits {
    fn default() -> Self {
        Self {
            per_conversation: Duration::from_secs(5),
            burst: 3,
            window: Duration::from_secs(10),
        }
    }
}

#[derive(Debug)]
struct Pending {
    latest: MessageNotice,
    count: u32,
    /// The ones before `latest`, to fall back to when it is withdrawn.
    earlier: Vec<MessageNotice>,
}

/// The most of [`Pending::earlier`].
const EARLIER: usize = 8;

/// Turns a stream of notices into a rate-limited stream of [`Toast`]s. Pure: time is passed in.
///
/// - The first message in a quiet conversation is shown at once.
/// - More messages in that conversation within `per_conversation` are held, then shown as one
///   "N new messages" notification (which replaces the previous one where the platform can).
/// - If more conversations are due than the burst budget allows, they become one summary.
#[derive(Debug)]
pub struct Coalescer {
    limits: CoalesceLimits,
    pending: BTreeMap<ConvId, Pending>,
    last_shown: HashMap<ConvId, Instant>,
    /// When recent toasts were shown, oldest first, within `limits.window`.
    shown: VecDeque<Instant>,
}

impl Coalescer {
    pub fn new(limits: CoalesceLimits) -> Self {
        Self {
            limits,
            pending: BTreeMap::new(),
            last_shown: HashMap::new(),
            shown: VecDeque::new(),
        }
    }

    /// Adds a notice and returns what is due now.
    pub fn push(&mut self, notice: MessageNotice, now: Instant) -> Vec<Toast> {
        match self.pending.get_mut(&notice.conv) {
            Some(p) => {
                p.count += 1;
                // A mention in the burst keeps showing as one.
                let mention = p.latest.mention || notice.mention;
                if p.earlier.len() >= EARLIER {
                    p.earlier.remove(0);
                }
                p.earlier.push(std::mem::replace(&mut p.latest, notice));
                p.latest.mention = mention;
            }
            None => {
                self.pending.insert(
                    notice.conv.clone(),
                    Pending {
                        latest: notice,
                        count: 1,
                        earlier: Vec::new(),
                    },
                );
            }
        }
        self.poll(now)
    }

    /// These conversations were read: drop what is held back for them.
    pub fn forget(&mut self, convs: &[ConvId]) {
        for conv in convs {
            self.pending.remove(conv);
        }
    }

    /// The message `msg` was recalled, deleted or disappeared: it is not told about.
    pub fn withdraw(&mut self, conv: &ConvId, msg: &MsgId) {
        let Some(p) = self.pending.get_mut(conv) else {
            return;
        };
        let is_it = |n: &MessageNotice| n.msg.as_ref() == Some(msg);
        if is_it(&p.latest) {
            let Some(before) = p.earlier.pop() else {
                self.pending.remove(conv);
                return;
            };
            p.latest = before;
        } else if let Some(at) = p.earlier.iter().position(is_it) {
            p.earlier.remove(at);
        } else {
            return;
        }
        p.count -= 1;
    }

    /// The user is looking at the window: drop everything held back.
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    fn due(&self, conv: &ConvId, now: Instant) -> bool {
        self.last_shown
            .get(conv)
            .is_none_or(|t| now.duration_since(*t) >= self.limits.per_conversation)
    }

    /// Returns the toasts that are due at `now`.
    pub fn poll(&mut self, now: Instant) -> Vec<Toast> {
        while self
            .shown
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.limits.window)
        {
            self.shown.pop_front();
        }
        self.last_shown
            .retain(|_, t| now.duration_since(*t) < self.limits.per_conversation);

        let due: Vec<ConvId> = self
            .pending
            .keys()
            .filter(|c| self.due(c, now))
            .cloned()
            .collect();
        let budget = self.limits.burst.saturating_sub(self.shown.len());
        if due.is_empty() || budget == 0 {
            return Vec::new();
        }
        let mut toasts = Vec::new();
        if due.len() <= budget {
            for conv in due {
                if let Some(p) = self.pending.remove(&conv) {
                    toasts.push(Toast::Conversation {
                        latest: Box::new(p.latest),
                        count: p.count,
                    });
                }
                self.last_shown.insert(conv, now);
                self.shown.push_back(now);
            }
        } else {
            let (mut messages, mut conversations) = (0, 0);
            for conv in due {
                if let Some(p) = self.pending.remove(&conv) {
                    messages += p.count;
                    conversations += 1;
                }
                self.last_shown.insert(conv, now);
            }
            self.shown.push_back(now);
            toasts.push(Toast::Summary {
                messages,
                conversations,
            });
        }
        toasts
    }

    /// When [`Self::poll`] next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        // `None` inside: a conversation that is due now, waiting only for the burst budget.
        let conv_due = self
            .pending
            .keys()
            .map(|c| {
                self.last_shown
                    .get(c)
                    .map(|t| *t + self.limits.per_conversation)
            })
            .min()?;
        let budget_free = if self.shown.len() >= self.limits.burst {
            self.shown.front().map(|t| *t + self.limits.window)
        } else {
            None
        };
        match (conv_due, budget_free) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::{ConvId, MsgId};
    use zalor_ui::notify_rules::newly_read;

    use super::*;
    use crate::notify::testing::{limits, notice};

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn burst_in_one_conversation_is_coalesced() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        let first = c.push(notice("g1", "một"), t0);
        assert_eq!(
            first,
            [Toast::Conversation {
                latest: Box::new(notice("g1", "một")),
                count: 1
            }]
        );
        assert!(c.push(notice("g1", "hai"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("g1", "ba"), t0 + secs(2)).is_empty());
        assert_eq!(c.next_deadline(), Some(t0 + secs(5)));
        assert!(c.poll(t0 + secs(4)).is_empty());
        assert_eq!(
            c.poll(t0 + secs(5)),
            [Toast::Conversation {
                latest: Box::new(notice("g1", "ba")),
                count: 2
            }]
        );
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn many_conversations_become_a_summary() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        // Three conversations use up the burst budget.
        for conv in ["d1", "d2", "d3"] {
            assert_eq!(c.push(notice(conv, "hi"), t0).len(), 1);
        }
        // Two more wait for the budget.
        assert!(c.push(notice("d4", "hi"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("d5", "hi"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("d5", "again"), t0 + secs(2)).is_empty());
        assert_eq!(c.next_deadline(), Some(t0 + secs(10)));
        assert_eq!(
            c.poll(t0 + secs(10)),
            [
                Toast::Conversation {
                    latest: Box::new(notice("d4", "hi")),
                    count: 1
                },
                Toast::Conversation {
                    latest: Box::new(notice("d5", "again")),
                    count: 2
                },
            ]
        );
    }

    #[test]
    fn over_budget_due_conversations_merge() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(CoalesceLimits {
            burst: 2,
            ..limits()
        });
        assert_eq!(c.push(notice("d1", "a"), t0).len(), 1);
        assert_eq!(c.push(notice("d2", "b"), t0).len(), 1);
        for conv in ["d3", "d4", "d5"] {
            assert!(c.push(notice(conv, "x"), t0 + secs(1)).is_empty());
        }
        assert_eq!(
            c.poll(t0 + secs(10)),
            [Toast::Summary {
                messages: 3,
                conversations: 3
            }]
        );
    }

    #[test]
    fn attending_drops_pending() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "a"), t0);
        c.push(notice("g1", "b"), t0);
        c.clear();
        assert!(c.poll(t0 + secs(6)).is_empty());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn a_mention_in_a_burst_is_kept_by_the_coalescer() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "một"), t0);
        let mut mention = notice("g1", "hai");
        mention.mention = true;
        assert!(c.push(mention, t0 + secs(1)).is_empty());
        assert!(c.push(notice("g1", "ba"), t0 + secs(2)).is_empty());
        let toasts = c.poll(t0 + secs(5));
        assert!(matches!(
            &toasts[..],
            [Toast::Conversation { latest, count: 2 }] if latest.mention
        ));
    }

    #[test]
    fn a_withdrawn_message_is_not_told_after_the_burst() {
        let mut c = Coalescer::new(limits());
        let start = Instant::now();
        let message = |id: &str| {
            let mut n = notice("d1", id);
            n.msg = Some(MsgId::new(id));
            n
        };
        assert_eq!(c.push(message("1"), start).len(), 1);
        for id in ["2", "3"] {
            assert!(c.push(message(id), start + secs(1)).is_empty());
        }
        let conv = ConvId::new("d1");
        c.withdraw(&conv, &MsgId::new("3"));
        let toasts = c.poll(start + secs(60));
        assert!(matches!(
            &toasts[..],
            [Toast::Conversation { latest, count: 1 }] if latest.preview == "2"
        ));
        assert!(c.push(message("4"), start + secs(61)).is_empty());
        c.withdraw(&conv, &MsgId::new("4"));
        assert!(c.poll(start + secs(120)).is_empty());
    }

    #[test]
    fn read_conversations_are_dropped_from_the_pending_burst() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "một"), t0);
        c.push(notice("g1", "hai"), t0 + secs(1));
        c.forget(&[ConvId::new("g1")]);
        assert!(c.poll(t0 + secs(6)).is_empty());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn newly_read_finds_the_conversations_that_left_the_unread_list() {
        let ids = |v: &[&str]| v.iter().map(|s| ConvId::new(*s)).collect::<Vec<_>>();
        let before = ids(&["a", "b", "c"]);
        let now = ids(&["b"]);
        assert_eq!(newly_read(&before, &now), ids(&["a", "c"]));
        assert!(
            newly_read(&now, &before).is_empty(),
            "new unread is not read"
        );
    }
}
