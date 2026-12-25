//! The gallery in the whole app: what it must never show or send.

use std::cell::Cell;
use std::rc::Rc;

use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::gallery::{
    Checked, GalleryCommand, GalleryEvent, GalleryIndex, GalleryItem, GalleryKind, SimilarGroup,
    SimilarPicture,
};
use zalor_model::list_actions::ListEvent;
use zalor_model::sharing::SharingEvent;
use zalor_model::vanish::VanishEvent;
use zalor_model::{
    Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, Reactions, Timestamp, UserId,
};

use crate::app::back::Back;
use crate::app::back::tests::{CONV, Screen};
use crate::rail::Section;

/// 2024-12-25, on the day the tests take as "today" in earlier years.
const EARLIER: i64 = 1_735_099_200_000;

fn photo(n: u32) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Image {
            width: 8,
            height: 8,
        },
        name: String::new(),
        size: 10,
        url: Some(format!("https://photo.zdn.vn/{n}.jpg")),
        thumb_url: None,
        full_url: None,
        duration_ms: 0,
        album: None,
        folder: false,
        urgency: None,
    })
}

fn received(s: &Screen, conv: &str, id: &str, ts: i64, body: MessageBody) {
    s.rig.events.send(ClientEvent::MessageReceived {
        conv: ConvId::new(conv),
        message: IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new("lan"),
            ts: Timestamp(ts),
            body,
            reactions: Reactions::default(),
        },
    });
}

/// The app in the gallery, with a picture in an open chat and one in a chat called "Bí mật".
fn gallery(width: f32) -> Screen {
    let mut s = Screen::new(width);
    s.ctx.enable_accesskit();
    s.rig
        .events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("secret"),
            ConversationKind::Group { member_count: 2 },
            "Bí mật",
        )]));
    received(&s, CONV, "p1", EARLIER, photo(1));
    received(&s, "secret", "p2", EARLIER + 1, photo(2));
    s.rig.app.section = Section::Gallery;
    s.settle();
    s
}

fn shown(s: &Screen) -> Vec<String> {
    let core = s.rig.app.model().lock();
    let now = crate::time_fmt::now().millis();
    let shown = core.state().gallery_shown(now);
    shown.map(|i| i.msg.as_str().to_owned()).collect()
}

/// Everything a screen reader is told.
fn said(s: &Screen) -> String {
    let tree = s.tree();
    tree.nodes
        .iter()
        .filter_map(|(_, n)| n.label().or_else(|| n.value()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn sent(s: &Screen) -> Vec<GalleryCommand> {
    s.rig
        .commands
        .try_iter()
        .filter_map(|c| match c {
            Command::Gallery(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn wait(s: &mut Screen) {
    for _ in 0..120 {
        s.frame(Vec::new());
    }
}

fn delete_first(s: &mut Screen) {
    s.click("Select");
    let key = |pressed| egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    s.frame(vec![key(true), key(false)]);
    s.settle();
    s.click("Delete");
    answer_check(s);
    // The dialog's button, painted above the bar's.
    s.click("Delete");
}

/// The client's answer to what the dialog asked: everything can be done.
fn answer_check(s: &mut Screen) {
    s.settle();
    let asked = sent(s).into_iter().find_map(|c| match c {
        GalleryCommand::Check { picks } => Some(picks),
        _ => None,
    });
    let asked = asked
        .expect("the dialog asks what can be done")
        .into_iter()
        .flat_map(|(c, msgs)| msgs.into_iter().map(move |m| (c.clone(), m)))
        .collect();
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Checked(Box::new(
            Checked {
                asked,
                ..Checked::default()
            },
        ))));
    s.settle();
}

#[test]
fn opening_reads_the_history_once_and_lists_every_chat() {
    let mut s = gallery(1000.0);
    assert_eq!(shown(&s), ["p2", "p1"]);
    s.settle();
    assert_eq!(sent(&s), [GalleryCommand::Load]);
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Loaded {
            index: Box::new(GalleryIndex::from_items(vec![GalleryItem {
                conv: ConvId::new(CONV),
                msg: MsgId::new("old"),
                part: 0,
                sender: UserId::new("me"),
                ts: Timestamp(1_000),
                kind: GalleryKind::File,
                name: "bao-cao.pdf".into(),
                url: "https://file.zdn.vn/a".into(),
                thumb: None,
                full: None,
                size: 3,
                ttl: 0,
            }])),
            truncated: false,
        }));
    s.settle();
    assert_eq!(shown(&s), ["p2", "p1", "old"]);
    assert!(said(&s).contains("bao-cao.pdf"));
}

#[test]
fn a_hidden_chat_is_in_no_list_count_or_reader_text() {
    let mut s = gallery(1000.0);
    assert!(said(&s).contains("Bí mật"));
    s.rig
        .events
        .send(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "secret",
        )])));
    s.settle();
    assert_eq!(shown(&s), ["p1"]);
    let said = said(&s);
    assert!(!said.contains("Bí mật"), "{said}");
}

