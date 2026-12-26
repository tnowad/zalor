//! Filters, folders, the archive, snoozes and actions on several chats, against the model.

use super::*;
use crate::model::{ModelOptions, SharedModel};
use zalor_model::organizer::arrange::Folder as OwnFolder;
use zalor_model::{Account, ClientEvent, ConversationKind, ListCommand, Preview, UserId};

struct Rig {
    model: SharedModel,
    commands: std::sync::mpsc::Receiver<Command>,
    ctx: egui::Context,
    list: ChatList,
}

fn chat(id: &str, name: &str, group: bool, unread: u32, sender: &str, ts: i64) -> Conversation {
    let kind = if group {
        ConversationKind::Group { member_count: 3 }
    } else {
        ConversationKind::Direct {
            peer: UserId::new(id),
        }
    };
    let mut c = Conversation::new(ConvId::new(id), kind, name);
    c.unread = unread;
    c.last_activity = Timestamp(ts);
    c.last_message = Some(Preview {
        sender: UserId::new(sender),
        text: "hi".into(),
        ts: Timestamp(ts),
    });
    c
}

impl Rig {
    fn new() -> Self {
        let (tx, commands) = std::sync::mpsc::channel();
        let model = SharedModel::new(
            Box::new(tx),
            &ModelOptions {
                auto_start_login: false,
                ..ModelOptions::default()
            },
        );
        {
            let mut core = model.lock();
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Me".into(),
                phone: None,
                avatar_url: None,
            }));
            core.apply(ClientEvent::ConversationsLoaded(vec![
                chat("u:an", "An", false, 2, "u:an", 30),
                chat("g:team", "Team", true, 0, "x", 20),
                chat("u:binh", "Binh", false, 0, "me", 10),
            ]));
        }
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        Self {
            model,
            commands,
            ctx,
            list: ChatList::default(),
        }
    }

    fn drive(&mut self) {
        let mut core = self.model.lock();
        self.list.drive(&self.ctx, &mut core);
    }

    fn frame(&mut self) {
        let core = self.model.lock();
        let mut out = self.ctx.run_ui(egui::RawInput::default(), |ui| {
            self.list.show(ui, core.state());
        });
        out.textures_delta.clear();
    }

    fn listed(&self) -> Vec<String> {
        self.list
            .listed(self.model.lock().state())
            .into_iter()
            .map(|c| c.as_str().to_owned())
            .collect()
    }

    fn bulk(&mut self, bulk: Bulk, ids: &[&str]) {
        let convs = ids.iter().map(|i| ConvId::new(*i)).collect();
        self.list.out.intents.push(ListIntent::Bulk(bulk, convs));
        self.drive();
    }

    fn sent_reads(&self) -> usize {
        self.commands
            .try_iter()
            .filter(|c| matches!(c, Command::List(ListCommand::MarkUnread { .. })))
            .count()
    }
}

#[test]
fn filters_combine() {
    let mut rig = Rig::new();
    rig.list.filters.unread = true;
    assert_eq!(rig.listed(), ["u:an"]);
    rig.list.filters.kind = ChatKind::Groups;
    assert!(rig.listed().is_empty());
    rig.list.filters = Filters {
        unanswered: true,
        ..Filters::default()
    };
    assert_eq!(rig.listed(), ["u:an", "g:team"]);
    rig.list.filters.kind = ChatKind::People;
    assert_eq!(rig.listed(), ["u:an"]);
    rig.frame();
}

#[test]
fn a_folder_is_a_tab_with_its_own_unread_count_and_order() {
    let mut rig = Rig::new();
    let id = rig
        .model
        .lock()
        .state_mut()
        .arrange(|a| {
            let mut f = OwnFolder {
                name: "Work".into(),
                ..OwnFolder::default()
            };
            f.rules.kind = ChatKind::People;
            a.put_folder(f)
        })
        .flatten()
        .unwrap();
    rig.list.view = Slot::Folder(id);
    rig.frame();
    assert_eq!(rig.listed(), ["u:an", "u:binh"]);
    let core = rig.model.lock();
    let tabs = rig.list.tabs_now(core.state());
    let work = tabs.iter().find(|t| t.slot == Slot::Folder(id)).unwrap();
    assert_eq!((work.name.as_ref(), work.unread), ("Work", 1));
    drop(core);
    rig.model
        .lock()
        .state_mut()
        .arrange(|a| a.delete_folder(id));
    rig.frame();
    assert_eq!(rig.list.view, Slot::Focused);
}

