//! A message as the three writers see it: names looked up, initials put in, words worded and
//! files placed. Nothing here is escaped; each writer does that for its format.

use std::collections::HashMap;

use zalor_model::compose::utf16_to_byte;
use zalor_model::{
    AttachmentKind, IncomingMessage, Mention, MessageBody, UserId, format_duration, human_size,
    sharing, system_line,
};

use crate::media::{Class, Plan};
use crate::{Chat, Options, Source, Words};

pub(crate) struct Entry {
    pub id: String,
    pub ts: i64,
    pub sender: String,
    /// Sent by the account that exports.
    pub mine: bool,
    /// A line of the app or the server, not something a person sent.
    pub system: bool,
    pub kind: &'static str,
    /// What was typed, or the line that stands for the message.
    pub text: String,
    /// `(who, what)` of the quoted message.
    pub reply: Option<(String, String)>,
    /// `(icon, count, who)`.
    pub reactions: Vec<(String, u32, Vec<String>)>,
    pub file: Option<FileEntry>,
}

pub(crate) struct FileEntry {
    pub class: Class,
    pub name: String,
    pub size: u64,
    pub duration_ms: u32,
    /// Relative to the chat's folder; `None` when the file is not in the export.
    pub path: Option<String>,
    /// Asked for, but not on this device.
    pub missing: bool,
    /// Kept off the disk because sharing is blocked.
    pub withheld: bool,
}

impl FileEntry {
    /// `name · 2.1 MB · 0:12`, for the parts that are known.
    pub(crate) fn detail(&self) -> String {
        let mut parts = Vec::new();
        if !self.name.is_empty() && self.class == Class::File {
            parts.push(self.name.clone());
        }
        if self.size > 0 {
            parts.push(human_size(self.size));
        }
        if self.duration_ms > 0 {
            parts.push(format_duration(self.duration_ms.div_ceil(1000)));
        }
        parts.join(" · ")
    }
}

/// Whether `c` reorders the text around it, so that a name could read as another.
pub(crate) fn is_bidi(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `text` without controls and reordering marks; line breaks and tabs stay.
pub(crate) fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\r' { '\n' } else { c })
        .filter(|c| *c == '\n' || *c == '\t' || !(c.is_control() || is_bidi(*c)))
        .collect()
}

/// [`clean`] on one line.
pub(crate) fn one_line(text: &str) -> String {
    clean(text).replace(['\n', '\t', '\u{2028}', '\u{2029}'], " ")
}

/// The first letters of the words of `name`: `Nguyễn Văn An` gives `N.V.A.`.
pub(crate) fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(4)
        .flat_map(|c| [c.to_uppercase().next().unwrap_or(c), '.'])
        .collect();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

/// Names of one chat's export, looked up once.
#[derive(Default)]
pub(crate) struct Names {
    shown: HashMap<UserId, String>,
    /// `(full, initials)` of everyone looked up, to shorten system lines.
    full: Vec<(String, String)>,
}

impl Names {
    fn get(
        &mut self,
        source: &dyn Source,
        words: &dyn Words,
        options: &Options,
        user: &UserId,
    ) -> String {
        if let Some(name) = self.shown.get(user) {
            return name.clone();
        }
        let known = source
            .name(user)
            .map(|n| one_line(&n))
            .filter(|n| !n.trim().is_empty());
        let name = match known {
            Some(full) if options.initials => {
                let short = initials(&full);
                self.full.push((full, short.clone()));
                self.sort();
                short
            }
            Some(full) => full,
            None if *user == options.me => words.word("export.you"),
            None => words.word("export.someone"),
        };
        self.shown.insert(user.clone(), name.clone());
        name
    }

    fn learn(&mut self, names: Vec<String>) {
        for name in names {
            let full = one_line(&name);
            if !full.trim().is_empty() {
                let short = initials(&full);
                self.full.push((full, short));
            }
        }
        self.sort();
    }

    /// Longest first, so that "An Bình" is not cut at "An".
    fn sort(&mut self) {
        self.full.sort_by_key(|(f, _)| std::cmp::Reverse(f.len()));
    }

    /// `line` with the names that stand as words in it replaced by initials.
    fn shorten(&self, mut line: String) -> String {
        for (full, short) in &self.full {
            line = replace_words(&line, full, short);
        }
        line
    }
}

/// `text` with `word` replaced by `with` where it is not part of a longer word.
fn replace_words(text: &str, word: &str, with: &str) -> String {
    let inside = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (at, found) in text.match_indices(word) {
        let end = at + found.len();
        if inside(text[..at].chars().next_back()) || inside(text[end..].chars().next()) {
            continue;
        }
        out.push_str(&text[done..at]);
        out.push_str(with);
        done = end;
    }
    out.push_str(&text[done..]);
    out
}

