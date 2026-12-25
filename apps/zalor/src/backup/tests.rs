//! Tests of [`BackupRunner`] against a model and temporary directories.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use zalor_model::{Account, ClientEvent, Command, ConvId, MessageBody, State, UserId};
use zalor_ui::{
    BackupOutcome, BackupRequest, BackupStatus, LeftOut, ModelOptions, SharedModel, Waker,
    event_channel,
};

use super::history::{History, account_history_path, import_zalo, load_history, save_history};
use super::testing::{backup_file, history, temp};
use super::*;
use crate::settings::{Settings, SharedSettings};
use zalor_backend::backup::archive::{collect_files, read_archive, write_archive};

fn signed_in_state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

#[test]
fn imported_messages_show_in_their_conversations() {
    let mut history = History::default();
    import_zalo(&backup_file("k"), "k", &mut history, |_, _| {}).unwrap();
    let mut state = signed_in_state();
    for event in history.events(|id| format!("Chat {id}")) {
        state.apply(event);
    }
    let group = state
        .conversation(&ConvId::new("g-77"))
        .expect("discovered");
    assert_eq!(group.name, "Chat g-77");
    let window = state
        .messages(&ConvId::new("g-77"))
        .expect("messages loaded");
    assert_eq!(window.len(), 80);
    // Oldest first, and the text is the backup's.
    let texts: Vec<String> = window
        .iter()
        .map(|m| match &m.body {
            MessageBody::Text(t) => t.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(texts[0], "Tin nhắn số 5 — xin chào, ăn cơm chưa?");
    assert_eq!(
        texts.last().unwrap(),
        "Tin nhắn số 400 — xin chào, ăn cơm chưa?"
    );
    // Loading the same history twice does not double it.
    for event in history.events(ToOwned::to_owned) {
        state.apply(event);
    }
    assert_eq!(state.messages(&ConvId::new("g-77")).unwrap().len(), 80);
}

fn new_runner(dirs: &Dirs, settings: &SharedSettings) -> (BackupRunner, SharedModel) {
    let (tx, _rx) = mpsc::channel::<Command>();
    let (_events, _) = event_channel();
    let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
    (
        BackupRunner::new(model.clone(), dirs.clone(), settings.clone(), Waker::new()),
        model,
    )
}

fn wait(runner: &BackupRunner) -> BackupStatus {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = runner.status();
        if !status.busy && status.outcome.is_some() {
            return status;
        }
        assert!(Instant::now() < deadline, "the job did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The whole flow through the runner: import a Zalo backup, then export zalor's data,
/// lose it, and restore it into a fresh run.
/// Starred messages live in the per-account chat cache, so the archive carries them and a
/// restore puts them back into the running model.
#[test]
fn starred_messages_travel_in_the_backup() {
    use zalor_model::{
        Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId, Reactions, State,
        Timestamp,
    };
    let root = temp("stars");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let settings = SharedSettings::new(Settings::default(), dirs.config.clone());
    // The account's cache as the app writes it, with one starred message.
    let mut source = State::new();
    source.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = ConvId::new("a");
    source.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv.clone(),
        ConversationKind::Direct {
            peer: UserId::new("bob"),
        },
        "Bob",
    )]));
    source.apply(ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: vec![IncomingMessage {
            server_id: MsgId::new("7"),
            local_id: None,
            sender: UserId::new("bob"),
            ts: Timestamp(500),
            body: MessageBody::Text("keep this".into()),
            reactions: Reactions::default(),
        }],
        has_older: false,
    });
    let uid = source
        .messages(&conv)
        .unwrap()
        .by_server_id(&MsgId::new("7"))
        .unwrap()
        .uid;
    assert!(source.set_starred(&conv, uid, true, Timestamp(900)));
    let data = dirs.data.as_ref().unwrap();
    fs::create_dir_all(data.join("chat-cache")).unwrap();
    crate::cache::save(
        &crate::cache::path_for(data, "me").unwrap(),
        &source.snapshot(50).unwrap(),
    )
    .unwrap();

    let (runner, _) = new_runner(&dirs, &settings);
    let archive = root.join("stars.zalorbak");
    runner.start(BackupRequest::Export {
        path: archive.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    });
    assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));

    // A fresh app without the cache: the restore brings the star back.
    fs::remove_dir_all(data.join("chat-cache")).unwrap();
    let (fresh_runner, fresh_model) = new_runner(&dirs, &settings);
    assert!(fresh_model.lock().state().starred().is_empty());
    fresh_runner.start(BackupRequest::Restore {
        path: archive,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&fresh_runner).outcome,
        Some(BackupOutcome::Restored(LeftOut::default()))
    );
    let model = fresh_model.lock();
    let stars = model.state().starred();
    assert_eq!(stars.len(), 1);
    assert_eq!(stars[0].server_id, MsgId::new("7"));
    assert_eq!(stars[0].body, MessageBody::Text("keep this".into()));
    assert_eq!(stars[0].starred_at, Timestamp(900));
    drop(model);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
