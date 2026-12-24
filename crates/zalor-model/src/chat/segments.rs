//! The cloud segment log: which stretches of a group's history are known to be contiguous with
//! the server, so a page that was already verified is not fetched again.
//!
//! This mirrors the official client's `cloud_segment` store and its `SegmentManager`
//! (`docs/re/cache-system.md` section 3.2; names are from `compact-app-pc.*.js`):
//!
//! | here | original |
//! |---|---|
//! | [`CloudSegment::ranges`] | `cloudSegmentCheck`, merged by `mergeNewSegment` |
//! | [`CloudSegment::first_cloud_id`] | `cloudFirstSmsLocalId` |
//! | [`CloudSegment::has_more`] | `hasMore` (`false` = `0`: nothing older on the server) |
//! | [`CloudSegment::max_cloud_id`] | `maxCloudMsgId` |
//! | [`CloudSegment::last_recent_ms`] | `lastGetMaxRecentTs` |
//! | [`SegmentLog::check_scroll_top`] | `checkVerifyId` with `isScrollTop` |
//! | [`SegmentLog::covers`] | `isVerifiedSegment` for a span of cached messages |
//! | [`SegmentLog::reset_old`] | `processCtrlEvents` `reset_cloud_old` |
//!
//! Message ids are compared as numbers (`MessageIdComparator`); an id that is not a plain
//! integer is never recorded and never verified, so the server is asked as before.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{ConvId, MsgId, Timestamp};

/// `new_msgcache.max_conv`: conversations the log keeps (the least recently updated go first).
pub const MAX_SEGMENT_CONVERSATIONS: usize = 1000;

/// `cloud.preventCloudLoadPolling` (3e5): a scroll-top is not sent to the cloud when the newest
/// cloud id was learned less than this long ago and the cursor is newer than it.
pub const PREVENT_CLOUD_LOAD_POLLING_MS: i64 = 300_000;

/// A server message id as a number, `None` for anything else (local ids, system lines).
pub fn numeric_id(id: &MsgId) -> Option<u64> {
    id.as_str().parse().ok()
}

/// What the log says about a scroll-top request, `checkVerifyId`'s answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The wanted position is inside a verified range, or nothing older exists.
    pub verified: bool,
    /// The cloud must not be called for this request (`preventCloudLoad`).
    pub prevent_cloud: bool,
    /// The server has nothing older than the position (`hasMore == 0` and `id <= first`).
    pub nothing_older: bool,
}

/// One conversation's row of `cloud_segment`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSegment {
    /// Sorted, disjoint `[min, max]` message id ranges known to be contiguous with the server.
    pub ranges: Vec<(u64, u64)>,
    /// `false` once a page answered that nothing is older (`hasMore` 0).
    pub has_more: bool,
    /// The oldest message id the server has, known only once `has_more` is `false`.
    pub first_cloud_id: Option<u64>,
    /// The newest message id learned from the cloud.
    pub max_cloud_id: Option<u64>,
    /// When (ms) the newest id was learned (`lastGetMaxRecentTs`).
    pub last_recent_ms: i64,
    /// Last change, for the least-recently-updated eviction.
    pub touched_ms: i64,
}

impl Default for CloudSegment {
    fn default() -> Self {
        Self {
            ranges: Vec::new(),
            has_more: true,
            first_cloud_id: None,
            max_cloud_id: None,
            last_recent_ms: 0,
            touched_ms: 0,
        }
    }
}

/// `mergeNewSegment`: adds `[lo, hi]` to sorted disjoint `ranges`, joining every range it
/// overlaps or touches.
fn merge(ranges: &mut Vec<(u64, u64)>, lo: u64, hi: u64) {
    if lo >= hi {
        // The original ignores a range of one id (`greaterThanOrEqual(e[0], e[1])`).
        return;
    }
    let (mut lo, mut hi) = (lo, hi);
    let mut out = Vec::with_capacity(ranges.len() + 1);
    let mut placed = false;
    for &(a, b) in ranges.iter() {
        if b.saturating_add(1) < lo {
            out.push((a, b));
        } else if hi.saturating_add(1) < a {
            if !placed {
                out.push((lo, hi));
                placed = true;
            }
            out.push((a, b));
        } else {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    }
    if !placed {
        out.push((lo, hi));
    }
    *ranges = out;
}

/// The segments of every conversation that loaded history from the cloud.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentLog {
    convs: BTreeMap<ConvId, CloudSegment>,
}

impl FromIterator<(ConvId, CloudSegment)> for SegmentLog {
    fn from_iter<I: IntoIterator<Item = (ConvId, CloudSegment)>>(rows: I) -> Self {
        Self {
            convs: rows.into_iter().collect(),
        }
    }
}

impl SegmentLog {
    pub fn is_empty(&self) -> bool {
        self.convs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.convs.len()
    }

    pub fn get(&self, conv: &ConvId) -> Option<&CloudSegment> {
        self.convs.get(conv)
    }

