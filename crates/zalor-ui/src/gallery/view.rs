//! What the gallery lists and where: the filters, the month headings, the row layout that only
//! draws what is in view, and "On this day". Plain functions, tested without a window.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate, Timelike};
use zalor_model::gallery::{GalleryItem, GalleryKind};
use zalor_model::{ConvId, MsgId, State, Timestamp, UserId};

use crate::time_fmt;

/// Names one item.
pub(crate) type ItemKey = (ConvId, MsgId, u8);

pub(crate) fn key(item: &GalleryItem) -> ItemKey {
    (item.conv.clone(), item.msg.clone(), item.part)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum When {
    #[default]
    Any,
    /// The last this many days.
    Days(u32),
    Year(i32),
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub chat: Option<ConvId>,
    pub sender: Option<UserId>,
    pub kind: Option<GalleryKind>,
    pub when: When,
}

impl Filter {
    /// Files, links and voice messages are read as lines, not tiles.
    pub fn is_list(&self) -> bool {
        matches!(
            self.kind,
            Some(GalleryKind::File | GalleryKind::Link | GalleryKind::Voice)
        )
    }

    fn admits(&self, item: &GalleryItem, now: i64, year: Option<i32>) -> bool {
        self.chat.as_ref().is_none_or(|c| *c == item.conv)
            && self.sender.as_ref().is_none_or(|s| *s == item.sender)
            && self.kind.is_none_or(|k| k == item.kind)
            && match self.when {
                When::Any => true,
                When::Days(n) => item.ts.millis() >= now - i64::from(n) * 86_400_000,
                When::Year(y) => year == Some(y),
            }
    }
}

/// The date of each of many times, newest first: a local day is worked out once, as that is
/// the slow part with a hundred thousand of them.
#[derive(Default)]
struct Dates {
    clock: time_fmt::LocalClock,
    /// The times from this local midnight to 23 hours later (every day is that long).
    day: Option<(i64, NaiveDate)>,
}

impl Dates {
    fn date(&mut self, ts: Timestamp) -> Option<NaiveDate> {
        const SURE: i64 = 23 * 3_600_000;
        if let Some((start, date)) = self.day
            && (start..start + SURE).contains(&ts.millis())
        {
            return Some(date);
        }
        let at = self.clock.naive(ts)?;
        let since = i64::from(at.time().num_seconds_from_midnight()) * 1_000;
        // A day the clocks jump in is not remembered from its changed part.
        self.day = Some((ts.millis() - since, at.date()));
        if self.clock.date(Timestamp(ts.millis() - since)) != Some(at.date()) {
            self.day = None;
        }
        Some(at.date())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Month {
    pub year: i32,
    /// 1 to 12.
    pub number: u32,
    pub items: Range<usize>,
}

/// The filtered list.
#[derive(Default)]
pub(crate) struct View {
    pub items: Vec<Arc<GalleryItem>>,
    pub months: Vec<Month>,
    /// What the filters offer: everything that may be shown, not only what matches.
    pub chats: BTreeSet<ConvId>,
    pub senders: BTreeSet<UserId>,
    pub years: BTreeSet<i32>,
    /// Photos from today's date in earlier years.
    pub memories: Vec<Arc<GalleryItem>>,
    /// When the next listed item disappears.
    pub expires: Option<i64>,
}

/// The most "On this day" pictures.
pub(crate) const MEMORIES: usize = 24;

/// Whether `date` is the same day of an earlier year as `today`; 29 February counts on the
/// 28th in other years.
pub(crate) fn same_day(date: NaiveDate, today: NaiveDate) -> bool {
    if date.year() >= today.year() {
        return false;
    }
    let leap_day = date.month() == 2 && date.day() == 29;
    let day = if leap_day && NaiveDate::from_ymd_opt(today.year(), 2, 29).is_none() {
        28
    } else {
        date.day()
    };
    date.month() == today.month() && day == today.day()
}

/// The list at `now`. `hidden` are items whose deletion waits to be undone; `memories_of` says
/// which pictures "On this day" may bring up (none when it is off).
pub(crate) fn build(
    state: &State,
    filter: &Filter,
    now: i64,
    hidden: &BTreeSet<ItemKey>,
    memories_of: Option<&dyn Fn(&GalleryItem) -> bool>,
) -> View {
    let mut view = View::default();
    let mut dates = Dates::default();
    let today = time_fmt::local_date(Timestamp(now));
    for item in state.gallery_shown(now) {
        if !hidden.is_empty() && hidden.contains(&key(item)) {
            continue;
        }
        if item.ttl > 0 {
            let at = item.ts.millis().saturating_add(item.ttl);
            view.expires = Some(view.expires.map_or(at, |e| e.min(at)));
        }
        if !view.chats.contains(&item.conv) {
            view.chats.insert(item.conv.clone());
        }
        if !view.senders.contains(&item.sender) {
            view.senders.insert(item.sender.clone());
        }
        let date = dates.date(item.ts);
        if let Some(date) = date {
            view.years.insert(date.year());
        }
        // Disappearing pictures are not brought up again.
        if item.kind == GalleryKind::Photo
            && item.ttl == 0
            && view.memories.len() < MEMORIES
            && let (Some(date), Some(today)) = (date, today)
            && same_day(date, today)
            && memories_of.is_some_and(|keep| keep(item))
        {
            view.memories.push(item.clone());
        }
        if !filter.admits(item, now, date.map(|d| d.year())) {
            continue;
        }
        let (year, month) = date.map_or((0, 0), |d| (d.year(), d.month()));
        let at = view.items.len();
        match view.months.last_mut() {
            Some(m) if m.year == year && m.number == month => m.items.end = at + 1,
            _ => view.months.push(Month {
                year,
                number: month,
                items: at..at + 1,
            }),
        }
        view.items.push(item.clone());
    }
    view
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowKind {
    Memories,
    /// The heading of `months[_]`.
    Heading(usize),
    Items(Range<usize>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub top: f32,
    pub height: f32,
    pub kind: RowKind,
}

pub(crate) const HEADING: f32 = 36.0;
pub(crate) const LINE: f32 = 56.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Layout {
    pub cols: usize,
    /// A tile's width and height; a line's height.
    pub cell: f32,
    pub rows: Vec<Row>,
    pub height: f32,
}

/// Tile widths the zoom steps aim for.
pub(crate) const ZOOMS: [f32; 4] = [72.0, 108.0, 156.0, 224.0];

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a few columns of screen points"
)]
pub(crate) fn layout(
    months: &[Month],
    width: f32,
    zoom: usize,
    list: bool,
    memories: f32,
) -> Layout {
    let cols = if list {
        1
    } else {
        ((width / ZOOMS[zoom.min(ZOOMS.len() - 1)]).floor() as usize).max(2)
    };
    let cell = if list {
        LINE
    } else {
        (width / cols as f32).floor()
    };
    let mut rows = Vec::new();
    let mut height = 0.0;
    let mut push = |tall: f32, kind| {
        rows.push(Row {
            top: height,
            height: tall,
            kind,
        });
        height += tall;
    };
    if memories > 0.0 {
        push(memories, RowKind::Memories);
    }
    for (at, month) in months.iter().enumerate() {
        push(HEADING, RowKind::Heading(at));
        let mut start = month.items.start;
        while start < month.items.end {
            let end = (start + cols).min(month.items.end);
            push(cell, RowKind::Items(start..end));
            start = end;
        }
    }
    Layout {
        cols,
        cell,
        rows,
        height,
    }
}

impl Layout {
    /// The row at height `y`.
    pub fn row_at(&self, y: f32) -> usize {
        self.rows
            .partition_point(|r| r.top + r.height <= y)
            .min(self.rows.len().saturating_sub(1))
    }

    /// The item nearest to `(x, y)`, for dragging a selection.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the columns"
    )]
    pub fn item_near(&self, x: f32, y: f32) -> Option<usize> {
        let at = self.row_at(y.max(0.0));
        let items = self.rows.get(at..)?.iter().find_map(|r| match &r.kind {
            RowKind::Items(items) => Some(items.clone()),
            _ => None,
        })?;
        let col = if self.cols == 1 {
            0
        } else {
            ((x / self.cell).max(0.0) as usize).min(self.cols - 1)
        };
        Some((items.start + col).min(items.end - 1))
    }

    /// The item at `(x, y)`, if one is drawn there.
    pub fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        let row = self.rows.get(self.row_at(y))?;
        let RowKind::Items(items) = &row.kind else {
            return None;
        };
        if y < row.top || y >= row.top + row.height || x < 0.0 {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not negative"
        )]
        let col = if self.cols == 1 {
            0
        } else {
            (x / self.cell) as usize
        };
        (col < items.len()).then(|| items.start + col)
    }

    /// Where the heading of `month` starts.
    pub fn top_of_month(&self, month: usize) -> f32 {
        self.rows
            .iter()
            .find(|r| r.kind == RowKind::Heading(month))
            .map_or(0.0, |r| r.top)
    }

    /// The month shown at height `y`.
    pub fn month_at(&self, months: &[Month], y: f32) -> Option<usize> {
        match &self.rows.get(self.row_at(y))?.kind {
            RowKind::Heading(m) => Some(*m),
            RowKind::Items(items) => months.iter().position(|m| m.items.contains(&items.start)),
            RowKind::Memories => (!months.is_empty()).then_some(0),
        }
    }
}

