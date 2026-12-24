//! What this device already holds of a chat, read without a session: for the chat export, in
//! the app and in `zalor export`. Blocking; nothing here connects.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zalo_client::api::GroupMsg;
use zalo_client::sync2::{HistoryStore, to_group_msg};
use zalor_model::{ConvId, IncomingMessage};
use zalor_ui::export_ui::LocalData;

use super::{download_index, files, map};

/// The messages of `conv` in the history synced from the phone, oldest first. Disappearing
/// messages are left out: a copy would outlive them.
pub fn synced_messages(data_dir: &Path, uid: &str, conv: &ConvId) -> Vec<IncomingMessage> {
    let Some((thread, id)) = map::parse_conv(conv) else {
        return Vec::new();
    };
    if !zalo_client::session::is_account_id(uid) {
        return Vec::new();
    }
    let store = HistoryStore::open(HistoryStore::dir_in(data_dir, uid));
    let stored = match store.load(thread == zalo_realtime::ThreadKind::Group, id) {
        Ok(Some(stored)) => stored,
        Ok(None) => return Vec::new(),
        Err(e) => {
            log::warn!("cannot read the synced history of a conversation: {e}");
            return Vec::new();
        }
    };
    let synced = stored.to_synced();
    let mut messages: Vec<IncomingMessage> = stored
        .messages
        .iter()
        .filter(|m| m.ttl_ms() == 0)
        .map(|m| map::incoming(&to_group_msg(&synced, m, uid), uid))
        .collect();
    messages.sort_by_key(|m| m.ts);
    messages
}

/// A message of a group's cloud history as the app shows it.
pub fn from_group_msg(message: &GroupMsg, self_uid: &str) -> IncomingMessage {
    map::incoming(message, self_uid)
}

/// The file on this device that holds what is at `url`: a download, else a cached picture.
pub fn local_file(data_dir: &Path, uid: &str, url: &str) -> Option<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    download_index::load(data_dir, uid)
        .lookup(url, now)
        .or_else(|| files::media::cached_picture_path(url))
}

/// The two above, for the app's export dialog.
pub fn local_data() -> LocalData {
    LocalData {
        history: |uid, conv| {
            zalo_client::session::data_dir()
                .map(|dir| synced_messages(&dir, uid, conv))
                .unwrap_or_default()
        },
        file: |uid, url| {
            let dir = zalo_client::session::data_dir().ok()?;
            local_file(&dir, uid, url)
        },
        temp: || {
            zalo_client::session::data_dir()
                .ok()
                .map(|dir| dir.join("export-tmp"))
        },
    }
}
