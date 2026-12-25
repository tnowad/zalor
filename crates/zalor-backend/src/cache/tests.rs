use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use zalor_model::group_admin::AdminEvent;
use zalor_model::vanish::VanishEvent;
use zalor_model::{
    Account, Attachment, AttachmentKind, Command, ConvId, Conversation, ConversationKind,
    IncomingMessage, ListEvent, MessageBody, MsgId, Profile, Reactions, SaveMark, Timestamp,
    UserId,
};
use zalor_ui::{CommandSink, ModelOptions};

use super::store::{chat_name, read_index};
use super::*;

/// Records every command; a network call would show up here.
struct Recorder(Arc<Mutex<Vec<Command>>>);

impl CommandSink for Recorder {
    fn send(&self, command: Command) -> bool {
        self.0.lock().unwrap().push(command);
        true
    }
}

pub(super) fn quiet_model() -> (SharedModel, Arc<Mutex<Vec<Command>>>) {
    let sent = Arc::default();
    let options = ModelOptions {
        auto_start_login: false,
        ..ModelOptions::default()
    };
    (
        SharedModel::new(Box::new(Recorder(Arc::clone(&sent))), &options),
        sent,
    )
}

pub(super) fn apply(model: &SharedModel, event: ClientEvent) {
    model.lock().state_mut().apply(event);
}

pub(super) fn account(uid: &str) -> Account {
    Account {
        user_id: UserId::new(uid),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }
}

fn group(id: &str, at: i64) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Group { member_count: 3 },
        format!("Team {id}"),
    );
    c.last_activity = Timestamp(at);
    c
}

fn message(id: &str, ts: i64) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("an"),
        ts: Timestamp(ts),
        body: MessageBody::Text(format!("hello {id}")),
        reactions: Reactions::default(),
    }
}

fn receive(model: &SharedModel, conv: &str, id: &str) {
    apply(
        model,
        ClientEvent::MessageReceived {
            conv: ConvId::new(conv),
            message: message(id, 10_000),
        },
    );
}

/// Account `uid` with two chats that have messages (`g:1`: 120, `g:2`: one), one without
/// (`g:3`), a known hidden set and a name.
fn populated_as(uid: &str) -> SharedModel {
    let (model, _) = quiet_model();
    apply(&model, ClientEvent::LoggedIn(account(uid)));
    apply(
        &model,
        ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new("g:3")])),
    );
    apply(
        &model,
        ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("an"),
            display_name: "An".into(),
            avatar_url: None,
        }]),
    );
    apply(
        &model,
        ClientEvent::ConversationsLoaded(vec![
            group("g:1", 500),
            group("g:2", 400),
            group("g:3", 300),
        ]),
    );
    for (conv, count) in [("g:1", 120), ("g:2", 1)] {
        apply(
            &model,
            ClientEvent::HistoryLoaded {
                conv: ConvId::new(conv),
                messages: (0..count)
                    .map(|i| message(&format!("{}{i}", &conv[2..]), i))
                    .collect(),
                has_older: true,
            },
        );
    }
    model
}

pub(super) fn populated() -> SharedModel {
    populated_as("me")
}

fn dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("zalor-cache-{name}-"))
        .tempdir()
        .unwrap()
}

/// A writer for a model that holds `me`'s cache.
fn writer_for(model: &SharedModel) -> Writer {
    model.lock().state_mut().keep_history();
    let epoch = model.lock().state().data_epoch();
    Writer::new(Some(("me".into(), epoch)))
}

/// One look of a writer that starts now.
pub(super) fn save_model(model: &SharedModel, data: &Path) -> Writer {
    let mut writer = writer_for(model);
    writer.tick(model, data);
    writer
}

fn folder(data: &Path) -> PathBuf {
    path_for(data, "me").unwrap()
}

fn chat_file(data: &Path, conv: &str) -> PathBuf {
    let folder = folder(data);
    let Ok(index) = read_index(&folder) else {
        panic!("no index");
    };
    folder.join(chat_name(&index.salt, &ConvId::new(conv)))
}

/// Every file under `dir` with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        if entry.file_type().unwrap().is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.insert(entry.path(), fs::read(entry.path()).unwrap());
        }
    }
    found
}

/// What the cache holds, however it is laid out.
fn comparable(mut snapshot: Snapshot) -> Snapshot {
    for c in &mut snapshot.conversations {
        c.rev = 0;
    }
    snapshot.conversations.sort_by(|a, b| a.id.cmp(&b.id));
    snapshot.messages.sort_by(|a, b| a.conv.cmp(&b.conv));
    snapshot.unencrypted.sort();
    snapshot
}

pub(super) fn snapshot_of(model: &SharedModel) -> Snapshot {
    let snapshot = model.lock().state().snapshot(MESSAGES_PER_CONVERSATION);
    comparable(snapshot.unwrap())
}

fn loaded(data: &Path) -> Snapshot {
    comparable(load(&folder(data)).expect("readable"))
}

fn messages_in(snapshot: &Snapshot, conv: &str) -> usize {
    let conv = ConvId::new(conv);
    snapshot
        .messages
        .iter()
        .find(|m| m.conv == conv)
        .map_or(0, |m| m.messages.len())
}

/// The startup state comes from the cache with zero network: no command is sent, and the chat
/// list, the hidden set and the newest messages are there before any event arrives.
#[test]
fn startup_state_comes_from_the_cache_without_network() {
    let d = dir("startup");
    let saved = populated();
    save_model(&saved, d.path());

    let (model, sent) = quiet_model();
    assert_eq!(restore(&model, d.path()).as_deref(), Some("me"));
    let core = model.lock();
    let state = core.state();
    assert_eq!(state.account().unwrap().user_id.as_str(), "me");
    assert!(state.is_hidden(&ConvId::new("g:3")));
    assert!(!state.is_hidden(&ConvId::new("g:1")));
    assert_eq!(state.conversations().len(), 3);
    let window = state.messages(&ConvId::new("g:1")).unwrap();
    assert_eq!(window.len(), MESSAGES_PER_CONVERSATION);
    assert_eq!(MESSAGES_PER_CONVERSATION, 68, "new_msgcache.msgs_per_conv");
    assert_eq!(
        window.last().map(|m| m.body.clone()),
        Some(MessageBody::Text("hello 1119".into()))
    );
    drop(core);
    assert!(sent.lock().unwrap().is_empty(), "no command, so no network");
}

#[test]
fn the_folder_holds_what_a_snapshot_holds() {
    let d = dir("whole");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    receive(&model, "g:3", "900");
    receive(&model, "u:9", "901");
    writer.tick(&model, d.path());
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    // And the same when it is written in one go.
    save(&folder(d.path()), &snapshot_of(&model)).unwrap();
    assert_eq!(loaded(d.path()), snapshot_of(&model));
}

