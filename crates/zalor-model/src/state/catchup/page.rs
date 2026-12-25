//! The lines of the "Catch up" page, most important first.

use std::collections::HashSet;

use super::rules;
use super::{DAY_MS, State, chat_key};
use crate::domain::{
    AttachmentKind, CallOutcome, Conversation, ConversationKind, Message, MessageBody,
};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::notices::{NoticeKind, mention_kind};

/// How far back a missed call, a task or a reminder is still worth a line.
const BEHIND_MS: i64 = 7 * DAY_MS;
/// How long a poll nobody voted in is offered.
const POLL_MS: i64 = 14 * DAY_MS;

/// Why a line is on the page, most important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CatchUpWhy {
    Mention,
    Reply,
    Question,
    MissedCall,
    Task,
    Reminder,
    Poll,
    Pinned,
    Frequent,
    Busy,
    Unread,
}

impl CatchUpWhy {
    /// Whether the line stands for the chat's unread messages (marking it reads the chat).
    pub fn is_of_messages(self) -> bool {
        !matches!(self, Self::Task | Self::Reminder | Self::Poll)
    }
}

/// What the loaded new messages of a chat hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub photos: u32,
    pub files: u32,
    pub links: u32,
}

impl Tally {
    pub(super) fn add(&mut self, body: &MessageBody) {
        match body {
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { .. }
                | AttachmentKind::Video { .. }
                | AttachmentKind::Gif { .. } => self.photos += 1,
                AttachmentKind::File => self.files += 1,
                AttachmentKind::Voice => {}
            },
            other if super::digest::link_of(other).is_some() => self.links += 1,
            _ => {}
        }
    }
}

/// One line of the page.
#[derive(Clone, PartialEq, Eq)]
pub struct CatchUpItem {
    pub why: CatchUpWhy,
    /// What [`State::mark_catch_up`] takes.
    pub key: String,
    pub stamp: i64,
    pub conv: Option<ConvId>,
    /// The message to open the chat at.
    pub msg: Option<MsgId>,
    pub sender: Option<UserId>,
    /// The message, question, task or reminder. It is read from the model each time, never kept.
    pub text: String,
    /// Unread messages of the chat; 0 for a chat only marked unread.
    pub count: u32,
    pub tally: Tally,
    pub muted: bool,
}

zalo_redact::redacted_debug!(struct CatchUpItem { why, stamp, conv, count, muted });

/// How much there is of each kind, for the daily summary and the entry's count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Mentions and replies.
    pub mentions: usize,
    pub questions: usize,
    pub calls: usize,
    /// Tasks and reminders.
    pub tasks: usize,
    pub polls: usize,
    /// Chats with new messages.
    pub chats: usize,
}

impl Summary {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn of(items: &[CatchUpItem]) -> Self {
        let mut s = Self::default();
        let mut chats = HashSet::new();
        for item in items {
            match item.why {
                CatchUpWhy::Mention | CatchUpWhy::Reply => s.mentions += 1,
                CatchUpWhy::Question => s.questions += 1,
                CatchUpWhy::MissedCall => s.calls += 1,
                CatchUpWhy::Task | CatchUpWhy::Reminder => s.tasks += 1,
                CatchUpWhy::Poll => s.polls += 1,
                _ => {}
            }
            if item.why.is_of_messages() {
                chats.insert(item.conv.as_ref());
            }
        }
        s.chats = chats.len();
        s
    }
}

struct Chat<'a> {
    c: &'a Conversation,
    muted: bool,
    key: String,
    stamp: i64,
}

impl Chat<'_> {
    fn line(&self, why: CatchUpWhy, m: Option<&Message>) -> CatchUpItem {
        CatchUpItem {
            why,
            key: self.key.clone(),
            stamp: self.stamp,
            conv: Some(self.c.id.clone()),
            msg: m.and_then(|m| m.server_id.clone()),
            sender: m.map(|m| m.sender.clone()),
            text: m.map(|m| m.body.preview_text()).unwrap_or_default(),
            count: self.c.unread,
            tally: Tally::default(),
            muted: self.muted,
        }
    }
}

impl State {
    /// The page's lines at `now`, most important first, newest first within one reason.
    /// `muted` says which chats are muted: of those only mentions of the account by name,
    /// replies, missed calls, tasks and polls are told of. `utc_offset_s` places weekly and
    /// monthly reminders.
    pub fn catch_up(
        &self,
        now: Timestamp,
        utc_offset_s: i32,
        muted: &dyn Fn(&ConvId) -> bool,
    ) -> Vec<CatchUpItem> {
        let Some(me) = self.my_id() else {
            return Vec::new();
        };
        if self.hidden_withheld() {
            return Vec::new();
        }
        let now = now.millis();
        let frequent: HashSet<ConvId> = self.frequent_people(Timestamp(now)).into_iter().collect();
        let mut items = Vec::new();
        let mut polls = HashSet::new();
        for c in self.conversations() {
            let may_call = now.saturating_sub(c.last_activity.millis()) <= BEHIND_MS;
            if !(c.has_unread() || may_call) || !self.catches_up(c) {
                continue;
            }
            let chat = Chat {
                c,
                muted: muted(&c.id),
                key: chat_key(&c.id),
                stamp: c.last_activity.millis(),
            };
            if self.catch_up_data().handled(&chat.key, chat.stamp) {
                continue;
            }
            self.chat_lines(&chat, me, now, &frequent, &mut polls, &mut items);
        }
        self.task_lines(me, now, &mut items);
        self.board_lines(now, utc_offset_s, muted, &mut polls, &mut items);
        items.sort_by(|a, b| {
            (a.why, b.stamp)
                .cmp(&(b.why, a.stamp))
                .then_with(|| a.key.cmp(&b.key))
        });
        items
    }