    /// A cloud page arrived: `ids` are its server message ids, `before` the cursor it was
    /// requested with (`None` = the newest page), `has_more` the server's flag. The page is
    /// contiguous from its oldest id up to the cursor (or its newest id for the newest page).
    pub fn record_page(
        &mut self,
        conv: &ConvId,
        before: Option<u64>,
        ids: &[u64],
        has_more: bool,
        now: Timestamp,
    ) {
        let (Some(&lo), Some(&hi)) = (ids.iter().min(), ids.iter().max()) else {
            return;
        };
        let seg = self.convs.entry(conv.clone()).or_default();
        seg.touched_ms = now.millis();
        merge(&mut seg.ranges, lo, before.map_or(hi, |b| b.max(hi)));
        if before.is_none() {
            // `lastGetMaxRecentTs`: the newest id was just learned from the server.
            seg.max_cloud_id = Some(seg.max_cloud_id.map_or(hi, |m| m.max(hi)));
            seg.last_recent_ms = now.millis();
        }
        seg.has_more = has_more;
        if !has_more {
            seg.first_cloud_id = Some(seg.first_cloud_id.map_or(lo, |f| f.min(lo)));
        }
        self.evict();
    }

    /// A realtime message `id` arrived right after `prev_newest`, the newest id the window held.
    /// When that was the newest cloud id, the live stream continues the segment, so the range
    /// grows with it (the original keeps `maxCloudMsgId` current from polling the same way).
    pub fn extend_live(&mut self, conv: &ConvId, prev_newest: u64, id: u64, now: Timestamp) {
        let Some(seg) = self.convs.get_mut(conv) else {
            return;
        };
        if seg.max_cloud_id != Some(prev_newest) || id <= prev_newest {
            return;
        }
        merge(&mut seg.ranges, prev_newest, id);
        seg.max_cloud_id = Some(id);
        seg.touched_ms = now.millis();
    }

    /// `checkVerifyId` for a scroll-top request whose cursor is the oldest loaded id `id`.
    pub fn check_scroll_top(&self, conv: &ConvId, id: u64, now: Timestamp) -> Verdict {
        let Some(seg) = self.convs.get(conv) else {
            return Verdict::default();
        };
        // "load from polling": the cursor is newer than anything the cloud returned, and the
        // newest id was learned less than five minutes ago.
        let from_polling = seg.max_cloud_id.is_some_and(|max| id > max)
            && seg.last_recent_ms > 0
            && now.millis() - seg.last_recent_ms < PREVENT_CLOUD_LOAD_POLLING_MS;
        let nothing_older = !seg.has_more && seg.first_cloud_id.is_some_and(|first| id <= first);
        if nothing_older || from_polling {
            return Verdict {
                verified: true,
                prevent_cloud: true,
                nothing_older,
            };
        }
        // `checkVerifyId(e, ranges, {isScrollTop})`: `a < id <= b` for some range.
        let verified = seg.ranges.iter().any(|&(a, b)| a < id && id <= b);
        Verdict {
            verified,
            ..Verdict::default()
        }
    }

    /// Whether the span `lo..=hi` lies inside one verified range, so cached messages between
    /// them need no check against the cloud (`isVerifiedSegment`).
    pub fn covers(&self, conv: &ConvId, lo: u64, hi: u64) -> bool {
        self.convs
            .get(conv)
            .is_some_and(|s| s.ranges.iter().any(|&(a, b)| a <= lo && hi <= b))
    }

    /// `reset_cloud_old`: the server has older messages after all (`hasMore = 1`).
    pub fn reset_old(&mut self, conv: &ConvId) {
        if let Some(seg) = self.convs.get_mut(conv) {
            seg.has_more = true;
        }
    }

    /// The conversation's history was cleared: the segment goes (`removeCloudSegmentByConvId`).
    pub fn forget(&mut self, conv: &ConvId) {
        self.convs.remove(conv);
    }

    /// Puts the row of `conv` back to what it was.
    pub(crate) fn set(&mut self, conv: &ConvId, segment: Option<CloudSegment>) {
        match segment {
            Some(segment) => {
                self.convs.insert(conv.clone(), segment);
            }
            None => self.forget(conv),
        }
    }

    /// Keeps only the conversations `keep` accepts (a restored cache of unknown chats).
    pub fn retain(&mut self, mut keep: impl FnMut(&ConvId) -> bool) {
        self.convs.retain(|c, _| keep(c));
    }

    /// Adds the segments of `other` for conversations this log does not have.
    pub fn absorb(&mut self, other: SegmentLog) {
        for (conv, seg) in other.convs {
            self.convs.entry(conv).or_insert(seg);
        }
        self.evict();
    }