/// One new message writes one file; a start after it, or no change, writes none.
#[test]
fn only_what_changed_is_written() {
    let d = dir("changed");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    let before = files(d.path());
    receive(&model, "g:2", "902");
    writer.tick(&model, d.path());
    let after = files(d.path());
    let changed: Vec<&PathBuf> = after
        .iter()
        .filter(|(path, bytes)| before.get(*path) != Some(bytes))
        .map(|(path, _)| path)
        .collect();
    // And one segment of the history grows.
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert_eq!(changed[0], &chat_file(d.path(), "g:2"));
    assert!(changed[1].extension().is_some_and(|x| x == "seg"));
    assert_eq!(before.len(), after.len());

    // A second run finds the files right. "Not touched" shows as the old modification time.
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
    for path in after.keys() {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(long_ago).unwrap();
    }
    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    let mut writer = save_model(&next, d.path());
    writer.tick(&next, d.path());
    for path in after.keys() {
        assert_eq!(
            fs::metadata(path).unwrap().modified().unwrap(),
            long_ago,
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_conversation_without_messages_or_gone_loses_its_file() {
    let d = dir("gone");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    let (one, two) = (chat_file(d.path(), "g:1"), chat_file(d.path(), "g:2"));
    assert!(one.exists() && two.exists());
    apply(
        &model,
        ClientEvent::MessageDeleted {
            conv: ConvId::new("g:2"),
            msg: MsgId::new("20"),
        },
    );
    writer.tick(&model, d.path());
    assert!(!two.exists(), "nothing left to cache");
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    assert_eq!(loaded(d.path()).conversations.len(), 3, "its row stays");

    apply(
        &model,
        ClientEvent::GroupAdmin(AdminEvent::Left {
            conv: ConvId::new("g:1"),
        }),
    );
    writer.tick(&model, d.path());
    assert!(!one.exists());
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    let all: Vec<u8> = files(d.path()).into_values().flatten().collect();
    assert!(!String::from_utf8_lossy(&all).contains("hello 1119"));
}

#[test]
fn sign_out_removes_the_account_and_only_it() {
    let d = dir("signout");
    save(&path_for(d.path(), "other").unwrap(), &{
        let model = populated_as("other");
        snapshot_of(&model)
    })
    .unwrap();
    let model = populated();
    let mut writer = save_model(&model, d.path());
    fs::write(
        chat_file(d.path(), "g:1").with_extension("chat.unreadable"),
        "x",
    )
    .unwrap();
    apply(&model, ClientEvent::LoggedOut { reason: None });
    writer.tick(&model, d.path());
    for path in account_paths(d.path(), "me") {
        assert!(!path.exists(), "{}", path.display());
    }
    assert!(load(&path_for(d.path(), "other").unwrap()).is_some());
}

#[cfg(unix)]
#[test]
fn files_are_private_and_names_tell_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("mode");
    let model = populated();
    save_model(&model, d.path());
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d.path().join(DIR_NAME)), 0o700);
    assert_eq!(mode(&folder(d.path())), 0o700);
    let all = files(&d.path().join(DIR_NAME));
    let single = single_path(&folder(d.path()));
    assert_eq!(mode(&single), 0o600);
    assert_eq!(all.len(), 6, "stub, index, rows, people, two chats");
    for path in all.keys() {
        assert_eq!(mode(path), 0o600, "{}", path.display());
        let name = path.file_name().unwrap().to_str().unwrap();
        let fixed = ["index", "rows", "people", "me.json"].contains(&name);
        let hashed = name
            .strip_suffix(".chat")
            .is_some_and(|stem| stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(fixed || hashed, "{name}");
    }
    // The salt differs from folder to folder, so the same chat has another name elsewhere.
    let other = dir("mode-other");
    save_model(&model, other.path());
    assert_ne!(
        chat_file(d.path(), "g:1").file_name(),
        chat_file(other.path(), "g:1").file_name()
    );
}

#[test]
fn a_damaged_file_costs_what_it_holds_and_is_kept() {
    let d = dir("damaged");
    let model = populated();
    save_model(&model, d.path());
    let bad = chat_file(d.path(), "g:1");
    fs::write(&bad, "{ nope").unwrap();
    // Reading for the storage figures or an export changes nothing.
    let read = loaded(d.path());
    assert_eq!(
        (messages_in(&read, "g:1"), messages_in(&read, "g:2")),
        (0, 1)
    );
    assert!(bad.exists());

    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    assert_eq!(fs::read(beside(&bad, ".unreadable")).unwrap(), b"{ nope");
    assert!(!bad.exists());
    assert_eq!(next.lock().state().conversations().len(), 2);
    save_model(&next, d.path());
    assert!(beside(&bad, ".unreadable").exists(), "kept");

    for (name, left) in [("rows", 2), ("people", 3)] {
        let d = dir(name);
        save_model(&model, d.path());
        fs::write(folder(d.path()).join(name), "?").unwrap();
        let (next, _) = quiet_model();
        restore(&next, d.path()).unwrap();
        assert_eq!(next.lock().state().conversations().len(), left, "{name}");
        assert!(folder(d.path()).join(format!("{name}.unreadable")).exists());
    }
}

#[test]
fn a_damaged_index_keeps_the_whole_folder_aside() {
    let d = dir("index");
    let model = populated();
    save_model(&model, d.path());
    let chat = chat_file(d.path(), "g:1");
    fs::write(folder(d.path()).join("index"), "?").unwrap();
    let (next, _) = quiet_model();
    assert_eq!(restore(&next, d.path()), None);
    let aside = beside(&folder(d.path()), ".unreadable");
    assert!(aside.join(chat.file_name().unwrap()).exists());
    // Signing in writes a new folder beside it.
    save_model(&model, d.path());
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    assert!(aside.exists());
}

/// Each write stops at one file, as when the disk is full or the process dies there: what is
/// on disk stays readable, the hidden set is never older than the chats, and the next look
/// finishes.
#[test]
fn a_write_that_stops_anywhere_leaves_a_readable_cache() {
    let change = |model: &SharedModel| {
        apply(
            model,
            ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new("g:2")])),
        );
        apply(
            model,
            ClientEvent::ProfilesLoaded(vec![Profile {
                user_id: UserId::new("binh"),
                display_name: "Binh".into(),
                avatar_url: None,
            }]),
        );
        receive(model, "g:1", "910");
        apply(
            model,
            ClientEvent::ConversationsLoaded(vec![group("g:4", 100)]),
        );
    };
    let stops: [&dyn Fn(&Path) -> PathBuf; 5] = [
        &|data| single_path(&folder(data)),
        &|data| folder(data).join("index"),
        &|data| folder(data).join("people"),
        &|data| chat_file(data, "g:1"),
        &|data| folder(data).join("rows"),
    ];
    for (step, stop) in stops.iter().enumerate() {
        let d = dir("stops");
        let model = populated();
        let mut writer = save_model(&model, d.path());
        let before = loaded(d.path());
        // A folder in the way of the temporary file: that write fails.
        let block = beside(&stop(d.path()), ".tmp");
        fs::create_dir(&block).unwrap();
        change(&model);
        writer.tick(&model, d.path());
        let after = loaded(d.path());
        assert_eq!(messages_in(&after, "g:1"), 68, "step {step}");
        assert_eq!(messages_in(&after, "g:2"), 1, "step {step}");
        let stub = store::read_single(&single_path(&folder(d.path())));
        let Single::Stub(stub_hidden) = stub else {
            panic!("no stub at step {step}");
        };
        if step > 1 {
            let hidden = Some(vec![ConvId::new("g:2")]);
            assert_eq!(after.hidden, hidden, "step {step}");
            assert_eq!(stub_hidden, hidden, "step {step}");
        } else {
            assert_eq!(after.hidden, before.hidden, "step {step}");
        }
        fs::remove_dir(block).unwrap();
        writer.tick(&model, d.path());
        assert_eq!(loaded(d.path()), snapshot_of(&model), "step {step}");
    }
}

/// An earlier version's `<uid>.json` is moved; the move can be interrupted at any point.
#[test]
fn the_single_file_is_moved_into_the_folder() {
    let d = dir("move");
    let single = single_path(&folder(d.path()));
    let old = serde_json::to_vec(&snapshot_of(&populated())).unwrap();
    fs::create_dir_all(single.parent().unwrap()).unwrap();
    fs::write(&single, &old).unwrap();

    let (model, _) = quiet_model();
    assert_eq!(restore(&model, d.path()).as_deref(), Some("me"));
    let mut writer = writer_for(&model);
    // The disk is full half way: the old file stays, and stays the one that is read.
    fs::create_dir_all(folder(d.path()).join("rows.tmp")).unwrap();
    writer.tick(&model, d.path());
    assert_eq!(fs::read(&single).unwrap(), old);
    let (again, _) = quiet_model();
    restore(&again, d.path()).unwrap();
    assert_eq!(again.lock().state().conversations().len(), 3);
    assert!(folder(d.path()).exists(), "not yet wanted, not removed");

    fs::remove_dir(folder(d.path()).join("rows.tmp")).unwrap();
    writer.tick(&model, d.path());
    assert!(matches!(store::read_single(&single), Single::Stub(Some(_))));
    assert_eq!(
        loaded(d.path()),
        comparable(serde_json::from_slice(&old).unwrap())
    );
}

/// A "Not encrypted" mark is kept over a restart, also one that arrives after its message was
/// written (the mark does not change the window's stamp), and when the cache is written in one
/// go.
/// A message that opens after it was written as unreadable is written again, once, in its
/// place; no unread count moves with it.
#[test]
fn a_revealed_message_replaces_the_placeholder_on_disk() {
    let d = dir("revealed");
    let model = populated();
    let conv = ConvId::new("g:1");
    let mut placeholder = message("late", 10_000);
    placeholder.body = MessageBody::Text(zalor_model::e2ee::UNREADABLE_TEXT.into());
    apply(
        &model,
        ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: placeholder,
        },
    );
    let mut writer = save_model(&model, d.path());
    let before = loaded(d.path());
    let unread = |s: &Snapshot| s.conversations.iter().map(|c| c.unread).collect::<Vec<_>>();
    apply(
        &model,
        ClientEvent::MessageRevealed {
            conv: conv.clone(),
            msg: MsgId::new("late"),
            body: MessageBody::Text("opened".into()),
        },
    );
    writer.tick(&model, d.path());
    let after = loaded(d.path());
    assert_eq!(after, snapshot_of(&model));
    assert_eq!(unread(&after), unread(&before));
    assert_eq!(messages_in(&after, "g:1"), messages_in(&before, "g:1"));
    let held = after.messages.iter().find(|m| m.conv == conv).unwrap();
    let last = held.messages.last().unwrap();
    assert_eq!(last.server_id, MsgId::new("late"), "in its place");
    assert_eq!(last.body, MessageBody::Text("opened".into()));
}

#[test]
fn the_not_encrypted_mark_survives_a_restart() {
    let d = dir("unencrypted");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    let (early, late) = (MsgId::new("20"), MsgId::new("1119"));
    for id in [&early, &late] {
        apply(
            &model,
            ClientEvent::Unencrypted {
                msgs: vec![id.clone()],
            },
        );
        writer.tick(&model, d.path());
    }
    let marked = |data: &Path| {
        let (next, _) = quiet_model();
        restore(&next, data).unwrap();
        let core = next.lock();
        [&early, &late].map(|id| core.state().is_unencrypted(id))
    };
    assert_eq!(marked(d.path()), [true, true]);
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    save(&folder(d.path()), &snapshot_of(&model)).unwrap();
    assert_eq!(marked(d.path()), [true, true]);
}

/// An earlier version starts empty and knows no mark: what is kept of a 1-1 chat over its run
/// stays marked.
#[test]
fn a_kept_one_to_one_message_stays_marked_over_an_earlier_version() {
    let d = dir("unencrypted-older");
    let model = populated();
    receive(&model, "u:9", "950");
    let id = MsgId::new("950");
    apply(
        &model,
        ClientEvent::Unencrypted {
            msgs: vec![id.clone()],
        },
    );
    save_model(&model, d.path());
    let newer = serde_json::to_vec(&snapshot_of(&populated())).unwrap();
    fs::write(single_path(&folder(d.path())), newer).unwrap();
    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    let core = next.lock();
    assert!(core.state().is_unencrypted(&id));
    assert!(core.state().messages(&ConvId::new("u:9")).is_some());
}

