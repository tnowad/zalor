//! `chat.json`, format `zalor-chat-export` version 1 (docs/export.md), written message by
//! message.

use std::io::{self, Write};

use serde::Serialize;

use crate::entry::Entry;
use crate::time;

pub(crate) const FORMAT: &str = "zalor-chat-export";
pub(crate) const VERSION: u32 = 1;

#[derive(Serialize)]
struct Head<'a> {
    format: &'a str,
    version: u32,
    exported: String,
    chat: ChatHead<'a>,
}

#[derive(Serialize)]
struct ChatHead<'a> {
    id: Option<&'a str>,
    name: &'a str,
    group: bool,
}

#[derive(Serialize)]
struct Line<'a> {
    id: Option<&'a str>,
    time: String,
    time_ms: i64,
    sender: &'a str,
    mine: bool,
    system: bool,
    kind: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<Reply<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reactions: Vec<Reaction<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachment: Option<Attachment<'a>>,
}

#[derive(Serialize)]
struct Reply<'a> {
    sender: &'a str,
    text: &'a str,
}

#[derive(Serialize)]
struct Reaction<'a> {
    icon: &'a str,
    count: u32,
    by: &'a [String],
}

#[derive(Serialize)]
struct Attachment<'a> {
    name: &'a str,
    size: u64,
    duration_ms: u32,
    path: Option<&'a str>,
    missing: bool,
}

/// Opens the document up to the messages. Ids name people, so initials leave them out.
pub(crate) fn head(
    out: &mut dyn Write,
    id: Option<&str>,
    name: &str,
    group: bool,
    now: i64,
    offset: Option<i32>,
) -> io::Result<()> {
    let head = serde_json::to_string(&Head {
        format: FORMAT,
        version: VERSION,
        exported: time::at(now, offset).to_rfc3339(),
        chat: ChatHead { id, name, group },
    })?;
    // Without the closing brace: the messages follow.
    write!(out, "{},\"messages\":[", &head[..head.len() - 1])
}

pub(crate) fn message(
    out: &mut dyn Write,
    entry: &Entry,
    first: bool,
    ids: bool,
    offset: Option<i32>,
) -> io::Result<()> {
    let line = Line {
        id: ids.then_some(entry.id.as_str()),
        time: time::at(entry.ts, offset).to_rfc3339(),
        time_ms: entry.ts,
        sender: &entry.sender,
        mine: entry.mine,
        system: entry.system,
        kind: entry.kind,
        text: &entry.text,
        reply_to: entry
            .reply
            .as_ref()
            .map(|(sender, text)| Reply { sender, text }),
        reactions: entry
            .reactions
            .iter()
            .map(|(icon, count, by)| Reaction {
                icon,
                count: *count,
                by,
            })
            .collect(),
        attachment: entry.file.as_ref().map(|f| Attachment {
            name: &f.name,
            size: f.size,
            duration_ms: f.duration_ms,
            path: f.path.as_deref(),
            missing: f.missing,
        }),
    };
    out.write_all(if first { b"\n" } else { b",\n" })?;
    serde_json::to_writer(out, &line).map_err(io::Error::other)
}

pub(crate) fn foot(out: &mut dyn Write) -> io::Result<()> {
    out.write_all(b"\n]}\n")
}
