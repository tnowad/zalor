//! What the person keeps on this device to write with: own quick messages in folders, the
//! messages planned to be sent later, the spelling dictionary of their own words, the chats
//! that are not spell checked and the versions of long drafts. Nothing of it goes to Zalo
//! until a planned message is sent like any other one.
//!
//! **Send later** is zalor's own queue: a planned message goes only while zalor runs. One whose
//! time passed by more than [`LATE_MS`] is never sent by itself; it waits for the person.

use serde::{Deserialize, Serialize};

use crate::{
    Command, ConnectionState, ConvId, ConversationKind, MessageBody, MsgId, Quote, RichText, State,
    Timestamp, UserId,
};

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
    /// Due: it goes as soon as the disk says that it is going.
    Going,
    /// That could not be saved, so it was not sent: better not at all than twice.
    NotSaved,
    /// zalor stopped, or could not save, around the time it went: it may have been sent.
    Unsure,
    /// Whether it may still be sent could not be checked.
    Unchecked,
    /// The message it replies to could not be found: the person decides.
    QuoteUnknown,
    /// The chat became encrypted since it was planned.
    EncryptionChanged,
    /// Came from a backup or another device: switched off, so that two devices never both
    /// send it.
    Moved,
}

/// A state this version does not know (a newer one wrote it) is one to ask about.
fn read_state<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PlanState, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or(PlanState::Unsure))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planned {
    pub id: u64,
    pub conv: ConvId,
    /// The account that planned it.
    #[serde(default)]
    pub account: String,
    /// Unix milliseconds.
    pub at: i64,
    pub text: RichText,
    pub quote: Option<Quote>,
    /// The chat was encrypted when this was planned.
    pub encrypted: bool,
    /// The chat's disappearing time (ms) when this was planned.
    pub ttl: i64,
    #[serde(default, deserialize_with = "read_state")]
    pub state: PlanState,
    /// The person was notified that it is held.
    #[serde(default)]
    pub told: bool,
}

impl Planned {
    /// Waits for the person: it will not go by itself.
    pub fn is_held(&self) -> bool {
        !matches!(self.state, PlanState::Waiting | PlanState::Going)
    }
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
    /// What the file holds and this version cannot read: entries by their list, and unknown
    /// parts under their own name. Written back as it was.
    #[serde(skip)]
    pub unread: Vec<(String, serde_json::Value)>,
}

/// The lists of the file, read entry by entry.
const LISTS: [&str; 5] = ["quick", "planned", "words", "spell_off", "versions"];

impl WritingData {
    /// Reads the file's text: what cannot be read is kept, not lost with the rest.
    pub fn from_file(bytes: &[u8]) -> serde_json::Result<Self> {
        let mut file: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)?;
        let mut unread = Vec::new();
        let mut known = serde_json::Map::new();
        for name in LISTS {
            let Some(serde_json::Value::Array(entries)) = file.remove(name) else {
                continue;
            };
            let (good, bad): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
                let alone = serde_json::json!({ name: [entry] });
                serde_json::from_value::<Self>(alone).is_ok()
            });
            unread.extend(bad.into_iter().map(|e| (name.to_owned(), e)));
            known.insert(name.to_owned(), good.into());
        }
        if let Some(next) = file.remove("next_id") {
            known.insert("next_id".to_owned(), next);
        }
        unread.extend(file);
        let mut data: Self = serde_json::from_value(known.into())?;
        data.unread = unread;
        Ok(data)
    }

    /// The file's text.
    pub fn to_file(&self) -> serde_json::Result<Vec<u8>> {
        let mut file = serde_json::to_value(self)?;
        if let Some(file) = file.as_object_mut() {
            for (name, value) in &self.unread {
                if LISTS.contains(&name.as_str()) {
                    if let Some(list) = file.get_mut(name).and_then(|l| l.as_array_mut()) {
                        list.push(value.clone());
                    }
                } else {
                    file.insert(name.clone(), value.clone());
                }
            }
        }
        serde_json::to_vec(&file)
    }
}

zalo_redact::redacted_debug!(struct WritingData { next_id });

/// How long after a failed save the next one is tried.
const RETRY_MS: i64 = 30 * 1000;

/// The planned message on its way out: picked, not yet in the send queue.
#[derive(Clone, Debug)]
struct Going {
    id: u64,
    /// When it was picked.
    at: Timestamp,
    /// The save that says it is going.
    seq: u64,
    /// The person said "send it now".
    manual: bool,
    /// For a 1-1 chat: the block list read before this one does not count.
    blocked_before: Option<u64>,
}

