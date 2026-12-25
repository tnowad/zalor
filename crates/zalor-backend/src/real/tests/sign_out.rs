//! What signing out removes from this computer (`files::sign_out`), with two accounts' files in
//! a temporary folder.

use std::path::Path;

use super::expiry::qr_login_replies;
use super::*;

/// Another account that signed in here before.
const OTHER: &str = "222";

/// The files of account `uid` that sign-out removes, below the data folder.
fn account_files_of(uid: &str) -> Vec<String> {
    let mut files: Vec<String> = [
        "chat-cache",
        "list-cache",
        "search-index",
        "sticker-store",
        "my-stickers",
        "own-stickers",
        "download-index",
        "settings-cache",
        "drafts",
        "todo",
        "auto-backup",
    ]
    .iter()
    .flat_map(|dir| [format!("{dir}/{uid}.json"), format!("{dir}/{uid}.json.tmp")])
    .collect();
    files.push(format!("chat-cache/{uid}/index"));
    files.push(format!("chat-cache/{uid}.unreadable/index"));
    files.push(format!("download-index/{uid}.json.bad"));
    files.push(format!("history/{uid}/u_9.json"));
    files.push(format!("media/{uid}/ZaloDownloads/secret.pdf"));
    files.push(format!("queues/{uid}.json"));
    files
}

/// [`account_files_of`] without the `.tmp` files, to look for those of an account this run has
/// signed in: a cache write of its session still under way takes the `.tmp` with it.
fn lasting_files_of(uid: &str) -> Vec<String> {
    let mut files = account_files_of(uid);
    files.retain(|f| Path::new(f).extension().is_none_or(|e| e != "tmp"));
    files
}

/// What no sign-out of [`UID`] removes.
fn kept_files() -> Vec<String> {
    let mut files = account_files_of(OTHER);
    files.extend(
        [
            "e2ee/100.json",
            // The user's own import: it stays, and only its owner is shown it.
            "imported-history.json",
            "imported-history/100.json",
            "attachments/100.json",
            "e2ee/222.json",
            "device.json",
            "trust.json",
            "Downloads/saved.pdf",
            "cache/emoji/sheet.png",
            "runtime/another.ics",
            "runtime/zalor-reminder-x.ics",
            // Only files are removed from the picture cache: a folder in there is not one.
            "cache/media/222/ZaloDownloads/theirs.pdf",
        ]
        .map(str::to_owned),
    );
    files
}

/// Copies and caches that go with any sign-out, whoever signed in.
fn shared_files() -> Vec<String> {
    [
        "cache/media/0123.jpg",
        "cache/resp_cache/404.json",
        "open/video/video-00.mp4",
        "open/report.pdf",
        "shared-out/1-0/photo.jpg",
        "runtime/zalor-reminder-42.ics",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn put(root: &Path, files: &[String]) {
    for file in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{}").unwrap();
        // A calendar file is left while the calendar may still be reading it.
        if file.starts_with("runtime/zalor-reminder-") {
            age(&path);
        }
    }
}

fn age(path: &Path) {
    let old = std::time::SystemTime::now() - Duration::from_hours(1);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(old).unwrap();
}

fn present(root: &Path, files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| root.join(f).exists())
        .cloned()
        .collect()
}

/// The account's files that are still there. Its caches may have been rewritten with what the
/// signed-in session loads, which is as good as present.
fn assert_all_there(root: &Path, files: &[String]) {
    // The old search index goes for every account at the first start.
    let files: Vec<String> = files
        .iter()
        .filter(|f| !f.starts_with("search-index/"))
        .cloned()
        .collect();
    assert_eq!(present(root, &files), files);
}

fn assert_signed_out_cleanly(h: &Harness) {
    let root = h.dir.path();
    let none = Vec::<String>::new();
    assert_eq!(present(root, &account_files_of(UID)), none);
    assert_eq!(present(root, &shared_files()), none);
    assert_eq!(present(root, &[format!("media/{UID}")]), none);
    assert_eq!(present(root, &["signed-out/100".to_owned()]), none);
    assert_all_there(root, &kept_files());
}

/// Asked for with the sign-out, the imported messages go with it; the rest that is kept stays.
#[test]
fn the_imported_messages_go_when_asked_for() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    put(h.dir.path(), &shared_files());
    put(h.dir.path(), &kept_files());
    h.send(Command::DeleteImportedHistory);
    sign_out(&mut h);
    let root = h.dir.path();
    let gone = ["imported-history/100.json".to_owned()];
    assert_eq!(present(root, &gone), Vec::<String>::new());
    let mut kept = kept_files();
    kept.retain(|f| !gone.contains(f));
    assert_all_there(root, &kept);
}