#[test]
fn archiving_several_can_be_undone_and_the_archive_is_a_line_at_the_end() {
    let mut rig = Rig::new();
    rig.bulk(Bulk::Archive(true), &["u:an", "g:team"]);
    assert_eq!(rig.listed(), ["u:binh"]);
    let core = rig.model.lock();
    let lines = rig.list.lines(core.state());
    assert!(matches!(
        lines.last(),
        Some(Line::Folder {
            folder: Folder::Archive,
            count: 2,
            unread: 1,
            ..
        })
    ));
    drop(lines);
    drop(core);
    rig.list.undoable.press_undo();
    rig.drive();
    assert_eq!(rig.listed(), ["u:an", "g:team", "u:binh"]);
}

#[test]
fn mark_read_is_sent_only_when_undo_is_over_and_undo_brings_the_count_back() {
    let mut rig = Rig::new();
    let unread = |rig: &Rig| rig.model.lock().state().total_unread();
    rig.bulk(Bulk::Read, &["u:an"]);
    assert_eq!((unread(&rig), rig.sent_reads()), (0, 0));
    rig.list.undoable.press_undo();
    rig.drive();
    assert_eq!((unread(&rig), rig.sent_reads()), (2, 0));
    rig.bulk(Bulk::Read, &["u:an"]);
    // The next action makes the one before final.
    rig.bulk(Bulk::Archive(true), &["g:team"]);
    assert_eq!(rig.sent_reads(), 1);
}

#[test]
fn quitting_sends_a_mark_read_still_waiting_for_undo() {
    let mut rig = Rig::new();
    rig.bulk(Bulk::Read, &["u:an"]);
    let marked = |rig: &Rig| {
        rig.commands
            .try_iter()
            .filter(|c| {
                matches!(
                    c,
                    Command::List(zalor_model::ListCommand::MarkUnread { .. })
                )
            })
            .count()
    };
    assert_eq!(marked(&rig), 0, "held while it can be taken back");
    rig.list.settle_undo(&mut rig.model.lock());
    assert_eq!(marked(&rig), 1);
}

#[test]
fn a_hidden_chat_is_not_touched_by_an_action_on_several() {
    let mut rig = Rig::new();
    let an = ConvId::new("u:an");
    let _ = rig.model.lock().state_mut().hide_conversation(&an, true);
    rig.bulk(Bulk::Archive(true), &["u:an"]);
    assert!(rig.model.lock().state().arrangement().archived.is_empty());
}

#[test]
fn a_snooze_that_is_over_notifies_past_a_mute_and_never_for_a_hidden_chat() {
    let rig = Rig::new();
    let (an, binh) = (ConvId::new("u:an"), ConvId::new("u:binh"));
    let mut core = rig.model.lock();
    core.state_mut().snooze_chat(&an, Timestamp(100));
    core.state_mut().snooze_chat(&binh, Timestamp(100));
    let _ = core.state_mut().hide_conversation(&binh, true);
    assert_eq!(core.state().total_unread(), 0);
    let notices = core.due_notices(Timestamp(100));
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].conv, an);
    assert_eq!(notices[0].kind, crate::NoticeKind::Snooze);
    let prefs = crate::app_prefs::AppPrefs {
        mutes: {
            let mut mutes = crate::mute::MuteList::default();
            mutes.mute("u:an", crate::mute::FOREVER);
            std::sync::Arc::new(mutes)
        },
        ..crate::app_prefs::AppPrefs::default()
    };
    assert!(crate::notify_rules::Rules::from_prefs(&prefs).notice_allowed(&notices[0], 200, 600));
    assert_eq!(core.state().total_unread(), 2);
}

/// The notice of a snoozed message says its words, but not behind the app lock and not for a
/// chat hidden since.
#[test]
fn a_snooze_notice_says_nothing_of_a_locked_or_hidden_chat() {
    let rig = Rig::new();
    let an = ConvId::new("u:an");
    let msg = zalor_model::MsgId::new("secret");
    let mut core = rig.model.lock();
    core.apply(ClientEvent::MessageReceived {
        conv: an.clone(),
        message: zalor_model::IncomingMessage {
            server_id: msg.clone(),
            local_id: None,
            sender: zalor_model::UserId::new("an"),
            ts: Timestamp(50),
            body: zalor_model::MessageBody::Text("mật khẩu 1234".into()),
            reactions: zalor_model::Reactions::default(),
        },
    });
    core.state_mut().close_conversation();
    let snooze = |core: &mut crate::model::ModelCore, at: i64| {
        assert!(core.state_mut().snooze_message(&an, &msg, Timestamp(at)));
    };
    let says = |notice: &crate::MessageNotice| {
        let (title, body) = crate::notify_rules::Toast::Conversation {
            latest: Box::new(notice.clone()),
            count: 1,
        }
        .content(true);
        format!("{title}\n{body}")
    };
    snooze(&mut core, 100);
    let first = core.due_notices(Timestamp(100)).remove(0);
    assert!(says(&first).contains("1234"), "{}", says(&first));
    let mut lock = crate::app_lock_ui::AppLock::new(&zalor_model::app_lock::LockStore::default());
    let mut store = zalor_model::app_lock::LockStore::default();
    let entry = zalor_model::app_lock::LockEntry::with_iterations("1234", [3; 16], 20);
    store.set("me", entry);
    assert!(lock.lock_now("me", &store));
    let locked = says(&first);
    assert!(!locked.contains("1234"), "{locked}");
    assert!(!locked.contains(&first.conv_name), "{locked}");
    drop(lock);
    // Hidden between the snooze and its time.
    snooze(&mut core, 200);
    let _ = core.state_mut().hide_conversation(&an, true);
    for notice in core.due_notices(Timestamp(200)) {
        assert!(notice.private && notice.preview.is_empty() && notice.conv_name.is_empty());
    }
}