/// The slots of a kept system line that hold names of people or of the group.
const NAME_SLOTS: [&str; 6] = ["actor", "by", "members", "name", "names", "group"];

/// The initials of each name of a slot's `value`; the app's own words ("You") stay.
fn initials_list(value: &str) -> String {
    value
        .split(", ")
        // `\u{1f}` surrounds a word the app puts in, which no name can hold.
        .map(|n| {
            if n.contains('\u{1f}') {
                n.to_owned()
            } else {
                initials(n)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `text` with each mention of a person replaced by `@initials`.
fn shorten_mentions(text: &str, mentions: &[Mention]) -> String {
    let mut mentions: Vec<&Mention> = mentions
        .iter()
        .filter(|m| m.uid != Mention::ALL_UID)
        .collect();
    mentions.sort_by_key(|m| m.pos);
    let mut out = String::new();
    let mut done = 0;
    for m in mentions {
        let from = utf16_to_byte(text, m.pos);
        let to = utf16_to_byte(text, m.pos.saturating_add(m.len));
        if from < done || to <= from {
            continue;
        }
        out.push_str(&text[done..from]);
        out.push('@');
        out.push_str(&initials(text[from..to].trim_start_matches('@')));
        done = to;
    }
    out.push_str(&text[done..]);
    out
}

pub(crate) struct Builder<'a> {
    pub chat: &'a Chat,
    pub words: &'a dyn Words,
    pub options: &'a Options,
    pub names: Names,
    pub media: Plan,
}

impl<'a> Builder<'a> {
    pub(crate) fn new(
        source: &dyn Source,
        chat: &'a Chat,
        words: &'a dyn Words,
        options: &'a Options,
        media: Plan,
    ) -> Self {
        let mut names = Names::default();
        if options.initials {
            names.learn(source.people());
        }
        Self {
            chat,
            words,
            options,
            names,
            media,
        }
    }

    /// [`Words::system`], with the names in the line as initials when those were asked for.
    fn system(&self, raw: &str) -> String {
        if !self.options.initials {
            return self.words.system(raw);
        }
        let short = system_line::map_args(raw, |slot, value| {
            if NAME_SLOTS.contains(&slot) {
                initials_list(value)
            } else {
                self.names.shorten(value.to_owned())
            }
        });
        let text = self.words.system(short.as_deref().unwrap_or(raw));
        self.names.shorten(text)
    }

    pub(crate) fn name(&mut self, source: &dyn Source, user: &UserId) -> String {
        self.names.get(source, self.words, self.options, user)
    }

    fn file(
        &mut self,
        source: &dyn Source,
        kind: AttachmentKind,
        url: Option<&str>,
        name: &str,
    ) -> (Option<String>, bool, bool) {
        let class = Class::of(kind);
        if self.chat.protected && sharing::protected(kind) {
            return (None, false, true);
        }
        let before = self.media.missing;
        let path = url.and_then(|url| {
            self.media
                .take(source, self.options.include, class, url, name)
        });
        (path, self.media.missing > before, false)
    }

    #[expect(clippy::too_many_lines, reason = "one arm per kind of message")]
    pub(crate) fn entry(&mut self, source: &dyn Source, m: &IncomingMessage) -> Entry {
        let initials_only = self.options.initials;
        let sender = self.name(source, &m.sender);
        let mut entry = Entry {
            id: m.server_id.as_str().to_owned(),
            ts: m.ts.millis(),
            sender,
            mine: m.sender == self.options.me,
            system: false,
            kind: "text",
            text: String::new(),
            reply: None,
            reactions: Vec::new(),
            file: None,
        };
        match &m.body {
            MessageBody::Text(t) => entry.text = system_line::plain(t),
            MessageBody::Todo(t) => {
                entry.kind = "todo";
                entry.text = system_line::plain(t);
            }
            MessageBody::RichText(r) => {
                let text = if initials_only {
                    shorten_mentions(&r.text, &r.mentions)
                } else {
                    r.text.clone()
                };
                entry.text = system_line::plain(&text);
                if let Some(u) = r.urgency {
                    let mark = self.words.system(u.tag());
                    entry.text = format!("{mark} {}", entry.text);
                }
                if let Some(q) = &r.quote {
                    let who = q.sender.as_ref().map_or_else(
                        || self.words.word("export.someone"),
                        |u| self.name(source, u),
                    );
                    let what = self.system(&q.text);
                    entry.reply = Some((who, system_line::plain(&what)));
                }
            }
            MessageBody::Attachment(a) => {
                entry.kind = match a.kind {
                    AttachmentKind::Image { .. } => "image",
                    AttachmentKind::Video { .. } => "video",
                    AttachmentKind::Gif { .. } => "gif",
                    AttachmentKind::Voice => "voice",
                    AttachmentKind::File => "file",
                };
                a.caption().unwrap_or_default().clone_into(&mut entry.text);
                let url = a.full_url.as_deref().or(a.url.as_deref());
                let (mut path, missing, withheld) = self.file(source, a.kind, url, &a.name);
                // The full picture may be missing while the one that was shown is here.
                if path.is_none() && !withheld && a.full_url.is_some() {
                    let (shown, still, _) = self.file(source, a.kind, a.url.as_deref(), &a.name);
                    if shown.is_some() && !still {
                        path = shown;
                    }
                }
                entry.file = Some(FileEntry {
                    class: Class::of(a.kind),
                    name: if a.kind == AttachmentKind::File {
                        one_line(a.title())
                    } else {
                        String::new()
                    },
                    size: a.size,
                    duration_ms: a.duration_ms,
                    missing: missing && path.is_none(),
                    path,
                    withheld,
                });
            }
            MessageBody::Sticker(s) => {
                entry.kind = "sticker";
                entry.text = self.words.word("export.sticker");
                let picture = AttachmentKind::Image {
                    width: 0,
                    height: 0,
                };
                let (path, missing, withheld) = self.file(source, picture, s.url.as_deref(), "");
                entry.file = Some(FileEntry {
                    class: Class::Picture,
                    name: String::new(),
                    size: 0,
                    duration_ms: 0,
                    path,
                    missing,
                    withheld,
                });
            }
            MessageBody::Poll(p) => {
                entry.kind = "poll";
                if let Some(event) = &p.event {
                    entry.system = true;
                    entry.text = self.system(event);
                } else {
                    entry.text = self.words.line(&m.body);
                }
            }
            MessageBody::Notice(t) => {
                entry.kind = "notice";
                entry.system = true;
                entry.text = self.system(t);
            }
            MessageBody::Recalled => {
                entry.kind = "recalled";
                entry.text = self.words.line(&m.body);
            }
            MessageBody::Link(l) => {
                entry.kind = "link";
                let mut lines = vec![l.title.as_str(), l.url.as_str(), l.description.as_str()];
                lines.retain(|l| !l.is_empty());
                entry.text = system_line::plain(&lines.join("\n"));
            }
            MessageBody::Contact(c) => {
                entry.kind = "contact";
                let mut card = c.clone();
                if initials_only {
                    card.name = initials(&c.name);
                }
                entry.text = self.words.line(&MessageBody::Contact(card));
                if !initials_only && !c.detail.is_empty() {
                    entry.text = format!("{}\n{}", entry.text, system_line::plain(&c.detail));
                }
            }
            MessageBody::Location(l) => {
                entry.kind = "location";
                entry.text = self.words.line(&m.body);
                if !l.address.is_empty() {
                    entry.text = format!("{}\n{}", entry.text, one_line(&l.address));
                }
                if let Some(at) = l.coords_text() {
                    entry.text = format!("{}\n{at}", entry.text);
                }
                if l.live.as_ref().is_some_and(|v| v.ended_at.is_some()) {
                    entry.text =
                        format!("{}\n{}", entry.text, self.words.word("place.ended_plain"));
                }
            }
            MessageBody::Call(_) => {
                entry.kind = "call";
                entry.text = self.words.line(&m.body);
            }
            MessageBody::Task(_)
            | MessageBody::BankAccount(_)
            | MessageBody::Template(_)
            | MessageBody::Unsupported { .. } => {
                entry.kind = if matches!(m.body, MessageBody::Unsupported { .. }) {
                    "unsupported"
                } else {
                    "card"
                };
                entry.text = self.words.line(&m.body);
            }
        }
        for (icon, count) in m.reactions.summary() {
            let users: Vec<UserId> = m.reactions.users(icon).map(|(u, _)| u.clone()).collect();
            let who = users.iter().map(|u| self.name(source, u)).collect();
            entry.reactions.push((one_line(icon), count, who));
        }
        entry.text = clean(&entry.text);
        if let Some((who, what)) = &mut entry.reply {
            who.clone_from(&one_line(who));
            *what = clean(what);
        }
        entry
    }
}
