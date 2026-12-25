use zalor_export::KEYS;
use zalor_model::{IncomingMessage, MessageBody, UserId};

use super::dialog::{Form, write_with};
use super::*;

#[test]
fn every_word_of_the_export_is_translated() {
    for lang in Lang::ALL {
        for key in KEYS {
            assert_ne!(UiWords(lang).word(key), key, "{key} {}", lang.code());
        }
    }
    let kept = crate::system_line::phrase("event.left", &[("members", "Lan")]);
    let (en, vi) = (UiWords(Lang::En), UiWords(Lang::Vi));
    assert_eq!(en.system(&kept), "Lan left the group");
    assert_ne!(vi.system(&kept), en.system(&kept));
    assert_ne!(
        vi.line(&MessageBody::Recalled),
        en.line(&MessageBody::Recalled)
    );
}

#[test]
fn history_and_loaded_messages_are_joined() {
    let message = |id: &str, ts: i64, text: &str| IncomingMessage {
        server_id: zalor_model::MsgId::new(id),
        local_id: None,
        sender: UserId::new("2"),
        ts: zalor_model::Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: zalor_model::Reactions::default(),
    };
    let history = vec![
        // Disappearing as loaded: the history's copy says nothing of it.
        message("4", 5, "vanishing"),
        message("1", 10, "old"),
        message("2", 20, "before the recall"),
    ];
    let loaded = [message("2", 20, "as loaded"), message("3", 30, "new")];
    let vanishing = [zalor_model::MsgId::new("4")].into_iter().collect();
    let all = data::merge(history, &loaded, &vanishing);
    let texts: Vec<_> = all.iter().map(|m| m.body.preview_text()).collect();
    assert_eq!(texts, ["old", "as loaded", "new"]);
}

#[test]
fn the_file_name_tells_of_a_chat_only_where_it_may() {
    let conv = zalor_model::ConvId::new("u:lan");
    let mut state = zalor_model::State::default();
    state.apply(zalor_model::ClientEvent::LoggedIn(zalor_model::Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            conv.clone(),
            zalor_model::ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        ),
    ]));
    let mut form = dialog::Form::new(Some(conv));
    assert!(form.name(&state).starts_with("zalor-export-Lan-"));
    form.zip = true;
    form.password = "secret".into();
    assert!(!form.name(&state).contains("Lan"));
}

/// A signed-in model with one encrypted chat and one that is not.
fn two_chats() -> zalor_model::State {
    let mut state = zalor_model::State::default();
    state.apply(zalor_model::ClientEvent::LoggedIn(zalor_model::Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let chat = |id: &str| {
        zalor_model::Conversation::new(
            zalor_model::ConvId::new(id),
            zalor_model::ConversationKind::Direct {
                peer: UserId::new(&id[2..]),
            },
            id,
        )
    };
    state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
        chat("u:lan"),
        chat("u:an"),
    ]));
    state.apply(zalor_model::ClientEvent::E2eeStatus {
        conv: zalor_model::ConvId::new("u:an"),
        status: Some(zalor_model::E2eeStatus::Ready),
    });
    state
}

#[test]
fn the_button_says_why_it_is_off() {
    let mut state = two_chats();
    let mut form = dialog::Form::new(None);
    assert_eq!(form.blocked(&state), Some("export.need_chat"));
    form.selected.insert(zalor_model::ConvId::new("u:an"));
    assert_eq!(form.blocked(&state), Some("export.need_e2ee_ok"));
    form.unencrypted_ok = true;
    assert_eq!(form.blocked(&state), Some("export.sharing_checking"));
    state.apply(zalor_model::ClientEvent::Sharing(
        zalor_model::sharing::SharingEvent::Loaded(Vec::new()),
    ));
    assert_eq!(form.blocked(&state), None);
    form.from = "soon".into();
    assert_eq!(form.blocked(&state), Some("export.bad_date"));
    form.formats = zalor_export::Formats {
        html: false,
        text: false,
        json: false,
    };
    assert_eq!(form.blocked(&state), Some("export.need_format"));
}

#[test]
fn pictures_stay_out_while_blocked_sharing_is_unknown() {
    use zalor_model::sharing::SharingEvent;
    let mut state = two_chats();
    let form = dialog::Form::new(Some(zalor_model::ConvId::new("u:lan")));
    let options = |state: &zalor_model::State| {
        let loaded = data::Loaded::take(state, &[zalor_model::ConvId::new("u:lan")]);
        let include = form.options(&loaded).include;
        (include.pictures, include.videos, include.files)
    };
    assert!(state.request_sharing().is_some(), "asked for");
    assert_eq!(state.sharing_read(), None);
    state.apply(zalor_model::ClientEvent::Sharing(SharingEvent::Failed));
    assert_eq!(state.sharing_read(), Some(false));
    assert_eq!(form.blocked(&state), None, "the rest can be exported");
    assert_eq!(options(&state), (false, false, true));
    // Asked again the next time, and once read it stays read.
    assert!(state.request_sharing().is_some());
    state.apply(zalor_model::ClientEvent::Sharing(SharingEvent::Loaded(
        Vec::new(),
    )));
    assert_eq!(options(&state), (true, true, true));
    assert!(state.request_sharing().is_none());
    state.apply(zalor_model::ClientEvent::Sharing(SharingEvent::Failed));
    assert_eq!(state.sharing_read(), Some(true));
}

