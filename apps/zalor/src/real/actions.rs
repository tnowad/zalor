//! Forward, delete for me and add member for [`super::RealBackend`] (`docs/re/message-actions.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Forward` | `{file}/api/message/mforward` for 1-1 targets and `{file}/api/group/mforward` for groups, then the note as a text message to each |
//! | `DeleteMessage` | `{chat}/api/message/delete` / `{group}/api/group/deletemsg` with `onlyMe` |
//! | `AddMembers` | `{group}/api/group/invite/v2` |
//!
//! All three are unverified calls (not captured on the wire). Forwarding and deleting need the
//! wire details of the message (`cliMsgId`, `msgType`, content), which come from
//! [`super::known::KnownMessages`].

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::message_actions::{
    DeleteGroupMessage, DeleteTarget, DeleteUserMessage, ForwardGroups, ForwardItem, ForwardTarget,
    ForwardUsers, InviteMembers, forward_item,
};
use zalo_client::api::unverified::SendText;
use zalo_client::api::{GroupMsg, SendGroupText};
use zalo_realtime::ThreadKind;
use zalor_model::{ClientEvent, Command, ConvId, MsgId, UserId};

use super::{Live, map};

/// Starts the task for a message action command.
pub fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: Command) {
    match command {
        Command::Forward {
            conv,
            msg,
            targets,
            note,
        } => {
            tokio::spawn(forward(live, conv, msg, targets, note));
        }
        Command::DeleteMessage { conv, msg, only_me } => {
            tokio::spawn(delete(live, conv, msg, only_me));
        }
        Command::AddMembers { conv, users } => {
            tokio::spawn(add_members(live, conv, users));
        }
        _ => {}
    }
}

/// The answer to a message action command while signed out.
pub fn signed_out(command: Command) -> ClientEvent {
    let reason = "Not signed in.".to_owned();
    match command {
        Command::Forward { targets, .. } => ClientEvent::Forwarded {
            sent: Vec::new(),
            failed: targets.into_iter().map(|t| (t, reason.clone())).collect(),
        },
        Command::DeleteMessage { conv, msg, .. } => ClientEvent::DeleteFailed { conv, msg, reason },
        _ => ClientEvent::Error { message: reason },
    }
}

/// The ids of `targets` of one kind, in order.
fn ids_of(targets: &[ConvId], kind: ThreadKind) -> Vec<(ConvId, String)> {
    targets
        .iter()
        .filter_map(|t| {
            let (k, id) = map::parse_conv(t)?;
            (k == kind).then(|| (t.clone(), id.to_owned()))
        })
        .collect()
}

/// The forward of `m`, or why it cannot be forwarded.
fn item_of(m: &GroupMsg) -> Result<ForwardItem, String> {
    forward_item(m).ok_or_else(|| {
        format!(
            "messages of this kind ({}) cannot be forwarded yet",
            m.msg_type
        )
    })
}

async fn forward<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    msg: MsgId,
    targets: Vec<ConvId>,
    note: Option<String>,
) {
    let source = live
        .known()
        .get(&conv, msg.as_str())
        .cloned()
        .ok_or_else(|| {
            "the message's details are not loaded; reload the conversation and try again".to_owned()
        });
    let item = source.as_ref().map_err(Clone::clone).and_then(item_of);
    let item = match item {
        Ok(item) => item,
        Err(reason) => {
            live.emit(ClientEvent::Forwarded {
                sent: Vec::new(),
                failed: targets.into_iter().map(|t| (t, reason.clone())).collect(),
            });
            return;
        }
    };
    let source = source.unwrap_or_default();
    // A text is sent again, encrypted, into E2EE chats (PC's E2EE forward calls are not mapped:
    // `docs/re/message-actions.md`); other kinds are refused there. An attachment of an E2EE
    // chat carries its key in its URL, so it does not leave for plain chats either.
    let text = (source.msg_type == "webchat")
        .then(|| source.content.as_str().map(str::to_owned))
        .flatten();
    let keyed = text.is_none()
        && source
            .content
            .to_string()
            .contains(zalo_e2ee::media::KEY_PARAM);
    let mut sent = Vec::new();
    let mut failed = Vec::new();
    let (e2ee_targets, targets): (Vec<ConvId>, Vec<ConvId>) = targets
        .into_iter()
        .partition(|t| super::e2ee::is_e2ee_chat(&live, t));
    for target in e2ee_targets {
        let Some(text) = &text else {
            failed.push((target, E2EE_ONLY_TEXT.to_owned()));
            continue;
        };
        match super::e2ee::send_text_to(&live, &target, text).await {
            Ok(_) => sent.push((target, String::new())),
            Err(reason) => failed.push((target, reason)),
        }
    }
    let targets = if keyed {
        failed.extend(targets.into_iter().map(|t| (t, E2EE_ATTACHMENT.to_owned())));
        Vec::new()
    } else {
        targets
    };
    let base = map::now().millis();
    for kind in [ThreadKind::User, ThreadKind::Group] {
        let group: Vec<(ConvId, String)> = ids_of(&targets, kind);
        if group.is_empty() {
            continue;
        }
        let ids: Vec<String> = group.iter().map(|(_, id)| id.clone()).collect();
        let list = ForwardTarget::many(&ids, base);
        let result = match kind {
            ThreadKind::User => {
                let call = ForwardUsers {
                    item: item.clone(),
                    targets: list,
                };
                live.api.call_api_raw(&call, &live.codec).await.map(drop)
            }
            ThreadKind::Group => {
                let call = ForwardGroups {
                    item: item.clone(),
                    targets: list,
                };
                live.api.call_api_raw(&call, &live.codec).await.map(drop)
            }
        };
        match result {
            Ok(()) => sent.extend(group),
            Err(e) => {
                log::warn!("forward failed: {e}");
                failed.extend(group.into_iter().map(|(c, _)| (c, e.to_string())));
            }
        }
    }
    if let Some(note) = note {
        for (conv, _) in &sent {
            send_note(&live, conv, &note).await;
        }
    }
    live.emit(ClientEvent::Forwarded {
        sent: sent.into_iter().map(|(c, _)| c).collect(),
        failed,
    });
}