#[test]
fn a_recalled_deleted_or_disappeared_picture_leaves_at_once() {
    let mut s = gallery(1000.0);
    s.rig.events.send(ClientEvent::MessageRecalled {
        conv: ConvId::new(CONV),
        msg: MsgId::new("p1"),
    });
    s.settle();
    assert_eq!(shown(&s), ["p2"]);
    // Its time was over when it was read.
    s.rig
        .events
        .send(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
            MsgId::new("gone"),
            1_000,
        )])));
    received(&s, CONV, "gone", EARLIER, photo(3));
    s.settle();
    assert_eq!(shown(&s), ["p2"]);
}

#[test]
fn a_chat_that_blocks_sharing_is_not_forwarded_or_saved() {
    let mut s = gallery(1000.0);
    s.rig
        .events
        .send(ClientEvent::Sharing(SharingEvent::Loaded(vec![
            ConvId::new(CONV),
        ])));
    s.settle();
    let mut core = s.rig.app.model().lock();
    let picks = [(ConvId::new(CONV), MsgId::new("p1"))];
    let to = [ConvId::new("secret")];
    assert!(core.state_mut().gallery_forward(&picks, &to, "").is_none());
    let item = core.state().gallery_shown(0).last().unwrap().clone();
    assert!(!crate::gallery::may_save(core.state(), &item));
}

#[test]
fn a_deletion_waits_and_undo_keeps_it() {
    let mut s = gallery(1000.0);
    sent(&s);
    delete_first(&mut s);
    assert!(sent(&s).is_empty(), "nothing goes before the time is up");
    s.click("Undo");
    wait(&mut s);
    assert!(sent(&s).is_empty());
    delete_first(&mut s);
    wait(&mut s);
    assert!(matches!(
        sent(&s).as_slice(),
        [GalleryCommand::DeleteForMe { picks }] if picks.len() == 2
    ));
}

#[test]
fn the_lock_drops_a_waiting_deletion_and_shows_nothing() {
    let mut s = gallery(1000.0);
    sent(&s);
    delete_first(&mut s);
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    s.rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(s.rig.app.lock.lock_now("me", &store));
    wait(&mut s);
    assert!(sent(&s).is_empty());
    let said = said(&s);
    assert!(!said.contains("Bí mật"), "{said}");
}

#[test]
fn signing_out_forgets_the_gallery_and_sends_nothing_later() {
    let mut s = gallery(1000.0);
    sent(&s);
    delete_first(&mut s);
    s.rig.events.send(ClientEvent::LoggedOut { reason: None });
    wait(&mut s);
    assert!(sent(&s).is_empty());
    assert!(shown(&s).is_empty());
    assert!(s.rig.app.model().lock().state().gallery().is_empty());
    // A late answer of the signed-out account is not taken.
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Loaded {
            index: Box::default(),
            truncated: true,
        }));
    s.settle();
    assert!(!s.rig.app.model().lock().state().gallery().truncated());
}

#[test]
fn escape_and_back_leave_selecting_first() {
    let mut s = gallery(360.0);
    s.click("Select");
    assert_eq!(s.back(), Back::Done);
    assert_eq!(s.rig.app.section, Section::Gallery);
    assert_eq!(s.back(), Back::Done);
    assert_eq!(s.rig.app.section, Section::Messages);
}

#[test]
fn the_review_keeps_one_copy_and_removes_only_what_is_confirmed() {
    let mut s = gallery(1000.0);
    s.rig.app.show_gallery_review();
    let copy = |n: u32| SimilarPicture {
        url: format!("https://photo.zdn.vn/{n}.jpg"),
        size: 10,
        width: 8,
        height: 8,
        preview_width: 1,
        preview_height: 1,
        preview: vec![0, 0, 0, 255].into(),
    };
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Similar {
            groups: vec![SimilarGroup {
                exact: true,
                pictures: vec![copy(1), copy(2)],
            }],
            looked: 2,
        }));
    s.settle();
    // The extra copy is ticked, one stays.
    assert!(said(&s).contains("Remove files: 1"), "{}", said(&s));
}