/// `keys` with their names, in the order of the names, for a filter list.
pub(crate) fn by_name<K: Clone + Ord>(
    keys: &BTreeSet<K>,
    name: impl Fn(&K) -> String,
) -> Vec<(K, String)> {
    let named: std::collections::BTreeSet<(String, K)> =
        keys.iter().map(|k| (name(k), k.clone())).collect();
    named.into_iter().map(|(n, k)| (k, n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn month(items: Range<usize>) -> Month {
        Month {
            year: 2026,
            number: 1,
            items,
        }
    }

    #[test]
    fn rows_cover_every_item_once_and_are_found_by_height() {
        let months = [month(0..7), month(7..8)];
        let l = layout(&months, 320.0, 1, false, 0.0);
        assert_eq!((l.cols, l.cell), (2, 160.0));
        let listed: Vec<_> = l
            .rows
            .iter()
            .filter_map(|r| match &r.kind {
                RowKind::Items(i) => Some(i.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(listed, [0..2, 2..4, 4..6, 6..7, 7..8]);
        assert_eq!(l.row_at(0.0), 0);
        assert_eq!(l.row_at(HEADING), 1);
        assert_eq!(l.row_at(1e9), l.rows.len() - 1);
        assert_eq!(l.item_near(200.0, HEADING + 1.0), Some(1));
        assert_eq!(l.item_near(0.0, 0.0), Some(0));
        assert_eq!(l.item_at(200.0, HEADING + 1.0), Some(1));
        assert_eq!(l.item_at(1.0, 1.0), None);
        assert_eq!(l.month_at(&months, 1e9), Some(1));
    }

    #[test]
    fn on_this_day_is_earlier_years_only_and_keeps_the_leap_day() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert!(same_day(d(2024, 12, 25), d(2026, 12, 25)));
        assert!(!same_day(d(2026, 12, 25), d(2026, 12, 25)));
        assert!(!same_day(d(2025, 12, 24), d(2026, 12, 25)));
        assert!(same_day(d(2024, 2, 29), d(2026, 2, 28)));
        assert!(!same_day(d(2024, 2, 29), d(2028, 2, 28)));
    }
}
