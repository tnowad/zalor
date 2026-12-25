//! What an export reads: the loaded messages, taken from the model on the UI thread, joined on
//! the job's thread with the history on this device.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use zalor_export::{Chat, Source};
use zalor_model::{ConvId, DeliveryStatus, IncomingMessage, MessageBody, MsgId, State, UserId};

use super::LocalData;

/// The part of the model an export reads.
#[derive(Default)]
pub(super) struct Loaded {
    pub uid: String,
    /// [`LocalData::session`] of the sign-in these were read under.
    pub session: u64,
    /// Pictures and videos stay out: where sharing is blocked could not be read.
    pub media_held: bool,
    pub names: HashMap<UserId, String>,
    pub chats: Vec<Chat>,
    windows: HashMap<ConvId, Vec<IncomingMessage>>,
    /// The loaded messages that disappear: not from the history either.
    vanishing: HashSet<MsgId>,
    /// URL to file, for what was downloaded in this run.
    files: HashMap<String, PathBuf>,
    /// The history is not deleted by hand until the export is over.
    pub history_use: Option<zalor_model::storage::HistoryUse>,
}

fn urls(body: &MessageBody) -> Vec<&str> {
    match body {
        MessageBody::Attachment(a) => [a.full_url.as_deref(), a.url.as_deref()]
            .into_iter()
            .flatten()
            .collect(),
        MessageBody::Sticker(s) => s.url.as_deref().into_iter().collect(),
        _ => Vec::new(),
    }
}

impl Loaded {
    /// The chats of `convs` as the model has them now. Disappearing messages are left out.
    pub(super) fn take(state: &State, convs: &[ConvId]) -> Self {
        let Some(account) = state.account() else {
            return Self::default();
        };
        let mut loaded = Self {
            uid: account.user_id.as_str().to_owned(),
            media_held: state.sharing_read() != Some(true),
            names: state
                .profiles()
                .map(|p| (p.user_id.clone(), p.display_name.clone()))
                .collect(),
            ..Self::default()
        };
        loaded
            .names
            .insert(account.user_id.clone(), account.display_name.clone());
        for conv in convs {
            let Some(c) = state.conversation(conv) else {
                continue;
            };
            loaded.chats.push(Chat {
                id: conv.clone(),
                name: c.name.clone(),
                group: c.is_group(),
                protected: state.sharing_blocked(conv),
            });
            if let zalor_model::ConversationKind::Direct { peer } = &c.kind {
                loaded
                    .names
                    .entry(peer.clone())
                    .or_insert_with(|| c.name.clone());
            }
            let Some(window) = state.messages(conv) else {
                continue;
            };
            loaded.vanishing.extend(
                window
                    .iter()
                    .filter(|m| state.message_ttl(m) > 0)
                    .filter_map(|m| m.server_id.clone()),
            );
            let messages = window
                .iter()
                .filter(|m| {
                    !matches!(
                        m.status,
                        DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
                    ) && state.message_ttl(m) == 0
                })
                .filter_map(|m| {
                    Some(IncomingMessage {
                        server_id: m.server_id.clone()?,
                        local_id: m.local_id,
                        sender: m.sender.clone(),
                        ts: m.ts,
                        body: m.body.clone(),
                        reactions: m.reactions.clone(),
                    })
                })
                .collect::<Vec<_>>();
            for url in messages.iter().flat_map(|m| urls(&m.body)) {
                if let Some(path) = state.downloaded_path(url) {
                    loaded.files.insert(url.to_owned(), path.into());
                }
            }
            loaded.windows.insert(conv.clone(), messages);
        }
        loaded
    }
}

/// The history of one chat with the loaded messages over it, oldest first.
pub(super) fn merge(
    history: Vec<IncomingMessage>,
    loaded: &[IncomingMessage],
    vanishing: &HashSet<MsgId>,
) -> Vec<IncomingMessage> {
    let known: HashSet<_> = loaded.iter().map(|m| &m.server_id).collect();
    let mut all: Vec<IncomingMessage> = history
        .into_iter()
        .filter(|m| !known.contains(&m.server_id) && !vanishing.contains(&m.server_id))
        .chain(loaded.iter().cloned())
        .collect();
    all.sort_by_key(|m| m.ts);
    all
}

/// [`Source`] over what was [`Loaded`] and what the device holds. One chat's messages are in
/// memory at a time.
pub(super) struct AppSource<'a> {
    loaded: &'a Loaded,
    local: Option<LocalData>,
    last: RefCell<Option<(ConvId, Rc<Vec<IncomingMessage>>)>>,
}

impl<'a> AppSource<'a> {
    pub(super) fn new(loaded: &'a Loaded, local: Option<LocalData>) -> Self {
        Self {
            loaded,
            local,
            last: RefCell::new(None),
        }
    }

    pub(super) fn chat(&self, conv: &ConvId) -> Rc<Vec<IncomingMessage>> {
        if let Some((last, messages)) = &*self.last.borrow()
            && last == conv
        {
            return messages.clone();
        }
        let history = self
            .local
            .and_then(|l| (l.history)(&self.loaded.uid, conv).ok())
            .unwrap_or_default();
        let window = self.loaded.windows.get(conv).map_or(&[][..], Vec::as_slice);
        let messages = Rc::new(merge(history, window, &self.loaded.vanishing));
        *self.last.borrow_mut() = Some((conv.clone(), messages.clone()));
        messages
    }
}

impl Source for AppSource<'_> {
    fn messages(
        &self,
        chat: &ConvId,
        each: &mut dyn FnMut(&IncomingMessage) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(local) = self.local {
            (local.history)(&self.loaded.uid, chat)?;
        }
        self.chat(chat).iter().try_for_each(each)
    }

    fn name(&self, user: &UserId) -> Option<String> {
        self.loaded.names.get(user).cloned()
    }

    fn people(&self) -> Vec<String> {
        self.loaded.names.values().cloned().collect()
    }

    fn local_file(&self, url: &str) -> Option<PathBuf> {
        self.loaded
            .files
            .get(url)
            .filter(|p| p.is_file())
            .cloned()
            .or_else(|| self.local.and_then(|l| (l.file)(&self.loaded.uid, url)))
    }

    fn only_encrypted(&self, url: &str) -> bool {
        self.local
            .is_some_and(|l| (l.locked)(&self.loaded.uid, url))
    }
}
