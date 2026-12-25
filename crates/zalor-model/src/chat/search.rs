//! Global search: contacts, groups and messages, Vietnamese accent-insensitive, with the match
//! ranges to highlight (`docs/re/chat-list-actions.md` §Search).
//!
//! The official client searches locally (its search worker indexes the message database); no
//! server-side message search call exists in the PC bundle. zalor does the same over what it
//! has: the loaded message windows (which include the restored cache) and, on request, the
//! synced history on disk ([`crate::State::search_stored`]).
//!
//! The in-chat search bar (`docs/re/message-actions.md` §5) uses [`find_matches`]: the query
//! as one phrase over one message. Both fold text with [`crate::text::fold_vietnamese`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::PhotoText;
use crate::domain::{AttachmentKind, ConversationKind, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::search_filter::Filter;
use crate::search_syntax::Kind;
use crate::search_text::{self, Letter};
use crate::state::State;
use crate::text::{fold_char, fold_vietnamese};

/// Messages kept per search.
pub const MAX_MESSAGE_HITS: usize = 50;
/// Characters of context kept before the first match of a message snippet.
const SNIPPET_LEAD: usize = 24;
/// Characters of a message snippet.
const SNIPPET_LEN: usize = 90;

/// A folded query: lowercase, no diacritics, split on spaces. What was typed with marks is kept
/// too: a text that has them exactly ranks first. A word that is not in a text is also looked for
/// as what Telex or VNI keys stand for, without an English ending, and (longer words) across
/// spaces ("hanoi" finds "Hà Nội").
#[derive(Clone, PartialEq, Eq)]
pub struct Query {
    folded: String,
    tokens: Vec<String>,
    /// Per token, what else it may stand for.
    alts: Vec<Vec<String>>,
    /// The tokens that were typed with marks.
    marked: Vec<Vec<Letter>>,
}

zalo_redact::redacted_debug!(
    struct Query {}
);

/// A score above every one without the marks of the query.
const EXACT_MARKS: u32 = 200;
/// A word found only by another reading of it.
const LOOSE: u32 = 10;
/// The shortest word looked for across spaces.
const SQUASHED_MIN: usize = 4;

/// Whether `token` is in the letters and digits of `folded`, whatever stands between them.
/// Allocates nothing: a search asks this of every name and message without the word.
fn contains_across(folded: &str, token: &str) -> bool {
    let Some(first) = token.chars().next() else {
        return false;
    };
    folded.match_indices(first).any(|(at, _)| {
        let mut letters = folded[at..].chars().filter(|c| c.is_alphanumeric());
        token.chars().all(|t| letters.next() == Some(t))
    })
}

impl Query {
    /// `None` for a query with nothing to look for.
    pub fn new(raw: &str) -> Option<Self> {
        let folded = fold_vietnamese(raw.trim());
        let tokens: Vec<String> = folded.split_whitespace().map(str::to_owned).collect();
        if tokens.is_empty() {
            return None;
        }
        let marked: Vec<Vec<Letter>> = raw
            .split_whitespace()
            .map(search_text::letters)
            .filter(|w| search_text::has_marks(w))
            .collect();
        let alts = tokens
            .iter()
            .map(|t| {
                // Words with marks were typed with the input method on.
                if marked.is_empty() {
                    [search_text::from_keys(t), search_text::stem(t)]
                        .into_iter()
                        .flatten()
                        .collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        Some(Self {
            folded: tokens.join(" "),
            tokens,
            alts,
            marked,
        })
    }

    /// The query of a search by filters alone: every text matches.
    pub fn everything() -> Self {
        Self {
            folded: String::new(),
            tokens: Vec::new(),
            alts: Vec::new(),
            marked: Vec::new(),
        }
    }

    /// Whether there are no words to look for.
    pub fn is_everything(&self) -> bool {
        self.tokens.is_empty()
    }

    /// The folded words of the query.
    pub fn tokens(&self) -> &[String] {
        &self.tokens
    }

    /// Each word with what else it may stand for: a matching text holds one of each.
    pub fn needles(&self) -> impl Iterator<Item = impl Iterator<Item = &str>> {
        self.tokens.iter().zip(&self.alts).map(|(token, alts)| {
            std::iter::once(token.as_str()).chain(alts.iter().map(String::as_str))
        })
    }

    /// The words typed with marks, letter by letter.
    pub fn marked(&self) -> &[Vec<Letter>] {
        &self.marked
    }

    /// How well `text` matches (higher is better), or `None` when some word of the query is
    /// missing. Order: the marks typed are there exactly; then, the whole text equals the query,
    /// starts with it, a word starts with it, it occurs inside, every word occurs, every word
    /// occurs in some other reading.
    pub fn score(&self, text: &str) -> Option<u32> {
        if self.tokens.is_empty() {
            return Some(LOOSE);
        }
        let folded = fold_vietnamese(text);
        let score = self.score_folded(&folded)?;
        let exact = !self.marked.is_empty() && {
            let letters = search_text::letters(text);
            self.marked
                .iter()
                .all(|w| search_text::contains_exact(&letters, w))
        };
        Some(if exact { score + EXACT_MARKS } else { score })
    }

    fn score_folded(&self, folded: &str) -> Option<u32> {
        let words = || folded.split(|c: char| !c.is_alphanumeric());
        // The same as joining the words with one space, without building that string.
        if folded
            .split_whitespace()
            .eq(self.tokens.iter().map(String::as_str))
        {
            return Some(100);
        }
        let mut loose = false;
        for (token, alts) in self.tokens.iter().zip(&self.alts) {
            if folded.contains(token.as_str()) {
                continue;
            }
            let other = alts
                .iter()
                .any(|a| words().any(|w| w.starts_with(a.as_str())))
                || (token.len() >= SQUASHED_MIN && contains_across(folded, token));
            if !other {
                return None;
            }
            loose = true;
        }
        if loose {
            Some(LOOSE)
        } else if folded.starts_with(&self.folded) {
            Some(80)
        } else if words().any(|w| w.starts_with(self.tokens[0].as_str()))
            && folded.contains(&self.folded)
        {
            Some(65)
        } else if folded.contains(&self.folded) {
            Some(50)
        } else if self
            .tokens
            .iter()
            .all(|t| words().any(|w| w.starts_with(t.as_str())))
        {
            Some(40)
        } else {
            Some(25)
        }
    }

    /// The byte ranges of `text` the query matches, for highlighting (sorted, not
    /// overlapping). Ranges are in `text`'s own bytes, accents included.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        let (folded, map) = fold_with_map(text);
        let mut found: Vec<Range<usize>> = Vec::new();
        if self.tokens.is_empty() {
            return found;
        }
        // The whole phrase when it is there, else each word, in the reading it is found in.
        let mut needles: Vec<&str> = Vec::new();
        let mut across = Vec::new();
        if folded.contains(&self.folded) {
            needles.push(&self.folded);
        } else {
            for (token, alts) in self.tokens.iter().zip(&self.alts) {
                if folded.contains(token.as_str()) {
                    needles.push(token);
                } else if let Some(alt) = alts.iter().find(|a| folded.contains(a.as_str())) {
                    needles.push(alt);
                } else if token.len() >= SQUASHED_MIN {
                    across.push(token.as_str());
                }
            }
        }
        for needle in needles {
            for (at, _) in folded.match_indices(needle) {
                let end = at + needle.len();
                let (Some(&(start, _)), Some(&(_, stop))) = (map.get(at), map.get(end - 1)) else {
                    continue;
                };
                found.push(start..stop);
            }
        }
        if !across.is_empty() {
            let mut squashed = String::new();
            let mut at_byte = Vec::new();
            for (at, c) in folded.char_indices().filter(|(_, c)| c.is_alphanumeric()) {
                for i in 0..c.len_utf8() {
                    at_byte.push(at + i);
                }
                squashed.push(c);
            }
            for needle in across {
                for (at, _) in squashed.match_indices(needle) {
                    let (first, last) = (at_byte[at], at_byte[at + needle.len() - 1]);
                    if let (Some(&(start, _)), Some(&(_, stop))) = (map.get(first), map.get(last)) {
                        found.push(start..stop);
                    }
                }
            }
        }
        found.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in found {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        merged
    }
}

/// `fold_vietnamese(s)` with, for every byte of the result, the byte range of the character of
/// `s` it came from (a combining mark folds to nothing, so it adds no bytes).
pub fn fold_with_map(s: &str) -> (String, Vec<(usize, usize)>) {
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len());
    for (start, c) in s.char_indices() {
        if let Some(f) = fold_char(c) {
            for _ in 0..f.len_utf8() {
                map.push((start, start + c.len_utf8()));
            }
            out.push(f);
        }
    }
    (out, map)
}

/// Where `query` occurs in `text` as one phrase, as byte ranges of `text`, ignoring case and
/// accents (the in-chat search). An empty (or all-blank) query matches nothing. A match covers
/// whole letters with their combining marks.
pub fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let found = phrase_matches(text, query);
    if !found.is_empty() || query.trim().is_empty() {
        return found;
    }
    // The words as Telex or VNI keys stand for them, or without an English ending.
    let mut other = false;
    let words: Vec<String> = fold_vietnamese(query.trim())
        .split_whitespace()
        .map(|w| {
            let alt = search_text::from_keys(w).or_else(|| search_text::stem(w));
            other |= alt.is_some();
            alt.unwrap_or_else(|| w.to_owned())
        })
        .collect();
    if other {
        phrase_matches(text, &words.join(" "))
    } else {
        found
    }
}

fn phrase_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.trim().chars().filter_map(fold_char).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // One entry per folded character: the original byte range it came from.
    let mut hay: Vec<(char, Range<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        match fold_char(c) {
            Some(f) => hay.push((f, at..end)),
            None => {
                if let Some(last) = hay.last_mut() {
                    last.1.end = end;
                }
            }
        }
    }
    let mut found = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()]
            .iter()
            .map(|(c, _)| *c)
            .eq(needle.iter().copied())
        {
            found.push(hay[i].1.start..hay[i + needle.len() - 1].1.end);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

/// The text of `body` that search looks in (`None` for bodies without words: system lines,
/// recalls, stickers, voice).
pub fn searchable_text(body: &MessageBody) -> Option<String> {
    searchable(body).map(Cow::into_owned)
}

/// [`searchable_text`], borrowed where the body holds the text as it is.
fn searchable(body: &MessageBody) -> Option<Cow<'_, str>> {
    match body {
        MessageBody::Text(t) | MessageBody::Todo(t) => Some(t.into()),
        MessageBody::RichText(r) => Some(r.text.as_str().into()),
        MessageBody::Attachment(a) => match &a.kind {
            AttachmentKind::File if !a.name.trim().is_empty() => Some(a.name.as_str().into()),
            _ => a.caption().map(Cow::from),
        },
        // The words sent with the link stand above its card.
        MessageBody::Link(l) => {
            Some(format!("{} {} {} {}", l.text, l.title, l.description, l.url).into())
        }
        MessageBody::Contact(c) => Some(format!("{} {}", c.name, c.detail).into()),
        // An update of a live location is no message.
        MessageBody::Location(l) if l.update_of().is_some() => None,
        MessageBody::Location(l) if l.address.is_empty() => Some(l.label.as_str().into()),
        MessageBody::Location(l) => Some(format!("{} {}", l.label, l.address).into()),
        MessageBody::Poll(p) => Some(p.question.as_str().into()),
        MessageBody::Template(t) => Some(t.preview_text().into()),
        _ => None,
    }
}

/// A person or a group found by name.
#[derive(Clone, PartialEq, Eq)]
pub struct NameHit {
    /// The conversation to open; `None` for a contact the account has not written to (opened
    /// with [`crate::State::open_direct`] through [`NameHit::user`]).
    pub conv: Option<ConvId>,
    /// The person, for a contact (`None` for a group).
    pub user: Option<UserId>,
    pub name: String,
    pub avatar_url: Option<String>,
    pub ranges: Vec<Range<usize>>,
    pub score: u32,
}

zalo_redact::redacted_debug!(struct NameHit { conv, user, score });

/// A message found.
#[derive(Clone, PartialEq, Eq)]
pub struct MessageHit {
    pub conv: ConvId,
    pub conv_name: String,
    pub msg: MsgId,
    pub sender: UserId,
    pub sender_name: String,
    pub outgoing: bool,
    /// A clipped piece of the message around the first match.
    pub snippet: String,
    /// Where the query matches inside `snippet`.
    pub ranges: Vec<Range<usize>>,
    pub ts: Timestamp,
    pub score: u32,
    /// The file's name when the message is a file (the "Files" tab and its type filter).
    pub file_name: Option<String>,
    /// The message is a place or a live location.
    pub place: bool,
}

zalo_redact::redacted_debug!(struct MessageHit { conv, msg, sender, outgoing, ts, score });

/// Everything a query found, best first within each group.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SearchResults {
    pub contacts: Vec<NameHit>,
    pub groups: Vec<NameHit>,
    pub messages: Vec<MessageHit>,
    /// How many messages matched in each conversation, most first (all of them, not only the
    /// ones kept in [`Self::messages`]).
    pub per_conv: Vec<ConvCount>,
}

