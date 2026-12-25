//! What the person keeps on this device to write with: own quick messages in folders, the
//! messages planned to be sent later, the spelling dictionary of their own words, the chats
//! that are not spell checked and the versions of long drafts. Nothing of it goes to Zalo
//! until a planned message is sent like any other one.
//!
//! **Send later** is zalor's own queue: a planned message goes only while zalor runs. One whose
//! time passed by more than [`LATE_MS`] is never sent by itself; it waits for the person.

use serde::{Deserialize, Serialize};

use crate::{Command, ConnectionState, ConvId, MsgId, Quote, RichText, State, Timestamp};

/// How late a planned message may still go by itself.
pub const LATE_MS: i64 = 2 * 60 * 1000;
pub const MAX_PLANNED: usize = 100;
pub const MAX_LOCAL_QUICK: usize = 500;
pub const MAX_WORDS: usize = 5000;
/// Characters of one quick message or planned message.
pub const MAX_TEXT: usize = 10_000;
const MAX_VERSIONS_PER_CHAT: usize = 10;
const MAX_VERSIONS: usize = 100;

/// A quick message kept on this device.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalQuick {
    pub id: u64,
    /// Empty: in no folder.
    pub folder: String,
    /// What is typed after `/`.
    pub keyword: String,
    pub text: String,
}

zalo_redact::redacted_debug!(struct LocalQuick { id });

/// Why a planned message has not gone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanState {
    #[default]
    Waiting,
    /// zalor was not running (or not connected) at the time.
    Missed,
    /// The chat was encrypted when it was written and is not any more.
    NoLongerEncrypted,
    /// The chat's disappearing time changed since it was planned.
    TimerChanged,
    /// The chat is gone, or this account may not send in it.
    CannotSend,
    /// The message it replies to was taken back.
    QuoteRecalled,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planned {
    pub id: u64,
    pub conv: ConvId,
    /// Unix milliseconds.
    pub at: i64,
    pub text: RichText,
    pub quote: Option<Quote>,
    /// The chat was encrypted when this was planned.
    pub encrypted: bool,
    /// The chat's disappearing time (ms) when this was planned.
    pub ttl: i64,
    #[serde(default)]
    pub state: PlanState,
}

zalo_redact::redacted_debug!(struct Planned { id, at, state });

/// An earlier state of a long draft.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftVersion {
    pub conv: ConvId,
    pub at: i64,
    pub text: RichText,
}

zalo_redact::redacted_debug!(struct DraftVersion { at });

/// Everything the account keeps for writing.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WritingData {
    pub quick: Vec<LocalQuick>,
    pub planned: Vec<Planned>,
    /// The personal dictionary.
    pub words: Vec<String>,
    pub spell_off: Vec<ConvId>,
    pub versions: Vec<DraftVersion>,
    pub next_id: u64,
}

zalo_redact::redacted_debug!(struct WritingData { next_id });

/// The account's [`WritingData`] in [`State`].
#[derive(Clone, Debug, Default)]
pub struct Writing {
    pub(crate) data: WritingData,
    loaded: bool,
    /// Changed by an event; saved on the next tick.
    dirty: bool,
}

/// What the person (or the clock) does with it.
#[derive(Clone, PartialEq, Eq)]
pub enum WritingOp {
    /// A new quick message (`id` 0) or an edited one.
    PutQuick(LocalQuick),
    DeleteQuick(u64),
    /// Adds the messages of a file; a keyword that is there already is replaced.
    ImportQuick(Vec<LocalQuick>),
    AddWord(String),
    RemoveWord(String),
    SpellOff(ConvId, bool),
    Plan {
        conv: ConvId,
        text: RichText,
        quote: Option<Quote>,
        at: i64,
    },
    Replan(u64, i64),
    CancelPlan(u64),
    /// The person says: send it now, whatever held it.
    SendPlanNow(u64),
    KeepVersion {
        conv: ConvId,
        text: RichText,
    },
}

zalo_redact::redacted_debug!(
    enum WritingOp {
        PutQuick,
        DeleteQuick,
        ImportQuick,
        AddWord,
        RemoveWord,
        SpellOff,
        Plan,
        Replan,
        CancelPlan,
        SendPlanNow,
        KeepVersion,
    }
);

impl WritingData {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn put_quick(&mut self, mut item: LocalQuick) {
        item.keyword = crate::quick::clean_keyword(&item.keyword);
        item.folder = item.folder.trim().chars().take(60).collect();
        item.text = item.text.trim().chars().take(MAX_TEXT).collect();
        if item.keyword.is_empty() || item.text.is_empty() {
            return;
        }
        // One message per keyword: the one written last.
        self.quick
            .retain(|q| q.id == item.id || !q.keyword.eq_ignore_ascii_case(&item.keyword));
        if let Some(old) = self.quick.iter_mut().find(|q| q.id == item.id) {
            *old = item;
        } else if self.quick.len() < MAX_LOCAL_QUICK {
            item.id = self.id();
            self.quick.push(item);
        }
    }

