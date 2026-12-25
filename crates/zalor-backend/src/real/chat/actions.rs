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
//! [`super::social::KnownMessages`].

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::e2ee::{E2eeAction, e2ee_action};
use zalo_client::api::message_actions::{
    DeleteGroupMessage, DeleteTarget, DeleteUserMessage, ForwardGroups, ForwardItem, ForwardTarget,
    ForwardUsers, InviteMembers, MultiUndoGroup, MultiUndoUser, RecallTarget, forward_item,
};
use zalo_client::api::unverified::{GroupUndo, SendText, Undo};
use zalo_client::api::{GroupMsg, SendGroupText};
use zalo_realtime::ThreadKind;
use zalor_model::group_invite::Refusal;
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
            drop_caption,
        } => {
            tokio::spawn(forward(live, conv, msg, targets, note, drop_caption));
        }
        Command::ForwardMany {
            conv,
            msgs,
            targets,
            note,
            drop_caption,
        } => {
            tokio::spawn(forward_many(live, conv, msgs, targets, note, drop_caption));
        }
        Command::Recall { conv, msgs } => {
            tokio::spawn(recall(live, conv, msgs));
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
    let reason = zalor_ui::i18n::t("err.signed_out").to_owned();
    match command {
        Command::Forward { targets, .. } => ClientEvent::Forwarded {
            sent: Vec::new(),
            failed: targets.into_iter().map(|t| (t, reason.clone())).collect(),
        },
        Command::ForwardMany { targets, .. } => ClientEvent::Forwarded {
            sent: Vec::new(),
            failed: targets.into_iter().map(|t| (t, reason.clone())).collect(),
        },
        Command::Recall { conv, .. } => ClientEvent::RecallFailed {
            conv,
            code: None,
            reason,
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
/// Whether [`forward_one`] could send this message on.
pub(super) fn forwardable(m: &GroupMsg) -> Option<()> {
    item_of(m).ok().map(drop)
}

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
    drop_caption: bool,
) {
    let noted = note.is_some();
    let (sent, failed) = forward_one(&live, &conv, &msg, targets, drop_caption, noted).await;
    if let Some(note) = note {
        for c in &sent {
            send_note(&live, c, &note).await;
        }
    }
    live.emit(ClientEvent::Forwarded { sent, failed });
}

/// `ForwardMany`: each message in turn (oldest first) to all targets, then the note once to
/// every conversation that got something. A target counts as sent when at least one message
/// reached it.
async fn forward_many<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    msgs: Vec<MsgId>,
    targets: Vec<ConvId>,
    note: Option<String>,
    drop_caption: bool,
) {
    let noted = note.is_some();
    let (sent, failed) = forward_each(&live, &conv, &msgs, &targets, drop_caption, noted).await;
    if let Some(note) = note {
        for c in &sent {
            send_note(&live, c, &note).await;
        }
    }
    live.emit(ClientEvent::Forwarded { sent, failed });
}

/// Each of `msgs` to all of `targets`: who got something, and who got nothing.
pub(super) async fn forward_each<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    msgs: &[MsgId],
    targets: &[ConvId],
    drop_caption: bool,
    noted: bool,
) -> (Vec<ConvId>, Vec<(ConvId, String)>) {
    let mut sent: Vec<ConvId> = Vec::new();
    let mut failed: Vec<(ConvId, String)> = Vec::new();
    for msg in msgs {
        let (ok, bad) = forward_one(live, conv, msg, targets.to_vec(), drop_caption, noted).await;
        for c in ok {
            if !sent.contains(&c) {
                sent.push(c);
            }
        }
        for (c, reason) in bad {
            if !failed.iter().any(|(f, _)| *f == c) {
                failed.push((c, reason));
            }
        }
    }
    failed.retain(|(c, _)| !sent.contains(c));
    (sent, failed)
}

