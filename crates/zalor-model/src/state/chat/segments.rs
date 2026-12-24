//! The state's side of the cloud segment log ([`crate::segments`]): recording the pages the
//! cloud answered and the live messages that continue them.

use super::State;
use crate::domain::IncomingMessage;
use crate::ids::{ConvId, MsgId, Timestamp};
use crate::segments::numeric_id;

impl State {
    pub(in crate::state) fn cloud_page_loaded(
        &mut self,
        conv: &ConvId,
        before: Option<&MsgId>,
        ids: &[MsgId],
        has_more: bool,
        at: Timestamp,
    ) {
        self.clock = self.clock.max(at);
        let ids: Vec<u64> = ids.iter().filter_map(numeric_id).collect();
        // A cursor that is not a number cannot anchor the page to the older ranges.
        let before = match before {
            None => None,
            Some(b) => match numeric_id(b) {
                Some(b) => Some(b),
                None => return,
            },
        };
        self.segments.record_page(conv, before, &ids, has_more, at);
    }

    /// A live message continues the conversation's verified segment when the window's newest
    /// server message is the newest id the cloud gave.
    pub(in crate::state) fn extend_segment(&mut self, conv: &ConvId, message: &IncomingMessage) {
        self.clock = self.clock.max(message.ts);
        let Some(id) = numeric_id(&message.server_id) else {
            return;
        };
        let Some(prev) = self
            .windows
            .get(conv)
            .and_then(|w| w.newest_server_id())
            .and_then(numeric_id)
        else {
            return;
        };
        self.segments.extend_live(conv, prev, id, message.ts);
    }

    /// Whether a restored window's cached messages lie inside one verified range.
    pub(in crate::state) fn window_verified(&self, conv: &ConvId) -> bool {
        let Some(window) = self.windows.get(conv) else {
            return false;
        };
        let (Some(lo), Some(hi)) = (
            window.oldest_server_id().and_then(numeric_id),
            window.newest_server_id().and_then(numeric_id),
        ) else {
            return false;
        };
        self.segments.covers(conv, lo, hi)
    }
}