    /// [`Summary::of`] the page.
    pub fn catch_up_summary(
        &self,
        now: Timestamp,
        utc_offset_s: i32,
        muted: &dyn Fn(&ConvId) -> bool,
    ) -> Summary {
        Summary::of(&self.catch_up(now, utc_offset_s, muted))
    }

    /// The loaded incoming messages of `c` that are unread, oldest first.
    fn new_messages(&self, c: &Conversation) -> Vec<&Message> {
        let Some(window) = self.windows.get(&c.id).filter(|_| c.unread > 0) else {
            return Vec::new();
        };
        let mut new: Vec<&Message> = window
            .iter()
            .rev()
            .filter(|m| !m.outgoing && !m.body.is_notice())
            .take(usize::try_from(c.unread).unwrap_or(usize::MAX))
            .collect();
        new.reverse();
        new
    }

    /// The newest missed call of `c` that nothing of the account came after.
    fn missed_call(&self, c: &Conversation, now: i64) -> Option<&Message> {
        let visited = self.catch_up_data().visited;
        let trimmed = self
            .trimmed_calls
            .iter()
            .filter(|t| t.conv == c.id && !t.answered)
            .map(|t| &t.line);
        for m in self.windows.get(&c.id)?.iter().rev().chain(trimmed) {
            if m.outgoing {
                return None;
            }
            if now.saturating_sub(m.ts.millis()) > BEHIND_MS {
                return None;
            }
            if matches!(&m.body, MessageBody::Call(r) if r.outcome == CallOutcome::Missed) {
                return (c.has_unread() || m.ts.millis() > visited).then_some(m);
            }
        }
        None
    }

    fn chat_lines(
        &self,
        chat: &Chat<'_>,
        me: &UserId,
        now: i64,
        frequent: &HashSet<ConvId>,
        polls: &mut HashSet<i64>,
        items: &mut Vec<CatchUpItem>,
    ) {
        let c = chat.c;
        let new = self.new_messages(c);
        let mut tally = Tally::default();
        for m in &new {
            tally.add(&m.body);
        }
        let start = items.len();
        // By name even in a muted chat; "@All" only where the chat is not muted.
        let mention = new.iter().rev().find(|m| {
            mention_kind(&m.body, me).is_some_and(|k| k == NoticeKind::Me || !chat.muted)
        });
        if let Some(m) = mention {
            items.push(chat.line(CatchUpWhy::Mention, Some(m)));
        } else if self.has_mention(&c.id) && c.has_unread() && !chat.muted {
            // The message is not loaded: the notice says which it was.
            let notice = self.mention_notices().iter().find(|n| n.conv == c.id);
            let mut line = chat.line(CatchUpWhy::Mention, None);
            if let Some(n) = notice {
                line.msg = Some(n.server_id.clone());
                line.sender = Some(n.sender.clone());
                line.text = n.body.preview_text();
            }
            items.push(line);
        }
        if let Some(m) = new.iter().rev().find(|m| rules::replies_to(&m.body, me))
            && items[start..].iter().all(|i| i.msg != m.server_id)
        {
            items.push(chat.line(CatchUpWhy::Reply, Some(m)));
        }
        if items.len() == start
            && !chat.muted
            && matches!(c.kind, ConversationKind::Direct { .. })
            && !matches!(c.special, crate::domain::SpecialChat::Official { .. })
            && !self.answered_since(&c.id, new.first().copied())
            && let Some(m) = new.iter().rev().find(|m| rules::asks(&m.body))
        {
            items.push(chat.line(CatchUpWhy::Question, Some(m)));
        }
        let call = self.missed_call(c, now);
        if let Some(m) = call {
            items.push(chat.line(CatchUpWhy::MissedCall, Some(m)));
        }
        // Polls the board knows nothing about yet: whether the account voted is not known.
        for m in &new {
            if let MessageBody::Poll(p) = &m.body
                && p.event.is_none()
                && p.poll_id
                    .is_none_or(|id| self.group_tools().find_poll(id).is_none())
                && p.poll_id.is_none_or(|id| polls.insert(id))
            {
                let mut line = chat.line(CatchUpWhy::Poll, Some(m));
                line.text.clone_from(&p.question);
                line.key = p.poll_id.map_or_else(
                    || format!("p:{}", line.msg.as_ref().map_or("", MsgId::as_str)),
                    |id| format!("p:{id}"),
                );
                line.stamp = m.ts.millis();
                if !self.catch_up_data().handled(&line.key, line.stamp) {
                    items.push(line);
                }
            }
        }
        // Everything else that is unread, unless the lines above said all there is.
        let only_calls = call.is_some()
            && !new.is_empty()
            && new.iter().all(|m| matches!(m.body, MessageBody::Call(_)));
        let told = items[start..].iter().any(|i| {
            matches!(
                i.why,
                CatchUpWhy::Mention | CatchUpWhy::Reply | CatchUpWhy::Question
            )
        });
        if c.has_unread() && !told && !only_calls && !chat.muted {
            let why = if c.is_pinned() {
                CatchUpWhy::Pinned
            } else if frequent.contains(&c.id) {
                CatchUpWhy::Frequent
            } else if c.is_group() {
                CatchUpWhy::Busy
            } else {
                CatchUpWhy::Unread
            };
            let mut line = chat.line(why, new.last().copied());
            if new.is_empty()
                && let Some(preview) = &c.last_message
            {
                line.text.clone_from(&preview.text);
                line.sender = Some(preview.sender.clone());
            }
            items.push(line);
        }
        for item in &mut items[start..] {
            item.tally = tally;
        }
    }