/// Collections are the user's own lists, not part of a chat: an export does not bring them.
#[test]
fn what_was_collected_is_not_exported() {
    let mut state = two_chats();
    let conv = zalor_model::ConvId::new("u:lan");
    state.organize(|o| {
        let id = o.collections.create("Keep").unwrap();
        o.collections.add(
            id,
            zalor_model::starred::StarredMessage {
                encrypted: false,
                conv: conv.clone(),
                server_id: zalor_model::MsgId::new("1"),
                sender: UserId::new("lan"),
                outgoing: false,
                ts: zalor_model::Timestamp(1),
                body: MessageBody::Text("collected".into()),
                starred_at: zalor_model::Timestamp(2),
            },
        )
    });
    let loaded = data::Loaded::take(&state, std::slice::from_ref(&conv));
    let source = data::AppSource::new(&loaded, None);
    assert!(source.chat(&conv).is_empty());
}

/// The dialog exports what only this device's history has, not just what is loaded.
#[test]
fn what_is_only_in_the_history_is_exported() {
    let local = LocalData {
        history: |_, _| {
            Ok(vec![IncomingMessage {
                server_id: zalor_model::MsgId::new("9"),
                local_id: None,
                sender: UserId::new("2"),
                ts: zalor_model::Timestamp(1),
                body: MessageBody::Text("only in the history".into()),
                reactions: zalor_model::Reactions::default(),
            }])
        },
        file: |_, _| None,
        locked: |_, _| false,
        temp: || None,
        session: |_| 0,
        watch: |_, _, _| {},
        commit: |_, _, write| {
            write();
            true
        },
    };
    let loaded = data::Loaded::default();
    let source = data::AppSource::new(&loaded, Some(local));
    let all = source.chat(&zalor_model::ConvId::new("u:7"));
    assert_eq!(all.len(), 1);
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "the shape of `LocalData::history`"
)]
fn history_of_one(_: &str, _: &zalor_model::ConvId) -> std::io::Result<Vec<IncomingMessage>> {
    Ok(vec![IncomingMessage {
        server_id: zalor_model::MsgId::new("9"),
        local_id: None,
        sender: UserId::new("2"),
        ts: zalor_model::Timestamp(1),
        body: MessageBody::Text("kept".into()),
        reactions: zalor_model::Reactions::default(),
    }])
}

/// The account is signed out as the export is written (the flag is set then, with no frame
/// drawn), or after its last check (the files get no name): nothing is left either way.
#[test]
fn a_sign_out_during_or_at_the_end_of_an_export_leaves_nothing() {
    let none = LocalData {
        history: history_of_one,
        file: |_, _| None,
        locked: |_, _| false,
        temp: || None,
        session: |_| 0,
        watch: |_, _, _| {},
        commit: |_, _, _| false,
    };
    let during = LocalData {
        watch: |_, _, stop| stop.store(true, std::sync::atomic::Ordering::SeqCst),
        commit: |_, _, write| {
            write();
            true
        },
        ..none
    };
    let root = tempfile::tempdir().unwrap();
    for (name, local) in [("late", none), ("during", during)] {
        for zip in [false, true] {
            let mut loaded = data::Loaded::default();
            loaded.uid = "1".into();
            loaded.chats.push(zalor_export::Chat {
                id: zalor_model::ConvId::new("u:7"),
                name: "A".into(),
                group: false,
                protected: false,
            });
            let mut form = Form::new(None);
            form.zip = zip;
            let path = root.path().join(format!("{name}-{zip}"));
            let ctx = egui::Context::default();
            let job = write_with(&ctx, loaded, &form, path, 1, Some(local)).unwrap();
            let done = job.done.recv_timeout(std::time::Duration::from_secs(20));
            assert!(done.unwrap().is_err(), "{name} {zip}");
        }
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn dates_are_taken_both_ways_and_said_back() {
    use crate::i18n::{Lang, with_lang};
    let mut form = dialog::Form::new(None);
    with_lang(Lang::En, || {
        assert_eq!(form.understood(), None);
        form.from = "5/12/2026".into();
        assert_eq!(form.understood().as_deref(), Some("From 05/12/2026"));
        form.to = "2026-12-07".into();
        assert_eq!(
            form.understood().as_deref(),
            Some("From 05/12/2026 to 07/12/2026")
        );
        form.from.clear();
        assert_eq!(form.understood().as_deref(), Some("Up to 07/12/2026"));
        for wrong in ["05/12/26", "2026-13-01", "soon"] {
            form.from = wrong.into();
            assert_eq!(form.understood(), None, "{wrong}");
        }
    });
}