/// A line of "Search in".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvCount {
    pub conv: ConvId,
    pub name: String,
    pub count: usize,
}

zalo_redact::redacted_debug!(
    struct SearchResults {}
);

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty() && self.groups.is_empty() && self.messages.is_empty()
    }
}

/// Searches `state` for `raw`. Hidden conversations are left out.
pub fn search(state: &State, raw: &str) -> SearchResults {
    search_filtered(state, raw, &Filter::default())
}

/// [`search`] with the messages narrowed by sender and date (and, for files, type). The
/// filter applies before the hits are capped, so a narrow filter still finds old messages.
/// Contacts and groups are not filtered, as in the original.
pub fn search_filtered(state: &State, raw: &str, filter: &Filter) -> SearchResults {
    let mut job = SearchJob::new(state, raw, filter.clone());
    loop {
        if let Some(results) = job.step(state, usize::MAX) {
            return results;
        }
    }
}

/// [`search_filtered`] a piece at a time, for a caller that must not stall: a large account
/// has far more loaded messages than one frame can look through. The state may change between
/// steps; what is hidden by the last one is left out.
pub struct SearchJob {
    q: Option<Query>,
    filter: Filter,
    /// [`State::data_epoch`] it began in.
    epoch: u64,
    out: Option<SearchResults>,
    found: Found,
    /// The conversations still to look through, the next one last.
    left: Vec<ConvId>,
    /// The photos still to look through, once the conversations are done.
    photos: Option<Vec<(ConvId, MsgId)>>,
}

