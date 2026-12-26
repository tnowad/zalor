use std::sync::Mutex;

use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, IncomingMessage, ListEvent, MsgId, Reactions,
    Timestamp, UserId,
};

use super::*;
use crate::shell::phone::tests::{chat, signed_in};

#[derive(Default)]
struct Told(Mutex<Vec<(bool, Vec<String>)>>);

impl Told {
    fn take(&self) -> Vec<(bool, Vec<String>)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl Bridge for Told {
    fn documents(&self, on: bool, revoke: Vec<String>) {
        self.0.lock().unwrap().push((on, revoke));
    }
    fn unname_calls(&self, _: Option<&str>, _: &[String]) -> bool {
        true
    }
    fn pin_call(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn add_contact(&self, _: &str, _: &str) -> bool {
        false
    }
    fn pick_contact(&self) -> bool {
        false
    }
}

/// A file's URL is a Zalo address ending in its path.
const HOST: &str = "https://f.zdn.vn";

struct Rig {
    root: PathBuf,
    documents: Documents,
    told: Arc<Told>,
    state: State,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Rig {
    /// Signed in with chats `u:2`, `u:3`, hidden and shared chats known, turned on.
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zalor-docs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("media/me/ZaloDownloads")).unwrap();
        let root = root.canonicalize().unwrap();
        let told = Arc::new(Told::default());
        let mut documents = Documents::new(&root, told.clone());
        documents.inline = true;
        documents.local = Some(LocalData {
            history: |_, _| Ok(Vec::new()),
            file: |_, url| url.strip_prefix(HOST).map(PathBuf::from),
            locked: |_, _| false,
            temp: || None,
            session: |_| 0,
            watch: |_, _, _| {},
            commit: |_, _, _| false,
        });
        let mut state = signed_in();
        for c in [chat("u:2", true), chat("u:3", true)] {
            state.apply(ClientEvent::ConversationsDiscovered(vec![c]));
        }
        state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        state.apply(ClientEvent::Sharing(
            zalor_model::sharing::SharingEvent::Loaded(Vec::new()),
        ));
        Self {
            root,
            documents,
            told,
            state,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.root.join("media/me/ZaloDownloads").join(name);
        std::fs::write(&path, name).unwrap();
        path
    }

    /// Puts messages holding `paths` into `conv`.
    fn send(&mut self, conv: &str, paths: &[&Path]) {
        let messages = paths
            .iter()
            .enumerate()
            .map(|(i, path)| IncomingMessage {
                server_id: MsgId::new(format!("{conv}-{i}")),
                local_id: None,
                sender: UserId::new("2"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Attachment(Attachment {
                    kind: AttachmentKind::File,
                    url: Some(format!("{HOST}{}", path.display())),
                    ..Attachment::default()
                }),
                reactions: Reactions::default(),
            })
            .collect();
        self.state.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new(conv),
            messages,
            has_older: false,
        });
    }

    fn frame(&mut self, passcode: bool) -> Option<Command> {
        self.documents.frame(&mut self.state, passcode)
    }

    fn turn_on(&mut self) {
        self.frame(false);
        self.documents.set_enabled(true);
        // The index is made at once, not at the next refresh.
        self.frame(false);
    }

    fn index(&self) -> String {
        std::fs::read_to_string(self.root.join("documents/index")).unwrap_or_default()
    }

    fn names(&self) -> Vec<String> {
        self.index()
            .lines()
            .skip(1)
            .map(|l| l.split('\t').nth(5).unwrap().to_owned())
            .collect()
    }

    fn id_of(&self, name: &str) -> String {
        let index = self.index();
        let line = index
            .lines()
            .find(|l| l.contains(&format!("\t{name}\t")))
            .unwrap();
        line.split('\t').next().unwrap().to_owned()
    }

    fn again(&mut self) {
        self.documents.lock().made_at = None;
        self.frame(false);
    }
}

#[test]
fn nothing_is_listed_until_it_is_turned_on() {
    let mut rig = Rig::new("off");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.frame(false);
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take(), [(false, Vec::new())]);
    rig.turn_on();
    assert_eq!(rig.names(), ["a.pdf"]);
    assert_eq!(rig.told.take(), [(true, Vec::new())]);
}

#[test]
fn an_id_is_random_stays_with_its_file_and_says_nothing_of_it() {
    let mut rig = Rig::new("ids");
    let (a, b) = (rig.file("a.pdf"), rig.file("b.pdf"));
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let id = rig.id_of("a.pdf");
    assert_eq!(id.len(), 32);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    rig.send("u:2", &[&a, &b]);
    rig.again();
    assert_eq!(rig.id_of("a.pdf"), id);
    assert_ne!(rig.id_of("b.pdf"), id);
    // A new process reads them back.
    let fresh = Documents::new(&rig.root, rig.told.clone());
    assert_eq!(fresh.lock().ids.len(), 2);
}

#[test]
fn a_passcode_takes_everything_away_and_revokes_the_grants() {
    let mut rig = Rig::new("passcode");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let id = rig.id_of("a.pdf");
    rig.told.take();
    rig.frame(true);
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take(), [(false, vec![id])]);
    // Nor can it be turned on under one.
    rig.documents.set_enabled(true);
    rig.frame(true);
    assert_eq!(rig.index(), "");
}

