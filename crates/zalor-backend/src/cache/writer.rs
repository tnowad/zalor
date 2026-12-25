//! The background writer's work: compare the model with what was written, and write the files
//! that differ (docs/chat-cache.md).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalo_client::seal::ASIDE_SUFFIXES;
use zalor_model::organizer::Organizer;
use zalor_model::organizer::arrange::Arrangement;
use zalor_model::storage::HistoryKeep;
use zalor_model::{
    CachedMessages, ClientEvent, ConvId, HistoryOp, Leaving, MAX_CACHED_CONVERSATIONS, MessageBody,
    Profile, Rejected, Snapshot, State, UserId,
};
use zalor_ui::SharedModel;

use super::history::{Agreed, History, Limits};
use super::join;
use super::marks::Unacknowledged;
use super::store::{
    self, ARRANGEMENT, BATCH, Chat, Digest, INDEX, Index, ORGANIZER, PEOPLE, ROWS, Row, Single,
    encode, sync_dir, write_file, write_files,
};
use super::{
    LEGACY_FILE, MESSAGES_PER_CONVERSATION, open_account, path_for, remove_account, single_path,
};

/// The hidden set as the stub has it.
#[derive(PartialEq, Eq)]
struct Stubbed(Option<Vec<ConvId>>);

/// What a conversation's file was made from.
struct Made {
    /// [`zalor_model::MessageWindow::stamp`] of the messages.
    stamp: u64,
    /// The file without its messages.
    chat: Chat,
}

/// A conversation file that is about to be written.
struct Pending {
    conv: ConvId,
    name: String,
    bytes: Vec<u8>,
    made: Made,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "separate facts about the folder"
)]
/// What the writer knows of one account's folder.
struct Disk {
    /// Whose folder, and since which [`State::data_epoch`]: with another, everything kept here
    /// is read again.
    account: (String, u64),
    dir: PathBuf,
    single: PathBuf,
    salt: String,
    index: Option<Digest>,
    rows: Option<Digest>,
    people: Option<Digest>,
    organizer: Option<Digest>,
    arrangement: Option<Digest>,
    /// The conversation files that are there, by name.
    chats: HashMap<String, Option<Digest>>,
    made: HashMap<ConvId, Made>,
    /// The windows that had nothing to cache, by their stamp.
    empty: HashMap<ConvId, u64>,
    names: HashMap<ConvId, String>,
    /// The conversations whose set-aside copies are gone. A copy is only made when the folder
    /// is opened, which starts a new `Disk`.
    forgotten: HashSet<ConvId>,
    /// What `rows` and `people` hold, once this run has written or compared them.
    rows_made: Option<HashMap<ConvId, Row>>,
    people_made: Option<HashMap<UserId, Profile>>,
    /// [`State::profiles_rev`] when `people_made` was last found or made the same.
    people_rev: Option<u64>,
    /// The hidden set of the stub; `None` while there is no stub.
    stub: Option<Stubbed>,
    /// The files that were plain have been sealed.
    sealed: bool,
    /// Something may have been renamed or removed since the folders were last synced.
    unsynced: bool,
    /// The same for the folders above it: the folder's own name and the stub's.
    parents_unsynced: bool,
    /// `<uid>.json` still is a whole cache: the stub takes its place only once the folder is
    /// written and read back.
    moving: bool,
}

/// What the model had at one look.
struct Look {
    head: Snapshot<()>,
    /// The conversations that have messages to cache.
    cached: HashSet<ConvId>,
    /// Those whose file may differ.
    fresh: Vec<(ConvId, u64, Chat)>,
    /// The conversations without messages to cache.
    other: Vec<ConvId>,
    rows: Option<Vec<Row>>,
    people: Option<Vec<Profile>>,
    /// [`State::profiles_rev`] of the profiles looked at.
    people_rev: u64,
    /// The conversations in which messages disappeared.
    expired: Vec<ConvId>,
}

fn row(state: &State, conv: &ConvId) -> Option<Row> {
    let mut conversation = state.conversation(conv)?.clone();
    conversation.rev = 0;
    Some(Row {
        mentioned: state.cached_mention(conv),
        segment: state.cached_segment(conv).cloned(),
        conversation,
    })
}

fn row_is(state: &State, conv: &ConvId, row: &Row) -> bool {
    state
        .conversation(conv)
        .is_some_and(|c| c.same_stored(&row.conversation))
        && state.cached_mention(conv) == row.mentioned
        && state.cached_segment(conv) == row.segment.as_ref()
}

