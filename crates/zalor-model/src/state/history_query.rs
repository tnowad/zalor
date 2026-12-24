//! Questions about the history on this device that the loaded window cannot answer: every match
//! of a search in a chat, where a message or a day is, and where a group's history has holes.

use super::{HISTORY_PAGE, State};
use crate::Command;
use crate::ids::{ConvId, MsgId, Timestamp};
use crate::search_filter::Filter;
use crate::segments::numeric_id;

/// What a jump into the history looks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryTarget {
    /// This message.
    Message(MsgId),
    /// The first message sent at or after this time.
    Since(Timestamp),
}

/// The stored matches of the latest search in a chat.
#[derive(Clone, Debug)]
struct Search {
    conv: ConvId,
    query: String,
    filter: Filter,
    /// Oldest first; `None` until the answer is there.
    hits: Option<Vec<(MsgId, Timestamp)>>,
}

/// The answer to the latest jump.
#[derive(Clone, Debug)]
struct Located {
    conv: ConvId,
    target: HistoryTarget,
    found: Option<MsgId>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct HistoryQueries {
    search: Option<Search>,
    located: Option<Located>,
    /// Grows with every answer.
    rev: u64,
    /// The hole whose messages were asked for, until the page is there.
    gap_asked: Option<(ConvId, MsgId)>,
    /// The holes the server had nothing for.
    closed: std::collections::HashSet<(ConvId, MsgId)>,
}

impl State {
    /// Searches the whole stored history of `conv`; the answer is in [`Self::history_hits`].
    pub fn request_history_search(
        &mut self,
        conv: &ConvId,
        query: &str,
        filter: &Filter,
    ) -> Command {
        self.history_queries.search = Some(Search {
            conv: conv.clone(),
            query: query.to_owned(),
            filter: filter.clone(),
            hits: None,
        });
        Command::SearchHistory {
            conv: conv.clone(),
            query: query.to_owned(),
            filter: filter.clone(),
        }
    }

    /// The stored messages that match, oldest first. Empty until the answer for exactly this
    /// search is there.
    pub fn history_hits(
        &self,
        conv: &ConvId,
        query: &str,
        filter: &Filter,
    ) -> &[(MsgId, Timestamp)] {
        self.history_queries
            .search
            .as_ref()
            .filter(|s| s.conv == *conv && s.query == query && s.filter == *filter)
            .and_then(|s| s.hits.as_deref())
            .unwrap_or_default()
    }

    /// Changes when an answer about the stored history arrives.
    pub fn history_answers(&self) -> u64 {
        self.history_queries.rev
    }

    pub(super) fn history_searched(
        &mut self,
        conv: &ConvId,
        query: &str,
        filter: &Filter,
        hits: Vec<(MsgId, Timestamp)>,
    ) {
        if let Some(search) = self
            .history_queries
            .search
            .as_mut()
            .filter(|s| s.conv == *conv && s.query == query && s.filter == *filter)
        {
            search.hits = Some(hits);
            self.history_queries.rev += 1;
        }
    }

    /// Asks for everything from `target` up to the oldest loaded message, from the history on
    /// this device. `None` while a request is in flight, or when the message is loaded.
    pub fn request_history_at(&mut self, conv: &ConvId, target: HistoryTarget) -> Option<Command> {
        let window = self.windows.get_mut(conv)?;
        let loaded = matches!(&target, HistoryTarget::Message(id)
            if window.uid_for_server(id).is_some());
        if window.loading_older || loaded {
            return None;
        }
        window.loading_older = true;
        let before = window.oldest_server_id().cloned();
        self.history_queries.located = None;
        Some(Command::LoadHistoryUntil {
            conv: conv.clone(),
            target,
            before,
        })
    }

    /// The answer about `target`: `Some(None)` when this device does not have it.
    pub fn history_located(&self, conv: &ConvId, target: &HistoryTarget) -> Option<Option<&MsgId>> {
        self.history_queries
            .located
            .as_ref()
            .filter(|l| l.conv == *conv && l.target == *target)
            .map(|l| l.found.as_ref())
    }

    pub(super) fn history_was_located(
        &mut self,
        conv: ConvId,
        target: HistoryTarget,
        found: Option<MsgId>,
    ) {
        if let Some(window) = self.windows.get_mut(&conv) {
            window.loading_older = false;
        }
        self.history_queries.located = Some(Located {
            conv,
            target,
            found,
        });
        self.history_queries.rev += 1;
    }

    /// The verified stretches of `conv`: [`Self::history_gaps`] changes only with these and the
    /// window.
    pub fn verified_ranges(&self, conv: &ConvId) -> &[(u64, u64)] {
        self.segments
            .get(conv)
            .map_or(&[], |segment| segment.ranges.as_slice())
    }

    /// The messages of a group (by row id) before which some may be missing: the server's
    /// verified stretches ([`crate::segments::SegmentLog`]) start there, after the message in
    /// front of them.
    pub fn history_gaps(&self, conv: &ConvId) -> Vec<(u64, MsgId)> {
        let (Some(segment), Some(window)) = (self.segments.get(conv), self.windows.get(conv))
        else {
            return Vec::new();
        };
        let mut gaps = Vec::new();
        let mut last = None;
        for message in window.iter() {
            let Some((server, id)) = message
                .server_id
                .as_ref()
                .and_then(|s| Some((s, numeric_id(s)?)))
            else {
                continue;
            };
            if let Some(last) = last
                && segment
                    .ranges
                    .iter()
                    .any(|&(low, _)| last < low && low <= id)
            {
                gaps.push((message.uid, server.clone()));
            }
            last = Some(id);
        }
        gaps
    }

    /// Whether the server answered that it has nothing before `msg` to fill the hole with.
    pub fn gap_closed(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.history_queries
            .closed
            .contains(&(conv.clone(), msg.clone()))
    }

    /// How many holes turned out to have nothing.
    pub fn gaps_closed(&self) -> u64 {
        self.history_queries.closed.len() as u64
    }

    /// The server's page before `before` is empty.
    pub(super) fn history_empty_before(&mut self, conv: &ConvId, before: &MsgId) {
        let asked = (conv.clone(), before.clone());
        if self.history_queries.gap_asked.as_ref() == Some(&asked) {
            self.history_queries.closed.insert(asked);
        }
    }

    /// An answer for `conv` arrived: whether it was for a hole, which says nothing about what
    /// is older than everything loaded.
    pub(super) fn take_gap_answer(&mut self, conv: &ConvId) -> bool {
        self.history_queries
            .gap_asked
            .take_if(|(c, _)| c == conv)
            .is_some()
    }

    /// Asks the server for the page before `msg`, to fill a hole there.
    pub fn request_gap(&mut self, conv: &ConvId, msg: &MsgId) -> Option<Command> {
        if self.gap_closed(conv, msg) {
            return None;
        }
        let window = self.windows.get_mut(conv)?;
        if window.loading_older {
            return None;
        }
        window.loading_older = true;
        self.history_queries.gap_asked = Some((conv.clone(), msg.clone()));
        Some(Command::LoadHistory {
            conv: conv.clone(),
            before: Some(msg.clone()),
            limit: HISTORY_PAGE,
        })
    }
}