fn sign_out(h: &mut Harness) {
    h.send(Command::Logout);
    // Not by the model's session, which an expired one can find signed out already.
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { reason: Some(_) }))
    });
    wait_for_removal(h);
}

/// The files go after the event; what is asked next is answered once they have. (The script has
/// no reply for a QR code, so the answer is a failure.)
fn wait_for_removal(h: &mut Harness) {
    h.send(Command::StartQrLogin);
    h.run_until("the files removed", |_, seen| {
        seen.iter()
            .skip_while(|e| !matches!(e, ClientEvent::LoggedOut { reason: Some(_) }))
            .any(|e| matches!(e, ClientEvent::LoginFailed { .. }))
    });
}

#[test]
fn signing_out_removes_the_accounts_files_and_only_them() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    put(h.dir.path(), &kept_files());
    put(h.dir.path(), &shared_files());
    std::fs::write(
        h.dir.path().join(IDENTITY_FILE),
        br#"{"version":1,"uid":"100","identityKey":"","pending":[]}"#,
    )
    .unwrap();
    sign_out(&mut h);
    assert_signed_out_cleanly(&h);
    assert!(!h.dir.path().join(IDENTITY_FILE).exists());
}

#[test]
fn the_sync_key_of_another_account_stays() {
    let (mut h, _conn) = restored();
    let key = h.dir.path().join(IDENTITY_FILE);
    std::fs::write(
        &key,
        br#"{"version":1,"uid":"222","identityKey":"","pending":[]}"#,
    )
    .unwrap();
    sign_out(&mut h);
    assert!(key.exists());
}

/// The window is told before the files are removed, which can take long, and the note of what
/// is left to remove is there from the start in case the app ends half way.
#[test]
fn the_window_is_signed_out_before_the_files_are_removed() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    std::fs::write(h.dir.path().join(HOLD_FILE), b"").unwrap();
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    assert!(h.store.lock().unwrap().is_none(), "the login is gone");
    assert!(h.dir.path().join("signed-out/100").exists());
    assert!(
        h.dir
            .path()
            .join("media/100/ZaloDownloads/secret.pdf")
            .exists()
    );
    std::fs::remove_file(h.dir.path().join(HOLD_FILE)).unwrap();
    wait_for_removal(&mut h);
    assert_eq!(
        present(h.dir.path(), &account_files_of(UID)),
        Vec::<String>::new()
    );
    assert!(!h.dir.path().join("signed-out/100").exists());
}

/// The session expires while running: nothing is removed until the user signs out.
#[test]
fn signing_out_after_the_session_expired_removes_the_same() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    put(h.dir.path(), &kept_files());
    put(h.dir.path(), &shared_files());
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    std::thread::sleep(Duration::from_millis(100));
    assert_all_there(h.dir.path(), &lasting_files_of(UID));
    assert_all_there(h.dir.path(), &shared_files());
    sign_out(&mut h);
    assert_signed_out_cleanly(&h);
}

/// The stored session is found expired at start-up, so it was never signed in in this run.
#[test]
fn signing_out_of_a_session_that_expired_while_closed_removes_its_files() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| http.push_ok(&url::<GetMe>(), 200, &api_error(102)),
        |dir| {
            put(dir, &account_files_of(UID));
            put(dir, &kept_files());
            put(dir, &["cache/media/0123.jpg".to_owned()]);
        },
    );
    h.run_until("the expiry", |s, _| s.session_expired());
    assert_all_there(h.dir.path(), &account_files_of(UID));
    assert_all_there(h.dir.path(), &["cache/media/0123.jpg".to_owned()]);
    put(h.dir.path(), &shared_files());
    sign_out(&mut h);
    assert_signed_out_cleanly(&h);
}

/// "Log in" after expiry and then another account: signing that one out leaves the first.
#[test]
fn signing_out_of_the_next_account_leaves_the_expired_one() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    qr_login_replies(&h.http, OTHER);
    let command = h.state.log_in_again().expect("expired");
    h.send(command);
    h.run_until("the other account", |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == OTHER)
    });
    put(h.dir.path(), &account_files_of(OTHER));
    sign_out(&mut h);
    assert_eq!(
        present(h.dir.path(), &account_files_of(OTHER)),
        Vec::<String>::new()
    );
    assert_all_there(h.dir.path(), &lasting_files_of(UID));
}