#[test]
fn turning_it_off_revokes_the_grants() {
    let mut rig = Rig::new("setting");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let id = rig.id_of("a.pdf");
    rig.told.take();
    rig.documents.set_enabled(false);
    assert!(!rig.documents.enabled());
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take(), [(false, vec![id])]);
}

#[test]
fn signing_out_takes_it_away_without_a_frame_and_the_setting_with_it() {
    let mut rig = Rig::new("signout");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let id = rig.id_of("a.pdf");
    rig.told.take();
    rig.state.apply(ClientEvent::LoggedOut { reason: None });
    rig.state.start_qr_login();
    rig.documents.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take(), [(false, vec![id])]);
    assert_eq!(rig.documents.turned_on_for(), None, "asked for again");
}

#[test]
fn another_account_is_not_offered_what_the_first_turned_on() {
    let mut rig = Rig::new("account");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    rig.told.take();
    rig.state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("other"),
        display_name: "Other".into(),
        phone: None,
        avatar_url: None,
    }));
    rig.documents.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take().first().map(|t| t.0), Some(false));
}

#[test]
fn a_hidden_chats_files_are_never_listed_even_when_also_elsewhere() {
    let mut rig = Rig::new("hidden");
    let (secret, shared, plain) = (rig.file("s.pdf"), rig.file("both.pdf"), rig.file("p.pdf"));
    rig.send("u:3", &[&secret, &shared]);
    rig.send("u:2", &[&shared, &plain]);
    rig.turn_on();
    assert_eq!(rig.names(), ["both.pdf", "p.pdf", "s.pdf"]);
    let secret_id = rig.id_of("s.pdf");
    rig.told.take();
    rig.state
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "u:3",
        )])));
    // Gone before any frame.
    rig.documents.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
    rig.frame(false);
    assert_eq!(rig.names(), ["p.pdf"]);
    let revoked: Vec<String> = rig.told.take().into_iter().flat_map(|t| t.1).collect();
    assert!(revoked.contains(&secret_id));
}

#[test]
fn a_chat_that_blocks_sharing_is_not_listed_and_nothing_is_until_that_is_known() {
    let mut rig = Rig::new("blocked");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.state.apply(ClientEvent::Sharing(
        zalor_model::sharing::SharingEvent::Changed {
            conv: ConvId::new("u:2"),
            blocked: true,
        },
    ));
    rig.turn_on();
    assert_eq!(rig.names(), Vec::<String>::new());

    let mut rig = Rig::new("unknown");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    let mut state = signed_in();
    std::mem::swap(&mut state, &mut rig.state);
    rig.frame(false);
    rig.documents.set_enabled(true);
    assert!(rig.frame(false).is_some(), "asks which chats block sharing");
    assert!(rig.frame(false).is_none(), "once");
    assert_eq!(rig.index(), "");
}

// Makes a symbolic link, which is Unix's here; the provider itself is Android only.
#[cfg(unix)]
#[test]
fn only_a_download_is_listed_whatever_a_message_points_at() {
    let mut rig = Rig::new("confined");
    let session = rig.root.join("session.json");
    std::fs::write(&session, "secret").unwrap();
    let link = rig.root.join("media/me/ZaloDownloads/link.pdf");
    std::os::unix::fs::symlink(&session, &link).unwrap();
    let dotted = rig
        .root
        .join("media/me/ZaloDownloads/../../../session.json");
    let inside = rig.file("ok.pdf");
    rig.send("u:2", &[&session, &link, &dotted, &inside]);
    rig.turn_on();
    assert_eq!(rig.names(), ["ok.pdf"]);
}

#[test]
fn a_list_made_before_it_was_withdrawn_is_not_written() {
    let mut rig = Rig::new("late");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let before = rig.documents.lock().generation;
    rig.frame(true);
    rig.documents.publish(
        before,
        Some(vec![Found {
            path: a,
            millis: 0,
            size: 1,
        }]),
    );
    assert_eq!(rig.index(), "");
}

#[test]
fn a_history_that_hides_what_to_leave_out_lists_nothing() {
    let mut rig = Rig::new("unreadable");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    if let Some(local) = &mut rig.documents.local {
        local.history = |_, conv| {
            if conv.as_str() == "u:3" {
                Err(std::io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(Vec::new())
            }
        };
    }
    rig.state
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "u:3",
        )])));
    rig.turn_on();
    assert_eq!(rig.index(), "");
}

#[test]
fn leaving_the_app_lists_what_was_just_downloaded() {
    let mut rig = Rig::new("left");
    let (a, b) = (rig.file("a.pdf"), rig.file("b.pdf"));
    rig.send("u:2", &[&a]);
    rig.turn_on();
    rig.send("u:2", &[&a, &b]);
    rig.frame(false);
    assert_eq!(rig.names(), ["a.pdf"], "not read again every frame");
    rig.documents.left();
    rig.frame(false);
    assert_eq!(rig.names(), ["a.pdf", "b.pdf"]);
}