    fn evict(&mut self) {
        while self.convs.len() > MAX_SEGMENT_CONVERSATIONS {
            let Some(oldest) = self
                .convs
                .iter()
                .min_by_key(|(_, s)| s.touched_ms)
                .map(|(c, _)| c.clone())
            else {
                return;
            };
            self.convs.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv() -> ConvId {
        ConvId::new("g:1")
    }

    fn at(ms: i64) -> Timestamp {
        Timestamp(ms)
    }

    #[test]
    fn ranges_merge_like_merge_new_segment() {
        let mut r = Vec::new();
        merge(&mut r, 50, 60);
        merge(&mut r, 10, 20);
        assert_eq!(r, [(10, 20), (50, 60)]);
        merge(&mut r, 20, 50);
        assert_eq!(r, [(10, 60)], "touching ranges join");
        merge(&mut r, 5, 5);
        assert_eq!(r, [(10, 60)], "a single id is not a range");
        merge(&mut r, 100, 120);
        merge(&mut r, 55, 110);
        assert_eq!(r, [(10, 120)]);
    }

    #[test]
    fn newest_then_older_pages_verify_the_span_between() {
        let mut log = SegmentLog::default();
        log.record_page(&conv(), None, &[100, 90, 80], true, at(1_000));
        assert!(log.covers(&conv(), 80, 100));
        assert!(!log.covers(&conv(), 70, 100));
        // The older page was requested before 80, so it joins at 80.
        log.record_page(&conv(), Some(80), &[79, 60], true, at(2_000));
        assert!(log.covers(&conv(), 60, 100));
        let seg = log.get(&conv()).unwrap();
        assert_eq!(seg.ranges, [(60, 100)]);
        assert_eq!(seg.max_cloud_id, Some(100));
        assert_eq!(
            seg.last_recent_ms, 1_000,
            "only the newest page is 'recent'"
        );
    }

    #[test]
    fn scroll_top_inside_a_range_is_verified() {
        let mut log = SegmentLog::default();
        log.record_page(&conv(), None, &[100, 50], true, at(0));
        let v = log.check_scroll_top(&conv(), 70, at(10 * 60_000));
        assert!(v.verified && !v.prevent_cloud);
        let v = log.check_scroll_top(&conv(), 50, at(10 * 60_000));
        assert!(
            !v.verified,
            "the oldest id of a range is not inside it: a < id"
        );
        assert_eq!(
            log.check_scroll_top(&ConvId::new("g:2"), 70, at(0)),
            Verdict::default()
        );
    }

    #[test]
    fn nothing_older_stops_the_cloud() {
        let mut log = SegmentLog::default();
        log.record_page(&conv(), None, &[100, 10], false, at(0));
        let v = log.check_scroll_top(&conv(), 10, at(99 * 60_000));
        assert!(v.verified && v.prevent_cloud && v.nothing_older);
        assert!(
            !log.check_scroll_top(&conv(), 11, at(99 * 60_000))
                .nothing_older
        );
        // `reset_cloud_old`: the server has older messages again.
        log.reset_old(&conv());
        let v = log.check_scroll_top(&conv(), 10, at(99 * 60_000));
        assert!(!v.prevent_cloud && !v.nothing_older);
    }

    #[test]
    fn polling_rule_lasts_five_minutes() {
        let mut log = SegmentLog::default();
        log.record_page(&conv(), None, &[100, 90], true, at(1_000));
        // A cursor newer than the newest cloud id: it came from polling.
        let within = at(1_000 + PREVENT_CLOUD_LOAD_POLLING_MS - 1);
        let after = at(1_000 + PREVENT_CLOUD_LOAD_POLLING_MS);
        assert!(log.check_scroll_top(&conv(), 150, within).prevent_cloud);
        assert!(!log.check_scroll_top(&conv(), 150, after).prevent_cloud);
        // An id the cloud returned is not "from polling".
        assert!(!log.check_scroll_top(&conv(), 95, within).prevent_cloud);
    }

    #[test]
    fn live_messages_extend_only_a_tail_adjacent_segment() {
        let mut log = SegmentLog::default();
        log.record_page(&conv(), None, &[100, 90], true, at(0));
        log.extend_live(&conv(), 100, 105, at(5));
        assert!(log.covers(&conv(), 90, 105));
        // After a gap (the window's newest was not the newest cloud id) nothing is proven.
        log.extend_live(&conv(), 100, 120, at(6));
        assert!(!log.covers(&conv(), 90, 120));
    }

    #[test]
    fn the_log_is_bounded_and_serialises() {
        let mut log = SegmentLog::default();
        for i in 0..=MAX_SEGMENT_CONVERSATIONS {
            log.record_page(
                &ConvId::new(format!("g:{i}")),
                None,
                &[2, 1],
                true,
                at(i64::try_from(i).unwrap()),
            );
        }
        assert_eq!(log.len(), MAX_SEGMENT_CONVERSATIONS);
        assert!(log.get(&ConvId::new("g:0")).is_none(), "the oldest went");
        let json = serde_json::to_string(&log).unwrap();
        assert_eq!(serde_json::from_str::<SegmentLog>(&json).unwrap(), log);
    }
}