/// Copies an earlier run left are removed at start-up; an account's files are not.
#[test]
fn start_up_removes_leftover_copies() {
    let device = device();
    let leftovers = [
        "open/video/video-00.mp4",
        "open/report.pdf",
        "runtime/zalor-reminder-42.ics",
    ]
    .map(str::to_owned);
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| {
            put(dir, &leftovers);
            put(dir, &account_files_of(OTHER));
            // Android expires these itself.
            put(dir, &["shared-out/1-0/photo.jpg".to_owned()]);
        },
    );
    h.run_until("signed in", |s, _| s.account().is_some());
    assert_eq!(present(h.dir.path(), &leftovers), Vec::<String>::new());
    assert_all_there(h.dir.path(), &account_files_of(OTHER));
    assert_all_there(h.dir.path(), &["shared-out/1-0/photo.jpg".to_owned()]);
}

/// A removal an earlier sign-out could not finish is done at the next start.
#[test]
fn start_up_finishes_an_earlier_sign_out() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| {
            put(dir, &account_files_of(OTHER));
            put(dir, &account_files_of("333"));
            // The signed-in account's own note is stale: it signed in again.
            put(dir, &["drafts/100.json".to_owned()]);
            put(dir, &["signed-out/222".into(), "signed-out/100".into()]);
        },
    );
    h.run_until("signed in", |s, _| s.account().is_some());
    let root = h.dir.path();
    assert_eq!(
        present(root, &account_files_of(OTHER)),
        Vec::<String>::new()
    );
    assert_all_there(root, &account_files_of("333"));
    assert!(root.join("drafts/100.json").exists());
    assert_eq!(
        present(root, &["signed-out/222".into(), "signed-out/100".into()]),
        Vec::<String>::new()
    );
}

/// Asked for at sign-out and not removed then, the imported messages still go at the next
/// start; without the asking they stay.
#[test]
fn imported_messages_that_were_asked_for_go_at_the_next_start() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| {
            put(
                dir,
                &[
                    "imported-history/222.json".to_owned(),
                    "imported-history/333.json".to_owned(),
                    "signed-out/222".to_owned(),
                    "signed-out/333".to_owned(),
                ],
            );
            std::fs::write(dir.join("signed-out/222"), "imported").unwrap();
        },
    );
    h.run_until("signed in", |s, _| s.account().is_some());
    let root = h.dir.path();
    assert!(!root.join("imported-history/222.json").exists());
    assert!(root.join("imported-history/333.json").exists());
    assert!(!root.join("signed-out/222").exists());
}

#[cfg(unix)]
#[test]
fn imported_messages_that_cannot_be_removed_stay_noted() {
    use std::os::unix::fs::PermissionsExt as _;
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    let folder = h.dir.path().join("imported-history");
    put(h.dir.path(), &[format!("imported-history/{UID}.json")]);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let writable = std::fs::write(folder.join("probe"), b"").is_ok();
    h.send(Command::DeleteImportedHistory);
    sign_out(&mut h);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let note = std::fs::read_to_string(h.dir.path().join("signed-out/100"));
    assert_eq!(note.ok().as_deref(), (!writable).then_some("imported"));
}

