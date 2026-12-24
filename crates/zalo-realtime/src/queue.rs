//! Queue cursors (`lastId` per `"<cmd>_<subCmd>"` queue) and the pull request.
//!
//! After AUTHEN the official client pulls every queue the server listed in
//! the AUTHEN `data` (`qCmds`, `ctrl_qCmds`; `bk_cmds` names a subset) with
//! `{first, reqId, lastId, preIds}`, sent on the queue's own `(cmd, subCmd)`
//! (capture web-1 §2.4, §3.6). Cursors come back in `queueStatus` on pull
//! answers and on pushes; [`QueueStore`] keeps those the consumer committed
//! ([`crate::Checkpoint`]) between connections (and, with a persistent
//! implementation, between runs).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use zalo_proto::ws::QueueId;

/// Where queue cursors live. Implementations must be cheap: they are called
/// from the connection task and from whoever commits a checkpoint.
pub trait QueueStore: Send + Sync + 'static {
    /// The last `lastId` seen for `queue`, if any.
    fn last_id(&self, queue: QueueId) -> Option<String>;
    /// Remember `lastId` for `queue` (from `queueStatus`, once committed).
    fn set_last_id(&self, queue: QueueId, last_id: &str);
}

/// In-memory [`QueueStore`] (the default): cursors survive reconnects but
/// not the process.
#[derive(Default)]
pub struct MemoryQueueStore(Mutex<HashMap<QueueId, String>>);

impl std::fmt::Debug for MemoryQueueStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoryQueueStore(..)")
    }
}

impl MemoryQueueStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// All cursors, sorted by queue.
    pub fn snapshot(&self) -> Vec<(QueueId, String)> {
        let mut v: Vec<_> = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        v.sort();
        v
    }
}

impl QueueStore for MemoryQueueStore {
    fn last_id(&self, queue: QueueId) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&queue)
            .cloned()
    }

    fn set_last_id(&self, queue: QueueId, last_id: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(queue, last_id.to_owned());
    }
}

/// `lastId`: a decimal string once a cursor is known; the integer 0 before
/// (518, which never returns a cursor, was sent as an integer in the capture).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum LastId {
    Cursor(String),
    None(i64),
}

zalo_redact::redacted_debug!(
    enum LastId {
        Cursor,
        None,
    }
);

/// Pull request body, in the captured key order.
#[derive(Serialize)]
pub(crate) struct PullBody<'a> {
    /// `true` on the first pull of the queue on this connection, `false` on
    /// follow-ups while the answer says `more` [I: the value was redacted].
    pub first: bool,
    #[serde(rename = "reqId")]
    pub req_id: &'a str,
    #[serde(rename = "lastId")]
    pub last_id: LastId,
    /// Always empty in the capture.
    #[serde(rename = "preIds")]
    pub pre_ids: [(); 0],
}

zalo_redact::redacted_debug!(struct PullBody<'a> { first });

impl LastId {
    pub(crate) fn from_store(v: Option<String>) -> Self {
        v.map_or(Self::None(0), Self::Cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_body_shape() {
        let b = PullBody {
            first: true,
            req_id: "r1",
            last_id: LastId::from_store(Some("123".into())),
            pre_ids: [],
        };
        assert_eq!(
            serde_json::to_string(&b).unwrap(),
            r#"{"first":true,"reqId":"r1","lastId":"123","preIds":[]}"#
        );
        let b = PullBody {
            first: false,
            req_id: "r2",
            last_id: LastId::from_store(None),
            pre_ids: [],
        };
        assert_eq!(
            serde_json::to_string(&b).unwrap(),
            r#"{"first":false,"reqId":"r2","lastId":0,"preIds":[]}"#
        );
    }

    #[test]
    fn memory_store() {
        let s = MemoryQueueStore::new();
        let q = QueueId::new(510, 1);
        assert_eq!(s.last_id(q), None);
        s.set_last_id(q, "9");
        s.set_last_id(QueueId::new(511, 0), "1");
        assert_eq!(s.last_id(q).as_deref(), Some("9"));
        assert_eq!(s.snapshot().len(), 2);
    }
}