/// The account's [`WritingData`] in [`State`].
#[derive(Clone, Debug, Default)]
pub struct Writing {
    pub(crate) data: WritingData,
    loaded: bool,
    /// Changed and not yet asked to be saved.
    dirty: bool,
    /// The number of the last save asked for.
    seq: u64,
    /// The last save the disk confirmed.
    saved: u64,
    /// The last save failed: nothing planned is sent until one works.
    failed: bool,
    retry_at: i64,
    going: Option<Going>,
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
    /// What a restored backup holds ([`WritingData::merge_moved`]).
    Merge(Box<WritingData>),
    /// The history is deleted: no planned text or draft version stays.
    ForgetHistory,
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
        Merge,
        ForgetHistory,
        KeepVersion,
    }
);

impl WritingData {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Adds what a backup or another device had of the own quick messages, planned messages
    /// and words. What is here stays; a planned one arrives switched off.
    pub fn merge_moved(&mut self, other: WritingData) {
        for mut quick in other.quick.into_iter().take(MAX_LOCAL_QUICK) {
            let known = self
                .quick
                .iter()
                .any(|q| q.keyword.eq_ignore_ascii_case(&quick.keyword));
            if !known {
                quick.id = 0;
                self.put_quick(quick);
            }
        }
        for mut planned in other.planned {
            let known = self.planned.iter().any(|p| {
                (&p.conv, p.at, &p.account) == (&planned.conv, planned.at, &planned.account)
                    && p.text == planned.text
            });
            if !known
                && self.planned.len() < MAX_PLANNED
                && planned.text.text.chars().count() <= MAX_TEXT
            {
                planned.id = self.id();
                planned.state = PlanState::Moved;
                planned.told = true;
                self.planned.push(planned);
            }
        }
        for word in other.words {
            if self.words.len() < MAX_WORDS && !self.words.contains(&word) {
                self.words.push(word);
            }
        }
        for conv in other.spell_off {
            if !self.spell_off.contains(&conv) {
                self.spell_off.push(conv);
            }
        }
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

    /// Whether the last save failed: nothing planned is sent meanwhile.
    pub fn writing_failed(&self) -> bool {
        self.writing.failed
    }

    /// Whether what is shown is on disk.
    pub fn writing_on_disk(&self) -> bool {
        !self.writing.dirty && self.writing.saved >= self.writing.seq
    }

    pub(crate) fn writing_read(&mut self, mut data: WritingData) {
        let mut dirty = false;
        for p in &mut data.planned {
            // Whether it reached the queue is not known.
            if p.state == PlanState::Going {
                p.state = PlanState::Unsure;
                dirty = true;
            }
        }
        self.writing = Writing {
            data,
            loaded: true,
            dirty,
            ..Writing::default()
        };
    }

    /// The planned messages that became held since the last call, once that is on disk (or
    /// cannot be), for a notification each.
    pub fn take_held_planned(&mut self) -> Vec<Planned> {
        if !(self.writing_on_disk() || self.writing.failed) {
            return Vec::new();
        }
        let mut held = Vec::new();
        for p in &mut self.writing.data.planned {
            if p.is_held() && !p.told {
                p.told = true;
                held.push(p.clone());
            }
        }
        self.writing.dirty |= !held.is_empty();
        held
    }

    /// The save of what is kept for writing, if something changed. Whoever sends commands
    /// sends this one first, so that what was stopped is on disk before anything else.
    pub fn writing_flush(&mut self) -> Option<Command> {
        if !std::mem::take(&mut self.writing.dirty) {
            return None;
        }
        self.writing.seq += 1;
        Some(Command::SaveWriting {
            data: Box::new(self.writing.data.clone()),
            seq: self.writing.seq,
        })
    }

    /// The answer to the save number `seq`.
    pub(crate) fn writing_saved(&mut self, seq: u64, ok: bool, now: Timestamp) {
        if ok {
            self.writing.saved = self.writing.saved.max(seq);
            self.writing.failed = false;
        } else {
            self.writing.failed = true;
            self.writing.retry_at = now.0 + RETRY_MS;
            self.set_error(crate::system_line::encode(
                "What you planned or kept for writing could not be saved",
                "writing.err_not_saved",
                &[],
            ));
        }
    }

    /// Sends the message that is going, once the disk says it is going and the block list
    /// was read again; then the save of what changed.
    pub(crate) fn writing_advance(&mut self) -> Vec<Command> {
        if !self.writing.loaded {
            return Vec::new();
        }
        let send = self.dispatch_going();
        self.writing_flush().into_iter().chain(send).collect()
    }

    fn dispatch_going(&mut self) -> Option<Command> {
        let going = self.writing.going.clone()?;
        let Some(at) = self
            .writing
            .data
            .planned
            .iter()
            .position(|p| p.id == going.id && p.state == PlanState::Going)
        else {
            // Cancelled or stopped meanwhile.
            self.writing.going = None;
            return None;
        };
        let saved = self.writing.saved >= going.seq;
        let held = if self.writing.failed && !saved {
            Some(PlanState::NotSaved)
        } else if !saved {
            return None;
        } else if let Some(before) = going.blocked_before {
            if self.contacts.blocked_reads() > before {
                None
            } else if self.contacts.blocked_failed() {
                Some(PlanState::Unchecked)
            } else {
                return None;
            }
        } else {
            None
        };
        let p = self.writing.data.planned[at].clone();
        // Checked here, from what is known now: no stop has to have arrived for this.
        let held = held.or_else(|| self.send_blocker(&p, going.manual));
        self.writing.going = None;
        self.writing.dirty = true;
        if let Some(state) = held {
            self.writing.data.planned[at].state = state;
            return None;
        }
        // A reply to what cannot be checked goes without it, and only when the person says.
        let quote = p
            .quote
            .filter(|q| self.quote_check(&p.conv, &q.msg).is_none());
        let send = self.send_rich(&p.conv, p.text, quote, going.at);
        if send.is_some() {
            self.writing.data.planned.remove(at);
        } else {
            self.writing.data.planned[at].state = PlanState::CannotSend;
        }
        send
    }

    /// Does `op` and returns the commands: the save, and the send of a planned message.
    pub fn writing_op(&mut self, op: WritingOp, now: Timestamp) -> Vec<Command> {
        if self.account().is_none() || !self.writing.loaded {
            return Vec::new();
        }
        let before = self.writing.data.clone();
        let mut check = None;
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
                        account: self.my_id().map(ToString::to_string).unwrap_or_default(),
                        conv,
                        at,
                        text,
                        quote,
                        state: PlanState::Waiting,
                        told: false,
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
                        p.told = false;
                    }
                }
            }
            WritingOp::CancelPlan(id) => self.writing.data.planned.retain(|p| p.id != id),
            WritingOp::SendPlanNow(id) => check = self.take_planned(id, now, true),
            WritingOp::Merge(other) => self.writing.data.merge_moved(*other),
            WritingOp::ForgetHistory => {
                self.writing.data.versions.clear();
                self.writing.data.planned.clear();
                self.writing
                    .data
                    .unread
                    .retain(|(list, _)| !matches!(list.as_str(), "planned" | "versions"));
            }
            WritingOp::KeepVersion { conv, text } => {
                // Nothing of a chat with disappearing messages is kept past them.
                if self.conv_ttl(&conv) > 0 {
                    self.writing.data.versions.retain(|v| v.conv != conv);
                } else {
                    self.writing.data.keep_version(&conv, text, now.0);
                }
            }
        }
        self.writing.dirty |= self.writing.data != before;
        self.writing_advance().into_iter().chain(check).collect()
    }

    /// Sends what is due and marks what cannot go. Called by the app as time passes.
    pub fn run_planned(&mut self, now: Timestamp) -> Vec<Command> {
        if self.account().is_none() || !self.writing.loaded {
            return Vec::new();
        }
        if self.writing.failed {
            // Only the save is tried again; nothing is picked until one works.
            if now.0 >= self.writing.retry_at {
                self.writing.retry_at = now.0 + RETRY_MS;
                self.writing.dirty = true;
            }
            return self.writing_advance();
        }
        let due: Vec<u64> = self
            .writing
            .data
            .planned
            .iter()
            .filter(|p| p.state == PlanState::Waiting && p.at <= now.0)
            .map(|p| p.id)
            .collect();
        let before = self.writing.data.clone();
        // A save or a block list that is never answered does not hold the others up for ever.
        if let Some(going) = &self.writing.going
            && now.0.saturating_sub(going.at.0) > LATE_MS
        {
            let id = going.id;
            self.writing.going = None;
            if let Some(p) = self.writing.data.planned.iter_mut().find(|p| p.id == id) {
                p.state = PlanState::Unchecked;
            }
        }
        // One at a time: the queue keeps their order and its own pace.
        let mut check = None;
        for id in due {
            if self.writing.going.is_some() {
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
                None
            };
            match verdict {
                Some(state) => {
                    if let Some(p) = self.writing.data.planned.iter_mut().find(|p| p.id == id) {
                        p.state = state;
                    }
                }
                None => check = self.take_planned(id, now, false),
            }
        }
        self.writing.dirty |= self.writing.data != before;
        self.writing_advance().into_iter().chain(check).collect()
    }

    /// When [`Self::run_planned`] has something to do next (unix ms).
    pub fn next_planned(&self) -> Option<i64> {
        if self.writing.failed {
            return Some(self.writing.retry_at);
        }
        if self.writing.dirty {
            return Some(0);
        }
        if let Some(going) = &self.writing.going {
            return Some(going.at.0 + LATE_MS + 1);
        }
        self.writing
            .data
            .planned
            .iter()
            .filter(|p| p.state == PlanState::Waiting)
            .map(|p| p.at)
            .min()
    }

    fn can_plan_to(&self, conv: &ConvId) -> bool {
        self.conversation(conv).is_some_and(|c| match &c.kind {
            ConversationKind::Direct { peer } => !self.contacts().is_blocked(peer),
            ConversationKind::Group { .. } => {
                self.may(conv, crate::group_admin::Action::SendMessage)
                    && !self
                        .group_admin()
                        .info(conv)
                        .is_some_and(|i| i.removed || i.disbanded)
            }
        })
    }

    /// Why the reply to `msg` cannot be sent as planned.
    fn quote_check(&self, conv: &ConvId, msg: &MsgId) -> Option<PlanState> {
        if self.was_recalled(conv, msg) {
            return Some(PlanState::QuoteRecalled);
        }
        let found = self
            .messages(conv)
            .and_then(|w| w.uid_for_server(msg).and_then(|uid| w.by_uid(uid)));
        match found {
            Some(m) if m.body == MessageBody::Recalled => Some(PlanState::QuoteRecalled),
            Some(_) => None,
            None => Some(PlanState::QuoteUnknown),
        }
    }

    /// Why planned message `p` must not go now, from the current state. The person saying
    /// `manual` overrides what only they can judge: the timer and a quote not found.
    fn send_blocker(&self, p: &Planned, manual: bool) -> Option<PlanState> {
        let mine = self.my_id().is_some_and(|me| me.to_string() == p.account);
        let secure = self.e2ee(&p.conv).is_some();
        if !mine || !self.can_plan_to(&p.conv) {
            Some(PlanState::CannotSend)
        } else if p.encrypted && !secure {
            Some(PlanState::NoLongerEncrypted)
        } else if manual {
            None
        } else if secure && !p.encrypted {
            Some(PlanState::EncryptionChanged)
        } else if p.ttl != self.conv_ttl(&p.conv) {
            Some(PlanState::TimerChanged)
        } else {
            p.quote
                .as_ref()
                .and_then(|q| self.quote_check(&p.conv, &q.msg))
        }
    }

    /// Marks planned message `id` as going, to be saved as such before it is sent. For a
    /// 1-1 chat the returned command reads the block list again.
    fn take_planned(&mut self, id: u64, now: Timestamp, manual: bool) -> Option<Command> {
        if self.writing.going.is_some() {
            return None;
        }
        let at = self.writing.data.planned.iter().position(|p| p.id == id)?;
        let conv = self.writing.data.planned[at].conv.clone();
        let direct = matches!(
            self.conversation(&conv).map(|c| &c.kind),
            Some(ConversationKind::Direct { .. })
        );
        let blocked_before = direct.then(|| self.contacts.blocked_reads());
        let check = direct.then(|| Command::Contacts(self.contacts.reload_blocked()));
        self.writing.data.planned[at].state = PlanState::Going;
        self.writing.data.planned[at].told = false;
        self.writing.dirty = true;
        self.writing.going = Some(Going {
            id,
            at: now,
            // The next save.
            seq: self.writing.seq + 1,
            manual,
            blocked_before,
        });
        check
    }

    /// The chat was deleted, blocked or left: nothing planned for it goes by itself, also
    /// should the chat come back.
    pub(crate) fn planned_stop(&mut self, conv: &ConvId) {
        let versions = self.writing.data.versions.len();
        self.writing.data.versions.retain(|v| v.conv != *conv);
        self.writing.dirty |= versions != self.writing.data.versions.len();
        self.planned_stop_sends(conv);
    }

    /// The account may not send in the chat any more: what is planned for it stays stopped,
    /// also should it be let in again.
    pub(crate) fn planned_stop_sends(&mut self, conv: &ConvId) {
        for p in &mut self.writing.data.planned {
            if p.conv == *conv && matches!(p.state, PlanState::Waiting | PlanState::Going) {
                p.state = PlanState::CannotSend;
                self.writing.dirty = true;
            }
        }
    }

    /// [`Self::planned_stop`] for the 1-1 chat with `user`, who was blocked.
    pub(crate) fn planned_stop_person(&mut self, user: &UserId) {
        let conv = self
            .direct_conversation(user)
            .cloned()
            .unwrap_or_else(|| crate::direct_conv_id(user));
        self.planned_stop(&conv);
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
}

#[cfg(test)]
mod tests;