/// A file that cannot be removed does not stop sign-out, and is noted for the next start.
/// (Not as root, who may remove it anyway.)
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_removed_does_not_block_sign_out() {
    use std::os::unix::fs::PermissionsExt as _;
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    let folder = h.dir.path().join("media/100/ZaloDownloads");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let writable = std::fs::write(folder.join("probe"), b"").is_ok();
    sign_out(&mut h);
    let left = folder.join("secret.pdf").exists();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(left, !writable);
    assert_eq!(h.dir.path().join("signed-out/100").exists(), !writable);
    assert!(!h.dir.path().join("drafts/100.json").exists());
    assert_eq!(h.cleared.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A calendar file another running copy has just written is still on its way to the calendar.
#[test]
fn a_fresh_calendar_file_of_another_copy_stays() {
    let (mut h, _conn) = restored();
    let mine = format!("runtime/zalor-reminder-{}.ics", std::process::id());
    let theirs = "runtime/zalor-reminder-1.ics".to_owned();
    for file in [&mine, &theirs] {
        let path = h.dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }
    sign_out(&mut h);
    assert_eq!(present(h.dir.path(), &[mine, theirs.clone()]), [theirs]);
}

/// The folder the user saves files to is never emptied, wherever they put it.
#[test]
fn a_save_folder_inside_zalors_own_folders_is_left() {
    for save_dir in ["open", "media/100/ZaloDownloads/mine"] {
        let (mut h, _conn) = restored();
        let saved = format!("{save_dir}/saved.pdf");
        put(h.dir.path(), std::slice::from_ref(&saved));
        std::fs::write(h.dir.path().join(SAVE_DIR_FILE), save_dir).unwrap();
        sign_out(&mut h);
        assert_all_there(h.dir.path(), &[saved]);
    }
}

/// A picture asked for before sign-out, whose "not found" arrives after it, is not noted.
#[test]
fn a_not_found_that_arrives_after_sign_out_is_not_noted() {
    use crate::real::files::resp_cache::{RespCache, now_secs};
    let list = RespCache::global().expect("in memory in tests");
    let (mut h, _conn) = restored();
    let (during, late) = (
        "https://f.test/sign-out/404-during",
        "https://f.test/sign-out/404-late",
    );
    h.http.serve_bytes(during, 404, Vec::new());
    h.send(Command::FetchMedia { url: during.into() });
    h.run_until("the first answer", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::MediaFailed { .. }))
    });
    assert!(list.has(during, now_secs()), "noted while signed in");

    h.http.serve_bytes(late, 404, Vec::new());
    let release = h.http.hold_bytes(late);
    h.send(Command::FetchMedia { url: late.into() });
    let deadline = Instant::now() + WAIT;
    while !h.http.downloads().iter().any(|u| u == late) {
        assert!(Instant::now() < deadline, "not asked");
        std::thread::sleep(Duration::from_millis(5));
    }
    sign_out(&mut h);
    release.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!list.has(late, now_secs()));
}

/// Links are removed or passed by, never followed.
#[cfg(unix)]
#[test]
fn sign_out_does_not_follow_links() {
    use std::os::unix::fs::symlink;
    let outside = TempDir::new("zalor-outside");
    let files = [
        "a/keep.txt".to_owned(),
        "ZaloDownloads/keep.txt".to_owned(),
        "100.json".to_owned(),
    ];
    put(outside.path(), &files);
    let (mut h, _conn) = restored();
    let root = h.dir.path().to_owned();
    std::fs::create_dir_all(root.join("open/video")).unwrap();
    std::fs::create_dir_all(root.join("media")).unwrap();
    std::fs::create_dir_all(root.join("cache")).unwrap();
    // A link among the videos, an account folder, a cache folder and a store folder.
    symlink(outside.path().join("a"), root.join("open/video/link")).unwrap();
    symlink(outside.path(), root.join("media/100")).unwrap();
    symlink(outside.path(), root.join("cache/media")).unwrap();
    let _ = std::fs::remove_dir_all(root.join("todo"));
    symlink(outside.path(), root.join("todo")).unwrap();
    sign_out(&mut h);
    assert_all_there(outside.path(), &files);
    assert!(root.join("open/video/link").symlink_metadata().is_err());
}