    fn keep_version(&mut self, conv: &ConvId, text: RichText, at: i64) {
        if text.text.trim().is_empty() || text.text.chars().count() > MAX_TEXT {
            return;
        }
        let last = self.versions.iter().rfind(|v| v.conv == *conv);
        if last.is_some_and(|v| v.text == text) {
            return;
        }
        self.versions.push(DraftVersion {
            conv: conv.clone(),
            at,
            text,
        });
        let mut of_chat = self.versions.iter().filter(|v| v.conv == *conv).count();
        self.versions.retain(|v| {
            let drop = v.conv == *conv && of_chat > MAX_VERSIONS_PER_CHAT;
            of_chat -= usize::from(drop);
            !drop
        });
        let excess = self.versions.len().saturating_sub(MAX_VERSIONS);
        self.versions.drain(..excess);
    }
}

impl State {
    /// What is kept for writing; empty until it has been read.
    pub fn writing(&self) -> &WritingData {
        &self.writing.data
    }

    pub fn writing_loaded(&self) -> bool {
        self.writing.loaded
    }

    pub(crate) fn writing_read(&mut self, data: WritingData) {
        self.writing = Writing {
            data,
            loaded: true,
            dirty: false,
        };
    }

    /// Does `op` and returns the commands: the save, and the send of a planned message.
    pub fn writing_op(&mut self, op: WritingOp, now: Timestamp) -> Vec<Command> {
        if self.account().is_none() || !self.writing.loaded {
            return Vec::new();
        }
        let before = self.writing.data.clone();
        let mut send = None;
        match op {
            WritingOp::PutQuick(item) => self.writing.data.put_quick(item),
            WritingOp::DeleteQuick(id) => self.writing.data.quick.retain(|q| q.id != id),
            WritingOp::ImportQuick(items) => {
                for mut item in items.into_iter().take(MAX_LOCAL_QUICK) {
                    item.id = 0;
                    self.writing.data.put_quick(item);
                }
            }
            WritingOp::AddWord(word) => {
                let words = &mut self.writing.data.words;
                if !word.is_empty() && words.len() < MAX_WORDS && !words.contains(&word) {
                    words.push(word);
                }
            }
            WritingOp::RemoveWord(word) => self.writing.data.words.retain(|w| *w != word),
            WritingOp::SpellOff(conv, off) => {
                self.writing.data.spell_off.retain(|c| *c != conv);
                if off {
                    self.writing.data.spell_off.push(conv);
                }
            }
            WritingOp::Plan {
                conv,
                text,
                quote,
                at,
            } => {
                if !text.text.trim().is_empty()
                    && text.text.chars().count() <= MAX_TEXT
                    && self.writing.data.planned.len() < MAX_PLANNED
                    && self.conversation(&conv).is_some()
                {
                    let planned = Planned {
                        id: self.writing.data.id(),
                        encrypted: self.e2ee(&conv).is_some(),
                        ttl: self.conv_ttl(&conv),
                        conv,
                        at,
                        text,
                        quote,
                        state: PlanState::Waiting,
                    };
                    self.writing.data.planned.push(planned);
                }
            }
            WritingOp::Replan(id, at) => {
                let now_encrypted: Vec<(u64, bool, i64)> = self
                    .writing
                    .data
                    .planned
                    .iter()
                    .filter(|p| p.id == id)
                    .map(|p| {
                        let secure = p.encrypted || self.e2ee(&p.conv).is_some();
                        (p.id, secure, self.conv_ttl(&p.conv))
                    })
                    .collect();
                for (id, secure, ttl) in now_encrypted {
                    if let Some(p) = self.writing.data.planned.iter_mut().find(|p| p.id == id) {
                        (p.at, p.encrypted, p.ttl) = (at, secure, ttl);
                        p.state = PlanState::Waiting;
                    }
                }
            }
            WritingOp::CancelPlan(id) => self.writing.data.planned.retain(|p| p.id != id),
            WritingOp::SendPlanNow(id) => send = self.take_planned(id, now),
            WritingOp::KeepVersion { conv, text } => {
                // Nothing of a chat with disappearing messages is kept past them.
                if self.conv_ttl(&conv) > 0 {
                    self.writing.data.versions.retain(|v| v.conv != conv);
                } else {
                    self.writing.data.keep_version(&conv, text, now.0);
                }
            }
        }
        self.writing_commands(&before, send)
    }