/// An earlier version run after this one: it cannot take the stub for a cache, what it then
/// writes is the newest, and an account it removed stays removed.
#[test]
fn an_earlier_version_can_run_afterwards() {
    let d = dir("older");
    let model = populated();
    save_model(&model, d.path());
    let single = single_path(&folder(d.path()));
    let stub = fs::read(&single).unwrap();
    assert!(serde_json::from_slice::<Snapshot>(&stub).is_err());

    receive(&model, "g:2", "920");
    let newer = serde_json::to_vec(&snapshot_of(&model)).unwrap();
    fs::write(&single, newer).unwrap();
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 2);
    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    save_model(&next, d.path());
    assert!(matches!(store::read_single(&single), Single::Stub(_)));
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 2);

    // Its sign-out removes `<uid>.json`, and knows nothing of the folder: nothing of it is
    // shown, and it goes with the account's other files.
    fs::remove_file(&single).unwrap();
    assert!(load(&folder(d.path())).is_none());
    let (next, _) = quiet_model();
    assert_eq!(restore(&next, d.path()), None);
    assert!(!folder(d.path()).exists());
    let aside = beside(&folder(d.path()), ".unreadable");
    assert!(aside.join("index").exists());
    assert!(account_paths(d.path(), "me").contains(&aside));
}

#[test]
fn the_earliest_single_file_is_adopted_once() {
    let d = dir("legacy");
    let legacy = d.path().join(LEGACY_FILE);
    fs::write(
        &legacy,
        serde_json::to_vec(&snapshot_of(&populated())).unwrap(),
    )
    .unwrap();
    let (model, _) = quiet_model();
    assert_eq!(restore(&model, d.path()).as_deref(), Some("me"));
    assert!(!legacy.exists());
    assert_eq!(messages_in(&loaded(d.path()), "g:1"), 68);

    fs::write(&legacy, "not a cache").unwrap();
    restore(&quiet_model().0, d.path()).unwrap();
    assert_eq!(
        fs::read(beside(&legacy, ".unreadable")).unwrap(),
        b"not a cache"
    );
}

#[test]
fn what_an_interrupted_replace_left_is_tidied() {
    let d = dir("tidy");
    let model = populated();
    save_model(&model, d.path());
    let folder = folder(d.path());
    // Stopped between the two renames.
    fs::rename(&folder, beside(&folder, ".old")).unwrap();
    fs::create_dir(beside(&folder, ".new")).unwrap();
    let (next, _) = quiet_model();
    assert_eq!(restore(&next, d.path()).as_deref(), Some("me"));
    assert!(folder.exists());
    assert!(!beside(&folder, ".new").exists() && !beside(&folder, ".old").exists());
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let d = dir("links");
    let outside = dir("outside");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    let target = outside.path().join("target");
    fs::write(&target, "mine").unwrap();
    // In place of a temporary file.
    symlink(&target, beside(&chat_file(d.path(), "g:2"), ".tmp")).unwrap();
    receive(&model, "g:2", "930");
    writer.tick(&model, d.path());
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 2);

    // In place of the account's folder.
    let moved = outside.path().join("moved");
    fs::rename(folder(d.path()), &moved).unwrap();
    symlink(&moved, folder(d.path())).unwrap();
    let held = files(&moved);
    assert!(load(&folder(d.path())).is_none());
    receive(&model, "g:2", "931");
    writer.tick(&model, d.path());
    save_model(&model, d.path());
    assert_eq!(files(&moved), held);
}

/// An account whose chats are not in the model gets them back before its files are written.
#[test]
fn signing_in_again_reads_the_cache_before_writing() {
    let d = dir("again");
    save(
        &path_for(d.path(), "other").unwrap(),
        &snapshot_of(&populated_as("other")),
    )
    .unwrap();
    let model = populated();
    let mut writer = save_model(&model, d.path());
    apply(&model, ClientEvent::LoggedIn(account("other")));
    writer.tick(&model, d.path());
    assert_eq!(model.lock().state().conversations().len(), 3);
    assert_eq!(
        messages_in(&load(&path_for(d.path(), "other").unwrap()).unwrap(), "g:1"),
        68
    );
    assert!(load(&folder(d.path())).is_some(), "the first keeps its own");
    // No session file: the most recently written cache is restored.
    let (next, _) = quiet_model();
    receive(&model, "g:1", "940");
    writer.tick(&model, d.path());
    assert_eq!(restore(&next, d.path()).as_deref(), Some("other"));
    assert!(path_for(d.path(), "../x").is_none());
}

#[test]
fn a_flush_and_a_clean_exit_write_at_once() {
    let d = dir("flush");
    let model = populated();
    let saver = CacheSaver::spawn(model.clone(), d.path().to_owned(), Some("me".into())).unwrap();
    saver.flusher().flush(Duration::from_secs(30));
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    receive(&model, "g:1", "950");
    saver.finish();
    assert_eq!(loaded(d.path()), snapshot_of(&model));
}

/// The same account finds its chats after a session that could not be used, also when both
/// happen between two looks of the saver; another account does not see them.
#[test]
fn a_failed_session_keeps_the_chats_for_the_same_account_only() {
    let d = dir("unavailable");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    let held = files(&folder(d.path()));
    for look_between in [true, false] {
        apply(&model, ClientEvent::SessionUnavailable { reason: None });
        if look_between {
            writer.tick(&model, d.path());
        }
        assert_eq!(model.lock().state().conversations().len(), 0);
        apply(&model, ClientEvent::LoggedIn(account("other")));
        writer.tick(&model, d.path());
        assert_eq!(model.lock().state().conversations().len(), 0);
        apply(&model, ClientEvent::SessionUnavailable { reason: None });
        apply(&model, ClientEvent::LoggedIn(account("me")));
        writer.tick(&model, d.path());
        {
            let core = model.lock();
            assert_eq!(core.state().conversations().len(), 3);
            assert_eq!(
                core.state()
                    .messages(&ConvId::new("g:1"))
                    .map(zalor_model::MessageWindow::len),
                Some(MESSAGES_PER_CONVERSATION)
            );
        }
        // Not one conversation file was lost or rewritten.
        for (path, bytes) in &held {
            if path.extension().is_some_and(|x| x == "chat") {
                assert_eq!(fs::read(path).ok().as_ref(), Some(bytes), "{look_between}");
            }
        }
    }
}

/// A set-aside message still waiting to be written does not follow into the next account.
#[test]
fn a_set_aside_message_stays_with_its_account() {
    let d = dir("aside-switch");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    // In the way of the set-aside folder, so that the message cannot be written yet.
    fs::write(folder(d.path()).join("set-aside"), "").unwrap();
    let mut bad = message("bad", 20_000);
    bad.body = MessageBody::Text(zalor_model::PANIC_SEAM.into());
    apply(
        &model,
        ClientEvent::MessageReceived {
            conv: ConvId::new("g:2"),
            message: bad,
        },
    );
    assert!(!writer.tick(&model, d.path()));
    // Both happen between two looks.
    apply(&model, ClientEvent::SessionUnavailable { reason: None });
    apply(&model, ClientEvent::LoggedIn(account("other")));
    receive(&model, "u:9", "1");
    assert!(writer.tick(&model, d.path()));
    let other = path_for(d.path(), "other").unwrap();
    assert!(other.exists() && !other.join("set-aside").exists());
}

/// The session is gone before the saver ever looked: what is on disk is not written over by
/// the empty model.
#[test]
fn a_session_that_fails_at_start_writes_nothing() {
    let d = dir("atstart");
    save_model(&populated(), d.path());
    let held = files(d.path());
    let (model, _) = quiet_model();
    restore(&model, d.path()).unwrap();
    let mut writer = writer_for(&model);
    apply(&model, ClientEvent::SessionUnavailable { reason: None });
    writer.tick(&model, d.path());
    assert_eq!(files(d.path()), held);
}

#[test]
fn a_file_that_cannot_be_understood_is_kept_aside() {
    let d = dir("understood");
    let single = single_path(&folder(d.path()));
    fs::create_dir_all(single.parent().unwrap()).unwrap();
    fs::write(&single, "not json").unwrap();
    fs::write(d.path().join(LEGACY_FILE), "not json either").unwrap();
    let (model, _) = quiet_model();
    assert_eq!(restore(&model, d.path()), None);
    apply(&model, ClientEvent::LoggedIn(account("me")));
    let mut writer = Writer::new(None);
    writer.tick(&model, d.path());
    let aside = |p: &Path| fs::read_to_string(beside(p, ".unreadable")).unwrap();
    assert_eq!(aside(&single), "not json");
    assert_eq!(aside(&d.path().join(LEGACY_FILE)), "not json either");
    assert!(load(&folder(d.path())).is_some());
}

/// A cache of another version of the format is set aside like a damaged one, and at most two
/// copies of any file are kept.
#[test]
fn another_version_is_set_aside_and_two_copies_are_kept() {
    let d = dir("version");
    let model = populated();
    for round in 1..=3 {
        save(&folder(d.path()), &snapshot_of(&model)).unwrap();
        let index = folder(d.path()).join("index");
        let text = fs::read_to_string(&index).unwrap();
        let other = text.replacen("\"format\":1", &format!("\"format\":{}", 90 + round), 1);
        assert_ne!(text, other);
        fs::write(&index, other).unwrap();
        assert_eq!(restore(&quiet_model().0, d.path()), None);
        assert!(!folder(d.path()).exists());
    }
    let marker =
        |suffix: &str| fs::read_to_string(beside(&folder(d.path()), suffix).join("index")).unwrap();
    assert!(marker(".unreadable").contains("\"format\":91"));
    assert!(marker(".unreadable.last").contains("\"format\":93"));
    assert_eq!(fs::read_dir(d.path().join(DIR_NAME)).unwrap().count(), 3);
}

/// `zalor logout` in a terminal: the next start shows none of that account's chats.
#[test]
fn an_account_signed_out_from_outside_is_not_restored() {
    let d = dir("noted");
    save_model(&populated(), d.path());
    zalo_client::session::note_signed_out(d.path(), "me").unwrap();
    assert_eq!(restore(&quiet_model().0, d.path()), None);
}