#[expect(clippy::too_many_lines, reason = "one flow, step by step")]
fn import_export_and_restore_round_trip() {
    let root = temp("flow");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    fs::create_dir_all(&root).unwrap();
    let settings = SharedSettings::new(
        Settings {
            language: "vi".into(),
            notify_sound: false,
            ..Settings::default()
        },
        dirs.config.clone(),
    );
    // Cache files the app wrote earlier (two accounts), derived caches and a session file
    // that must stay out.
    let data = dirs.data.as_ref().unwrap();
    fs::create_dir_all(data.join("chat-cache")).unwrap();
    fs::write(data.join("chat-cache/me.json"), b"not a snapshot").unwrap();
    fs::write(data.join("chat-cache/other.json"), b"other").unwrap();
    for derived in [
        "list-cache",
        "settings-cache",
        "sticker-store",
        "search-index",
        "download-index",
    ] {
        fs::create_dir_all(data.join(derived)).unwrap();
        fs::write(data.join(derived).join("me.json"), b"derived").unwrap();
    }
    fs::write(
        dirs.data.as_ref().unwrap().join("session.json"),
        b"SECRET COOKIES",
    )
    .unwrap();
    settings.update(|s| s.notify_calls = false);

    let (runner, model) = new_runner(&dirs, &settings);
    let zalo = root.join("zalo.zdb");
    fs::write(&zalo, backup_file("topsecret")).unwrap();

    // A wrong key first: reported, nothing written.
    runner.start(BackupRequest::ImportZalo {
        path: zalo.clone(),
        key: "wrong".into(),
    });
    assert_eq!(wait(&runner).outcome, Some(BackupOutcome::WrongKeyOrFile));
    assert!(
        !account_history_path(dirs.data.as_ref().unwrap(), "me")
            .unwrap()
            .exists()
    );

    runner.start(BackupRequest::ImportZalo {
        path: zalo,
        key: "topsecret".into(),
    });
    assert_eq!(
        wait(&runner).outcome,
        Some(BackupOutcome::Imported {
            messages: 401,
            conversations: 2,
            cut: false,
        })
    );
    // It is in the running model and on disk.
    assert_eq!(
        model
            .lock()
            .state()
            .messages(&ConvId::new("g-77"))
            .unwrap()
            .len(),
        80
    );
    assert_eq!(
        load_history(&account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap())
            .unwrap()
            .message_count(),
        401
    );

    // Export.
    let archive = root.join("mine.zalorbak");
    runner.start(BackupRequest::Export {
        path: archive.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    });
    assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));
    let bytes = fs::read(&archive).unwrap();
    assert!(!bytes.windows(14).any(|w| w == b"SECRET COOKIES"));
    let names: Vec<String> = read_archive(&bytes)
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(
        names,
        [
            "chat-cache/me.json",
            "imported-history/me.json",
            "settings.json"
        ]
    );

    // Lose the data, then restore into a fresh app.
    fs::remove_file(account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap()).unwrap();
    fs::remove_file(data.join("chat-cache/me.json")).unwrap();
    let fresh = SharedSettings::new(Settings::default(), dirs.config.clone());
    let (fresh_runner, fresh_model) = new_runner(&dirs, &fresh);
    fresh_runner.start(BackupRequest::Restore {
        path: archive,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&fresh_runner).outcome,
        Some(BackupOutcome::Restored(LeftOut::default()))
    );
    assert_eq!(
        load_history(&account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap())
            .unwrap()
            .message_count(),
        401
    );
    assert_eq!(
        fresh_model
            .lock()
            .state()
            .messages(&ConvId::new("1001"))
            .unwrap()
            .len(),
        321
    );
    // The settings came back, live and on disk.
    assert_eq!(fresh.get().language, "vi");
    assert!(!fresh.get().notify_sound && !fresh.get().notify_calls);
    assert_eq!(
        crate::settings::load(dirs.config.as_ref().unwrap()).language,
        "vi"
    );

    // Not an archive: reported, nothing changes.
    let junk = root.join("junk.zalorbak");
    fs::write(&junk, b"junk").unwrap();
    fresh_runner.start(BackupRequest::Restore {
        path: junk,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&fresh_runner).outcome,
        Some(BackupOutcome::WrongKeyOrFile)
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn restoring_keeps_this_machines_startup_switches() {
    let root = temp("startup");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let theirs = Settings {
        autostart: true,
        start_minimized: true,
        ..Settings::default()
    };
    let archive = write_archive(
        &[(
            "settings.json".to_owned(),
            serde_json::to_vec(&theirs).unwrap(),
        )],
        0,
    )
    .unwrap();
    fs::create_dir_all(&root).unwrap();
    let file = root.join("theirs.zalorbak");
    fs::write(&file, archive).unwrap();
    let mine = SharedSettings::new(Settings::default(), dirs.config.clone());
    let (runner, _model) = new_runner(&dirs, &mine);
    runner.start(BackupRequest::Restore {
        path: file,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&runner).outcome,
        Some(BackupOutcome::Restored(LeftOut::default()))
    );
    assert!(!mine.get().autostart && !mine.get().start_minimized);
    fs::remove_dir_all(&root).unwrap();
}

fn sign_in(model: &SharedModel, uid: &str) {
    let mut core = model.lock();
    let _ = core
        .state_mut()
        .apply(ClientEvent::LoggedOut { reason: None });
    let _ = core.state_mut().apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(uid),
        display_name: uid.into(),
        phone: None,
        avatar_url: None,
    }));
}