impl Disk {
    /// Looks at what is in the account's folder.
    fn open(data_dir: &Path, account: &(String, u64)) -> Option<Self> {
        let dir = path_for(data_dir, &account.0)?;
        let single = single_path(&dir);
        if !super::sealed::step_aside(&dir) {
            return None;
        }
        let (stub, moving) = match store::read_single(&single) {
            Single::Missing => (None, false),
            Single::Stub(hidden) => (Some(Stubbed(hidden)), false),
            Single::Cache(_) => (None, true),
            Single::Unreadable if store::set_aside(&single) => (None, false),
            Single::Unreadable => return None,
        };
        let salt = match store::read_index(&dir) {
            Ok(index) => Some(index.salt),
            Err(store::Unusable::Empty) => None,
            Err(store::Unusable::Damaged) if store::set_aside(&dir) => None,
            Err(store::Unusable::Damaged) => return None,
        };
        // Text an interrupted write left, possibly of messages that are gone since.
        for name in store::temporary_files(&dir) {
            // A folder under such a name is not zalor's: left where it is.
            drop(fs::remove_file(dir.join(name)));
        }
        let chats = store::chat_files(&dir)
            .unwrap_or_default()
            .into_iter()
            .map(|name| {
                let digest = Digest::of_file(&dir.join(&name));
                (name, digest)
            })
            .collect();
        Some(Self {
            account: account.clone(),
            index: Digest::of_file(&dir.join(INDEX)),
            rows: Digest::of_file(&dir.join(ROWS)),
            people: Digest::of_file(&dir.join(PEOPLE)),
            organizer: Digest::of_file(&dir.join(ORGANIZER)),
            arrangement: Digest::of_file(&dir.join(ARRANGEMENT)),
            salt: salt.unwrap_or_else(store::new_salt),
            chats,
            dir,
            single,
            made: HashMap::new(),
            empty: HashMap::new(),
            names: HashMap::new(),
            forgotten: HashSet::new(),
            rows_made: None,
            people_made: None,
            people_rev: None,
            stub,
            sealed: false,
            unsynced: true,
            parents_unsynced: true,
            moving,
        })
    }

    /// Compares the model with what was written. Holds the model's lock, so it copies only
    /// what differs.
    fn look(&mut self, state: &State, head: Snapshot<()>) -> Look {
        let mut cached = HashSet::new();
        let mut fresh = Vec::new();
        for (conv, window) in state.cached_windows() {
            if cached.len() == MAX_CACHED_CONVERSATIONS {
                break;
            }
            let stamp = window.stamp();
            if self.empty.get(conv) == Some(&stamp) {
                continue;
            }
            let ttls = state.cached_ttls(window);
            // A new mark does not change the window's stamp.
            let unencrypted = state.cached_unencrypted(window);
            if self.made.get(conv).is_some_and(|made| {
                made.stamp == stamp
                    && made.chat.ttls == ttls
                    && made.chat.unencrypted == unencrypted
                    && row_is(state, conv, &made.chat.row)
            }) {
                cached.insert(conv.clone());
                continue;
            }
            let Some(messages) = CachedMessages::newest(conv, window, MESSAGES_PER_CONVERSATION)
            else {
                self.empty.insert(conv.clone(), stamp);
                continue;
            };
            let Some(row) = row(state, conv) else {
                continue;
            };
            cached.insert(conv.clone());
            let chat = Chat {
                row,
                messages: messages.messages,
                ttls,
                unencrypted,
            };
            fresh.push((conv.clone(), stamp, chat));
        }

        let other: Vec<ConvId> = state
            .conversations()
            .filter(|c| !cached.contains(&c.id))
            .map(|c| c.id.clone())
            .collect();
        // A row left in `rows` for a conversation that has a file now would keep its old
        // line on disk.
        let rows_differ = self.rows_made.as_ref().is_none_or(|made| {
            made.keys()
                .any(|conv| cached.contains(conv) || state.conversation(conv).is_none())
                || other
                    .iter()
                    .any(|conv| made.get(conv).is_none_or(|r| !row_is(state, conv, r)))
        });
        let rows = rows_differ.then(|| {
            let mut rows: Vec<Row> = other.iter().filter_map(|c| row(state, c)).collect();
            rows.sort_by(|a, b| a.conversation.id.cmp(&b.conversation.id));
            rows
        });
        let profiles = state.cached_profiles();
        // Comparing 100,000 of them takes longer than all the rest of the look.
        let people_rev = state.profiles_rev();
        let people_differ = self.people_rev != Some(people_rev)
            && self.people_made.as_ref().is_none_or(|made| {
                made.len() != profiles.len()
                    || state
                        .cached_profiles()
                        .any(|p| made.get(&p.user_id) != Some(p))
            });
        if !people_differ {
            self.people_rev = Some(people_rev);
        }
        let people = people_differ.then(|| {
            let mut people: Vec<Profile> = profiles.cloned().collect();
            people.sort_by(|a, b| a.user_id.cmp(&b.user_id));
            people
        });
        Look {
            head,
            cached,
            fresh,
            other,
            rows,
            people,
            people_rev,
            expired: state.expired_in().cloned().collect(),
        }
    }

    /// Whether the files are still the size they were written: another process may remove or
    /// truncate them.
    fn intact(&self) -> bool {
        let whole = |path: PathBuf, digest: Option<Digest>| {
            digest.is_none_or(|digest| {
                // The digest is of the words; a sealed file is longer by its wrapping.
                let sealed = zalo_client::at_rest::sealed_len(digest.len());
                fs::symlink_metadata(path)
                    .is_ok_and(|m| m.len() == digest.len() || m.len() == sealed)
            })
        };
        (self.stub.is_none() || fs::symlink_metadata(&self.single).is_ok())
            && whole(self.dir.join(INDEX), self.index)
            && whole(self.dir.join(ROWS), self.rows)
            && whole(self.dir.join(PEOPLE), self.people)
            && whole(self.dir.join(ORGANIZER), self.organizer)
            && whole(self.dir.join(ARRANGEMENT), self.arrangement)
            && self
                .chats
                .iter()
                .all(|(name, digest)| whole(self.dir.join(name), *digest))
    }