#[test]
fn signing_out_removes_the_stored_backup_key() {
    use zalo_client::session::SecretBackend;
    let (mut h, _conn) = restored();
    std::fs::write(h.dir.path().join(KEYRING_FILE), b"").unwrap();
    let setup = format!("auto-backup/{UID}.json");
    put(h.dir.path(), std::slice::from_ref(&setup));
    std::fs::write(h.dir.path().join(&setup), br#"{"kept":true}"#).unwrap();
    h.keyring.set("backup-key:100", "a.b").unwrap();
    h.keyring.set("backup-key:222", "c.d").unwrap();
    sign_out(&mut h);
    assert!(!h.dir.path().join(&setup).exists());
    assert_eq!(h.keyring.get("backup-key:100").unwrap(), None);
    assert!(h.keyring.get("backup-key:222").unwrap().is_some());
}

/// With no keyring at hand the setup stays, and the note, so that a later start tries again.
#[test]
fn a_stored_backup_key_that_cannot_be_removed_is_tried_again() {
    let (mut h, _conn) = restored();
    let setup = format!("auto-backup/{UID}.json");
    put(h.dir.path(), std::slice::from_ref(&setup));
    std::fs::write(h.dir.path().join(&setup), br#"{"kept":true}"#).unwrap();
    sign_out(&mut h);
    let left = [setup, format!("signed-out/{UID}")];
    assert_eq!(present(h.dir.path(), &left), left);
}

/// `zalor logout` while the app runs: the app signs out as if it had been asked to, and leaves
/// the stored session, which is now a later login's, alone.
#[test]
fn a_sign_out_by_another_process_signs_the_app_out_the_same() {
    let (mut h, _conn) = restored();
    put(h.dir.path(), &account_files_of(UID));
    put(h.dir.path(), &kept_files());
    put(h.dir.path(), &shared_files());
    // What the other process does, then a login of its own.
    zalo_client::session::note_signed_out(h.dir.path(), UID).unwrap();
    let cleared = h.cleared.load(std::sync::atomic::Ordering::SeqCst);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    wait_for_removal(&mut h);
    assert_eq!(h.cleared.load(std::sync::atomic::Ordering::SeqCst), cleared);
    assert!(h.store.lock().unwrap().is_some());
    assert_signed_out_cleanly(&h);
}

/// A note of an earlier sign-out that cannot be removed does not sign the new sign-in out, is
/// said, and does not hide a later sign-out.
#[cfg(unix)]
#[test]
fn a_sign_in_wins_over_an_older_note_that_cannot_be_removed() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let device = device();
    let mut notes = PathBuf::new();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |root| {
            zalo_client::session::note_signed_out(root, UID).unwrap();
            notes = root.join("signed-out");
            mode(&notes, 0o500);
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let said = zalor_ui::i18n::t("err.signed_out_note");
    h.run_until("the warning", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Error { message } if message == said))
    });
    // At least one look of the runner for a sign-out elsewhere.
    std::thread::sleep(Duration::from_secs(6));
    while let Ok(event) = h.events.try_recv() {
        assert!(
            !matches!(event, ClientEvent::LoggedOut { .. }),
            "signed out"
        );
        h.state.apply(event);
    }
    assert!(h.state.account().is_some());
    // `zalor logout`, once the folder can be written again.
    mode(&notes, 0o700);
    zalo_client::session::note_signed_out(h.dir.path(), UID).unwrap();
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    wait_for_removal(&mut h);
}

/// A pasted picture still being copied while the session expires and another account signs in:
/// logging in again does not wait for it, and it is kept in its own account's queue.
/// The same when that other account then signs out, which is not a sign-out of the first.
#[test]
fn a_copy_under_way_as_another_account_signs_in_is_kept() {
    for then_signs_out in [false, true] {
        copy_under_way_as_another_account_signs_in(then_signs_out);
    }
}

fn copy_under_way_as_another_account_signs_in(then_signs_out: bool) {
    use crate::real::stores::outbox_store as store;
    use zalor_model::{LocalId, MediaSource, OutgoingItem};

    let (mut h, _conn) = restored();
    let hold = h.dir.path().join("hold-copy");
    std::fs::write(&hold, b"").unwrap();
    let data = b"a pasted file".to_vec();
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![OutgoingItem {
            local_id: LocalId(1_800_000_000_900),
            source: MediaSource::Bytes {
                data: data.clone().into(),
                name: "paste.bin".into(),
            },
            size: data.len() as u64,
        }],
    }));
    let deadline = Instant::now() + WAIT;
    while store::load(h.dir.path(), UID).is_empty() {
        assert!(Instant::now() < deadline, "not queued");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    qr_login_replies(&h.http, OTHER);
    let command = h.state.log_in_again().expect("expired");
    h.send(command);
    h.run_until("the other account", |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == OTHER)
    });
    while let Ok(event) = h.events.try_recv() {
        h.state.apply(event);
    }
    if then_signs_out {
        h.send(Command::Logout);
        h.run_until("signed out", |s, _| {
            matches!(s.session(), ModelSession::SignedOut)
        });
    }
    std::fs::remove_file(&hold).unwrap();
    let copy = h.dir.path().join("outbox/100/1800000000900/paste.bin");
    let deadline = Instant::now() + WAIT;
    let kept = || {
        store::load(h.dir.path(), UID)
            .iter()
            .flat_map(|i| i.payload.files())
            .any(|f| f.path.ends_with("1800000000900/paste.bin"))
    };
    while !kept() {
        assert!(Instant::now() < deadline, "the picture is in no queue");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(copy).unwrap(), data);
    // Nothing of its queue was said into the other sign-in.
    std::thread::sleep(Duration::from_millis(200));
    while let Ok(event) = h.events.try_recv() {
        assert!(
            !matches!(&event, ClientEvent::Outbox(entries) if !entries.is_empty()),
            "the first account's queue was shown"
        );
    }
}