zalo_redact::redacted_debug!(
    struct SearchJob {}
);

impl SearchJob {
    pub fn new(state: &State, raw: &str, filter: Filter) -> Self {
        let mut left: Vec<ConvId> = state.conversations().map(|c| c.id.clone()).collect();
        left.reverse();
        let found = Found {
            more: filter.pages() - 1,
            ..Found::default()
        };
        Self {
            // Filters alone list what passes them.
            q: Query::new(raw).or_else(|| filter.is_active().then(Query::everything)),
            filter,
            epoch: state.data_epoch(),
            out: None,
            found,
            left,
            photos: None,
        }
    }

    /// Looks through about `budget` messages more (whole conversations, at least one) and
    /// returns the results when nothing is left. An account's search ends empty when its data
    /// was dropped meanwhile.
    pub fn step(&mut self, state: &State, budget: usize) -> Option<SearchResults> {
        let Some(q) = &self.q else {
            return Some(SearchResults::default());
        };
        if state.data_epoch() != self.epoch {
            return Some(SearchResults::default());
        }
        if self.out.is_none() {
            self.out = Some(name_hits(state, q));
        }
        let mut seen = 0;
        while seen < budget {
            let Some(id) = self.left.pop() else {
                break;
            };
            // A conversation costs a little even with nothing loaded.
            seen += 1;
            let Some(c) = state.conversation(&id).filter(|_| !state.is_hidden(&id)) else {
                continue;
            };
            let Some(window) = state.messages(&id) else {
                continue;
            };
            for m in window.iter() {
                seen += 1;
                if let Some(msg) = &m.server_id {
                    let found = (&c.id, c.name.as_str(), msg, &m.sender, m.ts, &m.body);
                    push_hit(state, q, &self.filter, &mut self.found, found);
                }
            }
        }
        if !self.left.is_empty() {
            return None;
        }
        let photos = self.photos.get_or_insert_with(|| {
            stored_hits(state, q, &self.filter, &mut self.found);
            // Filters alone have no words to find in a photo: every one would match.
            if q.is_everything() {
                Vec::new()
            } else {
                state.photo_text_keys()
            }
        });
        while seen < budget {
            let Some(key) = photos.pop() else {
                break;
            };
            seen += 1;
            if let Some(photo) = state.photo_text(&key) {
                // A long text costs as much as several messages.
                seen += photo.text.len() / 100;
                photo_hit(state, q, &self.filter, &mut self.found, photo);
            }
        }
        if !photos.is_empty() {
            return None;
        }
        let mut out = self.out.take().unwrap_or_default();
        // What was hidden or deleted while the search ran.
        let shown = |conv: &ConvId| !state.is_hidden(conv);
        for hits in [&mut out.contacts, &mut out.groups] {
            hits.retain(|h| h.conv.as_ref().is_none_or(shown));
        }
        let mut found = std::mem::take(&mut self.found);
        found.hits.retain(|h| shown(&h.conv));
        found.counts.retain(|c| shown(&c.conv));
        (out.messages, out.per_conv) = found.ranked();
        Some(out)
    }
}

