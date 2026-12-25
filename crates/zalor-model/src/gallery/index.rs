//! The items in order, kept in shared chunks: a copy of the whole costs a few hundred
//! pointers, so a list can be made from it on another thread while this one goes on changing.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{GalleryItem, MAX_ITEMS};
use crate::{ConvId, MsgId};

/// A chunk is split at twice this.
const CHUNK: usize = 512;

/// Newest first, then by chat, message and part.
type At<'a> = (i64, &'a ConvId, &'a MsgId, u8);

fn order(item: &GalleryItem, at: At<'_>) -> Ordering {
    at.0.cmp(&item.ts.millis())
        .then_with(|| item.conv.cmp(at.1))
        .then_with(|| item.msg.cmp(at.2))
        .then_with(|| item.part.cmp(&at.3))
}

fn at(item: &GalleryItem) -> At<'_> {
    (item.ts.millis(), &item.conv, &item.msg, item.part)
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Sorted {
    chunks: Vec<Arc<Vec<Arc<GalleryItem>>>>,
    len: usize,
}

impl Sorted {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Arc<GalleryItem>> {
        self.chunks.iter().flat_map(|c| c.iter())
    }

    /// The chunk that holds, or would hold, `key`.
    fn chunk_of(&self, key: At<'_>) -> usize {
        self.chunks
            .partition_point(|c| c.last().is_some_and(|i| order(i, key).is_lt()))
            .min(self.chunks.len().saturating_sub(1))
    }

    fn get(&self, key: At<'_>) -> Option<&Arc<GalleryItem>> {
        let chunk = self.chunks.get(self.chunk_of(key))?;
        let found = chunk.binary_search_by(|i| order(i, key)).ok()?;
        chunk.get(found)
    }

    fn insert(&mut self, item: Arc<GalleryItem>) {
        if self.chunks.is_empty() {
            self.chunks.push(Arc::default());
        }
        let c = self.chunk_of(at(&item));
        let chunk = Arc::make_mut(&mut self.chunks[c]);
        match chunk.binary_search_by(|i| order(i, at(&item))) {
            Ok(found) => chunk[found] = item,
            Err(to) => {
                chunk.insert(to, item);
                self.len += 1;
                if chunk.len() >= 2 * CHUNK {
                    let rest = chunk.split_off(CHUNK);
                    self.chunks.insert(c + 1, Arc::new(rest));
                }
            }
        }
    }

    fn remove(&mut self, key: At<'_>) {
        let c = self.chunk_of(key);
        let Some(chunk) = self.chunks.get_mut(c) else {
            return;
        };
        let Ok(found) = chunk.binary_search_by(|i| order(i, key)) else {
            return;
        };
        Arc::make_mut(chunk).remove(found);
        self.len -= 1;
        if chunk.is_empty() {
            self.chunks.remove(c);
        }
    }

    fn pop_last(&mut self) -> Option<Arc<GalleryItem>> {
        let chunk = Arc::make_mut(self.chunks.last_mut()?);
        let item = chunk.pop();
        self.len -= usize::from(item.is_some());
        if chunk.is_empty() {
            self.chunks.pop();
        }
        item
    }
}

/// The items and where each message's are. The client makes one from the history away from
/// the screen, so taking it in costs next to nothing.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GalleryIndex {
    pub(super) sorted: Sorted,
    /// A message's time and how many items it has.
    pub(super) by_msg: HashMap<(ConvId, MsgId), (i64, u8)>,
}

zalo_redact::redacted_debug!(
    struct GalleryIndex {}
);

impl GalleryIndex {
    /// The newest [`MAX_ITEMS`] of `items`.
    pub fn from_items(mut items: Vec<GalleryItem>) -> Self {
        items.sort_by(|a, b| order(a, at(b)));
        let mut seen = HashSet::new();
        items.retain(|i| seen.insert((i.conv.clone(), i.msg.clone(), i.part)));
        items.truncate(MAX_ITEMS);
        let mut by_msg: HashMap<(ConvId, MsgId), (i64, u8)> = HashMap::new();
        for item in &items {
            let entry = by_msg
                .entry((item.conv.clone(), item.msg.clone()))
                .or_insert((item.ts.millis(), 0));
            entry.1 = entry.1.saturating_add(1);
        }
        let len = items.len();
        let mut rest = items.into_iter().map(Arc::new).peekable();
        let mut chunks = Vec::new();
        while rest.peek().is_some() {
            chunks.push(Arc::new(rest.by_ref().take(CHUNK).collect::<Vec<_>>()));
        }
        Self {
            sorted: Sorted { chunks, len },
            by_msg,
        }
    }

    pub(super) fn get(&self, conv: &ConvId, msg: &MsgId, part: u8) -> Option<&Arc<GalleryItem>> {
        let (ts, _) = self.by_msg.get(&(conv.clone(), msg.clone()))?;
        self.sorted.get((*ts, conv, msg, part))
    }

    /// The items of a message, taken out.
    pub(super) fn take(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let Some((ts, parts)) = self.by_msg.remove(&(conv.clone(), msg.clone())) else {
            return false;
        };
        for part in 0..parts {
            self.sorted.remove((ts, conv, msg, part));
        }
        true
    }

    /// Puts in the items of one message that has none here.
    pub(super) fn add(&mut self, key: (ConvId, MsgId), items: Vec<Arc<GalleryItem>>) {
        if let Some(first) = items.first() {
            let parts = u8::try_from(items.len()).unwrap_or(u8::MAX);
            self.by_msg.insert(key, (first.ts.millis(), parts));
        }
        for item in items {
            self.sorted.insert(item);
        }
    }

    /// Drops the oldest item; its message is no longer known.
    pub(super) fn drop_oldest(&mut self) -> bool {
        let Some(old) = self.sorted.pop_last() else {
            return false;
        };
        self.by_msg.remove(&(old.conv.clone(), old.msg.clone()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::GalleryKind;
    use crate::{Timestamp, UserId};

    fn item(n: u32) -> GalleryItem {
        GalleryItem {
            conv: ConvId::new("u:1"),
            msg: MsgId::new(n.to_string()),
            part: 0,
            sender: UserId::new("1"),
            ts: Timestamp(i64::from(n)),
            kind: GalleryKind::File,
            name: String::new(),
            url: String::new(),
            thumb: None,
            full: None,
            size: 0,
            ttl: 0,
        }
    }

    fn times(s: &Sorted) -> Vec<i64> {
        s.iter().map(|i| i.ts.millis()).collect()
    }

    #[test]
    fn chunks_keep_the_order_and_a_copy_does_not_change() {
        let mut index = GalleryIndex::from_items((0..3_000).map(|n| item(n * 2)).collect());
        let copy = index.sorted.clone();
        for n in 0..3_000 {
            index.add(
                (ConvId::new("u:1"), MsgId::new((n * 2 + 1).to_string())),
                vec![Arc::new(item(n * 2 + 1))],
            );
        }
        let all: Vec<i64> = (0..6_000).rev().collect();
        assert_eq!(times(&index.sorted), all);
        assert!(index.sorted.chunks.iter().all(|c| c.len() < 2 * CHUNK));
        for n in 0..6_000 {
            assert!(index.take(&ConvId::new("u:1"), &MsgId::new(n.to_string())));
        }
        assert_eq!((index.sorted.len(), index.sorted.chunks.len()), (0, 0));
        assert_eq!(copy.len(), 3_000);
        assert_eq!(times(&copy)[0], 5_998);
    }
}
