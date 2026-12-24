//! System lines that are not group events: who may share from a conversation
//! (`conv_settings` control `update_block_sharing`, PC `BlockSharingEventMessage`), and the
//! members an admin still has to approve after "Add members" (PC `_addMesssagePendingInfo`).

use std::sync::Arc;

use serde_json::{Map, Value};
use zalo_client::api::block_sharing::GetBlockSharingConvers;
use zalo_client::http::Transport;
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    ClientEvent, ConvId, MessageBody, MsgId, Reactions, SharingEvent, Timestamp, UserId,
};
use zalor_ui::system_line::phrase;

use super::{Live, map};

/// `errorData` codes of an invite that waits for an admin (`GROUP_MEMBER_ERROR`): newly asked,
/// and already on the list.
const WAITING_APPROVAL: &str = "240";
const EXISTED_WAITING_APPROVAL: &str = "252";
/// Names spelled out before "and N others".
const NAMED: usize = 3;

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn flag(v: &Value, key: &str) -> bool {
    matches!(text(v, key).as_str(), "1" | "true") || v.get(key) == Some(&Value::Bool(true))
}

/// "You don't allow sharing from this conversation" and its three siblings. `enabled`: blocking
/// is on (`isEnabled`, PC `STR_BSHA_MSGINFO_ON_*`).
fn block_sharing_line(actor: Option<&str>, enabled: bool) -> String {
    match (enabled, actor) {
        (true, None) => phrase("notice.sharing_on_self", &[]),
        (false, None) => phrase("notice.sharing_off_self", &[]),
        (true, Some(name)) => phrase("notice.sharing_on_peer", &[("name", name)]),
        (false, Some(name)) => phrase("notice.sharing_off_peer", &[("name", name)]),
    }
}

/// The line for the members waiting for approval (`listed`: they were on the list already).
/// `names` is not empty.
fn pending_line(names: &[String], listed: bool) -> String {
    let shown = names
        .iter()
        .take(NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let others = names.len().saturating_sub(NAMED);
    let key = match (listed, others, names.len()) {
        (false, 0, 1) => "notice.join_pending_one",
        (false, 0, _) => "notice.join_pending_many",
        (false, ..) => "notice.join_pending_more",
        (true, 0, 1) => "notice.join_listed_one",
        (true, 0, _) => "notice.join_listed_many",
        (true, ..) => "notice.join_listed_more",
    };
    phrase(key, &[("names", &shown), ("n", &others.to_string())])
}

fn emit_line<T: Transport + 'static>(
    live: &Live<T>,
    conv: ConvId,
    id: &str,
    sender: &str,
    ts: Timestamp,
    text: String,
) {
    live.emit(ClientEvent::MessageReceived {
        conv,
        message: zalor_model::IncomingMessage {
            server_id: MsgId::new(format!("ev:{id}")),
            local_id: None,
            sender: UserId::new(sender),
            ts,
            body: MessageBody::Notice(text),
            reactions: Reactions::default(),
        },
    });
}

/// A `conv_settings` control with `act` `update_block_sharing`:
/// `{threadId, isGroup, isEnabled, fromId, isMsgInfo}`.
pub(in crate::real) fn block_sharing<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    c: &ControlEvent,
) {
    let thread = text(&c.data, "threadId");
    if thread.is_empty() {
        return;
    }
    let kind = if flag(&c.data, "isGroup") {
        ThreadKind::Group
    } else {
        ThreadKind::User
    };
    let conv = map::conv_id(kind, &thread);
    // The setting changes whether or not a line is shown for it.
    live.emit(ClientEvent::Sharing(SharingEvent::Changed {
        conv: conv.clone(),
        blocked: flag(&c.data, "isEnabled"),
    }));
    if text(&c.data, "isMsgInfo") == "0" {
        return;
    }
    let from = text(&c.data, "fromId");
    let actor = if from.is_empty() { thread } else { from };
    let name = (actor != live.uid).then(|| {
        live.names()
            .user(&actor)
            .map_or_else(|| phrase("event.someone", &[]), str::to_owned)
    });
    let ts = c.ts.map_or_else(map::now, Timestamp);
    let shown = block_sharing_line(name.as_deref(), flag(&c.data, "isEnabled"));
    let id = format!("sharing-{}", ts.millis());
    emit_line(live, conv, &id, &actor, ts, shown);
}

/// After "Add members": one line for those now waiting for approval, one for those who already
/// were. `errors` is the invite's `errorData` (`{code: [uid]}`).
pub(in crate::real) fn pending_members<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    errors: &Map<String, Value>,
) {
    for (code, listed) in [(WAITING_APPROVAL, false), (EXISTED_WAITING_APPROVAL, true)] {
        let uids = errors.get(code).and_then(Value::as_array);
        let names: Vec<String> = uids
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|uid| {
                live.names()
                    .user(uid)
                    .map_or_else(|| phrase("event.someone", &[]), str::to_owned)
            })
            .collect();
        if names.is_empty() {
            continue;
        }
        let ts = map::now();
        emit_line(
            live,
            conv.clone(),
            &format!("pending-{code}-{}", ts.millis()),
            &live.uid,
            ts,
            pending_line(&names, listed),
        );
    }
}

/// Reads the conversations that have block sharing on.
pub(in crate::real) async fn load_block_sharing<T: Transport + 'static>(live: &Live<T>) {
    match live
        .api
        .call_api(&GetBlockSharingConvers, &live.codec)
        .await
    {
        Ok(list) => {
            let list = list
                .convers
                .iter()
                .map(|c| {
                    let kind = if c.is_group {
                        ThreadKind::Group
                    } else {
                        ThreadKind::User
                    };
                    map::conv_id(kind, c.dest_id.as_str())
                })
                .collect();
            live.emit(ClientEvent::Sharing(SharingEvent::Loaded(list)));
        }
        Err(e) => {
            log::warn!("cannot read where block sharing is on: {e}");
            live.emit(ClientEvent::Sharing(SharingEvent::Failed));
        }
    }
}

#[cfg(test)]
mod tests {
    use zalor_ui::i18n::{Lang, with_lang};

    use super::*;

    #[test]
    fn lines_name_who_and_count_the_rest() {
        let names: Vec<String> = ["An", "Bình", "Chi", "Dũng", "Em"]
            .map(str::to_owned)
            .into();
        with_lang(Lang::En, || {
            assert!(pending_line(&names[..1], false).starts_with("An needs"));
            assert!(pending_line(&names[..2], false).starts_with("An, Bình need "));
            assert!(pending_line(&names, false).starts_with("An, Bình, Chi and 2 others"));
            assert!(pending_line(&names[..1], true).contains("already"));
            assert!(block_sharing_line(None, true).starts_with("You don't allow"));
            assert!(block_sharing_line(Some("An"), false).starts_with("An allowed"));
        });
        for lang in [Lang::En, Lang::Vi] {
            with_lang(lang, || {
                for n in [1, 2, 5] {
                    for listed in [false, true] {
                        assert!(!pending_line(&names[..n], listed).starts_with("notice."));
                    }
                }
            });
        }
    }
}