/// One message to `targets`: where it arrived and where it did not. `noted`: a note follows.
#[expect(
    clippy::too_many_lines,
    reason = "one message to its targets, kind by kind"
)]
async fn forward_one<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    msg: &MsgId,
    targets: Vec<ConvId>,
    drop_caption: bool,
    noted: bool,
) -> (Vec<ConvId>, Vec<(ConvId, String)>) {
    let source = live
        .known()
        .get(conv, msg.as_str())
        .cloned()
        .ok_or_else(|| {
            "the message's details are not loaded; reload the conversation and try again".to_owned()
        });
    let item = source.as_ref().map_err(Clone::clone).and_then(item_of);
    let item = match item {
        Ok(item) if drop_caption => item.without_caption(),
        Ok(item) => item,
        Err(reason) => {
            return (
                Vec::new(),
                targets.into_iter().map(|t| (t, reason.clone())).collect(),
            );
        }
    };
    let source = source.unwrap_or_default();
    // Into E2EE chats a message is sent again, encrypted (`forward_e2ee`). An attachment of an
    // E2EE chat carries its key in its URL, so it does not leave for plain chats.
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
    let mut targets = targets;
    targets.retain(|t| {
        match live
            .outbox
            .may_send(t)
            .err()
            .or_else(|| super::e2ee::trust::held(live, t))
        {
            Some(why) => {
                failed.push((t.clone(), why.to_owned()));
                false
            }
            None => true,
        }
    });
    let timed = timed_targets(live, targets, noted, &mut failed).await;
    let (e2ee_targets, targets): (Vec<ConvId>, Vec<ConvId>) = timed
        .into_iter()
        .partition(|t| super::e2ee::is_e2ee_chat(live, t));
    for target in e2ee_targets {
        match to_encrypted(live, &target, &source, text.as_deref(), drop_caption).await {
            Ok(()) => sent.push((target, String::new())),
            Err(reason) => failed.push((target, reason)),
        }
    }
    let targets = if keyed {
        let why = zalor_ui::i18n::t("err.e2ee_forward_plain");
        failed.extend(targets.into_iter().map(|t| (t, why.to_owned())));
        Vec::new()
    } else {
        targets
    };
    let base = map::now().millis();
    for kind in [ThreadKind::User, ThreadKind::Group] {
        let mut group: Vec<(ConvId, String)> = ids_of(&targets, kind);
        // The encrypted sends above took a while: a target may have changed since.
        group.retain(|(c, _)| match super::e2ee::trust::plain_refusal(live, c) {
            Some(why) => {
                failed.push((c.clone(), why.to_owned()));
                false
            }
            None => true,
        });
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
    (sent.into_iter().map(|(c, _)| c).collect(), failed)
}

/// [`send_again`], unless the chat has been closed meanwhile: the sends before took a while.
async fn to_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    target: &ConvId,
    source: &GroupMsg,
    text: Option<&str>,
    drop_caption: bool,
) -> Result<(), String> {
    live.outbox.may_send(target).map_err(str::to_owned)?;
    send_again(live, target, source, text, drop_caption).await
}

/// What is written here again (encrypted, or the note) carries its chat's disappearing time:
/// nothing goes to a chat whose time is not known.
async fn timed_targets<T: Transport + 'static>(
    live: &Live<T>,
    targets: Vec<ConvId>,
    noted: bool,
    failed: &mut Vec<(ConvId, String)>,
) -> Vec<ConvId> {
    let mut timed = Vec::new();
    for target in targets {
        let written = noted || super::e2ee::is_e2ee_chat(live, &target);
        if written && super::vanish::ensure(live, &target).await != super::vanish::Time::Send {
            let why = zalor_ui::i18n::t("err.ttl_unknown");
            failed.push((target, why.to_owned()));
        } else {
            timed.push(target);
        }
    }
    timed
}

/// A forward into an encrypted chat: the text, or the message by its kind.
async fn send_again<T: Transport + 'static>(
    live: &Live<T>,
    target: &ConvId,
    source: &GroupMsg,
    text: Option<&str>,
    drop_caption: bool,
) -> Result<(), String> {
    match text {
        Some(text) => super::e2ee::send_text_to(live, target, text)
            .await
            .map(drop),
        None => super::forward_e2ee::forward(live, target, source, drop_caption).await,
    }
}

/// The note that goes with a forward: a text to the same conversation (encrypted in an E2EE
/// chat).
pub(super) async fn send_note<T: Transport + 'static>(live: &Live<T>, conv: &ConvId, note: &str) {
    if super::e2ee::is_e2ee_chat(live, conv) {
        if let Err(e) = super::e2ee::send_text_to(live, conv, note).await {
            log::warn!("the note of a forward to {conv} failed: {e}");
        }
        return;
    }
    if let Some(why) = super::e2ee::trust::plain_refusal(live, conv) {
        log::warn!("the note of a forward to {conv} was held: {why}");
        return;
    }
    let result = match map::parse_conv(conv) {
        Some((kind @ ThreadKind::Group, group)) => {
            let call = SendGroupText {
                ttl: live.ttl_of(kind, group),
                ..SendGroupText::new(group.to_owned(), note.to_owned())
            };
            live.api.call_api(&call, &live.codec).await.map(drop)
        }
        Some((kind @ ThreadKind::User, peer)) => {
            let call = SendText {
                ttl: live.ttl_of(kind, peer),
                ..SendText::new(peer.to_owned(), note.to_owned())
            };
            live.api.call_api(&call, &live.codec).await.map(drop)
        }
        None => return,
    };
    if let Err(e) = result {
        log::warn!("the note of a forward to {conv} failed: {e}");
    }
}

