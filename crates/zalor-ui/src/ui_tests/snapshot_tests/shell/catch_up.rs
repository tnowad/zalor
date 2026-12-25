//! "Catch up" through the whole window: the page, "Undo", the away bar, hidden chats and the
//! sizes. With `ZALOR_SNAPSHOT_DIR` set the screens are saved.

use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
    ListCommand, ListEvent, MessageBody, MsgId, Profile, Reactions, Timestamp, UserId,
};

use super::Shell;
use crate::i18n::{Lang, t, tf, with_lang};
use crate::model::ModelCore;

const SIZES: [[usize; 2]; 5] = [[320, 568], [360, 800], [800, 360], [768, 1024], [1280, 800]];
const GROUP: &str = "Dự án Sông Hồng và những người bạn";

fn say(core: &mut ModelCore, conv: &str, msg: &str, sender: &str, ago_ms: i64, text: &str) {
    core.apply(ClientEvent::MessageReceived {
        conv: ConvId::new(conv),
        message: IncomingMessage {
            server_id: MsgId::new(msg),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(crate::time_fmt::now().millis() - ago_ms),
            body: MessageBody::Text(text.into()),
            reactions: Reactions::default(),
        },
    });
}

fn setup(core: &mut ModelCore) {
    core.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Minh".into(),
        phone: None,
        avatar_url: None,
    }));
    core.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("an"),
        display_name: "Trần Văn An".into(),
        avatar_url: None,
    }]));
    let chat = |id: &str, name: &str| {
        let kind = if id.starts_with('g') {
            ConversationKind::Group { member_count: 5 }
        } else {
            ConversationKind::Direct {
                peer: UserId::new(id),
            }
        };
        Conversation::new(ConvId::new(id), kind, name)
    };
    core.apply(ClientEvent::ConversationsLoaded(vec![
        chat("an", "Trần Văn An"),
        chat("g1", GROUP),
        chat("an-secret", "Bí mật"),
    ]));
    say(
        core,
        "an",
        "a1",
        "an",
        7_200_000,
        "Chiều nay họp lúc ba giờ được không",
    );
    for n in 0..12_i64 {
        let text = if n == 3 {
            "xem https://zalor.test/tai-lieu nhé".to_owned()
        } else {
            format!("Tin nhắn số {n}")
        };
        say(
            core,
            "g1",
            &format!("g{n}"),
            "an",
            36_000_000 - n * 1000,
            &text,
        );
    }
    say(
        core,
        "an-secret",
        "s1",
        "an-secret",
        1000,
        "Đừng cho ai biết?",
    );
    core.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "an-secret",
    )])));
}

fn open(size: [usize; 2]) -> Shell {
    let mut shell = Shell::build(setup, &[], size);
    let header = shell.app.list_header_rect();
    let button = crate::input_mode::target(&shell.ctx, crate::tokens::size::CONTROL);
    // Catch up, add friend, create group: from the right.
    shell.click_at(egui::pos2(
        header.right() - 2.5 * button - 2.0,
        header.center().y,
    ));
    assert!(shell.text_at(t("catchup.tab_new")).is_some(), "{size:?}");
    shell
}

fn save(shell: &Shell, name: &str) {
    if let Ok(dir) = std::env::var("ZALOR_SNAPSHOT_DIR") {
        let path = std::path::Path::new(&dir)
            .join(format!("{name}-{}x{}.png", shell.size[0], shell.size[1]));
        shell.canvas().save(&path);
    }
}

fn marked_unread(commands: &[Command]) -> usize {
    commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::List(ListCommand::MarkUnread { unread: false, .. })
            )
        })
        .count()
}

#[test]
fn the_page_lists_what_is_new_at_every_size_and_never_a_hidden_chat() {
    for lang in [Lang::En, Lang::Vi] {
        with_lang(lang, || {
            for size in SIZES {
                let shell = open(size);
                assert!(shell.text_at("Trần Văn An").is_some(), "{size:?}");
                assert!(shell.text_at("Bí mật").is_none());
                if lang == Lang::Vi {
                    save(&shell, "catch-up");
                }
            }
        });
    }
}

#[test]
fn mark_all_can_be_undone_and_tells_the_server_only_after_that() {
    let mut shell = open([360, 800]);
    let _ = shell.commands();
    shell.click_text(t("catchup.mark_all"));
    assert!(shell.text_at(t("catchup.empty")).is_some());
    assert_eq!(marked_unread(&shell.commands()), 0, "held back");
    shell.click_text(t("list.undo"));
    assert!(shell.text_at("Trần Văn An").is_some());
    shell.idle(10.0);
    assert_eq!(marked_unread(&shell.commands()), 0);

    shell.click_text(t("catchup.mark_all"));
    shell.idle(10.0);
    let commands = shell.commands();
    assert_eq!(marked_unread(&commands), 2, "{commands:?}");
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::MarkRead { .. }))
    );
}

