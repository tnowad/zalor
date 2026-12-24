//! Auto reply rules on the real client (`zalor_model::auto_reply`); unverified
//! ([`zalo_client::api::auto_reply`]). After a change the list is read again.

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::auto_reply::{
    AutoReplyFields, CreateAutoReply, DeleteAutoReply, ListAutoReplies, UpdateAutoReply,
    WireAutoReply,
};
use zalor_model::auto_reply::{AutoReplyCommand, AutoReplyEvent, AutoReplyRule, ReplyScope};
use zalor_model::{ClientEvent, UserId};

use super::Live;

fn rule(w: WireAutoReply) -> AutoReplyRule {
    AutoReplyRule {
        id: Some(w.id.0),
        enabled: w.enable,
        content: w.content,
        start_ms: w.start_time,
        end_ms: w.end_time,
        recurrence: w.recurrence.unwrap_or_default(),
        scope: ReplyScope::from_wire(w.scope),
        people: w
            .uids
            .unwrap_or_default()
            .into_iter()
            .map(|u| UserId::new(u.0))
            .collect(),
    }
}

fn fields(r: &AutoReplyRule) -> AutoReplyFields {
    AutoReplyFields {
        enable: r.enabled,
        content: r.content.trim().to_owned(),
        start_time: r.start_ms,
        end_time: r.end_ms,
        recurrence: r.recurrence.clone(),
        scope: r.scope.wire(),
        uids: if r.scope.takes_people() {
            r.people.iter().map(|p| p.as_str().to_owned()).collect()
        } else {
            Vec::new()
        },
    }
}

/// The server's own message, or the transport error.
fn reason(e: &zalo_client::Error) -> String {
    match e {
        zalo_client::Error::Api { message, .. } if !message.is_empty() => message.clone(),
        _ => e.to_string(),
    }
}

/// Runs one [`AutoReplyCommand`] in its own task.
pub(super) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: AutoReplyCommand) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: AutoReplyCommand) {
    let lang = zalor_ui::i18n::language().code().to_owned();
    let changed = match command {
        AutoReplyCommand::Load => Ok(()),
        AutoReplyCommand::Save(r) => match r.id.clone() {
            None => live
                .api
                .call_api(
                    &CreateAutoReply {
                        lang: lang.clone(),
                        fields: fields(&r),
                    },
                    &live.codec,
                )
                .await
                .map(drop),
            Some(id) => live
                .api
                .call_api(
                    &UpdateAutoReply {
                        lang: lang.clone(),
                        id,
                        fields: fields(&r),
                    },
                    &live.codec,
                )
                .await
                .map(drop),
        },
        AutoReplyCommand::Delete(id) => live
            .api
            .call_api(
                &DeleteAutoReply {
                    lang: lang.clone(),
                    id,
                },
                &live.codec,
            )
            .await
            .map(drop),
    };
    if let Err(e) = changed {
        log::warn!("cannot change an auto reply: {e}");
        live.emit(ClientEvent::AutoReply(AutoReplyEvent::ChangeFailed(
            reason(&e),
        )));
        return;
    }
    let event = match live
        .api
        .call_api(&ListAutoReplies { lang }, &live.codec)
        .await
    {
        Ok(list) => AutoReplyEvent::Loaded(list.item.into_iter().map(rule).collect()),
        Err(e) => {
            log::warn!("cannot load the auto replies: {e}");
            AutoReplyEvent::LoadFailed(reason(&e))
        }
    };
    live.emit(ClientEvent::AutoReply(event));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_round_trip_and_drop_people_that_do_not_apply() {
        let wire: WireAutoReply = serde_json::from_value(serde_json::json!({
            "id": "5", "enable": true, "content": "hi", "startTime": 1, "endTime": 2,
            "scope": 3, "uids": ["9"]
        }))
        .unwrap();
        let mut r = rule(wire);
        assert_eq!(fields(&r).uids, ["9"]);
        r.scope = ReplyScope::Everyone;
        assert!(fields(&r).uids.is_empty());
    }
}