    /// Removes every copy that was set aside and could hold a message that is gone from one of
    /// `expired`: that conversation's own file, and any copy that names it. Other damaged
    /// files stay.
    fn forget_copies(&mut self, expired: &[ConvId]) {
        let new: Vec<&ConvId> = expired
            .iter()
            .filter(|conv| !self.forgotten.contains(*conv))
            .collect();
        if new.is_empty() {
            return;
        }
        // As the files write it, with its quotes: `u:1` is not in `"u:12"`.
        let ids: Vec<Vec<u8>> = new.iter().filter_map(|c| encode(c).ok()).collect();
        for conv in &new {
            let name = self.name(conv);
            let file = self.dir.join(name);
            for suffix in ASIDE_SUFFIXES {
                store::remove_path(&store::beside(&file, suffix));
            }
        }
        let legacy = self.dir.parent().and_then(Path::parent);
        let legacy = legacy.map(|data| data.join(LEGACY_FILE));
        let files = [self.dir.join(ROWS), self.single.clone()];
        for file in files.into_iter().chain(legacy) {
            for suffix in ASIDE_SUFFIXES {
                remove_naming(&store::beside(&file, suffix), &ids);
            }
        }
        // The messages that could not be applied.
        let kept = fs::read_dir(self.dir.join(store::ASIDE));
        for entry in kept.into_iter().flatten().flatten() {
            remove_naming(&entry.path(), &ids);
        }
        // The whole folders that were set aside.
        for suffix in ASIDE_SUFFIXES {
            let copy = store::beside(&self.dir, suffix);
            if !store::is_real_dir(&copy) {
                remove_naming(&copy, &ids);
                continue;
            }
            for entry in fs::read_dir(&copy).into_iter().flatten().flatten() {
                remove_naming(&entry.path(), &ids);
            }
        }
        self.forgotten.extend(new.into_iter().cloned());
    }

    fn name(&mut self, conv: &ConvId) -> String {
        self.names
            .entry(conv.clone())
            .or_insert_with(|| store::chat_name(&self.salt, conv))
            .clone()
    }

    fn write_stub(&mut self, hidden: &Stubbed) -> io::Result<()> {
        if self.stub.as_ref() != Some(hidden) {
            write_file(&self.single, &store::stub(hidden.0.clone())?)?;
            self.parents_unsynced = true;
            self.stub = Some(Stubbed(hidden.0.clone()));
        }
        Ok(())
    }

    fn part(
        dir: &Path,
        name: &str,
        on_disk: &mut Option<Digest>,
        unsynced: &mut bool,
        bytes: &[u8],
    ) -> io::Result<()> {
        let digest = Digest::of(bytes);
        if *on_disk != Some(digest) {
            write_file(&dir.join(name), bytes)?;
            *on_disk = Some(digest);
            *unsynced = true;
        }
        Ok(())
    }