/// The text of a message that disappeared leaves the folder, also the copies that were set
/// aside and could hold it.
#[test]
fn a_disappeared_message_leaves_every_copy() {
    let d = dir("vanish");
    let model = populated();
    receive(&model, "g:2", "777");
    let mut writer = save_model(&model, d.path());
    let chat = chat_file(d.path(), "g:2");
    let copies = [
        beside(&chat, ".unreadable"),
        beside(&chat, ".unreadable.last"),
        folder(d.path()).join("rows.unreadable"),
    ];
    let whole = beside(&folder(d.path()), ".unreadable");
    // Cut off after the text, as a damaged file is.
    let torn = r#"{"conversation":{"id":"g:2"},"messages":[{"Text":"hello 777"#;
    let unrelated = r#"{"conversation":{"id":"g:22"},"messages":[{"Text":"other"#;
    fs::create_dir(&whole).unwrap();
    fs::write(whole.join("x.chat"), torn).unwrap();
    fs::write(whole.join("y.chat"), unrelated).unwrap();
    let kept = [
        whole.join("y.chat"),
        beside(&d.path().join(LEGACY_FILE), ".unreadable"),
        beside(&single_path(&folder(d.path())), ".unreadable.last"),
    ];
    for copy in &kept[1..] {
        fs::write(copy, unrelated).unwrap();
    }
    let single_copy = beside(&single_path(&folder(d.path())), ".unreadable");
    for copy in copies.iter().chain([&single_copy]) {
        fs::write(copy, torn).unwrap();
    }
    // What an interrupted write left is gone with the next run.
    fs::write(beside(&chat, ".tmp"), "hello 777").unwrap();
    writer = {
        drop(writer);
        writer_for(&model)
    };
    apply(
        &model,
        ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(MsgId::new("777"), 1_000)])),
    );
    writer.tick(&model, d.path());
    model.lock().state_mut().sweep_vanished(1_000_000);
    writer.tick(&model, d.path());
    let left: Vec<u8> = files(d.path()).into_values().flatten().collect();
    assert!(!String::from_utf8_lossy(&left).contains("hello 777"));
    assert_eq!(loaded(d.path()), snapshot_of(&model));
    for copy in &kept {
        assert_eq!(fs::read_to_string(copy).unwrap(), unrelated, "{copy:?}");
    }
}

/// Deleting, pinning, marking and reading are saved without waiting for the server's answer.
#[test]
fn what_the_user_does_is_saved_at_once() {
    let d = dir("intents");
    let model = populated();
    // Somebody looks: opening a chat reads it.
    model.lock().set_presence(true, true);
    receive(&model, "g:2", "778");
    let mut writer = save_model(&model, d.path());
    let conv = ConvId::new("g:2");
    let row = |data: &Path| {
        loaded(data)
            .conversations
            .into_iter()
            .find(|c| c.id == conv)
    };
    let step = |writer: &mut Writer, act: &dyn Fn(&mut zalor_model::State)| {
        let before = model.lock().state().changes();
        act(model.lock().state_mut());
        assert_ne!(model.lock().state().changes(), before);
        writer.tick(&model, d.path());
        assert_eq!(loaded(d.path()), snapshot_of(&model));
    };
    step(&mut writer, &|s| drop(s.open_conversation(&conv)));
    assert_eq!(row(d.path()).unwrap().unread, 0);
    step(&mut writer, &|s| drop(s.mark_unread(&conv, true)));
    assert!(row(d.path()).unwrap().marked_unread);
    step(&mut writer, &|s| {
        drop(s.pin_conversation(&conv, true, Timestamp(5)));
    });
    assert!(row(d.path()).unwrap().pin_ts.is_some());
    step(&mut writer, &|s| drop(s.delete_conversation(&conv)));
    assert!(row(d.path()).is_none());
}

/// A file that cannot be read and cannot be moved out of the way stops the writing, and the
/// writer says it has to try again.
#[cfg(unix)]
#[test]
fn something_in_the_way_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("intheway");
    let single = single_path(&folder(d.path()));
    let parent = single.parent().unwrap();
    fs::create_dir_all(parent).unwrap();
    fs::write(&single, "not json").unwrap();
    let set = |mode| fs::set_permissions(parent, fs::Permissions::from_mode(mode)).unwrap();
    set(0o500);
    // As root the folder can still be written; there is nothing to show then.
    if fs::write(parent.join("probe"), "").is_ok() {
        set(0o700);
        return;
    }
    let model = populated();
    let mut writer = Writer::new(None);
    assert!(!writer.tick(&model, d.path()));
    assert_eq!(fs::read(&single).unwrap(), b"not json");
    set(0o700);
    assert!(writer.tick(&model, d.path()));
    assert_eq!(loaded(d.path()), snapshot_of(&model));
}

/// The writer sleeps while nothing changes, and writes after a change and when stopped.
#[test]
fn the_saver_sleeps_until_something_changes() {
    let d = dir("sleep");
    let model = populated();
    let interval = Duration::from_millis(5);
    let data = d.path().to_owned();
    let saver = CacheSaver::spawn_every(interval, model.clone(), data, None).unwrap();
    let ticks = Arc::clone(&saver.ticks);
    let reach = |n: usize| {
        for _ in 0..12_000 {
            if ticks.load(Ordering::SeqCst) >= n {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        // And it stays there.
        thread::sleep(interval * 20);
        assert_eq!(ticks.load(Ordering::SeqCst), n);
    };
    reach(1);
    assert!(
        load(&folder(d.path())).is_some(),
        "what was there at the start is written"
    );
    receive(&model, "g:2", "a1");
    reach(2);
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 2);
    receive(&model, "g:2", "a2");
    saver.finish();
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 3);
}

/// What the folder of an account holds after `full` was written to it: a restore keeps what
/// belongs to a listed conversation only.
fn listed(mut snapshot: Snapshot) -> Snapshot {
    let ids: BTreeSet<ConvId> = snapshot
        .conversations
        .iter()
        .map(|c| c.id.clone())
        .collect();
    snapshot.messages.retain(|m| ids.contains(&m.conv));
    snapshot.mentions.retain(|c| ids.contains(c));
    snapshot.segments.retain(|c| ids.contains(c));
    snapshot.vanish.messages.sort();
    snapshot.vanish.messages.dedup_by(|a, b| a.0 == b.0);
    comparable(snapshot)
}

/// Every kind of change at random (fixed seed): after each, the folder reads back as a full
/// snapshot, so no file is stale. Now and then another process removes or truncates one.
#[test]
#[allow(clippy::too_many_lines)] // one arm per kind of change
fn the_folder_is_always_the_full_snapshot() {
    let d = dir("random");
    let (model, _) = quiet_model();
    let mut writer = Writer::new(None);
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = move |n: u64| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) % n
    };
    apply(&model, ClientEvent::LoggedIn(account("me")));
    apply(&model, ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let mut saved = None;
    let mut compared = 0;
    for n in 0..2_500 {
        {
            let mut core = model.lock();
            let s = core.state_mut();
            // Few chats and ids, so that changes meet what is there.
            let conv = ConvId::new(format!("u:{}", below(6)));
            let held: Vec<MsgId> = s
                .messages(&conv)
                .map(|w| w.iter().filter_map(|m| m.server_id.clone()).collect())
                .unwrap_or_default();
            let pick = below(held.len().max(1) as u64);
            let msg = held
                .get(usize::try_from(pick).unwrap())
                .cloned()
                .unwrap_or_else(|| MsgId::new("0"));
            let at = i64::try_from(below(1_000)).unwrap();
            let incoming = |id: u64, text: u64| IncomingMessage {
                server_id: MsgId::new(id.to_string()),
                local_id: None,
                sender: UserId::new("an"),
                ts: Timestamp(at),
                body: MessageBody::Text(format!("chữ {text}")),
                reactions: Reactions::default(),
            };
            match below(20) {
                0..=2 => drop(s.apply(ClientEvent::MessageReceived {
                    conv,
                    message: incoming(below(10_000), n),
                })),
                3 => drop(
                    s.apply(ClientEvent::HistoryLoaded {
                        conv,
                        messages: (0..below(100))
                            .map(|i| incoming(20_000 + n * 100 + i, i))
                            .collect(),
                        has_older: true,
                    }),
                ),
                4 => drop(s.apply(ClientEvent::MessageDeleted { conv, msg })),
                5 => drop(s.apply(ClientEvent::MessageRecalled { conv, msg })),
                6 => drop(s.apply(ClientEvent::ReactionChanged {
                    conv,
                    msg,
                    user: UserId::new("an"),
                    emoji: (below(2) == 0).then(|| "❤️".into()),
                    action: (below(2) == 0).then(|| format!("a{}", below(50))),
                })),
                7 => {
                    if let Some(Command::SendText { local_id, .. }) =
                        s.send_text(&conv, "gửi", Timestamp(at))
                        && below(2) == 0
                    {
                        s.apply(ClientEvent::SendAcked {
                            conv,
                            local_id,
                            server_id: MsgId::new(format!("s{n}")),
                            ts: Timestamp(at + 1),
                        });
                    }
                }
                8 => drop(s.hide_conversation(&conv, below(2) == 0)),
                9 => drop(s.delete_conversation(&conv)),
                10 => drop(s.open_conversation(&conv)),
                11 => drop(s.pin_conversation(&conv, below(2) == 0, Timestamp(at))),
                12 if below(2) == 0 => saved = s.snapshot(MESSAGES_PER_CONVERSATION),
                12 => {
                    if let Some(snapshot) = saved.clone() {
                        s.apply(ClientEvent::Restored(Box::new(snapshot)));
                    }
                }
                13 if below(3) == 0 => {
                    let uid = ["me", "other"][usize::from(below(2) == 0)];
                    drop(s.apply(ClientEvent::LoggedIn(account(uid))));
                }
                14 if below(4) == 0 => {
                    drop(s.apply(ClientEvent::LoggedOut { reason: None }));
                }
                15 if below(3) == 0 => {
                    drop(s.apply(ClientEvent::SessionUnavailable { reason: None }));
                }
                16 => drop(s.mark_unread(&conv, below(2) == 0)),
                17 => drop(s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
                    msg,
                    i64::try_from(below(2_000)).unwrap(),
                )])))),
                18 => drop(s.sweep_vanished(at + 500)),
                _ => {
                    if s.account().is_none() {
                        s.apply(ClientEvent::LoggedIn(account("me")));
                    }
                }
            }
        }
        if below(20) == 0 && d.path().join(DIR_NAME).exists() {
            // A part of a folder, not the stub.
            let parts: Vec<PathBuf> = files(&d.path().join(DIR_NAME))
                .into_keys()
                .filter(|p| p.extension().is_none_or(|x| x == "chat"))
                .filter(|p| !p.to_string_lossy().contains(".unreadable"))
                .collect();
            if !parts.is_empty() {
                let part = &parts[usize::try_from(below(parts.len() as u64)).unwrap()];
                if below(2) == 0 {
                    fs::remove_file(part).unwrap();
                } else {
                    fs::write(part, b"{").unwrap();
                }
            }
        }
        // Looked at even when `changes` did not move, so that what is compared is what the
        // writer remembers and not the gate in front of it.
        writer.written = None;
        assert!(writer.tick(&model, d.path()), "step {n}");
        let full = model.lock().state().snapshot(MESSAGES_PER_CONVERSATION);
        let signed_out = model
            .lock()
            .state()
            .signed_out_by_user()
            .map(|u| u.as_str().to_owned());
        if let Some(full) = full {
            let path = path_for(d.path(), full.account.user_id.as_str()).unwrap();
            let read = load(&path).map(comparable);
            let want = listed(full);
            let Some(got) = read else {
                panic!("step {n}: unreadable");
            };
            macro_rules! same {
                ($($field:ident)*) => {$(
                    assert!(got.$field == want.$field, "step {n}: {}", stringify!($field));
                )*};
            }
            same!(account profiles conversations messages mentions segments starred notices vanish hidden);
            compared += 1;
        } else if let Some(uid) = signed_out {
            assert!(
                account_paths(d.path(), &uid).iter().all(|p| !p.exists()),
                "step {n}"
            );
        }
    }
    assert!(compared > 1_500, "{compared} folders compared");
}