/// The people and groups whose names match.
fn name_hits(state: &State, q: &Query) -> SearchResults {
    let mut out = SearchResults::default();
    if q.is_everything() {
        return out;
    }

    // Each person's 1-1 chat, the first in chat-list order as `State::direct_conversation`
    // finds it: asked once per person, that walks the whole list every time.
    let mut direct: HashMap<&UserId, &ConvId> = HashMap::new();
    for c in state.conversations() {
        if let ConversationKind::Direct { peer } = &c.kind {
            direct.entry(peer).or_insert(&c.id);
        }
    }

    // Contacts: every known person, and a person's row without a profile.
    let mut seen: HashSet<&UserId> = HashSet::new();
    for p in state.profiles() {
        // The name first: most people do not match, and the rest costs more.
        let Some(score) = q.score(&p.display_name) else {
            continue;
        };
        let chat = direct.get(&p.user_id).copied();
        let hidden = match chat {
            Some(chat) => state.is_hidden(chat),
            None => state.is_hidden(&crate::direct_conv_id(&p.user_id)),
        };
        if hidden {
            continue;
        }
        seen.insert(&p.user_id);
        out.contacts.push(NameHit {
            conv: chat.cloned(),
            user: Some(p.user_id.clone()),
            name: p.display_name.clone(),
            avatar_url: p.avatar_url.clone(),
            ranges: q.ranges(&p.display_name),
            score,
        });
    }
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        let Some(score) = q.score(&c.name) else {
            continue;
        };
        let hit = NameHit {
            conv: Some(c.id.clone()),
            user: match &c.kind {
                ConversationKind::Direct { peer } => Some(peer.clone()),
                ConversationKind::Group { .. } => None,
            },
            name: c.name.clone(),
            avatar_url: c.avatar_url.clone(),
            ranges: q.ranges(&c.name),
            score,
        };
        match &c.kind {
            ConversationKind::Group { .. } => out.groups.push(hit),
            ConversationKind::Direct { peer } if !seen.contains(peer) => out.contacts.push(hit),
            ConversationKind::Direct { .. } => {}
        }
    }
    let by_score = |a: &NameHit, b: &NameHit| b.score.cmp(&a.score).then(a.name.cmp(&b.name));
    out.contacts.sort_by(by_score);
    out.groups.sort_by(by_score);

    out
}