    /// Sends what is due and marks what cannot go. Called by the app as time passes.
    pub fn run_planned(&mut self, now: Timestamp) -> Vec<Command> {
        if self.account().is_none() || !self.writing.loaded {
            return Vec::new();
        }
        let due: Vec<u64> = self
            .writing
            .data
            .planned
            .iter()
            .filter(|p| p.state == PlanState::Waiting && p.at <= now.0)
            .map(|p| p.id)
            .collect();
        if due.is_empty() && !self.writing.dirty {
            return Vec::new();
        }
        let dirty = std::mem::take(&mut self.writing.dirty);
        let mut before = self.writing.data.clone();
        if dirty {
            before = WritingData::default();
        }
        // One each time: the queue keeps their order and its own pace.
        let mut send = None;
        for id in due {
            if send.is_some() {
                break;
            }
            let Some(p) = self.writing.data.planned.iter().find(|p| p.id == id) else {
                continue;
            };
            let verdict = if now.0.saturating_sub(p.at) > LATE_MS {
                Some(PlanState::Missed)
            } else if self.connection() != ConnectionState::Online
                || (p.encrypted && self.e2ee(&p.conv).is_none() && !self.may_look_up(&p.conv))
            {
                // Waits; it turns into `Missed` if this lasts.
                continue;
            } else {
                self.planned_blocker(p)
            };
            match verdict {
                Some(state) => {
                    if let Some(p) = self.writing.data.planned.iter_mut().find(|p| p.id == id) {
                        p.state = state;
                    }
                }
                None => send = self.take_planned(id, now),
            }
        }
        self.writing_commands(&before, send)
    }

    /// When [`Self::run_planned`] has something to do next (unix ms).
    pub fn next_planned(&self) -> Option<i64> {
        self.writing
            .data
            .planned
            .iter()
            .filter(|p| p.state == PlanState::Waiting)
            .map(|p| p.at)
            .min()
    }

    fn planned_blocker(&self, p: &Planned) -> Option<PlanState> {
        if !self.can_plan_to(&p.conv) {
            Some(PlanState::CannotSend)
        } else if p.encrypted && self.e2ee(&p.conv).is_none() {
            Some(PlanState::NoLongerEncrypted)
        } else if p.ttl != self.conv_ttl(&p.conv) {
            Some(PlanState::TimerChanged)
        } else {
            None
        }
    }

    fn can_plan_to(&self, conv: &ConvId) -> bool {
        self.conversation(conv).is_some_and(|c| {
            !c.is_group() || self.may(conv, crate::group_admin::Action::SendMessage)
        })
    }

    /// Takes planned message `id` off the list and returns what sends it. It stays listed if it
    /// cannot go: the chat is gone, or it would go unencrypted against what was planned.
    fn take_planned(&mut self, id: u64, now: Timestamp) -> Option<Command> {
        let at = self.writing.data.planned.iter().position(|p| p.id == id)?;
        let p = self.writing.data.planned[at].clone();
        let blocked = if !self.can_plan_to(&p.conv) {
            Some(PlanState::CannotSend)
        } else if p.encrypted && self.e2ee(&p.conv).is_none() {
            Some(PlanState::NoLongerEncrypted)
        } else {
            None
        };
        if let Some(state) = blocked {
            self.writing.data.planned[at].state = state;
            return None;
        }
        let command = self.send_rich(&p.conv, p.text, p.quote, now)?;
        self.writing.data.planned.remove(at);
        Some(command)
    }

    /// The chat was deleted, blocked or left: nothing planned for it goes by itself, also
    /// should the chat come back.
    pub(crate) fn planned_stop(&mut self, conv: &ConvId) {
        let versions = self.writing.data.versions.len();
        self.writing.data.versions.retain(|v| v.conv != *conv);
        self.writing.dirty |= versions != self.writing.data.versions.len();
        for p in &mut self.writing.data.planned {
            if p.conv == *conv && p.state == PlanState::Waiting {
                p.state = PlanState::CannotSend;
                self.writing.dirty = true;
            }
        }
    }

    /// A message was taken back: what replies to it does not go by itself.
    pub(crate) fn planned_recalled(&mut self, conv: &ConvId, msg: &MsgId) {
        for p in &mut self.writing.data.planned {
            if p.conv == *conv && p.quote.as_ref().is_some_and(|q| q.msg == *msg) {
                p.state = PlanState::QuoteRecalled;
                p.quote = None;
                self.writing.dirty = true;
            }
        }
    }

    /// The save goes first: should zalor stop in between, a planned message is lost rather
    /// than sent twice.
    fn writing_commands(&self, before: &WritingData, send: Option<Command>) -> Vec<Command> {
        let save = (self.writing.data != *before)
            .then(|| Command::SaveWriting(Box::new(self.writing.data.clone())));
        save.into_iter().chain(send).collect()
    }
}

#[cfg(test)]
mod tests;