#[test]
fn on_this_day_can_leave_a_chat_out() {
    let mut prefs = crate::gallery::GalleryPrefs::default();
    let s = gallery(1000.0);
    let core = s.rig.app.model().lock();
    // 25 December 2026, noon UTC.
    let today = 1_798_200_000_000;
    assert_eq!(crate::gallery::memories(core.state(), &prefs, today), 2);
    prefs.left_out_chats.insert(ConvId::new("secret"));
    assert_eq!(crate::gallery::memories(core.state(), &prefs, today), 1);
    prefs.left_out_people.insert(UserId::new("lan"));
    assert_eq!(crate::gallery::memories(core.state(), &prefs, today), 0);
}

/// The notification switched on, for a picture of a year ago today.
fn notifying(setup: impl FnOnce(&mut crate::app::UiApp)) -> Screen {
    let mut s = gallery(1000.0);
    let year_ago = chrono::Local::now()
        .checked_sub_months(chrono::Months::new(12))
        .unwrap()
        .timestamp_millis();
    received(&s, CONV, "year", year_ago, photo(9));
    setup(&mut s.rig.app);
    let prefs = std::sync::Arc::make_mut(&mut s.rig.app.app_prefs.gallery);
    prefs.notify = true;
    s.rig.app.app_prefs.notify.enabled = true;
    // The history has answered.
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Loaded {
            index: Box::default(),
            truncated: false,
        }));
    s.settle();
    s
}

#[test]
fn with_nothing_to_tell_the_gallery_is_not_listed_every_frame() {
    let mut s = notifying(|app| {
        std::sync::Arc::make_mut(&mut app.app_prefs.gallery)
            .left_out_people
            .insert(UserId::new("lan"));
    });
    wait(&mut s);
    assert_eq!(s.rig.app.gallery.counted(), (1, Some(0)));
}

#[test]
fn a_muted_chat_brings_nothing_up_in_the_notification() {
    let mut s = notifying(|app| {
        let mutes = std::sync::Arc::make_mut(&mut app.app_prefs.mutes);
        mutes.mute(CONV, crate::mute::FOREVER);
        mutes.mute("secret", crate::mute::FOREVER);
    });
    wait(&mut s);
    assert_eq!(s.rig.app.gallery.counted().1, Some(0));
}

/// The review with two copies of one picture, its removal confirmed.
fn remove_a_copy() -> Screen {
    let mut s = gallery(1000.0);
    s.rig.app.show_gallery_review();
    let copy = |n: u32| SimilarPicture {
        url: format!("https://photo.zdn.vn/{n}.jpg"),
        size: 10,
        width: 8,
        height: 8,
        preview_width: 1,
        preview_height: 1,
        preview: vec![0, 0, 0, 255].into(),
    };
    s.rig.app.model().lock().state_mut().find_similar_pictures();
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Similar {
            groups: vec![SimilarGroup {
                exact: true,
                pictures: vec![copy(1), copy(2)],
            }],
            looked: 2,
        }));
    s.settle();
    crate::gallery::LOOKED.with(|n| n.set(0));
    s.frame(Vec::new());
    assert!(
        crate::gallery::LOOKED.with(std::cell::Cell::get) <= 4,
        "the page looks up its own pictures, not the gallery"
    );
    s.click(&crate::i18n::tf(
        "gal.remove_n",
        &[
            ("n", "1"),
            ("size", &zalor_model::storage::format_bytes(10)),
        ],
    ));
    s.click("Remove");
    s
}

#[test]
fn removing_from_the_review_waits_names_what_stays_and_can_be_undone() {
    let mut s = remove_a_copy();
    assert!(s.rig.app.gallery_removals.is_empty(), "not at once");
    assert!(!said(&s).contains("Remove files: 1"), "it is out of sight");
    s.click("Undo");
    wait(&mut s);
    assert!(s.rig.app.gallery_removals.is_empty());
    assert!(said(&s).contains("Remove files: 1"), "and back");

    let mut s = remove_a_copy();
    wait(&mut s);
    let [request] = s.rig.app.gallery_removals.as_slice() else {
        panic!("one job: {}", s.rig.app.gallery_removals.len());
    };
    let crate::StorageJob::DeleteCopies(groups) = &request.job else {
        panic!("checked where the files are");
    };
    assert_eq!(groups[0].remove, ["https://photo.zdn.vn/2.jpg"]);
    assert_eq!(groups[0].keep, ["https://photo.zdn.vn/1.jpg"]);
    assert!(
        !said(&s).contains("Remove files: 1"),
        "nothing left to remove"
    );
}

