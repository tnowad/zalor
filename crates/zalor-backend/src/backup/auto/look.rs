//! What a backup holds, chat by chat, and the part of it that is some of the chats. All of it
//! is worked out in memory from the unpacked archive: nothing is written anywhere.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;
use zalor_model::{ConvId, IncomingMessage, MsgId};
use zalor_ui::auto_backup::{LookChat, Outcome};

use super::{Contents, MESSAGES_DIR};

/// A line of the message history, as `cache::history` writes it.
#[derive(Deserialize)]
struct Line {
    c: ConvId,
    m: IncomingMessage,
}

/// The chats of a backup.
pub(super) struct Chats {
    seen: BTreeMap<ConvId, Seen>,
    /// The chats it says were hidden when it was made.
    hidden: BTreeSet<ConvId>,
}

#[derive(Default)]
struct Seen {
    name: String,
    messages: HashSet<MsgId>,
    span: Option<(i64, i64)>,
    draft: bool,
}

impl Seen {
    fn add(&mut self, m: &IncomingMessage) {
        let at = m.ts.millis();
        let (from, to) = self.span.unwrap_or((at, at));
        self.span = Some((from.min(at), to.max(at)));
        self.messages.insert(m.server_id.clone());
    }
}

/// Reads every part of `files`: a part that does not read makes the backup a bad one.
pub(super) fn chats(
    files: &[(String, Vec<u8>)],
    contents: &Contents,
    uid: &str,
) -> Result<Chats, Outcome> {
    let (snapshot, drafts, ..) = contents;
    let mut seen: BTreeMap<ConvId, Seen> = BTreeMap::new();
    let mut hidden = BTreeSet::new();
    if let Some(snapshot) = snapshot {
        hidden.extend(snapshot.hidden.iter().flatten().cloned());
        for c in &snapshot.conversations {
            seen.entry(c.id.clone())
                .or_default()
                .name
                .clone_from(&c.name);
        }
        for cached in &snapshot.messages {
            let chat = seen.entry(cached.conv.clone()).or_default();
            cached.messages.iter().for_each(|m| chat.add(m));
        }
    }
    let history = format!("{MESSAGES_DIR}/{uid}.json");
    for (_, data) in files.iter().filter(|(name, _)| *name == history) {
        for line in data.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            let line: Line = serde_json::from_slice(line).map_err(|_| Outcome::Verify)?;
            seen.entry(line.c).or_default().add(&line.m);
        }
    }
    for conv in drafts.keys() {
        seen.entry(ConvId::new(conv.clone())).or_default().draft = true;
    }
    Ok(Chats { seen, hidden })
}

impl Chats {
    pub(super) fn ids(&self) -> Vec<ConvId> {
        let ids = self.seen.keys().filter(|c| !self.hidden.contains(*c));
        ids.cloned().collect()
    }

    /// The listed ones among `shown`, newest first.
    pub(super) fn list(&self, shown: &[ConvId]) -> Vec<LookChat> {
        let mut out: Vec<LookChat> = shown
            .iter()
            .filter(|c| !self.hidden.contains(*c))
            .filter_map(|c| Some((c, self.seen.get(c)?)))
            .map(|(conv, chat)| LookChat {
                conv: conv.as_str().to_owned(),
                name: chat.name.clone(),
                messages: chat.messages.len() as u64,
                draft: chat.draft,
                span: chat.span,
            })
            .collect();
        let newest = |c: &LookChat| c.span.map_or(i64::MIN, |s| s.1);
        out.sort_by(|a, b| newest(b).cmp(&newest(a)).then_with(|| a.name.cmp(&b.name)));
        out
    }
}

/// The part of a backup that is the chats `picked`: their rows, messages and drafts. What
/// belongs to the account as a whole (settings, stickers, collections, folders) stays out.
pub(super) fn only(contents: Contents, picked: &HashSet<ConvId>) -> Contents {
    let (mut snapshot, mut drafts, mut messages, _, _, locked) = contents;
    if let Some(s) = &mut snapshot {
        s.conversations.retain(|c| picked.contains(&c.id));
        s.messages.retain(|m| picked.contains(&m.conv));
        s.mentions.retain(|c| picked.contains(c));
        s.starred.retain(|m| picked.contains(&m.conv));
        s.organizer = zalor_model::organizer::Organizer::default();
        s.arrangement = zalor_model::organizer::arrange::Arrangement::default();
        s.notices = zalor_model::notices::Saved::default();
    }
    drafts.retain(|conv, _| picked.contains(&ConvId::new(conv.clone())));
    if let Some(data) = &mut messages {
        let kept: Vec<&[u8]> = data
            .split_inclusive(|b| *b == b'\n')
            .filter(|line| {
                serde_json::from_slice::<Line>(line).is_ok_and(|l| picked.contains(&l.c))
            })
            .collect();
        *data = kept.concat();
    }
    (snapshot, drafts, messages, Vec::new(), None, locked)
}