fn shows(model: &SharedModel, chat: &str) -> bool {
    model.lock().state().messages(&ConvId::new(chat)).is_some()
}

fn runner_in(root: &Path) -> (BackupRunner, SharedModel, PathBuf) {
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let settings = SharedSettings::new(Settings::default(), dirs.config.clone());
    let (runner, model) = new_runner(&dirs, &settings);
    (runner, model, root.join("data"))
}

#[test]
fn an_accounts_imported_history_is_shown_to_it_only() {
    let root = temp("owned");
    let (runner, model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1"])])).unwrap();
    runner.follow_account();
    assert!(shows(&model, "1"));
    sign_in(&model, "other");
    runner.follow_account();
    assert!(!shows(&model, "1"));
    assert!(!runner.status().unowned_history);
    sign_in(&model, "me");
    runner.follow_account();
    assert!(shows(&model, "1"));
    fs::remove_dir_all(&root).unwrap();
}

/// Switching leaves the model empty of it, also when the runner never saw the other account.
#[test]
fn imported_history_is_shown_again_after_switching_away_and_back() {
    let root = temp("back-again");
    let (runner, model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1"])])).unwrap();
    runner.follow_account();
    assert!(shows(&model, "1"));
    for uid in ["other", "me"] {
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::AccountSwitched {
                next: Some(Account {
                    user_id: UserId::new(uid),
                    display_name: uid.into(),
                    phone: None,
                    avatar_url: None,
                }),
                cache: None,
            });
    }
    assert!(!shows(&model, "1"));
    runner.follow_account();
    assert!(shows(&model, "1"));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_old_history_that_identifies_its_account_goes_to_that_account() {
    let root = temp("identified");
    let (runner, model, data) = runner_in(&root);
    let old = history_path(&data);
    save_history(&old, &history(&[("1", &["1", "7"])])).unwrap();
    runner.follow_account();
    assert!(!shows(&model, "1"), "another account's");
    assert!(!runner.status().unowned_history, "and not to be claimed");
    assert!(old.exists());
    sign_in(&model, "7");
    runner.follow_account();
    assert!(shows(&model, "1"));
    assert!(!old.exists());
    let moved = load_history(&account_history_path(&data, "7").unwrap()).unwrap();
    assert_eq!(moved.message_count(), 2);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_old_history_of_nobody_is_hidden_until_it_is_claimed() {
    let root = temp("unowned");
    let (runner, model, data) = runner_in(&root);
    let old = history_path(&data);
    save_history(&old, &history(&[("1", &["1"])])).unwrap();
    runner.follow_account();
    assert!(!shows(&model, "1"));
    assert!(runner.status().unowned_history);
    assert!(old.exists(), "kept");
    runner.start(BackupRequest::ClaimHistory);
    assert_eq!(
        wait(&runner).outcome,
        Some(BackupOutcome::Imported {
            messages: 1,
            conversations: 1,
            cut: false,
        })
    );
    assert!(shows(&model, "1"));
    assert!(!runner.status().unowned_history);
    assert!(!old.exists() && account_history_path(&data, "me").unwrap().exists());
    sign_in(&model, "other");
    runner.follow_account();
    assert!(!shows(&model, "1"));
    fs::remove_dir_all(&root).unwrap();
}

/// A history that cannot be read is neither written over nor removed.
#[test]
fn a_damaged_history_is_left_as_it_is() {
    let root = temp("damaged");
    let (runner, _, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"{ nope").unwrap();
    fs::write(history_path(&data), b"{ nor this").unwrap();
    let zalo = root.join("zalo.zdb");
    fs::write(&zalo, backup_file("k")).unwrap();
    runner.start(BackupRequest::ImportZalo {
        path: zalo,
        key: "k".into(),
    });
    assert!(matches!(
        wait(&runner).outcome,
        Some(BackupOutcome::Failed(_))
    ));
    runner.start(BackupRequest::ClaimHistory);
    assert!(matches!(
        wait(&runner).outcome,
        Some(BackupOutcome::Failed(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"{ nope");
    assert_eq!(fs::read(history_path(&data)).unwrap(), b"{ nor this");
    fs::remove_dir_all(&root).unwrap();
}

fn snapshot(uid: &str) -> Vec<u8> {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(uid),
        display_name: uid.into(),
        phone: None,
        avatar_url: None,
    }));
    serde_json::to_vec(&state.snapshot(5).unwrap()).unwrap()
}

fn lock_entry() -> zalor_model::app_lock::LockEntry {
    zalor_model::app_lock::LockEntry::with_iterations("1234", [1; 16], 10)
}

#[test]
fn an_export_holds_the_signed_in_accounts_data_only() {
    let root = temp("export-own");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let data = dirs.data.as_ref().unwrap();
    for uid in ["me", "other"] {
        for name in zalor_backend::backup::archive::account_files(uid) {
            fs::create_dir_all(data.join(&name).parent().unwrap()).unwrap();
            fs::write(data.join(name), uid).unwrap();
        }
    }
    fs::write(data.join(CACHE_FILE), snapshot("other")).unwrap();
    save_history(&history_path(data), &history(&[("1", &["1"])])).unwrap();
    let mut settings = Settings::default();
    settings.app_lock.set("me", lock_entry());
    settings.app_lock.set("other", lock_entry());
    settings.sync_handled = ["me".to_owned(), "other".to_owned()].into();
    crate::settings::save(dirs.config.as_ref().unwrap(), &settings).unwrap();

    let files = collect_files(&dirs, "me").unwrap();
    let names: Vec<_> = files.iter().map(|(n, _)| n.as_str()).collect();
    let mut own = zalor_backend::backup::archive::account_files("me").to_vec();
    own.push("settings.json".to_owned());
    own.push(zalor_backend::backup::archive::LOCK_NOTE.to_owned());
    assert_eq!(names, own);
    assert!(files[..6].iter().all(|(_, bytes)| bytes == b"me"));
    let exported: Settings = serde_json::from_slice(&files[6].1).unwrap();
    // That there was a lock, not the lock.
    assert!(exported.app_lock.0.is_empty());
    assert!(zalor_backend::backup::archive::had_app_lock(&files, "me"));
    assert_eq!(exported.sync_handled.iter().collect::<Vec<_>>(), ["me"]);
    assert!(collect_files(&dirs, "../other").unwrap().is_empty());
    fs::remove_dir_all(&root).unwrap();
}

/// The cache is a folder now; the archive holds it as one document, and one that gives nothing
/// stops the export.
#[test]
fn an_export_reads_the_cache_folder_or_fails() {
    let root = temp("export-folder");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let data = dirs.data.as_ref().unwrap();
    let folder = crate::cache::path_for(data, "me").unwrap();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    crate::cache::save(&folder, &serde_json::from_slice(&snapshot("me")).unwrap()).unwrap();
    let files = collect_files(&dirs, "me").unwrap();
    let (name, bytes) = &files[0];
    assert_eq!(name, "chat-cache/me.json");
    let exported: zalor_model::Snapshot = serde_json::from_slice(bytes).unwrap();
    assert_eq!(exported.account.user_id.as_str(), "me");

    fs::write(folder.join("index"), "?").unwrap();
    assert!(collect_files(&dirs, "me").is_err());
    fs::remove_dir_all(&root).unwrap();
}

/// An archive of an earlier version holds every account's data.
#[test]
fn a_restore_takes_the_signed_in_accounts_part_and_touches_no_other() {
    let root = temp("restore-own");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let data = dirs.data.as_ref().unwrap();
    fs::create_dir_all(data.join("drafts")).unwrap();
    fs::write(data.join("drafts/other.json"), b"keep").unwrap();
    save_history(&history_path(data), &history(&[("5", &["5"])])).unwrap();

    let mut theirs = Settings::default();
    theirs.app_lock.set("other", lock_entry());
    theirs.sync_handled = ["other".to_owned()].into();
    let nobodys = history(&[("9", &["9"])]);
    let files = [
        ("chat-cache/other.json".to_owned(), snapshot("other")),
        // Named for one account, holding another's.
        ("chat-cache/me.json".to_owned(), snapshot("third")),
        ("chat-cache.json".to_owned(), snapshot("me")),
        ("drafts/other.json".to_owned(), b"theirs".to_vec()),
        ("drafts/me.json".to_owned(), b"mine".to_vec()),
        ("imported-history/other.json".to_owned(), b"x".to_vec()),
        (
            HISTORY_FILE.to_owned(),
            serde_json::to_vec(&nobodys).unwrap(),
        ),
        (
            "settings.json".to_owned(),
            serde_json::to_vec(&theirs).unwrap(),
        ),
    ];
    fs::create_dir_all(&root).unwrap();
    let file = root.join("old.zalorbak");
    fs::write(&file, write_archive(&files, 0).unwrap()).unwrap();
    let mine = SharedSettings::new(Settings::default(), dirs.config.clone());
    mine.update(|s| s.app_lock.set("me", lock_entry()));
    let (runner, model) = new_runner(&dirs, &mine);
    runner.start(BackupRequest::Restore {
        path: file,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&runner).outcome,
        Some(BackupOutcome::Restored(LeftOut {
            other_accounts: 2,
            history_aside: true,
            account_settings: false,
        }))
    );
    assert_eq!(fs::read(data.join("drafts/other.json")).unwrap(), b"keep");
    assert_eq!(fs::read(data.join("drafts/me.json")).unwrap(), b"mine");
    // Its chats went into the running app, which saves them: a file written here would
    // pass for the newest cache at the next start.
    let restored: zalor_model::Snapshot = serde_json::from_slice(&snapshot("me")).unwrap();
    assert_eq!(
        model.lock().state().conversations().len(),
        restored.conversations.len()
    );
    for absent in [
        "chat-cache/me.json",
        "chat-cache/other.json",
        "imported-history/other.json",
        CACHE_FILE,
    ] {
        assert!(!data.join(absent).exists(), "{absent}");
    }
    // The waiting messages of nobody are added to, not replaced.
    assert_eq!(
        load_history(&history_path(data)).unwrap().message_count(),
        2
    );
    assert!(runner.status().unowned_history);
    // No other account's passcode comes in, and this one's stays.
    assert_eq!(mine.get().app_lock.0.keys().collect::<Vec<_>>(), ["me"]);
    assert!(mine.get().sync_handled.is_empty());
    fs::remove_dir_all(&root).unwrap();
}

/// An archive is a snapshot of an earlier day: restoring it adds its messages back and keeps
/// those imported since.
#[test]
fn restoring_keeps_messages_imported_after_the_backup() {
    let root = temp("restore-merge");
    let (runner, _model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1", "me"])])).unwrap();
    let file = root.join("old.zalorbackup");
    runner.start(BackupRequest::Export {
        path: file.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    });
    assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));

    save_history(&path, &history(&[("2", &["2", "me"])])).unwrap();
    runner.start(BackupRequest::Restore {
        path: file,
        password: zalor_ui::Password::default(),
    });
    assert!(matches!(
        wait(&runner).outcome,
        Some(BackupOutcome::Restored(_))
    ));
    let chats: Vec<String> = load_history(&path)
        .unwrap()
        .conversations
        .into_keys()
        .collect();
    assert_eq!(chats, ["1", "2"]);
    let _ = fs::remove_dir_all(&root);
}

/// A file that is there but cannot be read must not be left out of a "successful" export.
#[test]
fn an_export_that_cannot_read_a_file_fails() {
    let root = temp("unreadable");
    let (runner, _model, data) = runner_in(&root);
    // A directory where the drafts file should be: reading it is an error on every system.
    fs::create_dir_all(data.join("drafts/me.json")).unwrap();
    let file = root.join("export.zalorbak");
    runner.start(BackupRequest::Export {
        path: file.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    });
    assert!(matches!(
        wait(&runner).outcome,
        Some(BackupOutcome::Failed(_))
    ));
    assert!(!file.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_message_history_is_in_the_archive_only_when_asked() {
    use zalor_model::{IncomingMessage, MsgId, Timestamp};
    let root = temp("messages");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let data = dirs.data.as_ref().unwrap();
    fs::create_dir_all(data).unwrap();
    let settings = SharedSettings::new(Settings::default(), None);
    let conv = ConvId::new("u:7");
    let history = crate::cache::history::History::open(data, "me").unwrap();
    history
        .apply(&[zalor_model::HistoryOp::Put {
            conv: conv.clone(),
            message: Box::new(IncomingMessage {
                server_id: MsgId::new("1"),
                local_id: None,
                sender: UserId::new("7"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("from long ago".into()),
                reactions: zalor_model::Reactions::default(),
            }),
            ttl: 0,
            plain: false,
        }])
        .unwrap();
    let (runner, _) = new_runner(&dirs, &settings);
    let export = |name: &str, history: bool| {
        let path = root.join(name);
        runner.start(BackupRequest::Export {
            path: path.clone(),
            password: zalor_ui::Password::default(),
            history,
        });
        assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));
        path
    };
    let without = export("without.zalorbak", false);
    let with = export("with.zalorbak", true);
    let names = |path: &std::path::Path| -> Vec<String> {
        zalor_backend::backup::archive::read_archive(&fs::read(path).unwrap())
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    let entry = "message-history/me.json".to_owned();
    assert!(!names(&without).contains(&entry));
    assert!(names(&with).contains(&entry));

    fs::remove_dir_all(data).unwrap();
    fs::create_dir_all(data).unwrap();
    runner.start(BackupRequest::Restore {
        path: with,
        password: zalor_ui::Password::default(),
    });
    assert_eq!(
        wait(&runner).outcome,
        Some(BackupOutcome::Restored(LeftOut::default()))
    );
    let back = crate::cache::history::History::open(data, "me").unwrap();
    assert_eq!(back.page(&conv, None, 10, 0).unwrap().messages.len(), 1);
    assert!(!data.join("message-history").exists());
    fs::remove_dir_all(&root).unwrap();
}

/// `request`, overtaken at `step` by a sign-out the model has not heard of yet. Returns the
/// status it ends with.
fn overtaken(
    runner: &BackupRunner,
    data: &Path,
    step: (&'static str, f32),
    request: BackupRequest,
) -> BackupStatus {
    let data = data.to_owned();
    *runner.on_step.lock().unwrap() = Some(Box::new(move |name, at| {
        if name == step.0 && (at - step.1).abs() < f32::EPSILON {
            crate::cache::mark_signed_out(&data, "me");
        }
    }));
    runner.start(request);
    let deadline = Instant::now() + Duration::from_secs(60);
    while runner.status().busy {
        assert!(Instant::now() < deadline, "the job did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    runner.status()
}

#[test]
fn an_export_a_sign_out_overtakes_writes_and_says_nothing() {
    let root = temp("export-signout");
    let (runner, _model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1", "me"])])).unwrap();
    let file = root.join("out.zalorbackup");
    let request = BackupRequest::Export {
        path: file.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    };
    let status = overtaken(&runner, &data, ("backup.step_export", 0.8), request);
    assert_eq!(status.outcome, None);
    assert!(!file.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_restore_or_import_a_sign_out_overtakes_brings_nothing_back() {
    let root = temp("restore-signout");
    let (runner, _model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1", "me"])])).unwrap();
    let file = root.join("mine.zalorbackup");
    runner.start(BackupRequest::Export {
        path: file.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    });
    assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));

    fs::remove_file(&path).unwrap();
    let request = BackupRequest::Restore {
        path: file,
        password: zalor_ui::Password::default(),
    };
    let status = overtaken(&runner, &data, ("backup.step_restore", 0.5), request);
    assert_eq!(status.outcome, None);
    assert!(!path.exists(), "brought back after the sign-out");

    let zalo = root.join("zalo.zip");
    fs::write(&zalo, backup_file("k")).unwrap();
    let request = BackupRequest::ImportZalo {
        path: zalo,
        key: "k".into(),
    };
    let status = overtaken(&runner, &data, ("backup.step_apply", 0.8), request);
    assert_eq!(status.outcome, None);
    assert!(!path.exists(), "imported after the sign-out");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_sign_out_after_the_exports_last_check_leaves_no_file() {
    let root = temp("export-late-signout");
    let (runner, _model, data) = runner_in(&root);
    let path = account_history_path(&data, "me").unwrap();
    save_history(&path, &history(&[("1", &["1", "me"])])).unwrap();
    let file = root.join("out.zalorbackup");
    let request = BackupRequest::Export {
        path: file.clone(),
        password: zalor_ui::Password::default(),
        history: false,
    };
    let status = overtaken(&runner, &data, ("backup.step_export", 0.9), request);
    assert_eq!(status.outcome, None);
    assert!(!file.exists());
    assert!(!root.join("out.zalorbackup.zalor-part").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_file_too_large_to_be_an_archive_is_not_read() {
    let root = temp("huge-archive");
    let (runner, model, _) = runner_in(&root);
    sign_in(&model, "me");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("huge.zalorbackup");
    // A sparse file: it takes no room on disk.
    fs::File::create(&path).unwrap().set_len(1 << 30).unwrap();
    runner.start(BackupRequest::Restore {
        path,
        password: zalor_ui::Password::default(),
    });
    let outcome = wait(&runner).outcome;
    assert!(
        matches!(outcome, Some(BackupOutcome::TooLarge { .. })),
        "{outcome:?}"
    );
    let _ = fs::remove_dir_all(root);
}

/// A backup of an earlier version holds the lock itself: it restores, the lock stays behind and
/// a new one is asked for.
#[test]
fn an_old_backups_lock_is_not_restored_and_a_new_one_is_asked_for() {
    let root = temp("restore-lock");
    let dirs = Dirs {
        data: Some(root.join("data")),
        config: Some(root.join("config")),
    };
    let mut theirs = Settings::default();
    theirs.app_lock.set("me", lock_entry());
    let files = [
        ("chat-cache/me.json".to_owned(), snapshot("me")),
        (
            "settings.json".to_owned(),
            serde_json::to_vec(&theirs).unwrap(),
        ),
    ];
    fs::create_dir_all(&root).unwrap();
    let file = root.join("old.zalorbak");
    fs::write(&file, write_archive(&files, 0).unwrap()).unwrap();
    let mine = SharedSettings::new(Settings::default(), dirs.config.clone());
    let (runner, _model) = new_runner(&dirs, &mine);
    runner.start(BackupRequest::Restore {
        path: file,
        password: zalor_ui::Password::default(),
    });
    assert!(matches!(
        wait(&runner).outcome,
        Some(BackupOutcome::Restored(_))
    ));
    assert!(mine.get().app_lock.0.is_empty());
    assert!(zalor_ui::restored_lock::pending("me"));
    fs::remove_dir_all(&root).unwrap();
}