/// Sign-out removes the files before the model has heard of it: the writer, which still sees
/// the account signed in, writes none of them back, also when the app ends right then.
#[test]
fn a_sign_out_under_way_keeps_the_writer_off_the_account() {
    let d = dir("gate");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    {
        let _files = signing_out(d.path(), "me");
        for path in account_paths(d.path(), "me") {
            store::remove_path(&path);
        }
    }
    receive(&model, "g:2", "930");
    assert!(writer.tick(&model, d.path()));
    writer.tick(&model, d.path());
    assert!(account_paths(d.path(), "me").iter().all(|p| !p.exists()));

    signed_in(d.path(), "me");
    receive(&model, "g:2", "931");
    writer.tick(&model, d.path());
    assert!(load(&folder(d.path())).is_some());
}

/// Moving the file of the earliest versions replaces no folder that cannot be read.
#[test]
fn the_earliest_file_does_not_replace_a_damaged_folder() {
    let d = dir("legacy-over");
    save_model(&populated(), d.path());
    fs::write(folder(d.path()).join("index"), "torn").unwrap();
    let legacy = d.path().join(LEGACY_FILE);
    fs::write(
        &legacy,
        serde_json::to_vec(&snapshot_of(&populated())).unwrap(),
    )
    .unwrap();
    adopt_legacy(d.path());
    assert!(!legacy.exists());
    assert!(load(&folder(d.path())).is_some());
    let aside = beside(&folder(d.path()), ".unreadable");
    assert_eq!(fs::read(aside.join("index")).unwrap(), b"torn");
}

/// A recalled or deleted message leaves the folder and the copies that could hold it.
#[test]
fn a_recalled_message_leaves_every_copy() {
    for recalled in [true, false] {
        let d = dir("recall");
        let model = populated();
        receive(&model, "g:2", "777");
        save_model(&model, d.path());
        let copy = beside(&single_path(&folder(d.path())), ".unreadable");
        fs::write(&copy, serde_json::to_vec(&snapshot_of(&model)).unwrap()).unwrap();
        let (conv, msg) = (ConvId::new("g:2"), MsgId::new("777"));
        apply(
            &model,
            if recalled {
                ClientEvent::MessageRecalled { conv, msg }
            } else {
                ClientEvent::MessageDeleted { conv, msg }
            },
        );
        save_model(&model, d.path());
        let left: Vec<u8> = files(d.path()).into_values().flatten().collect();
        assert!(!String::from_utf8_lossy(&left).contains("hello 777"));
    }
}

/// What an interrupted write left beside the folders goes at the next start.
#[test]
fn temporary_files_beside_the_folders_go_at_start() {
    let d = dir("tmp");
    save_model(&populated(), d.path());
    let left = [
        beside(&single_path(&folder(d.path())), ".tmp"),
        beside(&d.path().join(LEGACY_FILE), ".tmp"),
    ];
    for file in &left {
        fs::write(file, "hello 777").unwrap();
    }
    restore(&quiet_model().0, d.path()).unwrap();
    assert!(left.iter().all(|file| !file.exists()));
}

/// Stars are on this computer only: an earlier version that ran in between started without
/// them, and they are still there afterwards. A recalled one is not.
#[test]
fn stars_outlive_a_run_of_an_earlier_version() {
    let d = dir("stars");
    let model = populated();
    receive(&model, "g:2", "777");
    receive(&model, "g:2", "778");
    let conv = ConvId::new("g:2");
    for id in ["777", "778"] {
        let mut core = model.lock();
        let state = core.state_mut();
        let uid = state
            .messages(&conv)
            .and_then(|w| w.by_server_id(&MsgId::new(id)))
            .map(|m| m.uid)
            .unwrap();
        assert!(state.set_starred(&conv, uid, true, Timestamp(20_000)));
    }
    save_model(&model, d.path());

    // What it wrote: its own chats, no stars, and one of the messages recalled since.
    let mut older = snapshot_of(&model);
    older.starred.clear();
    for message in older.messages.iter_mut().flat_map(|c| &mut c.messages) {
        if message.server_id == MsgId::new("778") {
            message.body = MessageBody::Recalled;
        }
    }
    fs::write(
        single_path(&folder(d.path())),
        serde_json::to_vec(&older).unwrap(),
    )
    .unwrap();

    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    save_model(&next, d.path());
    let stars: Vec<String> = loaded(d.path())
        .starred
        .iter()
        .map(|s| s.server_id.as_str().to_owned())
        .collect();
    assert_eq!(stars, ["777"]);
}