/// A message to look at: its conversation and that one's name, id, sender, time and body.
type Candidate<'a> = (
    &'a ConvId,
    &'a str,
    &'a MsgId,
    &'a UserId,
    Timestamp,
    &'a MessageBody,
);

/// The messages found so far: the best ones, and how many there are in each conversation.
#[derive(Default)]
struct Found {
    hits: Vec<MessageHit>,
    /// In the order the conversations were first found in.
    counts: Vec<ConvCount>,
    /// The score and time a hit must beat to be among the best, once there are enough.
    floor: Option<(u32, Timestamp)>,
    /// Pages beyond the first that are listed.
    more: usize,
}

impl Found {
    fn listed(&self) -> usize {
        MAX_MESSAGE_HITS * (self.more + 1)
    }

    /// Counts a match, and says whether it is good enough to be listed.
    fn count(&mut self, conv: &ConvId, name: &str, score: u32, ts: Timestamp) -> bool {
        // A conversation's messages come together, so the newest entry is nearly always it.
        match self.counts.iter_mut().rev().find(|c| c.conv == *conv) {
            Some(c) => c.count += 1,
            None => self.counts.push(ConvCount {
                conv: conv.clone(),
                name: name.to_owned(),
                count: 1,
            }),
        }
        // As good as the last listed one is not enough: the one found first stays.
        self.floor.is_none_or(|floor| (score, ts) > floor)
    }