/// Why a forward into an E2EE chat was refused.
const E2EE_ONLY_TEXT: &str = "only texts can be forwarded into an end-to-end encrypted chat";
/// Why a forward of an E2EE chat's attachment to a plain chat was refused.
const E2EE_ATTACHMENT: &str =
    "attachments of an end-to-end encrypted chat cannot be forwarded to other chats";

/// The note that goes with a forward: a text to the same conversation (encrypted in an E2EE
/// chat).
async fn send_note<T: Transport + 'static>(live: &Live<T>, conv: &ConvId, note: &str) {
    if super::e2ee::is_e2ee_chat(live, conv) {
        if let Err(e) = super::e2ee::send_text_to(live, conv, note).await {
            log::warn!("the note of a forward to {conv} failed: {e}");
        }
        return;
    }
    let result = match map::parse_conv(conv) {
        Some((ThreadKind::Group, group)) => live
            .api
            .call_api(
                &SendGroupText::new(group.to_owned(), note.to_owned()),
                &live.codec,
            )
            .await
            .map(drop),
        Some((ThreadKind::User, peer)) => live
            .api
            .call_api(
                &SendText::new(peer.to_owned(), note.to_owned()),
                &live.codec,
            )
            .await
            .map(drop),
        None => return,
    };
    if let Err(e) = result {
        log::warn!("the note of a forward to {conv} failed: {e}");
    }
}

async fn delete<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    msg: MsgId,
    only_me: bool,
) {
    let fail = |reason: String| ClientEvent::DeleteFailed {
        conv: conv.clone(),
        msg: msg.clone(),
        reason,
    };
    let Some((thread, id)) = map::parse_conv(&conv) else {
        live.emit(fail("unknown conversation".into()));
        return;
    };
    let Some(m) = live.known().get(&conv, msg.as_str()).cloned() else {
        live.emit(fail(
            "the message's details are not loaded; reload the conversation and try again".into(),
        ));
        return;
    };
    let owner = match m.uid_from.as_str() {
        "" | "0" => live.uid.clone(),
        other => other.to_owned(),
    };
    let target = DeleteTarget {
        cli_msg_id: m.cli_msg_id.to_string(),
        global_msg_id: m.msg_id.to_string(),
        owner_id: owner,
        dest_id: id.to_owned(),
    };
    let result = match thread {
        ThreadKind::Group => {
            let call = DeleteGroupMessage::new(id, vec![target], only_me);
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
        ThreadKind::User => {
            let call = DeleteUserMessage::new(id, vec![target], only_me);
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
    };
    match result {
        Ok(()) => live.emit(ClientEvent::MessageDeleted { conv, msg }),
        Err(e) => live.emit(fail(format!("Could not delete the message: {e}"))),
    }
}

async fn add_members<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, users: Vec<UserId>) {
    let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
        live.emit(ClientEvent::Error {
            message: "Members can only be added to a group.".into(),
        });
        return;
    };
    let call = InviteMembers {
        grid: group.to_owned(),
        members: users.iter().map(|u| u.as_str().to_owned()).collect(),
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(result) => {
            let refused_ids: Vec<&str> = result
                .error_data
                .values()
                .filter_map(serde_json::Value::as_array)
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .collect();
            let added = users
                .iter()
                .filter(|u| !refused_ids.contains(&u.as_str()))
                .cloned()
                .collect();
            live.emit(ClientEvent::MembersAdded {
                conv,
                added,
                refused: result.refused(),
            });
        }
        Err(e) => live.emit(ClientEvent::Error {
            message: format!("Could not add the members: {e}"),
        }),
    }
}