/// Records, when called, whether what it covers could be read from the disk by then.
struct Mark {
    data: PathBuf,
    text: &'static str,
    ready: std::sync::atomic::AtomicBool,
    calls: Arc<Mutex<Vec<(&'static str, bool)>>>,
}

impl zalor_model::AfterSave for Mark {
    fn saved(&self) -> bool {
        let ready = self.ready.load(Ordering::SeqCst);
        if ready {
            let on_disk = load(&folder(&self.data)).is_some_and(|snapshot| {
                serde_json::to_string(&snapshot).is_ok_and(|s| s.contains(self.text))
            });
            self.calls.lock().unwrap().push((self.text, on_disk));
        }
        ready
    }
}

type Calls = Arc<Mutex<Vec<(&'static str, bool)>>>;

fn mark(data: &Path, calls: &Calls, text: &'static str, ready: bool) -> Arc<Mark> {
    Arc::new(Mark {
        data: data.to_owned(),
        text,
        ready: ready.into(),
        calls: Arc::clone(calls),
    })
}

/// Message `id` of `g:2`, then the mark that covers it.
fn deliver(model: &SharedModel, id: &str, mark: &Arc<Mark>) {
    receive(model, "g:2", id);
    apply(model, ClientEvent::SaveMark(SaveMark(mark.clone())));
}

/// A mark is called once the files hold what came before it, in order, and not at all while a
/// conversation file cannot be written.
#[test]
fn marks_are_called_after_the_write_and_in_order() {
    let d = dir("marks");
    let model = populated();
    model.lock().state_mut().keep_save_marks();
    let calls = Calls::default();
    let mut writer = save_model(&model, d.path());

    // A folder where the conversation's next file goes: the write fails.
    let blocked = beside(&chat_file(d.path(), "g:2"), ".tmp");
    fs::create_dir(&blocked).unwrap();
    let first = mark(d.path(), &calls, "hello 940", true);
    deliver(&model, "940", &first);
    assert!(!writer.tick(&model, d.path()));
    assert!(!writer.tick(&model, d.path()));
    assert!(calls.lock().unwrap().is_empty());
    assert!(model.lock().state().last_error().is_some());

    // Written now, but something else of the first is still being saved.
    first.ready.store(false, Ordering::SeqCst);
    fs::remove_dir(&blocked).unwrap();
    deliver(&model, "941", &mark(d.path(), &calls, "hello 941", true));
    assert!(!writer.tick(&model, d.path()), "a mark waits: look again");
    assert!(calls.lock().unwrap().is_empty(), "the second does not pass");
    assert_eq!(model.lock().state().last_error(), None);
    first.ready.store(true, Ordering::SeqCst);
    assert!(writer.tick(&model, d.path()));
    assert_eq!(
        *calls.lock().unwrap(),
        [("hello 940", true), ("hello 941", true)]
    );
}

/// The marks of events that were never written are never called: the account signed out, is
/// being removed, or its data was dropped and read again after a write had failed.
#[test]
fn marks_of_what_is_not_written_are_dropped() {
    for case in ["signed out", "removed", "session failed"] {
        let d = dir("dropped");
        let model = populated();
        model.lock().state_mut().keep_save_marks();
        let calls = Calls::default();
        let mut writer = save_model(&model, d.path());
        let blocked = beside(&chat_file(d.path(), "g:2"), ".tmp");
        fs::create_dir(&blocked).unwrap();
        deliver(&model, "950", &mark(d.path(), &calls, "hello 950", true));
        writer.tick(&model, d.path());
        fs::remove_dir(&blocked).unwrap();
        match case {
            "signed out" => apply(&model, ClientEvent::LoggedOut { reason: None }),
            "removed" => drop(signing_out(d.path(), "me")),
            _ => {
                apply(&model, ClientEvent::SessionUnavailable { reason: None });
                apply(&model, ClientEvent::LoggedIn(account("me")));
            }
        }
        // Something to write after it, with its own mark.
        if case == "removed" {
            receive(&model, "g:2", "951");
        }
        writer.tick(&model, d.path());
        writer.tick(&model, d.path());
        assert!(calls.lock().unwrap().is_empty(), "{case}");
        signed_in(d.path(), "me");
    }
}

/// Says when it is called.
struct Tell(mpsc::Sender<()>);

impl zalor_model::AfterSave for Tell {
    fn saved(&self) -> bool {
        self.0.send(()).is_ok()
    }
}

/// A mark that comes with no change (a frame of repeats) is still called, by a saver that
/// sleeps until something happens.
#[test]
fn a_mark_alone_wakes_the_saver() {
    let d = dir("wake");
    let model = populated();
    let saver = CacheSaver::spawn_every(
        Duration::from_millis(1),
        model.clone(),
        d.path().to_owned(),
        Some("me".into()),
    )
    .unwrap();
    saver.flusher().flush(Duration::from_secs(30));
    let (called, calls) = mpsc::channel();
    apply(
        &model,
        ClientEvent::SaveMark(SaveMark(Arc::new(Tell(called)))),
    );
    calls.recv_timeout(Duration::from_secs(30)).expect("called");
    saver.finish();
}

/// 1-1 messages are not on the server: those only the folder has survive a run of an earlier
/// version. Group messages are fetched again, and a disappearing message that is over stays gone.
#[test]
fn one_to_one_messages_outlive_a_run_of_an_earlier_version() {
    let d = dir("older-direct");
    let model = populated();
    let conv = ConvId::new("u:5");
    apply(
        &model,
        ClientEvent::ConversationsDiscovered(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("5"),
            },
            "Five",
        )]),
    );
    for id in ["961", "962"] {
        receive(&model, "u:5", id);
    }
    apply(
        &model,
        ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(MsgId::new("962"), 1_000)])),
    );
    save_model(&model, d.path());

    // What it wrote: it knows neither the chat nor the group's messages.
    let mut older = snapshot_of(&model);
    older.conversations.retain(|c| c.id != conv);
    older.messages.clear();
    older.vanish = zalor_model::vanish::VanishSnapshot::default();
    let single = single_path(&folder(d.path()));
    fs::write(&single, serde_json::to_vec(&older).unwrap()).unwrap();

    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    save_model(&next, d.path());
    let now = loaded(d.path());
    let ids: Vec<&str> = now
        .messages
        .iter()
        .flat_map(|chat| &chat.messages)
        .map(|m| m.server_id.as_str())
        .collect();
    assert_eq!(ids, ["961"]);
    assert!(now.conversations.iter().any(|c| c.id == conv));
}

/// Messages that fall out of the cache are in the history, written before anything counts as
/// saved; one that cannot be written acknowledges nothing.
#[test]
fn what_leaves_the_cache_is_in_the_history() {
    let d = dir("history");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    for n in 0..200 {
        receive(&model, "g:2", &(5_000 + n).to_string());
    }
    assert!(writer.tick(&model, d.path()));
    let history = history::History::open(d.path(), "me").unwrap();
    let conv = ConvId::new("g:2");
    let stored = || history.page(&conv, None, 1_000, 0).unwrap().messages;
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 68);
    assert_eq!(stored().len(), 201, "also what was there before");

    // A recall of a message the cache no longer has.
    apply(
        &model,
        ClientEvent::MessageRecalled {
            conv: conv.clone(),
            msg: MsgId::new("5000"),
        },
    );
    writer.tick(&model, d.path());
    let recalled = stored()
        .into_iter()
        .find(|m| m.server_id == MsgId::new("5000"))
        .unwrap();
    assert_eq!(recalled.body, MessageBody::Recalled);

    // The history cannot be written: the writer says so and does it later.
    let real = d.path().join(history::DIR_NAME);
    let moved = d.path().join("moved");
    fs::rename(&real, &moved).unwrap();
    fs::write(&real, "in the way").unwrap();
    receive(&model, "g:2", "9000");
    assert!(!writer.tick(&model, d.path()));
    fs::remove_file(&real).unwrap();
    fs::rename(&moved, &real).unwrap();
    assert!(writer.tick(&model, d.path()));
    assert!(stored().iter().any(|m| m.server_id == MsgId::new("9000")));
}

/// The first write of a history can be interrupted: what was loaded is taken again at the next
/// start, and no mark is called while the history lacks it.
#[test]
fn an_interrupted_first_history_write_is_taken_up_at_the_next_start() {
    let d = dir("seed");
    let model = populated();
    model.lock().state_mut().keep_save_marks();
    let calls = Calls::default();
    let mut writer = writer_for(&model);
    let real = d.path().join(history::DIR_NAME);
    fs::remove_dir_all(&real).ok();
    // As a kill part way leaves it: the folder is there, the loaded messages are not all.
    fs::create_dir_all(real.join("me")).unwrap();
    writer.tick(&model, d.path());
    let history = history::History::open(d.path(), "me").unwrap();
    let conv = ConvId::new("g:2");
    assert_eq!(history.page(&conv, None, 10, 0).unwrap().messages.len(), 1);
    assert!(history.seeded());

    fs::remove_dir_all(&real).unwrap();
    fs::write(&real, "in the way").unwrap();
    let mark = mark(d.path(), &calls, "hello 5000", true);
    deliver(&model, "5000", &mark);
    assert!(!writer.tick(&model, d.path()));
    assert!(calls.lock().unwrap().is_empty());
    fs::remove_file(&real).unwrap();
    assert!(writer.tick(&model, d.path()));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(history.page(&conv, None, 10, 0).unwrap().messages.len(), 2);
}

#[test]
fn switching_accounts_writes_the_old_ones_last_changes_at_once() {
    let data = dir("switch");
    let model = populated_as("1");
    // An interval that never passes: only the switch can get it written.
    let saver = CacheSaver::spawn_every(
        std::time::Duration::from_secs(3600),
        model.clone(),
        data.path().to_owned(),
        None,
    )
    .unwrap();
    let had = snapshot_of(&model);
    apply(
        &model,
        ClientEvent::AccountSwitched {
            next: Some(account("2")),
            cache: None,
        },
    );
    saver.finish();
    let folder = path_for(data.path(), "1").unwrap();
    let written = load(&folder).expect("account 1 was saved");
    assert_eq!(comparable(written).conversations, had.conversations);
}

/// A message that panics while it is applied: the others are saved and acknowledged, it is kept
/// in the folder, and a recall or the account's removal takes it away again.
#[test]
fn a_message_that_panics_is_kept_aside_and_does_not_hold_the_queue_back() {
    let d = dir("aside");
    let model = populated();
    model.lock().state_mut().keep_save_marks();
    let mut writer = save_model(&model, d.path());
    for i in 0..40 {
        let mut bad = message(&format!("9{i}"), 20_000);
        bad.body = MessageBody::Text(zalor_model::PANIC_SEAM.into());
        apply(
            &model,
            ClientEvent::MessageReceived {
                conv: ConvId::new("g:2"),
                message: bad,
            },
        );
        writer.tick(&model, d.path());
    }
    receive(&model, "g:2", "990");
    writer.tick(&model, d.path());
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), 2);
    let aside = folder(d.path()).join("set-aside");
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 40);
    assert_eq!(model.lock().state().unshown(), Some((40, 0)));

    apply(
        &model,
        ClientEvent::MessageRecalled {
            conv: ConvId::new("g:2"),
            msg: MsgId::new("990"),
        },
    );
    writer.tick(&model, d.path());
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 0);
    assert!(account_paths(d.path(), "me").contains(&folder(d.path())));
}

/// Beyond the limits the oldest set-aside files go, and are counted.
#[test]
fn set_aside_messages_are_limited_by_number_and_size() {
    let d = dir("aside-limits");
    let file = |n: u64| d.path().join(format!("{n}.json"));
    (0..6).for_each(|n| fs::write(file(n), [0; 10]).unwrap());
    let all: Vec<u64> = (0..6).collect();
    assert_eq!(store::trim_aside(d.path(), &all, 4, 1_000), 2);
    assert!(!file(1).exists() && file(2).exists());
    assert_eq!(store::trim_aside(d.path(), &all[2..], 4, 25), 2);
    assert!(!file(3).exists() && file(4).exists());
    // The newest stays, however big.
    assert_eq!(store::trim_aside(d.path(), &all[4..], 4, 5), 1);
    assert!(file(5).exists());
}

