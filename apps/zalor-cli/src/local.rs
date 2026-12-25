//! What this device holds of the account, for the commands that read: the app's chat cache, the
//! history synced from the phone and the downloaded files. Nothing connects unless `--online`
//! asks for it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context as _, bail};
use zalo_client::api::ListHidden;
use zalo_client::api::block_sharing::GetBlockSharingConvers;
use zalo_client::session::{data_dir, default_store};
use zalo_client::sync2::HistoryStore;
use zalor_export::{Chat, Source};
use zalor_model::{ConvId, IncomingMessage, Snapshot, UserId, pin_hash};

use crate::chat::{Ctx, api_error};
use crate::cli::AccessArgs;
use crate::exit::{EXIT_HIDDEN, EXIT_NOT_FOUND, EXIT_NOT_LOGGED_IN, EXIT_OFFLINE, Failure};

/// `u:<id>` or `g:<id>`, as the app keys a conversation.
pub fn conv(group: bool, id: &str) -> ConvId {
    ConvId::new(format!("{}:{id}", if group { "g" } else { "u" }))
}

/// The id Zalo knows a conversation by, and whether it is a group.
pub fn parts(conv: &ConvId) -> (bool, &str) {
    let s = conv.as_str();
    s.strip_prefix("g:").map_or_else(
        || (false, s.strip_prefix("u:").unwrap_or(s)),
        |id| (true, id),
    )
}

/// Which chats are hidden, and whether their PIN was given.
#[derive(Default)]
struct Hidden {
    /// `None` when nothing on this device or from Zalo says.
    set: Option<HashSet<ConvId>>,
    unlocked: bool,
}

/// Registers the app's key for what of `uid` is encrypted on this device. Only when something
/// is: the CLI never makes a key.
pub fn unlock(dir: &std::path::Path, uid: &str) {
    if zalo_client::at_rest::account::has_sealed(dir, uid) {
        let store = zalo_client::session::KeyringBackend::default();
        if zalo_client::at_rest::account::open(dir, uid, Some(&store)).is_err() {
            eprintln!("warning: stored messages are encrypted and the system keyring gives no key");
        }
    }
}

pub struct Local {
    pub uid: String,
    dir: PathBuf,
    snapshot: Option<Snapshot>,
    hidden: Hidden,
    /// The chats with sharing blocked; `None` until Zalo has said.
    blocked: Option<HashSet<ConvId>>,
    names: HashMap<UserId, String>,
    /// Files fetched by `export --download`, by URL.
    pub fetched: HashMap<String, PathBuf>,
    last: RefCell<Option<(ConvId, Rc<Vec<IncomingMessage>>)>>,
}

/// One chat known on this device.
pub struct Known {
    pub conv: ConvId,
    pub name: String,
}

impl Local {
    pub fn open(access: &AccessArgs) -> anyhow::Result<Self> {
        let store = default_store().context("opening the session store")?;
        let Some(session) = store.load().context("loading the session")? else {
            return Err(Failure::err(
                EXIT_NOT_LOGGED_IN,
                "Not logged in. Run `zalor login`.",
            ));
        };
        let dir = data_dir().context("finding the data directory")?;
        unlock(&dir, &session.uid);
        let snapshot = zalor_backend::cache::path_for(&dir, &session.uid)
            .and_then(|folder| zalor_backend::cache::load(&folder));
        let mut local = Self::from_parts(session.uid, dir, snapshot);
        if access.online {
            eprintln!("Connecting to Zalo (--online)...");
            local.ask_hidden(access.hidden_pin.as_deref())?;
        } else if access.hidden_pin.is_some() {
            bail!("a PIN can only be checked against Zalo: add --online");
        }
        Ok(local)
    }

    /// What is on disk, before anything is asked of Zalo.
    pub fn from_parts(uid: String, dir: PathBuf, snapshot: Option<Snapshot>) -> Self {
        let mut names = HashMap::new();
        let mut hidden = Hidden::default();
        if let Some(s) = &snapshot {
            names.extend(
                s.profiles
                    .iter()
                    .map(|p| (p.user_id.clone(), p.display_name.clone())),
            );
            names.insert(s.account.user_id.clone(), s.account.display_name.clone());
            hidden.set = s.hidden.as_ref().map(|h| h.iter().cloned().collect());
        }
        Self {
            uid,
            dir,
            snapshot,
            hidden,
            blocked: None,
            names,
            fetched: HashMap::new(),
            last: RefCell::new(None),
        }
    }