#[test]
fn signing_out_without_the_sign_in_screen_takes_it_away_too() {
    let mut rig = Rig::new("loggedout");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let id = rig.id_of("a.pdf");
    rig.told.take();
    rig.state.apply(ClientEvent::LoggedOut { reason: None });
    rig.documents.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
    assert_eq!(rig.told.take(), [(false, vec![id])]);
}

#[test]
fn a_process_without_a_screen_withdraws_what_an_earlier_one_listed() {
    let mut rig = Rig::new("headless");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let headless = Documents::new(&rig.root, rig.told.clone());
    // Not restored yet, then as it was: the list stays.
    headless.model_changed(&State::new());
    headless.model_changed(&rig.state);
    assert_eq!(rig.names(), ["a.pdf"]);
    rig.state
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "u:2",
        )])));
    headless.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
}

#[test]
fn a_list_nothing_is_known_about_is_removed() {
    let mut rig = Rig::new("orphan");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    std::fs::remove_file(rig.root.join("documents/made")).unwrap();
    let _fresh = Documents::new(&rig.root, rig.told.clone());
    assert_eq!(rig.index(), "");
}

#[test]
fn an_ended_session_or_a_takeover_unlists_until_the_same_account_is_back() {
    for event in [
        ClientEvent::SessionExpired,
        ClientEvent::Terminated {
            reason: "elsewhere".into(),
        },
    ] {
        let mut rig = Rig::new(&format!(
            "revoked-{}",
            matches!(event, ClientEvent::SessionExpired)
        ));
        let a = rig.file("a.pdf");
        rig.send("u:2", &[&a]);
        rig.turn_on();
        let id = rig.id_of("a.pdf");
        rig.told.take();
        rig.state.apply(event.clone());
        // Without a frame.
        rig.documents.model_changed(&rig.state);
        assert_eq!(rig.index(), "");
        assert_eq!(rig.told.take(), [(false, vec![id])]);
        rig.frame(false);
        assert_eq!(rig.index(), "");
        assert!(rig.documents.turned_on_for().is_some(), "the setting stays");
    }
    // Signing in again after the session ended goes through the QR screen, which keeps it too.
    let mut rig = Rig::new("relogin");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    rig.state.apply(ClientEvent::SessionExpired);
    assert!(rig.state.log_in_again().is_some());
    rig.documents.model_changed(&rig.state);
    rig.frame(false);
    assert_eq!(rig.index(), "");
    assert!(rig.documents.turned_on_for().is_some());
    rig.state.apply(ClientEvent::LoggedIn(zalor_model::Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    rig.again();
    assert_eq!(rig.names(), ["a.pdf"]);
}

/// No frame is drawn after the removal, and the stored history still holds the message: the
/// app is in the background and has not written it yet.
#[test]
fn a_removed_message_leaves_the_list_without_a_frame_and_loses_its_grant() {
    let removals: [(&str, ClientEvent); 2] = [
        (
            "recall",
            ClientEvent::MessageRecalled {
                conv: ConvId::new("u:2"),
                msg: MsgId::new("u:2-1"),
            },
        ),
        (
            "delete",
            ClientEvent::MessageDeleted {
                conv: ConvId::new("u:2"),
                msg: MsgId::new("u:2-1"),
            },
        ),
    ];
    for (name, event) in removals {
        let mut rig = Rig::new(name);
        let (a, b) = (rig.file("a.pdf"), rig.file("b.pdf"));
        rig.send("u:2", &[&a, &b]);
        rig.turn_on();
        let gone = rig.id_of("b.pdf");
        let kept = rig.id_of("a.pdf");
        rig.told.take();
        rig.state.apply(event);
        rig.documents.model_changed(&rig.state);
        assert_eq!(rig.names(), ["a.pdf"], "{name}");
        assert_eq!(rig.id_of("a.pdf"), kept, "{name}");
        assert_eq!(rig.told.take(), [(true, vec![gone])], "{name}");
    }
}

#[test]
fn a_removal_that_cannot_be_read_anew_leaves_nothing_listed() {
    let mut rig = Rig::new("closed");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    rig.documents.local = None;
    rig.state.forget_photo_texts();
    rig.documents.model_changed(&rig.state);
    assert_eq!(rig.index(), "");
}

#[test]
fn only_a_connected_app_keeps_an_old_list_fresh() {
    let mut rig = Rig::new("fresh");
    let a = rig.file("a.pdf");
    rig.send("u:2", &[&a]);
    rig.turn_on();
    let index = rig.root.join("documents/index");
    let age = || {
        std::fs::metadata(&index)
            .unwrap()
            .modified()
            .unwrap()
            .elapsed()
            .unwrap_or_default()
    };
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&index).unwrap();
    file.set_modified(old).unwrap();
    rig.documents.model_changed(&rig.state);
    assert!(age() >= CONFIRM, "offline: nothing is known");
    rig.state
        .apply(ClientEvent::Connection(ConnectionState::Online));
    rig.documents.model_changed(&rig.state);
    assert!(age() < CONFIRM);
}
