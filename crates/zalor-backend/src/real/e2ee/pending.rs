//! Messages that could not be decrypted when they came: kept (ciphertext only, in memory) and
//! tried again when a key arrives from their sender, so that the placeholder fills in. What
//! was sent before a member's key reached this computer's chain stays unreadable.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use zalo_client::Transport;
use zalo_realtime::{ChatMessage, ThreadKind};
use zalor_model::{ClientEvent, MsgId};

use super::{Live, map};

/// The oldest is dropped beyond this.
const MAX_PENDING: usize = 200;

#[derive(Default)]
pub(in crate::real) struct Pending(Mutex<VecDeque<ChatMessage>>);

impl Pending {
    pub(super) fn keep(&self, m: &ChatMessage) {
        let mut q = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if q.iter().any(|p| p.msg_id == m.msg_id) {
            return;
        }
        if q.len() >= MAX_PENDING {
            q.pop_front();
        }
        q.push_back(m.clone());
    }

    /// Takes out what `wanted` picks.
    fn take(&self, wanted: impl Fn(&ChatMessage) -> bool) -> Vec<ChatMessage> {
        let mut q = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (taken, kept) = q.drain(..).partition(|m| wanted(m));
        *q = kept;
        taken.into()
    }
}

/// Tries again what `sender` sent (in `group`, else in 1-1 chats): a key of theirs arrived.
/// What still fails goes back to waiting.
pub(super) fn retry<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    group: Option<&str>,
    sender: &str,
) {
    let waiting = live.e2ee.pending.take(|m| {
        let from = if m.is_self || m.uid_from == "0" {
            live.uid.as_str()
        } else {
            m.uid_from.as_str()
        };
        from == sender
            && match group {
                Some(g) => m.thread == ThreadKind::Group && m.thread_id == g,
                None => m.thread == ThreadKind::User,
            }
    });
    for mut m in waiting {
        let id = m.msg_id.clone();
        let decrypted = if m.thread == ThreadKind::Group {
            super::group::incoming(live, &mut m)
        } else {
            super::decrypt_direct(live, &mut m)
        };
        let Some(clear) = decrypted.filter(|_| !super::is_placeholder(&m)) else {
            continue;
        };
        let conv = map::conv_id(m.thread, &m.thread_id);
        let g = map::group_msg(&m);
        live.know(&conv, [&g]);
        let message = live.to_incoming(&g);
        if clear {
            live.emit(ClientEvent::Unencrypted {
                msgs: vec![MsgId::new(id.as_str())],
            });
        }
        live.emit(ClientEvent::MessageRevealed {
            conv,
            msg: MsgId::new(id.as_str()),
            body: message.body,
        });
    }
}