#[test]
fn selecting_everything_stops_at_a_bounded_number() {
    let mut s = gallery(1000.0);
    for n in 0..600 {
        received(&s, CONV, &format!("m{n}"), EARLIER + 10 + n, photo(1));
    }
    // The app takes events in by the frame, as many as it has time for.
    while shown(&s).len() < 602 {
        s.frame(Vec::new());
    }
    s.settle();
    s.click("Select");
    let key = egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    s.frame(vec![key]);
    s.settle();
    let said = said(&s);
    let line = said.lines().find(|l| l.ends_with("selected"));
    assert_eq!(line, Some("500 selected"));
}

#[test]
fn closing_the_app_sends_the_deletion_that_waits() {
    let mut s = gallery(1000.0);
    sent(&s);
    delete_first(&mut s);
    s.rig.app.exit();
    assert!(matches!(
        sent(&s).as_slice(),
        [GalleryCommand::DeleteForMe { .. }]
    ));
}

#[test]
fn hiding_to_the_tray_does_not_leave_the_deletion_for_a_frame() {
    let mut s = gallery(1000.0);
    let (shell, requests) = crate::shell_channel(&crate::Waker::new());
    s.rig.app.desktop = Some(crate::Desktop {
        hooks: Box::new(Busy::default()),
        requests,
    });
    sent(&s);
    delete_first(&mut s);
    assert!(shell.send(crate::ShellRequest::Hide));
    let ctx = s.ctx.clone();
    s.rig.app.shell_logic(&ctx);
    assert!(
        sent(&s)
            .iter()
            .any(|c| matches!(c, GalleryCommand::DeleteForMe { .. }))
    );
}

/// A desktop whose storage job can be kept running, with what it was asked.
#[derive(Default)]
struct Busy {
    running: Rc<Cell<bool>>,
    /// The job ends after this many looks at it.
    ends_after: Rc<Cell<usize>>,
    asked: Rc<Cell<usize>>,
    outcome: Rc<std::cell::RefCell<Option<crate::StorageOutcome>>>,
}

impl crate::DesktopHooks for Busy {
    fn close_to_tray(&mut self) -> bool {
        true
    }
    fn storage_status(&mut self) -> crate::StorageStatus {
        if let Some(left) = self.ends_after.get().checked_sub(1) {
            self.ends_after.set(left);
            self.running.set(left > 0);
        }
        crate::StorageStatus {
            busy: self.running.get(),
            outcome: self.outcome.borrow().clone(),
            ..crate::StorageStatus::default()
        }
    }
    fn storage_request(&mut self, _request: crate::StorageRequest) {
        self.asked.set(self.asked.get() + 1);
    }
}

#[test]
fn a_removal_that_leaves_files_behind_says_how_many() {
    let mut s = gallery(1000.0);
    let hooks = Busy::default();
    let (busy, outcome) = (hooks.running.clone(), hooks.outcome.clone());
    let (_shell, requests) = std::sync::mpsc::channel();
    s.rig.app.desktop = Some(crate::Desktop {
        hooks: Box::new(hooks),
        requests,
    });
    let urls = vec!["a".to_owned(), "b".to_owned()];
    let core = s.rig.app.model().clone();
    let ctx = s.ctx.clone();
    s.rig
        .app
        .remove_files(&ctx, &core.lock(), crate::StorageJob::DeleteItems(urls));
    busy.set(true);
    wait(&mut s);
    assert!(!said(&s).contains("Still on this device"), "{}", said(&s));
    *outcome.borrow_mut() = Some(crate::StorageOutcome::Partly {
        removed: 1,
        left: crate::LeftFiles(vec!["b".to_owned()]),
        detail: String::new(),
    });
    busy.set(false);
    wait(&mut s);
    assert!(
        said(&s).contains("Removed from this device: 1. Still on this device: 1"),
        "{}",
        said(&s)
    );
    s.click("Dismiss");
    s.settle();
    assert!(!said(&s).contains("Still on this device"), "{}", said(&s));
}