    fn push(&mut self, hit: MessageHit) {
        self.hits.push(hit);
        // Held before the worse ones are let go: far fewer than a common word finds.
        if self.hits.len() >= 4 * self.listed() {
            self.keep_best();
            self.floor = self.hits.last().map(|h| (h.score, h.ts));
        }
    }

    /// Best match first, then newest.
    fn keep_best(&mut self) {
        self.hits
            .sort_by(|a, b| b.score.cmp(&a.score).then(b.ts.cmp(&a.ts)));
        self.hits.truncate(self.listed());
    }

    /// The hits to show, and the count per conversation, most first.
    fn ranked(mut self) -> (Vec<MessageHit>, Vec<ConvCount>) {
        self.keep_best();
        self.counts
            .sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        (self.hits, self.counts)
    }
}

fn push_hit(
    state: &State,
    q: &Query,
    filter: &Filter,
    found: &mut Found,
    (conv, conv_name, id, sender, ts, body): Candidate<'_>,
) {
    // Stored hits come from the synced store, hidden chats and all.
    if state.is_hidden(conv)
        || body.is_notice()
        || *body == MessageBody::Recalled
        || !filter.allows_message(conv, sender, ts, body)
    {
        return;
    }
    let file_name = match body {
        MessageBody::Attachment(a) if a.kind == AttachmentKind::File => Some(a.name.clone()),
        _ => None,
    };
    // The type narrows files only; it hides every other message.
    if filter.file_type.is_some() && !file_name.as_deref().is_some_and(|n| filter.allows_file(n)) {
        return;
    }
    // A voice message has no words: the filters alone find it.
    let text = searchable(body).or_else(|| q.is_everything().then_some(Cow::Borrowed("")));
    let Some(text) = text else {
        return;
    };
    let Some(score) = q.score(&text) else {
        return;
    };
    if !found.count(conv, conv_name, score, ts) {
        return;
    }
    let (snippet, ranges) = snippet(&text, q);
    found.push(MessageHit {
        conv: conv.clone(),
        conv_name: conv_name.to_owned(),
        sender_name: state.display_name(sender).to_owned(),
        outgoing: state.account().is_some_and(|a| &a.user_id == sender),
        msg: id.clone(),
        sender: sender.clone(),
        snippet,
        ranges,
        ts,
        score,
        file_name,
        place: matches!(body, MessageBody::Location(_)),
    });
}

/// The hits of the synced history on disk that no loaded window holds.
fn stored_hits(state: &State, q: &Query, filter: &Filter, found: &mut Found) {
    if let Some((stored_query, stored)) = state.stored_hits()
        && Query::new(stored_query).unwrap_or_else(Query::everything) == *q
    {
        for h in stored {
            let m = &h.message;
            if state.is_unlisted(&h.conv, &m.server_id, m.ts) {
                continue;
            }
            let known = state
                .messages(&h.conv)
                .is_some_and(|w| w.by_server_id(&m.server_id).is_some());
            if known {
                continue;
            }
            let name = state.conversation(&h.conv).map_or("", |c| c.name.as_str());
            let candidate = (&h.conv, name, &m.server_id, &m.sender, m.ts, &m.body);
            push_hit(state, q, filter, found, candidate);
        }
    }
}

/// Marks a snippet that was read in a photo.
pub const PHOTO_MARK: &str = "\u{1f5bc} ";

