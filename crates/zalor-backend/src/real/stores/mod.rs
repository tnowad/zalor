//! What one account keeps on disk between runs.

pub(super) mod call_note_store;
pub(super) mod draft_store;
pub(super) mod list_store;
pub(super) mod outbox_store;
pub(super) mod recent_store;
pub(super) mod synced_search;
pub(super) mod versions_live;
pub(super) mod versions_store;
pub(super) mod writing_store;

use super::{Live, map};
