//! Auto-reply rules on the real client.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `autoreply/list` (12048) |
//! | `Save` | `autoreply/create` (12049) or `update` (12050), then `list` |
//! | `Delete` | `autoreply/delete` (12051), then `list` |
//!
//! Every call is unverified (taken from the PC bundle, not captured).

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::autoreply::{
    AutoReplyRule, CreateAutoReply, DAILY, DeleteAutoReply, ListAutoReplies, UpdateAutoReply,
};
use zalor_model::{AutoReplyCommand, AutoReplyEvent, ClientEvent, ReplyRule, ReplyScope};

use super::Live;

fn rule_of(r: AutoReplyRule) -> ReplyRule {
    ReplyRule {
        id: r.id,
        content: r.content,
        enable: r.enable,
        start: r.start_time,
        end: r.end_time,
        recurrence: r.recurrence,
        scope: ReplyScope::from_wire(r.scope),
        uids: r.uids,
    }
}

fn wire_of(r: ReplyRule) -> AutoReplyRule {
    AutoReplyRule {
        id: r.id,
        content: r.content,
        enable: r.enable,
        start_time: r.start,
        end_time: r.end,
        recurrence: if r.recurrence.is_empty() {
            vec![DAILY.to_owned()]
        } else {
            r.recurrence
        },
        scope: r.scope.wire(),
        uids: if r.scope.picks() { r.uids } else { Vec::new() },
    }
}

pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: AutoReplyCommand,
) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: AutoReplyCommand) {
    let changed = match command {
        AutoReplyCommand::Load => Ok(()),
        AutoReplyCommand::Save(rule) => {
            let rule = wire_of(rule);
            if rule.id.is_empty() {
                let call = CreateAutoReply(rule);
                live.api.call_api_raw(&call, &live.codec).await.map(drop)
            } else {
                let call = UpdateAutoReply(rule);
                live.api.call_api_raw(&call, &live.codec).await.map(drop)
            }
        }
        AutoReplyCommand::Delete { id } => live
            .api
            .call_api_raw(&DeleteAutoReply { id }, &live.codec)
            .await
            .map(drop),
    };
    if let Err(e) = changed {
        log::warn!("changing an auto-reply failed: {e}");
        return live.emit(ClientEvent::AutoReply(AutoReplyEvent::Failed(
            e.to_string(),
        )));
    }
    let event = match live.api.call_api(&ListAutoReplies, &live.codec).await {
        Ok(list) => AutoReplyEvent::Loaded(list.0.into_iter().map(rule_of).collect()),
        Err(e) => {
            log::warn!("reading the auto-replies failed: {e}");
            AutoReplyEvent::LoadFailed
        }
    };
    live.emit(ClientEvent::AutoReply(event));
}