    /// Whether the account wrote in `conv` after `first`.
    fn answered_since(&self, conv: &ConvId, first: Option<&Message>) -> bool {
        let (Some(first), Some(window)) = (first, self.windows.get(conv)) else {
            return false;
        };
        window.iter().rev().any(|m| m.outgoing && m.ts > first.ts)
    }

    fn task_lines(&self, me: &UserId, now: i64, items: &mut Vec<CatchUpItem>) {
        for task in self.todo().all() {
            let Some(due) = task.due.filter(|d| *d > 0) else {
                continue;
            };
            let class = task.class(me, now);
            let conv = task.conv.as_ref();
            if !class.assignee
                || class.completed
                || due > now + DAY_MS
                || due < now - BEHIND_MS
                || conv.is_some_and(|c| self.is_hidden(c))
            {
                continue;
            }
            let key = format!("t:{}", task.id);
            if !self.catch_up_data().handled(&key, due) {
                items.push(CatchUpItem {
                    why: CatchUpWhy::Task,
                    key,
                    stamp: due,
                    conv: conv.cloned(),
                    msg: task.msg_id.as_deref().map(MsgId::new),
                    sender: Some(task.creator.clone()),
                    text: task.content.clone(),
                    count: 0,
                    tally: Tally::default(),
                    muted: false,
                });
            }
        }
    }

    /// Reminders and unvoted polls of the group boards that were read, and the messages the
    /// account asked to be reminded of.
    fn board_lines(
        &self,
        now: i64,
        utc_offset_s: i32,
        muted: &dyn Fn(&ConvId) -> bool,
        polls: &mut HashSet<i64>,
        items: &mut Vec<CatchUpItem>,
    ) {
        let data = self.catch_up_data();
        for c in self.conversations() {
            if !self.catches_up(c) {
                continue;
            }
            let mut push = |why, key: String, stamp: i64, sender: Option<&UserId>, text: &str| {
                if !data.handled(&key, stamp) {
                    items.push(CatchUpItem {
                        why,
                        key,
                        stamp,
                        conv: Some(c.id.clone()),
                        msg: None,
                        sender: sender.cloned(),
                        text: text.to_owned(),
                        count: 0,
                        tally: Tally::default(),
                        muted: muted(&c.id),
                    });
                }
            };
            if let Some(woken) = self.woken(&c.id) {
                let text = woken
                    .msg
                    .as_ref()
                    .and_then(|id| self.windows.get(&c.id)?.by_server_id(id))
                    .map(|m| m.body.preview_text())
                    .unwrap_or_default();
                let key = format!("z:{}", c.id.as_str());
                push(CatchUpWhy::Reminder, key, woken.at.millis(), None, &text);
            }
            let Some(board) = self.group_tools().board(&c.id) else {
                continue;
            };
            for r in &board.reminders {
                let at = r.next(Timestamp(now - DAY_MS), utc_offset_s);
                if let Some(at) = at.filter(|at| at.millis() <= now + DAY_MS)
                    && r.my_response != crate::group_tools::ReminderResponse::Declined
                {
                    let key = format!("r:{}", r.id);
                    push(
                        CatchUpWhy::Reminder,
                        key,
                        at.millis(),
                        Some(&r.creator),
                        &r.title,
                    );
                }
            }
            for p in &board.polls {
                if !p.closed
                    && !p.joined
                    && p.deadline.is_none_or(|d| d.millis() > now)
                    && p.created.millis() >= now - POLL_MS
                    && polls.insert(p.id)
                {
                    let key = format!("p:{}", p.id);
                    let at = p.created.millis();
                    push(CatchUpWhy::Poll, key, at, Some(&p.creator), &p.question);
                }
            }
        }
    }
}
