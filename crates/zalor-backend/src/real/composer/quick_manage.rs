//! `Command::SaveQuickMessage` and `Command::DeleteQuickMessage`: the quick-message manager's
//! create, update and delete (`quickmessage/create|update|delete`; unverified, see
//! [`zalo_client::api::quick_messages`]). After a change the list is read again, so the
//! composer's `/` suggestions and the manager show what the server holds, and a failed refresh
//! falls back to the stored copy like a normal load.

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::quick_messages::{
    CreateQuickMessage, DeleteQuickMessages, UpdateQuickMessage,
};
use zalor_model::{ClientEvent, QuickError, QuickOp};

use super::Live;

/// The user-facing reason of a failed call: the server's own message, none when there is only a
/// transport error (the dialog then says "an error occurred").
fn reason(e: &zalo_client::Error) -> String {
    match e {
        zalo_client::Error::Api { message, .. } => message.clone(),
        _ => String::new(),
    }
}

fn done<T: Transport + 'static>(live: &Live<T>, op: QuickOp, error: Option<QuickError>) {
    live.emit(ClientEvent::QuickMessageChanged { op, error });
}

/// Creates (`id` is `None`) or updates a quick message.
pub(in crate::real) async fn save<T: Transport + 'static>(
    live: Arc<Live<T>>,
    id: Option<u64>,
    keyword: String,
    text: String,
) {
    let (op, result) = match id {
        None => (
            QuickOp::Create,
            live.api
                .call_api(
                    &CreateQuickMessage {
                        keyword,
                        content: text,
                    },
                    &live.codec,
                )
                .await
                .map(drop),
        ),
        Some(id) => {
            // The item's picture is sent back unchanged: this client cannot add or remove one.
            let media = live
                .stored_quick()
                .and_then(|l| l.items.into_iter().find(|i| i.id.as_u64() == Some(id)))
                .and_then(|i| i.media)
                .filter(|m| !m.is_null());
            (
                QuickOp::Update,
                live.api
                    .call_api(
                        &UpdateQuickMessage {
                            id: id.to_string(),
                            keyword,
                            content: text,
                            media,
                        },
                        &live.codec,
                    )
                    .await
                    .map(drop),
            )
        }
    };
    finish(&live, op, result).await;
}

/// Deletes quick message `id`.
pub(in crate::real) async fn delete<T: Transport + 'static>(live: Arc<Live<T>>, id: u64) {
    let call = DeleteQuickMessages {
        ids: vec![id.to_string()],
    };
    let result = live.api.call_api(&call, &live.codec).await.map(drop);
    finish(&live, QuickOp::Delete, result).await;
}

async fn finish<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    op: QuickOp,
    result: zalo_client::Result<()>,
) {
    match result {
        Ok(()) => {
            // The refreshed list first, so the dialog closes onto the new state.
            super::composer::load_quick(live.clone()).await;
            done(live, op, None);
        }
        Err(e) => {
            log::warn!("quick message {op:?} failed: {e}");
            done(live, op, Some(QuickError::Failed(reason(&e))));
        }
    }
}