/// With a secret store: what is there is sealed at sign-in, and after sign-out neither the key
/// nor a sealed file of the account is left, so that a copy made before can't be read.
#[test]
fn signing_out_removes_the_key_and_every_sealed_file() {
    use zalo_client::session::SecretBackend as _;

    let device = device();
    let draft =
        r#"{"u:1":{"text":{"text":"secret one","styles":[],"mentions":[]},"quote":null,"time":1}}"#;
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| {
            zalo_client::at_rest::account::turn_sealing_on(dir);
            std::fs::write(dir.join(KEYRING_FILE), b"").unwrap();
            std::fs::create_dir_all(dir.join("drafts")).unwrap();
            std::fs::write(dir.join(format!("drafts/{UID}.json")), draft).unwrap();
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let root = h.dir.path().to_owned();
    let sealed = root.join(format!("drafts/{UID}.json.s"));
    assert!(sealed.exists());
    assert!(!root.join(format!("drafts/{UID}.json")).exists());
    let account = format!("data:{UID}");
    assert!(h.keyring.get(&account).unwrap().is_some());

    sign_out(&mut h);
    assert!(h.keyring.get(&account).unwrap().is_none());
    assert!(!sealed.exists());
    assert!(zalo_client::at_rest::key(&root, UID).is_none());
}

fn files_under(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            files_under(&entry.path(), found);
        } else {
            found.push(entry.path());
        }
    }
}

/// Nothing under `h`'s data folder is sealed and the secret store has no key for it.
fn assert_plain(h: &Harness) {
    use zalo_client::session::SecretBackend as _;

    let mut files = Vec::new();
    files_under(h.dir.path(), &mut files);
    for file in files {
        let name = file.to_string_lossy();
        assert!(!name.ends_with(".s") && !name.ends_with(".sseg"), "{name}");
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(!zalo_client::at_rest::is_sealed(&bytes), "{name}");
    }
    assert!(h.keyring.get(&format!("data:{UID}")).unwrap().is_none());
    assert!(zalo_client::at_rest::key(h.dir.path(), UID).is_none());
}

fn quit(h: &mut Harness) {
    h.send(Command::Shutdown);
    h.client.take().unwrap().join(WAIT);
}

/// Sealing is off by default: with a secret store there, a plain account stays plain through
/// start, sending, quitting and the next start, and what waited is still sent.
#[test]
fn a_plain_account_stays_plain_through_start_send_quit_and_restart() {
    use super::outbox::{acks, offline, online, say, sent};

    let draft =
        r#"{"g:g1":{"text":{"text":"nháp","styles":[],"mentions":[]},"quote":null,"time":1}}"#;
    let mut h = offline(
        |dir| {
            std::fs::write(dir.join(KEYRING_FILE), b"").unwrap();
            std::fs::create_dir_all(dir.join("drafts")).unwrap();
            std::fs::write(dir.join(format!("drafts/{UID}.json")), draft).unwrap();
        },
        acks,
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    say(&mut h, &u3(), "chờ");
    h.run_until("queued", |s, _| s.outbox_queued() == 1);
    let queue = h.dir.path().join(format!("outbox/{UID}.json"));
    super::outbox::wait_until("the queue is written", || queue.exists());
    assert_plain(&h);
    super::list_cache::wait_for_cache(h.dir.path());
    quit(&mut h);
    assert_plain(&h);

    let before = h.dir.path().to_owned();
    let device = device();
    let mut next = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        // A warm start: the group list comes from what the first run cached.
        |http| {
            me_reply(http);
            http.push_ok(
                &url::<ListHidden>(),
                200,
                &encrypted(&json!({"pin": null, "threads": []})),
            );
            super::list_cache::last_msgs_reply(http);
            acks(http);
        },
        |dir| {
            let mut files = Vec::new();
            files_under(&before, &mut files);
            for file in files {
                let to = dir.join(file.strip_prefix(&before).unwrap());
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::copy(&file, to).unwrap();
            }
        },
    );
    next.run_until("the queue again", |s, _| s.outbox().len() == 1);
    let _conn = online(&mut next);
    next.run_until("sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&next), ["chờ"]);
    let said = |e: &ClientEvent| matches!(e, ClientEvent::AtRest(zalor_model::AtRest::Off));
    assert!(next.seen.iter().any(said), "Settings is not told");
    assert_plain(&next);
    quit(&mut next);
    assert_plain(&next);
}
