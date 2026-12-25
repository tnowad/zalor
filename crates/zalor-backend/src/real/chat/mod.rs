//! The chat list and what happens in a conversation.

pub(super) mod actions;
pub(super) mod chat_list;
pub(super) mod cloud_segments;
pub(super) mod conv_notices;
mod forward_e2ee;
pub(in crate::real) mod gallery;
pub(super) mod history;
pub(super) mod local_history;
pub(super) mod name_queue;
pub(super) mod remote_delete;
pub(super) mod row_sync;
pub(super) mod social;
pub(super) mod translate;
pub(super) mod vanish;
pub(super) mod voice_text;

use super::{Live, blocking, e2ee, group_invite, map, synced_search};