/// The wire calls of a recall for `msgs`: one message goes through `undo` / `undomsg`
/// (`undoMessage`), several through `multi_undo` / `multi_undomsg` (`undoMultiMessage`). Each
/// entry is `(msgId, cliMsgId)` of the original message.
pub(in crate::real) enum RecallCall {
    UserOne(Undo),
    GroupOne(GroupUndo),
    UserMany(MultiUndoUser),
    GroupMany(MultiUndoGroup),
}

/// Builds the call for `targets` (`msgId`, `cliMsgId`) in `thread`/`id`; `base` seeds the fresh
/// client ids (the original's `ClientId.next()`).
pub(in crate::real) fn recall_call(
    thread: ThreadKind,
    id: &str,
    targets: &[(String, String)],
    base: i64,
) -> Option<RecallCall> {
    let [(msg_id, cli)] = targets else {
        if targets.is_empty() {
            return None;
        }
        let msgs = targets
            .iter()
            .zip(0..)
            .map(|((msg_id, cli), i)| RecallTarget {
                cli_msg_id: base + i,
                cli_msg_id_undo: cli.clone(),
                global_msg_id: msg_id.clone(),
            })
            .collect();
        return Some(match thread {
            ThreadKind::User => RecallCall::UserMany(MultiUndoUser {
                toid: id.to_owned(),
                msgs,
            }),
            ThreadKind::Group => RecallCall::GroupMany(MultiUndoGroup {
                grid: id.to_owned(),
                msgs,
            }),
        });
    };
    Some(match thread {
        ThreadKind::User => RecallCall::UserOne(Undo {
            msg_id: msg_id.clone(),
            client_id: base,
            cli_msg_id_undo: cli.clone(),
            toid: id.to_owned(),
        }),
        ThreadKind::Group => RecallCall::GroupOne(GroupUndo {
            msg_id: msg_id.clone(),
            client_id: base,
            cli_msg_id_undo: cli.clone(),
            grid: id.to_owned(),
        }),
    })
}

/// Sends a recall or delete: to the E2EE host when `conv` is encrypted (`e2ee_action`), else
/// to the plain one.
pub(in crate::real) async fn send_action<T: Transport + 'static, C: E2eeAction>(
    live: &Live<T>,
    conv: &ConvId,
    call: &C,
) -> zalo_client::Result<()> {
    if super::e2ee::is_e2ee_chat(live, conv) {
        let request = e2ee_action(call, live.api.info());
        live.api.call(&request, &live.codec).await.map(drop)
    } else {
        live.api.call_api_raw(call, &live.codec).await.map(drop)
    }
}

/// A recall (`docs/re/message-actions.md` section 7). Unverified on the wire.
async fn recall<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, msgs: Vec<MsgId>) {
    let fail = |code: Option<i64>, reason: String| ClientEvent::RecallFailed {
        conv: conv.clone(),
        code,
        reason,
    };
    let Some((thread, id)) = map::parse_conv(&conv) else {
        live.emit(fail(None, zalor_ui::i18n::t("err.no_such_conv").to_owned()));
        return;
    };
    let mut targets = Vec::new();
    for msg in &msgs {
        let known = live
            .known()
            .get(&conv, msg.as_str())
            .map(|m| (m.msg_id.to_string(), m.cli_msg_id.to_string()));
        let sent = || {
            let client = live.e2ee.sent_client_id(msg.as_str())?;
            Some((msg.as_str().to_owned(), client.to_string()))
        };
        let Some(target) = known.or_else(sent) else {
            live.emit(fail(
                None,
                "the message's details are not loaded; reload the conversation and try again"
                    .into(),
            ));
            return;
        };
        targets.push(target);
    }
    let Some(call) = recall_call(thread, id, &targets, map::now().millis()) else {
        return;
    };
    let result = match &call {
        RecallCall::UserOne(c) => send_action(&live, &conv, c).await,
        RecallCall::GroupOne(c) => send_action(&live, &conv, c).await,
        RecallCall::UserMany(c) => send_action(&live, &conv, c).await,
        RecallCall::GroupMany(c) => send_action(&live, &conv, c).await,
    };
    match result {
        // The server also pushes the recall to every device; applying it here is idempotent.
        Ok(()) => {
            for msg in msgs {
                live.emit(ClientEvent::MessageRecalled {
                    conv: conv.clone(),
                    msg,
                });
            }
        }
        Err(e) => {
            log::warn!("recall failed: {e}");
            live.emit(fail(
                e.api_code().map(zalo_client::ApiCode::code),
                e.to_string(),
            ));
        }
    }
}