/// A cached message that panics while it is restored: it alone is set aside, and the next
/// start is an ordinary one.
#[test]
fn a_cached_message_that_panics_is_set_aside() {
    let d = dir("cached-panic");
    let mut snapshot = snapshot_of(&populated());
    let mut held = 0;
    for cached in &mut snapshot.messages {
        if cached.conv == ConvId::new("g:2") {
            let mut bad = cached.messages[0].clone();
            bad.server_id = MsgId::new("bad");
            bad.body = MessageBody::Text(zalor_model::PANIC_SEAM.into());
            cached.messages.push(bad);
            held = cached.messages.len() - 1;
        }
    }
    save(&folder(d.path()), &snapshot).unwrap();
    let (model, _) = quiet_model();
    restore(&model, d.path()).unwrap();
    save_model(&model, d.path());
    let aside = folder(d.path()).join("set-aside");
    assert_eq!(fs::read_dir(aside).unwrap().count(), 1);
    assert_eq!(messages_in(&loaded(d.path()), "g:2"), held);
    let (next, _) = quiet_model();
    restore(&next, d.path()).unwrap();
    assert!(next.lock().state_mut().take_rejected().is_empty());
}

/// A part whose parser panics counts as damaged.
#[test]
fn a_file_that_panics_the_parser_is_damaged() {
    struct Panics;
    impl<'de> serde::Deserialize<'de> for Panics {
        fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
            panic!("the panic a test asked for");
        }
    }
    let d = dir("parser-panic");
    fs::write(d.path().join("part"), "1").unwrap();
    let mut damaged = Vec::new();
    assert!(store::read_part::<Panics>(d.path(), "part", &mut damaged).is_none());
    assert_eq!(damaged, [d.path().join("part")]);
}

/// The populated model with a note and one message in a collection.
fn organized() -> SharedModel {
    let model = populated();
    receive(&model, "g:2", "777");
    let mut core = model.lock();
    let state = core.state_mut();
    let conv = ConvId::new("g:2");
    let uid = state.messages(&conv).unwrap().iter().last().unwrap().uid;
    assert!(state.organize(|o| {
        o.collections.create("Trip").is_some() && o.set_note(&UserId::new("an"), "likes tea")
    }));
    let id = state.organizer().collections.all()[0].id;
    assert!(state.collect_message(id, &conv, uid, Timestamp(1)));
    drop(core);
    model
}

/// An older version rewrites `index` without what it does not know, and leaves other files
/// alone: the collections and notes must be in one of those.
#[test]
fn the_organizer_has_a_file_of_its_own() {
    let d = dir("organizer");
    let model = organized();
    let mut writer = save_model(&model, d.path());
    let file = folder(d.path()).join("organizer");
    let own = fs::read_to_string(&file).unwrap();
    assert!(own.contains("Trip") && own.contains("likes tea"), "{own}");
    let index = fs::read_to_string(folder(d.path()).join("index")).unwrap();
    assert!(
        !index.contains("organizer") && !index.contains("likes tea"),
        "{index}"
    );
    let kept = loaded(d.path()).organizer;
    assert_eq!(kept, model.lock().state().organizer().clone());
    // Emptied, the file goes.
    model
        .lock()
        .state_mut()
        .organize(|o| o.collections.delete(1) && o.set_note(&UserId::new("an"), ""));
    writer.tick(&model, d.path());
    assert!(!file.exists());
    assert!(loaded(d.path()).organizer.is_empty());
}

#[test]
fn folders_the_archive_and_snoozes_have_a_file_of_their_own() {
    let d = dir("arrangement");
    let model = populated();
    let conv = ConvId::new("g:2");
    assert!(model.lock().state_mut().set_archived(&conv, true));
    let mut writer = save_model(&model, d.path());
    let file = folder(d.path()).join("arrangement");
    assert!(file.exists());
    let index = fs::read_to_string(folder(d.path()).join("index")).unwrap();
    assert!(!index.contains("arrangement"), "{index}");
    assert_eq!(
        &loaded(d.path()).arrangement,
        model.lock().state().arrangement()
    );
    assert!(model.lock().state_mut().set_archived(&conv, false));
    writer.tick(&model, d.path());
    assert!(!file.exists());
}

#[test]
fn a_message_recalled_under_an_older_version_leaves_its_collection() {
    let d = dir("organizer-recall");
    let model = organized();
    let mut snapshot = snapshot_of(&model);
    let chat = snapshot
        .messages
        .iter_mut()
        .find(|c| c.conv == ConvId::new("g:2"))
        .unwrap();
    for m in &mut chat.messages {
        m.body = MessageBody::Recalled;
    }
    save(&folder(d.path()), &snapshot).unwrap();
    let kept = loaded(d.path()).organizer;
    assert!(kept.collections.all()[0].items.is_empty());
    assert_eq!(kept.note(&UserId::new("an")), Some("likes tea"));
}

/// An account with `chats` conversations of one message each: several batches of files.
fn many(chats: usize) -> SharedModel {
    let model = populated();
    for n in 0..chats {
        receive(&model, &format!("u:{n}"), &format!("m{n}"));
    }
    model
}

fn chat_files_in(data: &Path) -> usize {
    store::chat_files(&folder(data)).map_or(0, |names| names.len())
}

/// Runs `other` on a thread of its own once a batch of chat files is on the disk and the next
/// is being synced, and holds the write there until `other` waits for the files.
fn in_the_middle_of_a_write(
    data: &Path,
    other: impl FnOnce(&Path) + Send + 'static,
) -> Arc<Mutex<Option<thread::JoinHandle<()>>>> {
    let started = Arc::new(Mutex::new(None));
    let other = Mutex::new(Some(other));
    let (handle, data_dir) = (Arc::clone(&started), data.to_owned());
    store::on_sync(
        data,
        Arc::new(move || {
            if chat_files_in(&data_dir) < store::BATCH {
                return;
            }
            let Some(other) = other.lock().unwrap().take() else {
                return;
            };
            let dir = data_dir.clone();
            *handle.lock().unwrap() = Some(thread::spawn(move || other(&dir)));
            while lock_of(&data_dir).waiting.load(Ordering::SeqCst) == 0 {
                thread::yield_now();
            }
        }),
    );
    started
}

fn join(started: &Mutex<Option<thread::JoinHandle<()>>>) {
    let handle = started.lock().unwrap().take();
    handle.expect("the write got that far").join().unwrap();
}

#[test]
fn a_sign_in_does_not_wait_for_the_whole_of_a_slow_write() {
    let d = dir("fair");
    let model = many(4 * store::BATCH);
    let seen = Arc::new(AtomicUsize::new(0));
    let at_sign_in = Arc::clone(&seen);
    let started = in_the_middle_of_a_write(d.path(), move |data| {
        signed_in(data, "someone");
        at_sign_in.store(chat_files_in(data), Ordering::SeqCst);
    });
    save_model(&model, d.path());
    join(&started);
    let total = chat_files_in(d.path());
    assert!(total > 3 * store::BATCH, "{total}");
    let seen = seen.load(Ordering::SeqCst);
    assert!(seen < total, "let in at {seen} of {total}");
}

#[test]
fn a_removal_in_the_middle_of_a_write_leaves_nothing_of_it() {
    let d = dir("removed");
    let model = many(4 * store::BATCH);
    let started = in_the_middle_of_a_write(d.path(), |data| {
        let files = signing_out(data, "me");
        fs::remove_dir_all(folder(data)).unwrap();
        // There again, empty: writes into it would succeed.
        fs::create_dir(folder(data)).unwrap();
        drop(files);
        // Signed in again at once: the write must not go on into the empty folder.
        signed_in(data, "me");
    });
    let mut writer = save_model(&model, d.path());
    join(&started);
    let left = fs::read_dir(folder(d.path())).unwrap().count();
    assert_eq!(left, 0, "nothing was written after it");
    writer.tick(&model, d.path());
    // Those, and the two chats of the sample account that have messages.
    assert_eq!(chat_files_in(d.path()), 4 * store::BATCH + 2);
}

