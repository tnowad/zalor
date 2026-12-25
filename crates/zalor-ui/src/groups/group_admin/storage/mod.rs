//! The storage view: every photo and video, file and link of a conversation's loaded messages,
//! by month, with filters by sender and date and a jump to a date, the largest files first, and
//! open, save, forward and delete, one item or several.
//!
//! The official client builds this view from its local message database, not from a server
//! call (`docs/re/group-admin.md` §8), so zalor does the same with the messages it has.

mod items;
mod view;

pub use view::StorageView;

use std::collections::HashSet;

use chrono::{Datelike as _, NaiveDate};
use zalor_model::{AttachmentKind, Message, MessageBody, Timestamp, UserId};

use crate::i18n::t;
use crate::message_log::{find_links, link_url};
use crate::time_fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Media,
    Files,
    Links,
    Voices,
    /// Everything with a size, biggest first.
    Largest,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::Media,
        Self::Files,
        Self::Links,
        Self::Voices,
        Self::Largest,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Media => t("info.photos_videos"),
            Self::Files => t("info.files"),
            Self::Links => t("info.links"),
            Self::Voices => t("info.voices"),
            Self::Largest => t("gadmin.largest"),
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Media => t("info.no_photos"),
            Self::Files | Self::Largest => t("info.no_files"),
            Self::Links => t("info.no_links"),
            Self::Voices => t("info.no_voices"),
        }
    }
}

/// How far back the date filter looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Any,
    Days7,
    Days30,
    Days90,
}

impl Range {
    pub const ALL: [Self; 4] = [Self::Any, Self::Days7, Self::Days30, Self::Days90];

    fn label(self) -> &'static str {
        match self {
            Self::Any => t("gadmin.range_any"),
            Self::Days7 => t("gadmin.range_7"),
            Self::Days30 => t("gadmin.range_30"),
            Self::Days90 => t("gadmin.range_90"),
        }
    }

    /// The oldest time that passes, `None` for everything.
    pub fn since(self, now: Timestamp) -> Option<Timestamp> {
        let days: i64 = match self {
            Self::Any => return None,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
        };
        Some(Timestamp(now.millis() - days * 24 * 60 * 60 * 1000))
    }
}

/// One shared item.
#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    /// The message's row in the window, to delete it by.
    pub uid: u64,
    pub tab: Tab,
    pub ts: Timestamp,
    pub sender: UserId,
    /// A file's or picture's name; a link's address.
    pub name: String,
    pub size: u64,
    /// What opens or saves: the file, the picture, the link.
    pub url: Option<String>,
    /// A picture to show as the tile.
    pub thumb: Option<String>,
    pub video: bool,
}

zalo_redact::redacted_debug!(struct Item { uid, ts, sender, size, video });

/// The shared items of `messages`, newest first: pictures and videos, files and voice
/// messages, links (once each, at their newest message).
pub fn collect<'a>(messages: impl DoubleEndedIterator<Item = &'a Message>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for m in messages.rev() {
        let mut item = |tab, name: String, size, url: Option<String>, thumb, video| {
            items.push(Item {
                uid: m.uid,
                tab,
                ts: m.ts,
                sender: m.sender.clone(),
                name,
                size,
                url,
                thumb,
                video,
            });
        };
        match &m.body {
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => item(
                    Tab::Media,
                    a.name.clone(),
                    a.size,
                    a.viewer_url().or(a.url.as_deref()).map(str::to_owned),
                    a.preview_url().map(str::to_owned),
                    false,
                ),
                AttachmentKind::Video { .. } => item(
                    Tab::Media,
                    a.name.clone(),
                    a.size,
                    a.url.clone(),
                    a.preview_url().map(str::to_owned),
                    true,
                ),
                AttachmentKind::File => {
                    item(
                        Tab::Files,
                        a.name.clone(),
                        a.size,
                        a.url.clone(),
                        None,
                        false,
                    );
                }
                AttachmentKind::Voice => {
                    item(
                        Tab::Voices,
                        a.name.clone(),
                        a.size,
                        a.url.clone(),
                        None,
                        false,
                    );
                }
            },
            MessageBody::Link(l) => {
                if seen.insert(l.url.clone()) {
                    item(
                        Tab::Links,
                        l.url.clone(),
                        0,
                        Some(l.url.clone()),
                        None,
                        false,
                    );
                }
            }
            MessageBody::Text(text) | MessageBody::RichText(zalor_model::RichText { text, .. }) => {
                for range in find_links(text) {
                    let url = link_url(&text[range]);
                    if seen.insert(url.clone()) {
                        item(Tab::Links, url.clone(), 0, Some(url), None, false);
                    }
                }
            }
            _ => {}
        }
    }
    items
}

/// The items of `tab` that pass the filters.
pub fn filtered<'a>(
    items: &'a [Item],
    tab: Tab,
    sender: Option<&UserId>,
    range: Range,
    now: Timestamp,
) -> Vec<&'a Item> {
    let since = range.since(now);
    items
        .iter()
        .filter(|i| {
            if tab == Tab::Largest {
                i.size > 0
            } else {
                i.tab == tab
            }
        })
        .filter(|i| sender.is_none_or(|s| &i.sender == s))
        .filter(|i| since.is_none_or(|s| i.ts >= s))
        .collect()
}

/// The people who sent items, in order of first appearance (newest first).
pub fn senders(items: &[Item], tab: Tab) -> Vec<UserId> {
    let mut out: Vec<UserId> = Vec::new();
    for i in items
        .iter()
        .filter(|i| i.tab == tab || (tab == Tab::Largest && i.size > 0))
    {
        if !out.contains(&i.sender) {
            out.push(i.sender.clone());
        }
    }
    out
}

/// The first day of the month `day` is in.
fn month_of(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
}

/// Consecutive items of one local month (given as its first day), newest month first.
pub fn by_month<'a>(items: &[&'a Item]) -> Vec<(Option<NaiveDate>, Vec<&'a Item>)> {
    let mut months: Vec<(Option<NaiveDate>, Vec<&Item>)> = Vec::new();
    for item in items {
        let month = time_fmt::local_date(item.ts).map(month_of);
        match months.last_mut() {
            Some((m, list)) if *m == month => list.push(item),
            _ => months.push((month, vec![item])),
        }
    }
    months
}

/// The days that have items, newest first: what "Jump to date" offers.
pub fn days(items: &[&Item]) -> Vec<NaiveDate> {
    let mut days: Vec<NaiveDate> = items
        .iter()
        .filter_map(|i| time_fmt::local_date(i.ts))
        .collect();
    days.dedup();
    days
}

/// "December" / "Tháng 12", for a month from 1 to 12.
pub(crate) fn month_name(month: u32) -> &'static str {
    const KEYS: [&str; 12] = [
        "month.1", "month.2", "month.3", "month.4", "month.5", "month.6", "month.7", "month.8",
        "month.9", "month.10", "month.11", "month.12",
    ];
    // The Vietnamese names carry the comma that stands before the year.
    t(KEYS[(month.max(1) as usize - 1) % 12]).trim_end_matches(',')
}

/// "December 2026".
pub fn month_label(month: NaiveDate) -> String {
    let name = month_name(month.month());
    let comma = if crate::i18n::language() == crate::i18n::Lang::Vi {
        ","
    } else {
        ""
    };
    format!("{name}{comma} {}", month.year())
}

/// Biggest first; equal sizes keep their order (newest first).
pub fn largest(items: &mut [&Item]) {
    items.sort_by_key(|i| std::cmp::Reverse(i.size));
}