/// A photo whose words match ([`crate::PhotoText`]), unless the message itself already does.
fn photo_hit(state: &State, q: &Query, filter: &Filter, found: &mut Found, photo: &PhotoText) {
    if q.score(&photo.text).is_none() || state.is_unlisted(&photo.conv, &photo.msg, photo.ts) {
        return;
    }
    // Its words stand in as a text below, which would pass for a link and never for a photo:
    // the kind is asked here.
    if filter.kind.is_some_and(|kind| kind != Kind::Photo) {
        return;
    }
    let filter = &Filter {
        kind: None,
        ..filter.clone()
    };
    let matches = |body: &MessageBody| searchable(body).is_some_and(|t| q.score(&t).is_some());
    let loaded = state
        .messages(&photo.conv)
        .and_then(|w| w.by_server_id(&photo.msg));
    // Listed from the synced history already.
    let stored = loaded.is_none()
        && state.stored_hits().is_some_and(|(query, hits)| {
            Query::new(query).as_ref() == Some(q)
                && hits.iter().any(|h| {
                    h.conv == photo.conv
                        && h.message.server_id == photo.msg
                        && matches(&h.message.body)
                })
        });
    if stored || loaded.is_some_and(|m| matches(&m.body)) {
        return;
    }
    let name = state
        .conversation(&photo.conv)
        .map_or("", |c| c.name.as_str());
    let body = MessageBody::Text(photo.text.clone());
    let candidate = (
        &photo.conv,
        name,
        &photo.msg,
        &photo.sender,
        photo.ts,
        &body,
    );
    push_hit(state, q, filter, found, candidate);
    // Not there when better hits fill the list.
    let marked = found
        .hits
        .iter_mut()
        .find(|h| h.conv == photo.conv && h.msg == photo.msg);
    if let Some(hit) = marked {
        hit.snippet.insert_str(0, PHOTO_MARK);
        for r in &mut hit.ranges {
            *r = r.start + PHOTO_MARK.len()..r.end + PHOTO_MARK.len();
        }
    }
}

/// A clipped one-line piece of `text` around the first match, and the matches inside it.
pub fn snippet(text: &str, q: &Query) -> (String, Vec<Range<usize>>) {
    let line = text
        .lines()
        .find(|l| !q.ranges(l).is_empty())
        .or_else(|| text.lines().next())
        .unwrap_or_default();
    let ranges = q.ranges(line);
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let first = ranges.first().map_or(0, |r| r.start);
    let first_char = chars.iter().position(|(i, _)| *i >= first).unwrap_or(0);
    let from = first_char.saturating_sub(SNIPPET_LEAD);
    let to = (from + SNIPPET_LEN).min(chars.len());
    let start = chars.get(from).map_or(0, |(i, _)| *i);
    let end = chars.get(to).map_or(line.len(), |(i, _)| *i);
    let mut out = String::new();
    let lead = if from > 0 { "…" } else { "" };
    out.push_str(lead);
    out.push_str(&line[start..end]);
    if to < chars.len() {
        out.push('…');
    }
    let shift = |n: usize| n - start + lead.len();
    let ranges = ranges
        .into_iter()
        .filter(|r| r.start >= start && r.end <= end)
        .map(|r| shift(r.start)..shift(r.end))
        .collect();
    (out, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_sent_with_a_link_are_searched() {
        let link = MessageBody::Link(crate::LinkPreview {
            text: "xem nha".into(),
            url: "https://a.vn/".into(),
            ..crate::LinkPreview::default()
        });
        assert!(searchable_text(&link).is_some_and(|t| t.contains("xem nha")));
    }

    #[test]
    fn matches_ignore_case_and_accents_and_report_byte_ranges() {
        let text = "Hôm nay đi ĐÀ nẵng";
        let hits = find_matches(text, "da nang");
        assert_eq!(hits.len(), 1);
        assert_eq!(&text[hits[0].clone()], "ĐÀ nẵng");
        let hits = find_matches("tuấn, Tuan, TUẤN", "tuan");
        assert_eq!(hits.len(), 3);
        assert!(find_matches("abc", "   ").is_empty());
        assert!(find_matches("abc", "").is_empty());
        assert!(find_matches("abc", "abcd").is_empty());
    }

    #[test]
    fn the_folded_map_points_at_the_original_letters() {
        let (folded, map) = fold_with_map("Đà e\u{301}");
        assert_eq!(folded, "da e");
        assert_eq!(map.len(), folded.len());
        assert_eq!(map[0], (0, 2));
        assert_eq!(map[1], (2, 4));
    }

    #[test]
    fn combining_marks_stay_inside_the_match() {
        let text = "xe\u{301}y";
        let hits = find_matches(text, "e");
        assert_eq!(hits.len(), 1);
        assert_eq!(&text[hits[0].clone()], "e\u{301}");
    }
}

#[cfg(test)]
mod photo_tests;
#[cfg(test)]
mod vietnamese_tests;
