//! What happened in the open chat since the account was last there.

use std::collections::HashMap;

use super::rules;
use super::{State, Tally};
use crate::domain::{AttachmentKind, MessageBody};
use crate::ids::{ConvId, Timestamp, UserId};
use crate::notices::mention_kind;

/// Unread messages from which an absence counts as long.
const LONG_COUNT: u32 = 20;
/// Or this long since the first of them.
const LONG_MS: i64 = 8 * 3_600_000;
/// Most files, links and writers listed.
const MAX_LISTED: usize = 20;

/// The new messages of a chat, by what one wants to jump to. Row ids, oldest first.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AwayDigest {
    /// The first unread message.
    pub first: u64,
    /// How many were unread when the chat was opened.
    pub count: u32,
    pub since: Timestamp,
    pub mentions: Vec<u64>,
    pub replies: Vec<u64>,
    pub polls: Vec<u64>,
    /// Row and file name.
    pub files: Vec<(u64, String)>,
    /// Row and address.
    pub links: Vec<(u64, String)>,
    /// Who wrote, the most first.
    pub writers: Vec<(UserId, u32)>,
    pub tally: Tally,
    /// Long enough for the summary of who wrote and what was shared.
    pub long: bool,
}

zalo_redact::redacted_debug!(struct AwayDigest { first, count, since, long });

/// The first web address of `body`.
pub(super) fn link_of(body: &MessageBody) -> Option<&str> {
    if let MessageBody::Link(link) = body {
        return Some(&link.url);
    }
    let text = rules::words(body)?;
    let at = match (text.find("https://"), text.find("http://")) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    let rest = &text[at..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some(&rest[..end])
}

impl State {
    /// The digest of `conv`, the open chat, when it was opened with unread messages that are
    /// loaded.
    pub fn away_digest(&self, conv: &ConvId, now: Timestamp) -> Option<AwayDigest> {
        let first = self.first_unread(conv)?;
        let me = self.my_id()?;
        let window = self.windows.get(conv)?;
        let count = self.unread_at_open(conv);
        let mut digest = AwayDigest {
            first,
            count,
            since: window.by_uid(first)?.ts,
            ..AwayDigest::default()
        };
        let mut writers: HashMap<&UserId, u32> = HashMap::new();
        let new = window
            .iter()
            .skip_while(|m| m.uid != first)
            .filter(|m| !m.outgoing && !m.body.is_notice())
            // What arrived since the chat was opened was seen as it came.
            .take(usize::try_from(count).unwrap_or(usize::MAX));
        for m in new {
            *writers.entry(&m.sender).or_default() += 1;
            digest.tally.add(&m.body);
            if mention_kind(&m.body, me).is_some() {
                digest.mentions.push(m.uid);
            }
            if rules::replies_to(&m.body, me) {
                digest.replies.push(m.uid);
            }
            match &m.body {
                MessageBody::Poll(p) if p.event.is_none() => digest.polls.push(m.uid),
                MessageBody::Attachment(a) if a.kind == AttachmentKind::File => {
                    digest.files.push((m.uid, a.title().to_owned()));
                }
                body => {
                    if let Some(url) = link_of(body) {
                        digest.links.push((m.uid, url.chars().take(200).collect()));
                    }
                }
            }
        }
        // The newest of a long list.
        for list in [&mut digest.files, &mut digest.links] {
            list.drain(..list.len().saturating_sub(MAX_LISTED));
        }
        let mut writers: Vec<(UserId, u32)> =
            writers.into_iter().map(|(u, n)| (u.clone(), n)).collect();
        writers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        writers.truncate(MAX_LISTED);
        digest.writers = writers;
        digest.long =
            count >= LONG_COUNT || now.millis().saturating_sub(digest.since.millis()) >= LONG_MS;
        Some(digest)
    }
}