#[test]
fn the_waiting_and_options_tabs_fit_a_narrow_phone() {
    for lang in [Lang::En, Lang::Vi] {
        with_lang(lang, || {
            let mut shell = open([320, 568]);
            shell.click_text(t("catchup.tab_waiting"));
            assert!(shell.text_at(t("catchup.waiting_mine")).is_some());
            shell.click_text(t("catchup.tab_options"));
            for key in ["catchup.send_seen", "catchup.summary"] {
                assert!(shell.text_at(t(key)).is_some(), "{key}");
            }
        });
    }
}

#[test]
fn a_chat_left_for_hours_says_what_happened() {
    for size in SIZES {
        let mut shell = Shell::build(setup, &[], size);
        shell.click_text(GROUP);
        let title = tf("catchup.away", &[("n", "12")]);
        assert!(shell.text_at(&title).is_some(), "{size:?}");
        save(&shell, "away-bar");
        if size == [360, 800] {
            shell.click_text(t("catchup.away_details"));
            assert!(shell.text_at(t("catchup.away_writers")).is_some());
            save(&shell, "away-summary");
        }
    }
}

#[test]
fn a_forward_suggests_by_own_use_and_never_a_hidden_chat() {
    let shell = Shell::build(setup, &[], [360, 800]);
    {
        let mut core = shell.model.lock();
        let now = crate::time_fmt::now();
        assert!(
            crate::forward_dialog::candidates(core.state(), "")[0]
                .detail
                .is_empty()
        );
        let _ = core.state_mut().send_text(&ConvId::new("g1"), "hi", now);
        let rows = crate::forward_dialog::candidates(core.state(), "");
        assert_eq!(rows[0].key, "g1");
        assert!(rows[0].detail.starts_with(t("catchup.suggested")));
        assert!(rows.iter().all(|r| r.name != "Bí mật"));
    }
}

#[test]
fn a_locked_app_shows_nothing_of_the_page_or_the_bar() {
    use zalor_model::app_lock::{LockEntry, LockStore, SALT_LEN};
    let mut shell = open([360, 800]);
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; SALT_LEN], 20));
    let prefs = crate::app_prefs::AppPrefs {
        app_lock: store.into(),
        ..crate::app_prefs::AppPrefs::default()
    };
    let app = std::mem::replace(&mut shell.app, crate::app::UiApp::new(shell.model.clone()));
    shell.app = app.with_app_prefs(prefs);
    shell.frames(10);
    for hidden in [t("catchup.tab_new"), "Trần Văn An", GROUP] {
        assert!(shell.text_at(hidden).is_none(), "{hidden}");
    }
}

#[test]
fn escape_leaves_the_page_and_the_visit_is_noted() {
    let mut shell = open([1280, 800]);
    shell.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    shell.frames(10);
    assert!(shell.text_at(t("catchup.tab_new")).is_none());
    assert!(shell.model.lock().state().catch_up_data().visited > 0);
}

#[test]
fn the_shortcut_opens_the_page_over_a_phones_open_chat() {
    let mut shell = Shell::build(setup, &[], [360, 800]);
    shell.click_text(GROUP);
    shell.frame(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    }]);
    shell.frames(10);
    assert!(shell.text_at(t("catchup.tab_new")).is_some());
    assert!(shell.model.lock().state().active().is_none());
}

#[test]
fn a_dismissed_question_can_be_taken_back() {
    let mut shell = open([360, 800]);
    shell.click_text(t("catchup.tab_waiting"));
    assert!(shell.text_at("Trần Văn An").is_some());
    let waiting = |shell: &Shell| {
        let core = shell.model.lock();
        let now = crate::time_fmt::now();
        core.state().waiting(now, &|_| false).mine.len()
    };
    let before = waiting(&shell);
    // The cross at the row's right end.
    let name = shell.text_at("Trần Văn An").expect("the row");
    shell.click_at(egui::pos2(360.0 - 36.0, name.y + 10.0));
    assert_eq!(waiting(&shell), before - 1);
    assert!(shell.text_at(t("catchup.dismissed")).is_some());
    shell.click_text(t("list.undo"));
    assert_eq!(waiting(&shell), before);
}
