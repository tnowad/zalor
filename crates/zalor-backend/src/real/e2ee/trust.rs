//! What the user is told about trust in encrypted chats (`docs/re/e2ee.md` §13): messages
//! that came in the clear, changed keys and new devices, and encryption turned off, which
//! holds sends until the user has seen it. Nothing here sends anything to Zalo.

use std::sync::atomic::Ordering;
use zalo_e2ee::E2eeStore;

use zalor_model::e2ee::SecurityNotice;
use zalor_model::{AttachCommand, ClientEvent, Command, ConvId, LocalId, UserId};

use super::{Live, ThreadKind, Transport, Vault, conv, map};

/// Why a send waits: encryption was turned off and the user has not yet agreed.
pub(in crate::real) const OFF_UNCONFIRMED: &str = "e2ee.off_unconfirmed";
/// Why a send waits: the key store cannot be opened, so which chats are encrypted is only
/// known once the server's list has arrived.
pub(in crate::real) const NOT_LISTED_YET: &str = "e2ee.not_listed_yet";
/// Another process holds the key store, and its file says the chat is encrypted, or cannot
/// be read.
pub(in crate::real) const STATE_UNKNOWN: &str = "e2ee.state_unknown";

fn event<T: Transport + 'static>(live: &Live<T>, chat: &str) {
    let notice = live.e2ee.store().trust.notice(chat);
    live.emit(ClientEvent::E2eeNotice {
        conv: ConvId::new(chat),
        notice: SecurityNotice {
            off: notice.off,
            changed: notice.changed.iter().map(UserId::new).collect(),
            added: notice.added.iter().map(UserId::new).collect(),
        },
    });
}

/// Every stored notice, and after them what is now known not to be encrypted. For a new
/// connection, once the stored chats have their status.
pub(in crate::real) fn announce_all<T: Transport + 'static>(live: &Live<T>) {
    announce_notices(live);
    listed(live);
}

/// Every stored notice (they outlive restarts until closed). Alone at sign-in, where no chat
/// has its status yet, so none may be taken as not encrypted.
pub(in crate::real) fn announce_notices<T: Transport + 'static>(live: &Live<T>) {
    let chats: Vec<String> = live
        .e2ee
        .store()
        .trust
        .notices()
        .map(|(c, _)| c.to_owned())
        .collect();
    for chat in chats {
        event(live, &chat);
    }
}

/// Says which chats without a status now count as not encrypted. Told after the statuses, so
/// that stored state is there first.
fn listed<T: Transport + 'static>(live: &Live<T>) {
    use std::sync::atomic::Ordering::Relaxed;
    // A computer with keys, or with a store it cannot read, goes by the server's list of
    // groups. Any other does not ask for it: there a group is encrypted when stored state or
    // something received from it has said so.
    let by_list = super::registered(live) || matches!(live.e2ee.vault(), super::Vault::Locked);
    live.emit(ClientEvent::E2eeListed {
        peers: live.e2ee.listed.load(Relaxed),
        groups: !by_list || live.e2ee.groups_listed.load(Relaxed),
    });
}

/// Puts key changes noticed so far into chats: into `chat` those of `members` (and of this
/// account's own devices), and into each contact's 1-1 chat their own. One notice per chat,
/// however many people or messages.
pub(super) fn deliver<T: Transport + 'static>(
    live: &Live<T>,
    chat: Option<&ConvId>,
    members: &[String],
) {
    let touched = {
        let mut store = live.e2ee.store();
        let peers: Vec<String> = store.peers.keys().cloned().collect();
        let touched = store
            .trust
            .deliver(&live.uid, chat.map(ConvId::as_str), members, |uid| {
                peers
                    .iter()
                    .any(|p| p == uid)
                    .then(|| conv(uid).as_str().to_owned())
            });
        if !touched.is_empty() {
            live.e2ee.save(&store);
        }
        touched
    };
    for chat in touched {
        event(live, &chat);
    }
}

/// `chat` is encrypted (again): sends to it are no longer held.
pub(super) fn turned_on<T: Transport + 'static>(live: &Live<T>, chat: &ConvId) {
    let was_off = {
        let mut store = live.e2ee.store();
        let was_off = store.trust.clear_off(chat.as_str());
        if was_off {
            live.e2ee.save(&store);
        }
        was_off
    };
    if was_off {
        event(live, chat.as_str());
    }
}

/// Tells that `chat` stopped being encrypted, and not because the user asked for it. The
/// caller has set it off in the store, in the same lock as it forgot the chat's keys.
pub(super) fn announce_off<T: Transport + 'static>(live: &Live<T>, chat: &ConvId) {
    log::info!("e2ee: a chat is no longer encrypted; sends wait for the user");
    event(live, chat.as_str());
}

/// The user closed `chat`'s notice; `saw_off`: it said encryption was off.
pub(in crate::real) fn acknowledge<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
    saw_off: bool,
) {
    let still = {
        let mut store = live.e2ee.store();
        store.trust.acknowledge(chat.as_str(), saw_off);
        live.e2ee.save(&store);
        store.trust.is_off(chat.as_str())
    };
    if still {
        event(live, chat.as_str());
    }
}