#[test]
fn quitting_waits_for_the_storage_job_and_then_removes() {
    let mut s = gallery(1000.0);
    let hooks = Busy::default();
    let (busy, ends, asked) = (
        hooks.running.clone(),
        hooks.ends_after.clone(),
        hooks.asked.clone(),
    );
    let (_shell, requests) = std::sync::mpsc::channel();
    s.rig.app.desktop = Some(crate::Desktop {
        hooks: Box::new(hooks),
        requests,
    });
    busy.set(true);
    let core = s.rig.app.model().clone();
    let ctx = s.ctx.clone();
    s.rig.app.remove_files(
        &ctx,
        &core.lock(),
        crate::StorageJob::DeleteItems(vec!["a".to_owned()]),
    );
    assert_eq!(asked.get(), 0);
    ends.set(3);
    s.rig.app.gallery_exit(&ctx, &mut core.lock());
    assert_eq!(asked.get(), 1);
}

#[test]
fn a_removal_waits_for_the_storage_job_instead_of_being_dropped() {
    let mut s = gallery(1000.0);
    let hooks = Busy::default();
    let (busy, asked) = (hooks.running.clone(), hooks.asked.clone());
    let (_shell, requests) = crate::shell_channel(&crate::Waker::new());
    s.rig.app.desktop = Some(crate::Desktop {
        hooks: Box::new(hooks),
        requests,
    });
    busy.set(true);
    s.rig.app.gallery_removals.push(crate::StorageRequest {
        account: "me".into(),
        job: crate::StorageJob::DeleteItems(vec!["a".into()]),
    });
    wait(&mut s);
    assert_eq!(asked.get(), 0);
    busy.set(false);
    wait(&mut s);
    assert_eq!(asked.get(), 1);
}

#[test]
fn nothing_is_forwarded_or_saved_before_the_blocking_list_is_read() {
    let s = gallery(1000.0);
    let mut core = s.rig.app.model().lock();
    // Asked, not answered.
    core.state_mut().request_sharing();
    let picks = [(ConvId::new(CONV), MsgId::new("p1"))];
    let to = [ConvId::new("secret")];
    assert!(core.state_mut().gallery_forward(&picks, &to, "").is_none());
    let item = core.state().gallery_shown(0).last().unwrap().clone();
    assert!(!crate::gallery::may_save(core.state(), &item));
}

/// A list asked for, then something happens before it arrives.
fn overtaken(happens: impl FnOnce(&Screen)) -> Screen {
    let mut s = gallery(1000.0);
    s.rig.app.gallery.hold_lists(true);
    received(&s, CONV, "p3", EARLIER + 2, photo(3));
    s.settle();
    happens(&s);
    s.settle();
    s
}

#[test]
fn while_a_list_is_made_the_last_one_shows_without_what_has_left() {
    let mut s = overtaken(|s| {
        s.rig.events.send(ClientEvent::MessageRecalled {
            conv: ConvId::new(CONV),
            msg: MsgId::new("p1"),
        });
    });
    assert_eq!(s.rig.app.gallery.listed(), ["p2", "p1"]);
    assert!(!said(&s).contains("Nhóm, 25/12/2024"), "{}", said(&s));
    s.rig.app.gallery.hold_lists(false);
    s.settle();
    assert_eq!(s.rig.app.gallery.listed(), ["p3", "p2"]);
}

#[test]
fn a_list_that_arrives_after_its_chat_was_hidden_is_thrown_away() {
    let mut s = overtaken(|s| {
        s.rig
            .events
            .send(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
                "secret",
            )])));
    });
    assert!(!said(&s).contains("Bí mật"), "{}", said(&s));
    s.rig.app.gallery.hold_lists(false);
    s.settle();
    assert_eq!(s.rig.app.gallery.listed(), ["p3", "p1"]);
}

#[test]
fn a_list_asked_for_before_the_app_locked_is_thrown_away() {
    let mut s = overtaken(|_| {});
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    s.rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(s.rig.app.lock.lock_now("me", &store));
    wait(&mut s);
    // The page starts over with a new worker: nothing held is left to arrive.
    s.rig.app.gallery.hold_lists(false);
    wait(&mut s);
    assert_eq!(s.rig.app.gallery.listed(), ["p2", "p1"]);
}