/// With every file sync 60 ms slow, signing in while the history is first written waits for one
/// step of it, not for all of it.
#[test]
fn a_sign_in_does_not_wait_for_the_first_history_write() {
    const CHATS: usize = 60;
    let d = dir("fair-history");
    let data = d.path().to_owned();
    let model = many(CHATS);
    let messages = data.join(history::DIR_NAME);
    let asked = Arc::new(Mutex::new(None));
    let waited = Arc::new(Mutex::new(None));
    let (handle, result, at, hook_data) = (
        Arc::clone(&asked),
        Arc::clone(&waited),
        messages.clone(),
        data.clone(),
    );
    let syncs = AtomicUsize::new(0);
    store::on_sync(
        &data,
        Arc::new(move || {
            thread::sleep(Duration::from_millis(60));
            let chats = |dir: &Path| {
                fs::read_dir(dir.join("me"))
                    .map_or(0, |e| e.flatten().filter(|e| e.path().is_dir()).count())
            };
            // A few conversations into the history.
            if chats(&at) < 3 || syncs.fetch_add(1, Ordering::SeqCst) != 0 {
                return;
            }
            let (result, at, data) = (Arc::clone(&result), at.clone(), hook_data.clone());
            *handle.lock().unwrap() = Some(thread::spawn(move || {
                let asked_at = chats(&at);
                signed_in(&data, "someone");
                *result.lock().unwrap() = Some((asked_at, chats(&at)));
            }));
        }),
    );
    save_model(&model, &data);
    join(&asked);
    let (asked_at, written) = waited.lock().unwrap().expect("asked");
    let total = fs::read_dir(messages.join("me"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .count();
    assert!(total >= CHATS, "{total}");
    assert!(written < total, "let in only after {written} of {total}");
    // Counted in conversations, not in time: a slow disk makes each one slower, not more.
    assert!(
        written - asked_at <= CHATS / 4,
        "asked at {asked_at}, let in at {written}"
    );
}

/// The cache's files after a bad disk or a hand in them: reading them gives what is left, never
/// a panic. Seeded; `ZALOR_FUZZ_ROUNDS` runs it longer.
#[test]
fn damaged_cache_files_do_not_panic() {
    let data = dir("fuzz");
    let model = populated();
    save_model(&model, data.path());
    let originals = files(data.path());
    assert!(originals.len() >= 2);
    let rounds = std::env::var("ZALOR_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n.max(1) as u64).unwrap()
    };
    let numbers = [
        "18446744073709551615",
        "9223372036854775807",
        "-9223372036854775808",
        "0",
        "-1",
    ];
    let names: Vec<_> = originals.keys().cloned().collect();
    for _ in 0..rounds {
        let victim = &names[next(names.len())];
        let mut bytes = originals[victim].clone();
        for _ in 0..=next(3) {
            if bytes.is_empty() {
                break;
            }
            let at = next(bytes.len());
            match next(4) {
                0 | 1 => {
                    if let Some(from) = (at..bytes.len()).find(|&i| bytes[i].is_ascii_digit()) {
                        let to = (from..bytes.len())
                            .find(|&i| !bytes[i].is_ascii_digit())
                            .unwrap_or(bytes.len());
                        bytes.splice(from..to, numbers[next(numbers.len())].bytes());
                    }
                }
                2 => bytes[at] = u8::try_from(next(256)).unwrap(),
                _ => bytes.truncate(at),
            }
        }
        // Each round anew: start-up moves what it cannot read out of the way.
        let copy = dir("fuzz-round");
        for (path, original) in &originals {
            let to = copy.path().join(path.strip_prefix(data.path()).unwrap());
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            let damaged = if path == victim { &bytes } else { original };
            fs::write(to, damaged).unwrap();
        }
        restore(&quiet_model().0, copy.path());
    }
}

/// The words read in photos are written with the cache, go with their message, and go when the
/// setting is turned off.
#[test]
fn photo_words_are_written_and_go_with_their_message() {
    let d = dir("photo-words");
    let model = populated();
    let conv = ConvId::new("g:1");
    let mut photo = message("77", 20_000);
    photo.body = MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Image {
            width: 4,
            height: 4,
        },
        name: String::new(),
        size: 0,
        url: Some("https://p.zdn.vn/a.jpg".into()),
        thumb_url: None,
        full_url: None,
        duration_ms: 0,
        album: None,
        folder: false,
        urgency: None,
    });
    apply(
        &model,
        ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: photo,
        },
    );
    let file = d.path().join("ocr-index").join("me.json");
    let mut writer = save_model(&model, d.path());
    assert!(!file.exists(), "off: nothing");

    model.lock().state_mut().set_photo_search(true);
    let msg = MsgId::new("77");
    model
        .lock()
        .state_mut()
        .add_photo_text(&conv, &msg, "hoá đơn", true);
    writer.tick(&model, d.path());
    assert!(fs::read_to_string(&file).unwrap().contains("hoá đơn"));

    // A new start reads it back.
    let again = populated();
    again.lock().state_mut().set_photo_search(true);
    save_model(&again, d.path());
    assert_eq!(again.lock().state().photo_texts().count(), 1);

    // Another account's list, and what an interrupted write left.
    let other = d.path().join("ocr-index").join("other.json");
    let left = d.path().join("ocr-index").join("other.json.tmp");
    fs::write(&other, "[]").unwrap();
    fs::write(&left, "[").unwrap();
    model.lock().state_mut().set_photo_search(false);
    writer.tick(&model, d.path());
    assert!(!file.exists(), "turned off: erased");
    assert!(!other.exists() && !left.exists(), "every account's");

    // Off at start, with nobody signed in.
    fs::write(&other, "[]").unwrap();
    let (nobody, _) = quiet_model();
    nobody.lock().state_mut().set_photo_search(false);
    Writer::new(None).tick(&nobody, d.path());
    assert!(!other.exists());
}

/// With the account's key the list is sealed on disk; without it the file is left alone.
#[test]
fn photo_words_are_sealed_and_a_locked_file_is_left_alone() {
    use zalo_client::at_rest::{DataKey, set_key};
    let d = dir("photo-words-sealed");
    let file = d.path().join("ocr-index").join("me.json");
    set_key(d.path(), "me", Some(DataKey::new([7; 32])));
    let entry = zalor_model::PhotoText {
        conv: ConvId::new("g:1"),
        msg: MsgId::new("77"),
        sender: UserId::new("an"),
        ts: Timestamp(20_000),
        text: "made-up words".into(),
        reduced: false,
    };
    let with_list = || {
        let model = populated();
        model.lock().state_mut().set_photo_search(true);
        model
    };
    let first = with_list();
    let mut writer = save_model(&first, d.path());
    first
        .lock()
        .state_mut()
        .load_photo_texts(vec![entry.clone()]);
    // Something to write.
    first.lock().state_mut().photo_texts_not_stored();
    writer.tick(&first, d.path());
    let sealed = fs::read(&file).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("made-up"));

    let again = with_list();
    save_model(&again, d.path());
    assert_eq!(again.lock().state().photo_texts().count(), 1);

    set_key(d.path(), "me", None);
    let locked = with_list();
    let mut writer = save_model(&locked, d.path());
    assert!(!locked.lock().state().photo_texts_loaded());
    locked.lock().state_mut().photo_texts_not_stored();
    writer.tick(&locked, d.path());
    assert_eq!(fs::read(&file).unwrap(), sealed, "not written over");

    // Deleting the history does not need to read the file.
    locked.lock().state_mut().forget_photo_texts();
    writer.tick(&locked, d.path());
    assert!(!file.exists());

    // A message deleted while the list is locked is noted, without words, and the note holds
    // for a later run.
    set_key(d.path(), "me", Some(DataKey::new([7; 32])));
    fs::write(&file, &sealed).unwrap();
    set_key(d.path(), "me", None);
    let locked = with_list();
    let mut writer = save_model(&locked, d.path());
    locked.lock().apply(ClientEvent::MessageDeleted {
        conv: ConvId::new("g:1"),
        msg: MsgId::new("77"),
    });
    writer.tick(&locked, d.path());
    let note = d.path().join("ocr-index").join("me.gone.json");
    assert!(!fs::read_to_string(&note).unwrap().contains("made-up"));
    assert_eq!(fs::read(&file).unwrap(), sealed);

    set_key(d.path(), "me", Some(DataKey::new([7; 32])));
    let later = with_list();
    let mut writer = save_model(&later, d.path());
    writer.tick(&later, d.path());
    assert_eq!(later.lock().state().photo_texts().count(), 0);
    assert!(!note.exists() && !file.exists());
}

/// Switches `model` to another account and returns what it handed over.
fn switch_away(model: &SharedModel) -> Leaving {
    let handed: Arc<Mutex<Vec<Leaving>>> = Arc::default();
    let into = Arc::clone(&handed);
    model.lock().state_mut().on_leave(Arc::new(move |leaving| {
        into.lock().unwrap().push(leaving);
    }));
    apply(
        model,
        ClientEvent::AccountSwitched {
            next: Some(account("other")),
            cache: None,
        },
    );
    handed.lock().unwrap().remove(0)
}

fn unshowable(model: &SharedModel, id: &str) {
    let mut bad = message(id, 20_000);
    bad.body = MessageBody::Text(zalor_model::PANIC_SEAM.into());
    apply(
        model,
        ClientEvent::MessageReceived {
            conv: ConvId::new("g:2"),
            message: bad,
        },
    );
}

fn set_aside_in(data: &Path) -> usize {
    fs::read_dir(folder(data).join("set-aside")).map_or(0, Iterator::count)
}

/// What the writer already put away, and what it could not read, is not lost with the save
/// an account switch makes.
#[test]
fn leaving_an_account_keeps_what_was_set_aside() {
    let d = dir("leave-aside");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    unshowable(&model, "bad");
    assert!(writer.tick(&model, d.path()));
    assert_eq!(set_aside_in(d.path()), 1);
    let damaged = folder(d.path()).join("0123.chat.unreadable");
    fs::write(&damaged, "not json").unwrap();
    receive(&model, "g:2", "late");

    writer.leave(d.path(), switch_away(&model));

    assert_eq!(set_aside_in(d.path()), 1);
    assert!(damaged.exists());
    let saved = loaded(d.path());
    assert_eq!(messages_in(&saved, "g:2"), 2);
}

/// One set aside since the last look is nowhere but in the model when the account is left.
#[test]
fn leaving_an_account_puts_away_what_was_not_written_yet() {
    let d = dir("leave-pending");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    unshowable(&model, "bad");

    writer.leave(d.path(), switch_away(&model));

    assert_eq!(set_aside_in(d.path()), 1);
}

/// And when it cannot be put away, the files stay as they were.
#[test]
fn leaving_an_account_writes_nothing_over_what_cannot_be_set_aside() {
    let d = dir("leave-blocked");
    let model = populated();
    let mut writer = save_model(&model, d.path());
    fs::write(folder(d.path()).join("set-aside"), "").unwrap();
    let before = files(&folder(d.path()));
    unshowable(&model, "bad");
    receive(&model, "g:2", "late");

    writer.leave(d.path(), switch_away(&model));

    assert_eq!(files(&folder(d.path())), before);
}

/// Left before the writer had read its folder into the model: the model has less than the
/// folder.
#[test]
fn leaving_an_account_not_read_back_yet_keeps_its_folder() {
    let d = dir("leave-early");
    save_model(&populated(), d.path());
    let before = files(&folder(d.path()));
    let (model, _) = quiet_model();
    apply(&model, ClientEvent::LoggedIn(account("me")));
    let mut writer = Writer::new(None);

    writer.leave(d.path(), switch_away(&model));

    assert_eq!(files(&folder(d.path())), before);
}

/// "Add account" leaves nobody signed in: the chats the run started with are not put back.
#[test]
fn after_a_switch_the_account_of_the_start_is_not_looked_for() {
    let d = dir("start-left");
    let model = populated();
    let mut writer = Writer::new(None);
    writer.at_start = Some("me".into());
    writer.late = true;
    writer.leave(d.path(), switch_away(&model));
    assert!(writer.at_start.is_none() && !writer.late);
    assert!(!writer.awaits(&model, d.path()));
}