/// One rule for every number: the rail, the tray and title, the widget and the Android badge.
#[test]
fn archived_snoozed_and_hidden_chats_are_in_no_count() {
    let rig = Rig::new();
    let an = ConvId::new("u:an");
    let counts = |core: &crate::model::ModelCore| {
        let state = core.state();
        let mutes = crate::mute::MuteList::default();
        let (tray, top) = crate::app::counted_unread(state, &mutes, 0);
        let home = crate::home_view::home(state, &mutes, 0, false);
        assert_eq!(
            top.len(),
            home.chats.iter().filter(|c| c.unread > 0).count()
        );
        (state.total_unread(), tray, home.total)
    };
    let mut core = rig.model.lock();
    core.apply(ClientEvent::List(zalor_model::ListEvent::HiddenSet(
        Vec::new(),
    )));
    assert_eq!(counts(&core), (2, 2, 2));
    core.state_mut().set_archived(&an, true);
    assert_eq!(counts(&core), (0, 0, 0));
    core.state_mut().set_archived(&an, false);
    core.state_mut().snooze_chat(&an, Timestamp(100));
    assert_eq!(counts(&core), (0, 0, 0));
}

#[test]
fn mark_all_read_leaves_what_is_set_aside() {
    let mut rig = Rig::new();
    let an = ConvId::new("u:an");
    rig.model
        .lock()
        .state_mut()
        .snooze_chat(&an, Timestamp(i64::MAX));
    let model = rig.model.clone();
    rig.list
        .picked(model.lock().state(), FilterPick::MarkAllRead);
    rig.drive();
    assert_eq!(
        rig.model.lock().state().conversation(&an).unwrap().unread,
        2
    );
}

/// A filtered list is of chats: the strangers' ones are behind a line only while unfiltered.
#[test]
fn a_filter_of_chats_finds_strangers_too() {
    let mut rig = Rig::new();
    let mut stranger = chat("u:new", "New", false, 1, "u:new", 40);
    stranger.stranger = true;
    rig.model
        .lock()
        .apply(ClientEvent::ConversationsLoaded(vec![stranger]));
    assert!(!rig.listed().contains(&"u:new".to_owned()));
    rig.list.filters.unanswered = true;
    assert!(rig.listed().contains(&"u:new".to_owned()));
    rig.list.filters = Filters {
        kind: ChatKind::People,
        ..Filters::default()
    };
    assert!(rig.listed().contains(&"u:new".to_owned()));
}

#[test]
fn a_folders_count_follows_an_incoming_message() {
    let mut rig = Rig::new();
    let id = rig
        .model
        .lock()
        .state_mut()
        .arrange(|a| {
            let mut f = OwnFolder {
                name: "Groups".into(),
                ..OwnFolder::default()
            };
            f.rules.kind = ChatKind::Groups;
            a.put_folder(f)
        })
        .flatten()
        .unwrap();
    let unread = |rig: &mut Rig| {
        let core = rig.model.lock();
        let tabs = rig.list.tabs_now(core.state());
        tabs.iter()
            .find(|t| t.slot == Slot::Folder(id))
            .unwrap()
            .unread
    };
    assert_eq!(unread(&mut rig), 0);
    rig.model.lock().apply(ClientEvent::MessageReceived {
        conv: ConvId::new("g:team"),
        message: zalor_model::IncomingMessage {
            server_id: zalor_model::MsgId::new("m9"),
            local_id: None,
            sender: UserId::new("x"),
            ts: Timestamp(99),
            body: zalor_model::MessageBody::Text("new".into()),
            reactions: zalor_model::Reactions::default(),
        },
    });
    assert_eq!(unread(&mut rig), 1);
}