    /// Writes the conversation files in `batch`; only then are they remembered as written.
    fn flush(&mut self, batch: &mut Vec<Pending>) -> io::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let files: Vec<(&str, &[u8])> = batch
            .iter()
            .map(|p| (p.name.as_str(), p.bytes.as_slice()))
            .collect();
        self.unsynced = true;
        if let Err(e) = write_files(&self.dir, &files) {
            // Some may have been renamed: what these hold is not known any more.
            for pending in batch.drain(..) {
                self.chats.insert(pending.name, None);
            }
            return Err(e);
        }
        for pending in batch.drain(..) {
            let digest = Some(Digest::of(&pending.bytes));
            self.chats.insert(pending.name, digest);
            self.made.insert(pending.conv, pending.made);
        }
        Ok(())
    }

    /// Puts the names of everything written on the disk too.
    fn sync(&mut self) -> io::Result<()> {
        if self.unsynced {
            sync_dir(&self.dir)?;
            self.unsynced = false;
        }
        if self.parents_unsynced {
            if let Some(caches) = self.dir.parent() {
                sync_dir(caches)?;
                if let Some(data) = caches.parent() {
                    sync_dir(data)?;
                }
            }
            self.parents_unsynced = false;
        }
        Ok(())
    }

    fn remove_chat(&mut self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.dir.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => {
                self.unsynced = true;
                self.chats.remove(name);
                Ok(())
            }
        }
    }

    /// Puts away what the model could not apply, into the folder's set-aside files. Each
    /// leaves `rejected` once it is written; `dropped` counts the older ones that made room.
    fn set_aside_rejected(
        &mut self,
        rejected: &mut Vec<Rejected>,
        dropped: &mut u32,
    ) -> io::Result<()> {
        while let Some(next) = rejected.first() {
            store::private_dir(&self.dir)?;
            *dropped += store::keep_aside(&self.dir, next)?;
            // A copy that a recall or a deletion has to take away again.
            let (Rejected::Live { conv, .. } | Rejected::Unparsed { conv, .. }) = next;
            self.forgotten.remove(conv);
            self.unsynced = true;
            rejected.remove(0);
        }
        Ok(())
    }

    /// The last step of the move from a single file: the folder is read back, then the file
    /// is replaced by the stub.
    fn finish_move(&mut self, hidden: &Stubbed) -> io::Result<()> {
        if self.moving {
            match store::read_folder(&self.dir) {
                Ok(folder) if folder.damaged.is_empty() => {
                    self.write_stub(hidden)?;
                    self.sync()?;
                    self.moving = false;
                }
                _ => return Err(io::Error::other("the moved chat cache does not read back")),
            }
        }
        Ok(())
    }

    fn write_organizer(&mut self, organizer: &Organizer) -> io::Result<()> {
        if !organizer.is_empty() {
            let bytes = encode(organizer)?;
            Self::part(
                &self.dir,
                ORGANIZER,
                &mut self.organizer,
                &mut self.unsynced,
                &bytes,
            )?;
        } else if self.organizer.is_some() {
            // Emptied by the user. What was never written or could not be read stays.
            store::remove_path(&self.dir.join(ORGANIZER));
            self.organizer = None;
            self.unsynced = true;
        }
        Ok(())
    }

    fn write_arrangement(&mut self, arrangement: &Arrangement) -> io::Result<()> {
        if !arrangement.is_empty() {
            let bytes = encode(arrangement)?;
            Self::part(
                &self.dir,
                ARRANGEMENT,
                &mut self.arrangement,
                &mut self.unsynced,
                &bytes,
            )?;
        } else if self.arrangement.is_some() {
            store::remove_path(&self.dir.join(ARRANGEMENT));
            self.arrangement = None;
            self.unsynced = true;
        }
        Ok(())
    }

    /// [`Self::write`] under `files`, which is let go between the steps so that a sign-in or
    /// a removal does not wait for all of it. Also returns whether the write stopped because
    /// account files were removed meanwhile.
    fn write_locked(
        &mut self,
        files: super::Files,
        look: Look,
        then: impl FnOnce(super::Pause) -> io::Result<()>,
    ) -> (io::Result<()>, bool) {
        files.with_pauses(|pause| self.write(look, pause).and_then(|()| then(pause)))
    }

    /// Writes what differs, in an order in which every step leaves a readable folder.
    fn write(&mut self, look: Look, pause: super::Pause) -> io::Result<()> {
        let Look {
            head,
            cached,
            fresh,
            other,
            rows,
            people,
            people_rev,
            expired,
        } = look;
        let hidden = Stubbed(head.hidden.clone());
        store::private_dir(&self.dir)?;
        if !self.moving {
            self.write_stub(&hidden)?;
        }
        pause()?;
        self.write_organizer(&head.organizer)?;
        self.write_arrangement(&head.arrangement)?;
        let index = encode(&Index::of(head, &self.salt))?;
        Self::part(
            &self.dir,
            INDEX,
            &mut self.index,
            &mut self.unsynced,
            &index,
        )?;
        pause()?;
        if let Some(people) = people {
            let bytes = encode(&people)?;
            Self::part(
                &self.dir,
                PEOPLE,
                &mut self.people,
                &mut self.unsynced,
                &bytes,
            )?;
            self.people_made = Some(people.into_iter().map(|p| (p.user_id.clone(), p)).collect());
            self.people_rev = Some(people_rev);
        }
        pause()?;
        let mut batch = Vec::new();
        for (conv, stamp, mut chat) in fresh {
            let name = self.name(&conv);
            let bytes = encode(&chat)?;
            chat.messages = Vec::new();
            let made = Made { stamp, chat };
            if self.chats.get(&name) == Some(&Some(Digest::of(&bytes))) {
                self.made.insert(conv, made);
                continue;
            }
            batch.push(Pending {
                conv,
                name,
                bytes,
                made,
            });
            if batch.len() == BATCH {
                self.flush(&mut batch)?;
                pause()?;
            }
        }
        self.flush(&mut batch)?;
        pause()?;
        self.made.retain(|conv, _| cached.contains(conv));

        let wanted: HashSet<String> = cached.iter().map(|c| self.name(c)).collect();
        let surplus: Vec<String> = self
            .chats
            .keys()
            .filter(|name| !wanted.contains(*name))
            .cloned()
            .collect();
        // A conversation that is gone loses its file first; one that only lost its messages
        // keeps it until its row is in `rows`.
        let emptied: HashSet<String> = if surplus.is_empty() {
            HashSet::new()
        } else {
            other.iter().map(|c| self.name(c)).collect()
        };
        for name in surplus.iter().filter(|n| !emptied.contains(*n)) {
            self.remove_chat(name)?;
        }
        pause()?;
        if let Some(rows) = rows {
            let bytes = encode(&rows)?;
            Self::part(&self.dir, ROWS, &mut self.rows, &mut self.unsynced, &bytes)?;
            self.rows_made = Some(
                rows.into_iter()
                    .map(|r| (r.conversation.id.clone(), r))
                    .collect(),
            );
        }
        for name in surplus.iter().filter(|n| emptied.contains(*n)) {
            self.remove_chat(name)?;
        }

        if !expired.is_empty() {
            self.forget_copies(&expired);
        }

        // Before anything else counts on these files: the file they were moved from, and the
        // queue cursors that pass their messages.
        self.sync()?;
        pause()?;

        self.finish_move(&hidden)?;
        Ok(())
    }
}