/// Why nothing may be sent to `chat` for now.
pub(in crate::real) fn held<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
) -> Option<&'static str> {
    if live.e2ee.store().trust.is_off(chat.as_str()) {
        return Some(OFF_UNCONFIRMED);
    }
    // While another process keeps the store, the file itself answers ([`plain_refusal`]).
    (matches!(live.e2ee.vault(), Vault::Locked)
        && !live.e2ee.busy()
        && !live.e2ee.listed.load(Ordering::Relaxed))
    .then_some(NOT_LISTED_YET)
}

/// Why `chat` may not be written to without encryption now. Asked right before every such
/// send or upload: the chat may have changed since the command was given.
pub(in crate::real) fn plain_refusal<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
) -> Option<&'static str> {
    if let Err(why) = live.outbox.may_send(chat) {
        return Some(why);
    }
    let parsed = map::parse_conv(chat);
    let encrypted = |store: &E2eeStore| {
        parsed.is_some_and(|(kind, id)| match kind {
            ThreadKind::User => store.is_peer(id),
            ThreadKind::Group => store.is_group(id),
        })
    };
    {
        // One look: a second one could take a newer file in between.
        let store = live.e2ee.store();
        if encrypted(&store) {
            return Some(super::attach::TURNED_ON);
        }
        if store.trust.is_off(chat.as_str()) {
            return Some(OFF_UNCONFIRMED);
        }
        if !store.is_current()
            && live
                .e2ee
                .file_forbids(|file| encrypted(file) || file.trust.is_off(chat.as_str()))
        {
            return Some(STATE_UNKNOWN);
        }
    }
    held(live, chat)
}

/// [`plain_refusal`] for a message row: fails it and returns whether it did.
pub(in crate::real) fn refused_plain<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
    local_id: LocalId,
) -> bool {
    let Some(reason) = plain_refusal(live, chat) else {
        return false;
    };
    live.emit(ClientEvent::SendFailed {
        conv: chat.clone(),
        local_id,
        reason: reason.to_owned(),
    });
    true
}

/// The chat a send command writes to, and the rows that show it.
fn target(command: &Command) -> Option<(&ConvId, Vec<LocalId>)> {
    use zalor_model::gif::GifCommand;
    use zalor_model::link_preview::LinkCommand;
    Some(match command {
        Command::SendText { conv, local_id, .. }
        | Command::SendRich { conv, local_id, .. }
        | Command::SendUrgent { conv, local_id, .. }
        | Command::SendSticker { conv, local_id, .. }
        | Command::Gif(GifCommand::Send { conv, local_id, .. })
        | Command::Link(LinkCommand::Send { conv, local_id, .. }) => (conv, vec![*local_id]),
        Command::Attach(a) => match a {
            AttachCommand::SendPhotos { conv, items, .. }
            | AttachCommand::SendFiles { conv, items }
            | AttachCommand::SendVideos { conv, items, .. } => {
                (conv, items.iter().map(|i| i.local_id).collect())
            }
            AttachCommand::SendVoice { conv, item, .. } => (conv, vec![item.local_id]),
            AttachCommand::SendContactCard { conv, local_id, .. }
            | AttachCommand::SendBankCard { conv, local_id, .. } => (conv, vec![*local_id]),
            _ => return None,
        },
        _ => return None,
    })
}

/// Fails a send command whose chat is [`held`]. Returns whether it did. Forwards and tasks
/// check per chat themselves.
pub(in crate::real) fn refuse<T: Transport + 'static>(live: &Live<T>, command: &Command) -> bool {
    let Some((chat, rows)) = target(command) else {
        return false;
    };
    let Some(reason) = held(live, chat) else {
        return false;
    };
    for local_id in rows {
        live.emit(ClientEvent::SendFailed {
            conv: chat.clone(),
            local_id,
            reason: reason.to_owned(),
        });
    }
    true
}

/// Whether a message without encryption in `chat` is to be marked. Only a live push (501,
/// 521) is: what history and old-message answers keep of an encrypted message has not been
/// seen, so their messages are counted in the log and not marked (`docs/re/e2ee.md` §13.1).
pub(in crate::real) fn unencrypted<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
    pushed: bool,
) -> bool {
    let Some((kind, id)) = map::parse_conv(chat) else {
        return false;
    };
    let store = live.e2ee.store();
    let encrypted = store.trust.is_off(chat.as_str())
        || match kind {
            ThreadKind::User => store.is_peer(id),
            ThreadKind::Group => store.is_group(id),
        };
    encrypted && pushed
}

/// Whether the chat of a message is one [`unencrypted`] would look at.
pub(in crate::real) fn known_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
) -> bool {
    unencrypted(live, chat, true)
}

impl<T: Transport + 'static> Live<T> {
    /// The keys the phone signed a message sync with: remembered in the key store. Nothing
    /// shows that the phone keeps the key between app runs, so a different one is only logged
    /// (`docs/re/e2ee.md` §13.5).
    pub(in crate::real) fn note_sync_keys(&self, keys: &[Vec<u8>]) {
        if keys.is_empty() {
            return;
        }
        let mut store = self.e2ee.store();
        for key in keys {
            if store.trust.observe_sync_sender(&self.uid, key) {
                log::info!("e2ee: the phone's sync key differs from the last sync");
            }
        }
        self.e2ee.save(&store);
    }
}