/// 100 000 made-up items: `cargo test --release -p zalor-ui --lib gallery_perf -- --ignored
/// --nocapture`.
#[test]
#[ignore = "a measurement"]
fn gallery_perf() {
    let mut s = Screen::new(1280.0);
    let conv = ConvId::new(CONV);
    let kinds = [
        GalleryKind::Photo,
        GalleryKind::Photo,
        GalleryKind::Photo,
        GalleryKind::Video,
        GalleryKind::File,
    ];
    let items: Vec<GalleryItem> = (0..100_000_i64)
        .map(|n| GalleryItem {
            conv: conv.clone(),
            msg: MsgId::new(format!("{n}")),
            part: 0,
            sender: UserId::new(if n % 2 == 0 { "me" } else { "lan" }),
            ts: Timestamp(1_700_000_000_000 - n * 600_000),
            kind: kinds[usize::try_from(n % 5).unwrap_or(0)],
            name: "a.pdf".into(),
            url: format!("https://photo.zdn.vn/{n}.jpg"),
            thumb: None,
            full: None,
            size: 3,
            ttl: 0,
        })
        .collect();
    s.rig.app.section = Section::Gallery;
    s.settle();
    let time = |what: &str, s: &mut Screen| {
        let started = std::time::Instant::now();
        s.frame(Vec::new());
        println!("{what}: {:?}", started.elapsed());
    };
    let started = std::time::Instant::now();
    let index = GalleryIndex::from_items(items);
    println!("index, in the client: {:?}", started.elapsed());
    s.rig.app.gallery.hold_lists(true);
    s.rig
        .events
        .send(ClientEvent::Gallery(GalleryEvent::Loaded {
            index: Box::new(index),
            truncated: false,
        }));
    time("frame that takes the answer and asks for a list", &mut s);
    s.rig.app.gallery.hold_lists(false);
    time(
        "frame that makes the list (its own thread in the app)",
        &mut s,
    );
    s.settle();
    let started = std::time::Instant::now();
    for _ in 0..100 {
        s.frame(Vec::new());
    }
    println!("idle frame: {:?}", started.elapsed() / 100);
    let started = std::time::Instant::now();
    let snapshot = s.rig.app.model().lock().state().gallery_snapshot();
    println!("snapshot: {:?}", started.elapsed());
    drop(snapshot);
    let wheel = |delta| {
        vec![
            egui::Event::PointerMoved(egui::pos2(600.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, delta),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let started = std::time::Instant::now();
    for _ in 0..100 {
        s.frame(wheel(-4_000.0));
    }
    println!("scrolling frame: {:?}", started.elapsed() / 100);
    s.rig.app.gallery.hold_lists(true);
    received(&s, CONV, "new", 1_800_000_000_000, photo(1));
    time("frame with one new message", &mut s);
}

/// Where the pictures are drawn, left to right.
fn tiles(s: &Screen) -> Vec<egui::Pos2> {
    let mut at: Vec<egui::Pos2> = s
        .tree()
        .nodes
        .iter()
        .filter(|(_, n)| n.label().is_some_and(|l| l.starts_with("Photos, ")))
        .filter_map(|(_, n)| n.bounds())
        .map(|r| egui::pos2((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0))
        .collect();
    // The lowest row is the grid's: above it is "On this day".
    let lowest = at.iter().map(|p| p.y).fold(0.0, f32::max);
    at.retain(|p| (p.y - lowest).abs() < 1.0);
    at.sort_by(|a, b| a.x.total_cmp(&b.x));
    at
}

fn three(width: f32) -> Screen {
    let mut s = gallery(width);
    received(&s, CONV, "p3", EARLIER + 2, photo(3));
    s.settle();
    s
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn a_mouse_drag_selects_what_it_passes() {
    let mut s = three(1000.0);
    let at = tiles(&s);
    assert_eq!(at.len(), 3);
    s.frame(vec![egui::Event::PointerMoved(at[0])]);
    s.frame(vec![button(at[0], true)]);
    s.frame(vec![egui::Event::PointerMoved(at[1])]);
    s.frame(vec![egui::Event::PointerMoved(at[2])]);
    s.frame(vec![button(at[2], false)]);
    s.settle();
    assert!(said(&s).contains("3 selected"), "{}", said(&s));
}

#[test]
fn a_long_press_and_drag_selects_on_touch() {
    let mut s = three(360.0);
    let at = tiles(&s);
    let touch = |phase, pos| egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    };
    s.frame(vec![
        touch(egui::TouchPhase::Start, at[0]),
        egui::Event::PointerMoved(at[0]),
        button(at[0], true),
    ]);
    // Held past the long press.
    wait(&mut s);
    s.frame(vec![
        touch(egui::TouchPhase::Move, at[1]),
        egui::Event::PointerMoved(at[1]),
    ]);
    s.frame(vec![
        touch(egui::TouchPhase::End, at[1]),
        button(at[1], false),
        egui::Event::PointerGone,
    ]);
    s.settle();
    assert!(said(&s).contains("2 selected"), "{}", said(&s));
}