/// Removes `path` if it holds one of `ids`, or if that cannot be told.
fn remove_naming(path: &Path, ids: &[Vec<u8>]) {
    match store::read_file(path) {
        // Sealed and the key is not at hand: what cannot be read is not deleted.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
        Ok(bytes)
            if !ids
                .iter()
                .any(|id| bytes.windows(id.len()).any(|w| w == id)) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => store::remove_path(path),
    }
}

/// The history is checked against its limits after this much was added to it.
const ENFORCE_EVERY: u64 = 4 << 20;

/// What is still to go into the message history.
#[derive(Default)]
struct Unstored {
    ops: Vec<HistoryOp>,
    /// Whose they are.
    owner: Option<(String, u64)>,
    added: u64,
    /// [`State::history_mark`] of the newest of `ops`, and of the newest written: what the
    /// model may let go of.
    mark: u64,
    done: u64,
    /// `ops` start with what was loaded before the history existed.
    seeding: bool,
    /// What was last enforced, and on whose history.
    enforced: Option<((String, u64), HistoryKeep, Option<HistoryKeep>)>,
    /// Whose disagreement about the limits was told already.
    asked: Option<String>,
    /// The user is to be asked which limits to keep.
    ask: bool,
    /// Conversations something was removed from: their other copies are to lose it.
    scrub: Vec<ConvId>,
}

impl Unstored {
    fn take(&mut self, account: &(String, u64), history: &History, state: &mut State) {
        if self.owner.as_ref() != Some(account) {
            self.ops.clear();
            self.seeding = false;
            self.scrub.clear();
            self.owner = Some(account.clone());
        }
        if !state.keeps_history() {
            return;
        }
        // A new history starts with what is loaded. Until that is all written, also after a
        // restart, it is taken again: what leaves the cache would be in neither.
        if !self.seeding && !history.seeded() {
            let mut seed = state.history_seed();
            seed.append(&mut self.ops);
            self.ops = seed;
            self.seeding = true;
        }
        self.ops.append(&mut state.take_history_ops());
        self.mark = state.history_mark();
    }

    /// What a write leaves to do without the files' lock.
    fn follow_up(&mut self, model: &SharedModel, data_dir: &Path, uid: &str) {
        if std::mem::take(&mut self.ask) {
            model.lock().state_mut().apply(ClientEvent::Error {
                message: zalor_ui::i18n::t("history.limits_ask").into(),
            });
        }
        crate::real::scrub::removed(data_dir, uid, &std::mem::take(&mut self.scrub));
    }

    /// Writes what was taken, then applies the limits when they are new or enough was added.
    fn write(&mut self, history: &History, pause: super::Pause) -> io::Result<()> {
        self.added += history.apply_pausing(&self.ops, pause)?;
        for op in &self.ops {
            let conv = match op {
                HistoryOp::Recall { conv, .. }
                | HistoryOp::Delete { conv, .. }
                | HistoryOp::DropChat { conv, .. } => conv,
                HistoryOp::Put { conv, message, .. } if message.body == MessageBody::Recalled => {
                    conv
                }
                _ => continue,
            };
            if !self.scrub.contains(conv) {
                self.scrub.push(conv.clone());
            }
        }
        // Not `clear`: the first write's list holds every cached message.
        self.ops = Vec::new();
        self.done = self.mark;
        let seeded = self.seeding;
        if self.seeding {
            history.set_seeded()?;
            self.seeding = false;
        }
        let set = crate::real::file_prefs::current().history_keep();
        // The new history takes the limits it was made under.
        if seeded && history.limits().is_ok_and(|kept| kept.is_none()) {
            history.set_limits(set)?;
        }
        let kept = history.limits().ok().flatten();
        let now = self.owner.clone().map(|owner| (owner, set, kept));
        if self.enforced != now || self.added >= ENFORCE_EVERY {
            // What was added is on the disk: a failure here holds up no acknowledgement.
            let done = history.agreed(set).and_then(|agreed| {
                let limits = if agreed == Agreed::Yes {
                    Limits::from(set)
                } else {
                    // Only what has disappeared goes.
                    Limits::default()
                };
                // Limits wait for the key where they cannot be read: applied again at the next start.
                let _ = history.enforce_pausing(limits, super::now_ms(), pause)?;
                Ok(agreed)
            });
            match done {
                Ok(agreed) => {
                    let uid = self.owner.as_ref().map(|o| o.0.clone());
                    if agreed != Agreed::Yes && self.asked != uid {
                        self.asked = uid;
                        self.ask = true;
                    }
                    self.enforced = now;
                    self.added = 0;
                }
                Err(e) => log::warn!("cannot bound the message history: {}", e.kind()),
            }
        }
        Ok(())
    }
}

/// The state of the background writer.
pub(super) struct Writer {
    /// Whose cache is in the model, and since which [`State::data_epoch`].
    account: Option<(String, u64)>,
    /// [`State::changes`] that is on disk.
    pub(super) written: Option<u64>,
    /// The same, when the files hold it: `written` also moves past what is not to be written.
    durable: Option<u64>,
    disk: Option<Disk>,
    marks: Unacknowledged,
    history: Unstored,
    /// Taken from the model and not yet put away.
    rejected: Vec<Rejected>,
    /// The account this run started with.
    pub(super) at_start: Option<String>,
    /// The sealed cache of [`Self::at_start`] was not in the model at the start: it is looked
    /// for until it is, or somebody signs in.
    pub(super) late: bool,
    /// Sealed folders that are in the model and not yet known to be on the disk.
    joining: Vec<join::Joining>,
    /// The account they are of.
    joining_uid: String,
}

