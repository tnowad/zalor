use zalor_export::KEYS;
use zalor_model::{IncomingMessage, MessageBody, UserId};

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