    fn ask_hidden(&mut self, pin: Option<&str>) -> anyhow::Result<()> {
        let ctx = Ctx::open()?;
        let answer = crate::runtime()?
            .block_on(ctx.client.call_api(&ListHidden, &ctx.codec))
            .map_err(|e| api_error(&e))
            .context("asking which chats are hidden failed")?;
        self.hidden.set = Some(
            answer
                .threads
                .iter()
                .filter(|t| !t.thread_id.is_empty())
                .map(|t| conv(t.is_group != 0, &t.thread_id.to_string()))
                .collect(),
        );
        if let Some(pin) = pin {
            let hash = answer.pin.as_ref().and_then(serde_json::Value::as_str);
            if !hash.is_some_and(|h| h.eq_ignore_ascii_case(&pin_hash(pin))) {
                return Err(Failure::err(EXIT_HIDDEN, "Wrong hidden-chat PIN."));
            }
            self.hidden.unlocked = true;
        }
        Ok(())
    }

    /// Asks Zalo in which chats sharing is blocked; nothing on this device says.
    pub fn ask_blocking(&mut self) -> anyhow::Result<()> {
        let ctx = Ctx::open()?;
        let answer =
            crate::runtime()?.block_on(ctx.client.call_api(&GetBlockSharingConvers, &ctx.codec));
        match answer {
            Ok(list) => {
                self.blocked = Some(
                    list.convers
                        .iter()
                        .map(|c| conv(c.is_group, c.dest_id.as_str()))
                        .collect(),
                );
            }
            Err(e) => eprintln!(
                "warning: cannot read in which chats sharing is blocked: {}",
                api_error(&e)
            ),
        }
        Ok(())
    }

    pub fn blocking_known(&self) -> bool {
        self.blocked.is_some()
    }

    /// Fails when nothing says which chats are hidden: then none may be shown.
    fn hidden_set(&self) -> anyhow::Result<&HashSet<ConvId>> {
        self.hidden.set.as_ref().ok_or_else(|| {
            Failure::err(
                EXIT_HIDDEN,
                "Which chats are hidden is not known on this device (the app has not stored it). \
                 Run again with --online, or open the app once.",
            )
        })
    }

    pub fn is_hidden(&self, conv: &ConvId) -> bool {
        self.hidden.set.as_ref().is_none_or(|h| h.contains(conv))
    }