impl Writer {
    pub(super) fn new(account: Option<(String, u64)>) -> Self {
        Self {
            account,
            written: None,
            durable: None,
            disk: None,
            marks: Unacknowledged::default(),
            history: Unstored::default(),
            rejected: Vec::new(),
            at_start: None,
            late: false,
            joining: Vec::new(),
            joining_uid: String::new(),
        }
    }

    /// The account whose sealed folders could be taken in: the one signed in, else the one the
    /// run started with while nobody has been.
    fn joinable(&self, model: &SharedModel) -> Option<String> {
        let core = model.lock();
        let state = core.state();
        match state.account() {
            // Only once its plain cache is in the model (`read_back`).
            Some(a) => self
                .account
                .as_ref()
                .filter(|o| o.0 == a.user_id.as_str() && o.1 == state.data_epoch())
                .map(|o| o.0.clone()),
            None => self
                .at_start
                .clone()
                .filter(|_| state.signed_out_by_user().is_none()),
        }
    }

    /// Whether a sealed folder waits for its key or for a write.
    pub(super) fn awaits(&self, model: &SharedModel, data_dir: &Path) -> bool {
        !self.joining.is_empty()
            || self
                .joinable(model)
                .is_some_and(|uid| super::waiting(data_dir, &uid))
    }

    /// Reads the cache in place once the key that was still awaited at the start is there, so
    /// that the chats show before anybody has signed in.
    fn read_late(&mut self, model: &SharedModel, data_dir: &Path) {
        if !self.late {
            return;
        }
        {
            let core = model.lock();
            let state = core.state();
            // A sign-in reads it itself (`read_back`).
            if state.account().is_some() || state.signed_out_by_user().is_some() {
                self.late = false;
                return;
            }
        }
        let Some(uid) = self.at_start.clone() else {
            self.late = false;
            return;
        };
        if zalo_client::at_rest::key(data_dir, &uid).is_none() {
            return;
        }
        self.late = false;
        let files = super::files(data_dir);
        let signed_out = super::signed_out_note(data_dir, &uid).exists();
        drop(files);
        if signed_out {
            return;
        }
        let Ok(Some(snapshot)) = super::open_account(data_dir, &uid) else {
            return;
        };
        let mut core = model.lock();
        let state = core.state_mut();
        if state.account().is_none() {
            state.apply(ClientEvent::Restored(Box::new(snapshot)));
            self.account = Some((uid, state.data_epoch()));
            // Nothing new to write: what is in the model is what was read.
        }
    }

    fn join(&mut self, model: &SharedModel, data_dir: &Path) {
        if !self.joining.is_empty() {
            return;
        }
        let Some(uid) = self.joinable(model) else {
            return;
        };
        if !super::waiting(data_dir, &uid) {
            return;
        }
        // Held so that no removal comes between the read and the model.
        let files = super::files(data_dir);
        self.joining = join::take_in(model, data_dir, &uid);
        drop(files);
        if self.joining.is_empty() {
            return;
        }
        // What the model holds now is to be written, whoever signed in.
        let core = model.lock();
        let state = core.state();
        if let Some(a) = state.account() {
            self.account = Some((a.user_id.as_str().to_owned(), state.data_epoch()));
        }
        drop(core);
        self.joining_uid = uid;
        self.written = None;
    }

    /// Puts the cache of an account that has just signed in into the model, before anything is
    /// written over it. Returns `false` when something is in the way.
    fn read_back(&mut self, model: &SharedModel, data_dir: &Path) -> bool {
        let signed_in = {
            let core = model.lock();
            let state = core.state();
            let uid = state.account().map(|a| a.user_id.as_str().to_owned());
            uid.map(|uid| (uid, state.data_epoch()))
        };
        let Some(signed_in) = signed_in else {
            return true;
        };
        if self
            .at_start
            .as_ref()
            .is_some_and(|uid| *uid != signed_in.0)
        {
            self.forget_start();
        }
        if self.account.as_ref() == Some(&signed_in) {
            return true;
        }
        self.disk = None;
        // What could not be put away belongs to the account before.
        self.rejected.clear();
        let Ok(snapshot) = open_account(data_dir, &signed_in.0) else {
            return false;
        };
        if let Some(snapshot) = snapshot {
            let mut core = model.lock();
            let state = core.state_mut();
            if state.account().map(|a| a.user_id.as_str()) != Some(signed_in.0.as_str()) {
                return false;
            }
            state.apply(ClientEvent::Restored(Box::new(snapshot)));
        }
        self.account = Some(signed_in);
        true
    }

    /// What [`Self::tick`] returns when the model has not changed since the files were written.
    fn unchanged(&mut self, model: &SharedModel) -> Option<bool> {
        let mut core = model.lock();
        let state = core.state_mut();
        if self.written != Some(state.changes()) {
            return None;
        }
        // Marks of events that changed nothing: covered by what is on the disk, or by nothing
        // that will ever be written.
        let marks = state.take_save_marks();
        let durable = self.durable == self.written;
        drop(core);
        if !durable {
            self.marks.clear();
            return Some(true);
        }
        self.marks.take(self.account.as_ref(), marks);
        Some(self.marks.on_disk())
    }