pub(super) async fn delete<T: Transport + 'static>(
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
        live.emit(fail(zalor_ui::i18n::t("err.no_such_conv").to_owned()));
        return;
    };
    let known = live.known().get(&conv, msg.as_str()).map(|m| {
        let owner = match m.uid_from.as_str() {
            "" | "0" => live.uid.clone(),
            other => other.to_owned(),
        };
        (m.cli_msg_id.to_string(), m.msg_id.to_string(), owner)
    });
    let sent = || {
        let client = live.e2ee.sent_client_id(msg.as_str())?;
        Some((
            client.to_string(),
            msg.as_str().to_owned(),
            live.uid.clone(),
        ))
    };
    let Some((cli_msg_id, global_msg_id, owner)) = known.or_else(sent) else {
        live.emit(fail(
            "the message's details are not loaded; reload the conversation and try again".into(),
        ));
        return;
    };
    let target = DeleteTarget {
        cli_msg_id,
        global_msg_id,
        owner_id: owner,
        dest_id: id.to_owned(),
    };
    let result = match thread {
        ThreadKind::Group => {
            let call = DeleteGroupMessage::new(id, vec![target], only_me);
            send_action(&live, &conv, &call).await
        }
        ThreadKind::User => {
            let call = DeleteUserMessage::new(id, vec![target], only_me);
            send_action(&live, &conv, &call).await
        }
    };
    match result {
        Ok(()) if only_me => live.emit(ClientEvent::MessageDeleted { conv, msg }),
        // Deleted for everyone: the line stays, as other devices show it (`remote_delete.rs`).
        Ok(()) => live.emit(ClientEvent::MessageRecalled { conv, msg }),
        Err(e) => live.emit(fail(zalor_ui::i18n::tf(
            "err.delete_message",
            &[("e", &e.to_string())],
        ))),
    }
}

async fn add_members<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, users: Vec<UserId>) {
    let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
        live.emit(ClientEvent::Error {
            message: zalor_ui::i18n::t("err.members_group_only").to_owned(),
        });
        return;
    };
    let members: Vec<String> = users.iter().map(|u| u.as_str().to_owned()).collect();
    let call = InviteMembers {
        grid: group.to_owned(),
        by_phone: members
            .iter()
            .filter(|m| live.found_by_phone(m))
            .cloned()
            .collect(),
        members,
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(result) => {
            let refused = super::group_invite::refusals(&result.error_data);
            let added = users
                .iter()
                .filter(|u| !refused.iter().any(|r| r.users.contains(u)))
                .cloned()
                .collect();
            live.emit(ClientEvent::MembersAdded {
                conv: conv.clone(),
                added,
                refused,
            });
            super::conv_notices::pending_members(&live, &conv, &result.error_data);
        }
        Err(e) => match super::group_invite::problem_of(&e) {
            Some(problem) => live.emit(ClientEvent::MembersAdded {
                conv,
                added: Vec::new(),
                refused: vec![Refusal { problem, users }],
            }),
            None => live.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.add_members", &[("e", &e.to_string())]),
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (format!("g{i}"), format!("c{i}"))).collect()
    }

    #[test]
    fn one_message_uses_undo_and_several_use_multi_undo() {
        assert!(matches!(
            recall_call(ThreadKind::User, "5", &targets(1), 100),
            Some(RecallCall::UserOne(Undo { client_id: 100, ref cli_msg_id_undo, ref msg_id, .. }))
                if cli_msg_id_undo == "c0" && msg_id == "g0"
        ));
        assert!(matches!(
            recall_call(ThreadKind::Group, "7", &targets(1), 100),
            Some(RecallCall::GroupOne(_))
        ));
        let Some(RecallCall::UserMany(call)) = recall_call(ThreadKind::User, "5", &targets(3), 100)
        else {
            panic!("multi");
        };
        let ids: Vec<i64> = call.msgs.iter().map(|m| m.cli_msg_id).collect();
        assert_eq!(ids, [100, 101, 102]);
        assert_eq!(call.msgs[2].cli_msg_id_undo, "c2");
        assert!(matches!(
            recall_call(ThreadKind::Group, "7", &targets(2), 1),
            Some(RecallCall::GroupMany(_))
        ));
        assert!(recall_call(ThreadKind::User, "5", &[], 1).is_none());
    }
}