    /// Whether `conv` may be shown.
    pub fn visible(&self, conv: &ConvId) -> bool {
        self.hidden.set.is_some() && (self.hidden.unlocked || !self.is_hidden(conv))
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// Every chat on this device that may be shown: the cache's, newest first, then those
    /// only the synced history has.
    pub fn chats(&self) -> anyhow::Result<Vec<Known>> {
        self.hidden_set()?;
        let mut chats: Vec<Known> = Vec::new();
        let mut seen = HashSet::new();
        if let Some(s) = &self.snapshot {
            let mut cached: Vec<_> = s.conversations.iter().collect();
            cached.sort_by_key(|c| std::cmp::Reverse((c.pin_ts, c.last_activity)));
            for c in cached {
                seen.insert(c.id.clone());
                chats.push(Known {
                    conv: c.id.clone(),
                    name: c.name.clone(),
                });
            }
        }
        let synced = HistoryStore::open(HistoryStore::dir_in(&self.dir, &self.uid))
            .list()
            .context("reading the synced history")?;
        if synced.unread > 0 {
            eprintln!(
                "{} chats of the synced history are encrypted and cannot be read here.",
                synced.unread
            );
        }
        for stored in synced.conversations {
            let id = conv(stored.group, &stored.thread_id);
            if seen.insert(id.clone()) && !stored.messages.is_empty() {
                chats.push(Known {
                    name: self.chat_name(&id),
                    conv: id,
                });
            }
        }
        let (kept, unread) = zalor_backend::real::kept_chats(&self.dir, &self.uid);
        if unread > 0 {
            eprintln!(
                "{unread} chats of the message history are encrypted and cannot be read here: \
                 unlock the system keyring."
            );
        }
        for id in kept {
            if seen.insert(id.clone()) {
                chats.push(Known {
                    name: self.chat_name(&id),
                    conv: id,
                });
            }
        }
        if chats.is_empty() {
            return Err(Failure::err(
                EXIT_OFFLINE,
                "Nothing on this device yet: use the app or `zalor sync`, or add --online.",
            ));
        }
        chats.retain(|c| self.visible(&c.conv));
        Ok(chats)
    }

    pub fn chat_name(&self, id: &ConvId) -> String {
        let cached = self
            .snapshot
            .as_ref()
            .and_then(|s| s.conversations.iter().find(|c| c.id == *id));
        if let Some(c) = cached {
            return c.name.clone();
        }
        let (group, raw) = parts(id);
        match self.names.get(&UserId::new(raw)) {
            Some(name) if !group => name.clone(),
            _ => raw.to_owned(),
        }
    }

    /// The chat of `--user` / `--group` with that id, if it may be shown.
    pub fn chat(&self, group: bool, id: &str) -> anyhow::Result<Chat> {
        let conv = conv(group, id);
        self.hidden_set()?;
        if !self.visible(&conv) {
            return Err(Failure::err(
                EXIT_HIDDEN,
                "That chat is hidden: give its PIN with --hidden-pin (or ZALOR_HIDDEN_PIN) and \
                 --online.",
            ));
        }
        Ok(Chat {
            name: self.chat_name(&conv),
            protected: self.blocked.as_ref().is_some_and(|b| b.contains(&conv)),
            id: conv,
            group,
        })
    }

    /// The history synced from the phone with the cached messages over it, oldest first.
    /// Disappearing messages are left out.
    pub fn history(&self, id: &ConvId) -> Rc<Vec<IncomingMessage>> {
        if let Some((last, messages)) = &*self.last.borrow()
            && last == id
        {
            return messages.clone();
        }
        let mut all = zalor_backend::real::device_messages(&self.dir, &self.uid, id)
            .unwrap_or_else(|e| {
                eprintln!("the stored history of this chat is left out: {e}");
                Vec::new()
            });
        if let Some(s) = &self.snapshot {
            let timed: HashSet<_> = s.vanish.messages.iter().map(|(m, _)| m).collect();
            if let Some(cached) = s.messages.iter().find(|m| m.conv == *id) {
                let known: HashSet<_> = cached.messages.iter().map(|m| &m.server_id).collect();
                all.retain(|m| !known.contains(&m.server_id));
                all.extend(cached.messages.iter().cloned());
            }
            all.retain(|m| !timed.contains(&m.server_id));
        }
        all.sort_by_key(|m| m.ts);
        zalor_model::fold_live_updates(&mut all);
        let all = Rc::new(all);
        *self.last.borrow_mut() = Some((id.clone(), all.clone()));
        all
    }

    pub fn not_found(what: &str) -> anyhow::Error {
        Failure::err(EXIT_NOT_FOUND, what)
    }
}

impl Source for Local {
    fn messages(
        &self,
        chat: &ConvId,
        each: &mut dyn FnMut(&IncomingMessage) -> io::Result<()>,
    ) -> io::Result<()> {
        self.history(chat).iter().try_for_each(each)
    }

    fn name(&self, user: &UserId) -> Option<String> {
        self.names.get(user).cloned()
    }

    fn people(&self) -> Vec<String> {
        self.names.values().cloned().collect()
    }

    fn local_file(&self, url: &str) -> Option<PathBuf> {
        self.fetched
            .get(url)
            .cloned()
            .or_else(|| zalor_backend::real::local_file(&self.dir, &self.uid, url))
    }
}

/// Messages already chosen, with the names of `local`: what `history` renders.
pub struct Chosen<'a> {
    pub local: &'a Local,
    pub messages: &'a [IncomingMessage],
    pub names: HashMap<UserId, String>,
}

impl Source for Chosen<'_> {
    fn messages(
        &self,
        _: &ConvId,
        each: &mut dyn FnMut(&IncomingMessage) -> io::Result<()>,
    ) -> io::Result<()> {
        self.messages.iter().try_for_each(each)
    }

    fn name(&self, user: &UserId) -> Option<String> {
        self.names
            .get(user)
            .cloned()
            .or_else(|| self.local.name(user))
    }

    fn local_file(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests;