    /// Writes what an account had when another took over ([`State::on_leave`]), the way every
    /// write goes: what was set aside stays. No mark is called for it, so the server delivers
    /// again what was not on the disk before. Nothing of the account stays in this writer.
    pub(super) fn leave(&mut self, data_dir: &Path, leaving: Leaving) {
        let uid = leaving.snapshot.account.user_id.as_str().to_owned();
        let read_back = self.account.as_ref().is_some_and(|a| a.0 == uid);
        let mut rejected = leaving.rejected;
        if read_back {
            rejected.append(&mut self.rejected);
        }
        let mut unstored = std::mem::take(&mut self.history);
        if unstored.owner.as_ref().is_none_or(|o| o.0 != uid) {
            unstored.ops.clear();
        }
        unstored.ops.extend(leaving.history);
        // Not the account this run started with any more: its sealed folders wait for its
        // next sign-in.
        self.forget_start();
        self.account = None;
        self.disk = None;
        self.written = None;
        self.durable = None;
        self.rejected.clear();
        self.marks.clear();
        let Some(folder) = path_for(data_dir, &uid) else {
            return;
        };
        let files = super::files(data_dir);
        if files.signed_out(&folder) {
            return;
        }
        // What was removed from the photo texts since the last write.
        if let Some(gone) = &leaving.photo_gone {
            super::photo_text::note(data_dir, &uid, gone);
        }
        // Signed in a moment ago, its folder not read into the model yet: the model has less
        // than the folder, which stays as it is.
        let partial = !read_back && folder.exists();
        let account = (uid, 0);
        let Some(mut disk) = Disk::open(data_dir, &account) else {
            return;
        };
        let history = History::open(data_dir, &account.0);
        let mut dropped = 0;
        let written = disk
            .set_aside_rejected(&mut rejected, &mut dropped)
            .and_then(|()| {
                let mut state = State::new();
                state.apply(ClientEvent::Restored(Box::new(leaving.snapshot)));
                // What the restore itself could not apply.
                disk.set_aside_rejected(&mut state.take_rejected(), &mut dropped)?;
                let head = state.cache_head().filter(|_| !partial);
                let Some(head) = head else {
                    // The history still hears of what was recalled and deleted.
                    return history
                        .as_ref()
                        .map_or(Ok(()), |history| unstored.write(history, &mut || Ok(())));
                };
                let mut look = disk.look(&state, head);
                look.expired = leaving.expired;
                disk.write_locked(files, look, |pause| {
                    history
                        .as_ref()
                        .map_or(Ok(()), |history| unstored.write(history, pause))
                })
                .0
            });
        crate::real::scrub::removed(data_dir, &account.0, &std::mem::take(&mut unstored.scrub));
        if let Err(e) = written {
            log::warn!("cannot save the chat cache: {}", e.kind());
        }
    }

    /// The account the run started with is not looked after any more.
    fn forget_start(&mut self) {
        self.at_start = None;
        self.late = false;
        self.joining.clear();
    }

    /// Brings the files up to date and calls the marks of what they hold. `false` when that
    /// is not done and has to be tried again.
    #[allow(clippy::too_many_lines)] // one pass, step by step
    pub(super) fn tick(&mut self, model: &SharedModel, data_dir: &Path) -> bool {
        // Somebody else touched the files: look at them again.
        if self.disk.as_ref().is_some_and(|disk| !disk.intact()) {
            self.disk = None;
            self.written = None;
            self.durable = None;
        }
        self.read_late(model, data_dir);
        self.join(model, data_dir);
        if let Some(done) = self.unchanged(model) {
            return done;
        }
        // Photo search turned off: whoever is signed in, or nobody.
        let erase = model.lock().state_mut().take_photo_erase();
        if erase && !super::photo_text::erase(data_dir) {
            model.lock().state_mut().photo_erase_failed();
        }
        if !self.read_back(model, data_dir) {
            self.marks.report(model, true);
            return false;
        }
        let (changes, account, signed_out, signed_in) = {
            let core = model.lock();
            let state = core.state();
            let account = state.cache_head().map(|head| {
                let uid = head.account.user_id.as_str().to_owned();
                (uid, state.data_epoch())
            });
            (
                state.changes(),
                account,
                state.signed_out_by_user().map(|u| u.as_str().to_owned()),
                state.account().is_some(),
            )
        };
        let Some(account) = account else {
            // Nobody is signed in. Only the user's sign-out removes chats.
            if let Some(uid) = signed_out {
                remove_account(data_dir, &uid);
            }
            self.account = None;
            self.disk = None;
            return self.skip(model, changes);
        };
        // Its cache is not in the model: nothing to write it from. Or not a plain id: nothing
        // can be stored.
        // Somebody signed in after `read_back` looked: the next look reads that folder.
        if signed_in && self.account.as_ref() != Some(&account) {
            return false;
        }
        let folder = path_for(data_dir, &account.0);
        let Some(folder) = folder.filter(|_| self.account.as_ref() == Some(&account)) else {
            return self.skip(model, changes);
        };
        crate::real::scrub::at_start(data_dir, &account.0);
        super::photo_text::load_once(model, data_dir, &account);
        // Held from the look to the last file: a removal is before the one or after the other.
        let files = super::files(data_dir);
        if files.signed_out(&folder) {
            self.disk = None;
            drop(files);
            return self.skip(model, changes);
        }
        if self.disk.as_ref().is_none_or(|d| d.account != account) {
            // Outside the lock: it reads every file once.
            self.disk = Disk::open(data_dir, &account);
        }
        let Some(disk) = self.disk.as_mut() else {
            drop(files);
            self.marks.report(model, true);
            return false;
        };
        // Once per account and run, as soon as there is a key: files that do not change would
        // else stay plain. Under the files' lock, so that nothing removed comes back.
        if !disk.sealed && zalo_client::at_rest::key(data_dir, &account.0).is_some() {
            match super::sealed::seal_folder(&disk.dir) {
                Ok(()) => disk.sealed = true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("cannot encrypt the chat cache yet: {}", e.kind()),
            }
        }
        let history = History::open(data_dir, &account.0);
        let max_days = crate::real::file_prefs::current().history_keep().max_days;
        let (changes, look, photos, noted, photos_read) = {
            let mut core = model.lock();
            let state = core.state_mut();
            let head = state.cache_head().filter(|head| {
                head.account.user_id.as_str() == account.0 && state.data_epoch() == account.1
            });
            let Some(head) = head else {
                return false;
            };
            // With the look, under one lock: what a mark covers is in it, or in what is to be
            // set aside.
            self.rejected.extend(state.take_rejected());
            self.marks
                .take(self.account.as_ref(), state.take_save_marks());
            if let Some(history) = &history {
                self.history.take(&account, history, state);
            }
            let kept = super::photo_text::not_before(max_days, super::now_ms());
            let photos = state.take_photo_texts(kept);
            let noted = state.take_photo_gone();
            let read = state.photo_texts_loaded();
            (state.changes(), disk.look(state, head), photos, noted, read)
        };
        let mut photos_done = photos.is_none();
        let mut note_done = noted.is_none();
        let mut dropped = 0;
        let unstored = &mut self.history;
        let (written, removed) = disk
            .set_aside_rejected(&mut self.rejected, &mut dropped)
            .map_or_else(
                |e| (Err(e), false),
                |()| {
                    // The history last: nothing is acknowledged while it or a file fails.
                    disk.write_locked(files, look, |pause| {
                        if let Some(list) = &photos {
                            photos_done = super::photo_text::write(data_dir, &account.0, list);
                        }
                        if let Some(gone) = &noted {
                            note_done = super::photo_text::note(data_dir, &account.0, gone);
                        }
                        if photos_read && photos_done {
                            super::photo_text::forget_note(data_dir, &account.0);
                        }
                        history
                            .as_ref()
                            .map_or(Ok(()), |history| unstored.write(history, pause))
                    })
                },
            );
        if !photos_done {
            model.lock().state_mut().photo_texts_not_stored();
        }
        model.lock().state_mut().history_written(self.history.done);
        if !note_done {
            model.lock().state_mut().photo_gone_not_stored();
        }
        let damaged = history.as_ref().is_some_and(History::take_damaged);
        tell_losses(model, dropped, damaged);
        self.history.follow_up(model, data_dir, &account.0);
        if removed {
            // What this write was made from may be gone: the next one reads the folder again.
            self.disk = None;
            return false;
        }
        match written {
            Ok(()) => {
                if !self.joining.is_empty()
                    && self.joining_uid == account.0
                    && let Some(folder) = path_for(data_dir, &account.0)
                {
                    let files = super::files(data_dir);
                    join::settle(
                        data_dir,
                        &account.0,
                        &folder,
                        std::mem::take(&mut self.joining),
                    );
                    drop(files);
                }
                self.written = Some(changes);
                self.durable = self.written;
                self.marks.report(model, false);
                self.marks.on_disk()
            }
            // Nothing is acknowledged, and the client stops reading at its bound.
            Err(e) => {
                log::warn!("cannot save the chat cache: {}", e.kind());
                self.marks.report(model, true);
                false
            }
        }
    }

    /// What the model holds is not to be written: its marks are never called, and nothing is
    /// left to do until it changes.
    fn skip(&mut self, model: &SharedModel, changes: u64) -> bool {
        self.joining.clear();
        {
            let mut core = model.lock();
            drop(core.state_mut().take_save_marks());
            drop(core.state_mut().take_history_ops());
            core.state_mut().history_lost();
        }
        self.history.ops.clear();
        self.marks.clear();
        self.rejected.clear();
        drop(model.lock().state_mut().take_rejected());
        self.written = Some(changes);
        self.durable = None;
        true
    }
}

/// What a pass could not keep, or found damaged, for the user to be told.
fn tell_losses(model: &SharedModel, unkept: u32, damaged: bool) {
    let mut core = model.lock();
    core.state_mut().note_unkept(unkept);
    if damaged {
        core.state_mut().apply(ClientEvent::Error {
            message: zalor_ui::i18n::t("history.damaged").into(),
        });
    }
}
