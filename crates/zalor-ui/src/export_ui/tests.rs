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
        message("1", 10, "old"),
        message("2", 20, "before the recall"),
    ];
    let loaded = [message("2", 20, "as loaded"), message("3", 30, "new")];
    let all = data::merge(history, &loaded);
    let texts: Vec<_> = all.iter().map(|m| m.body.preview_text()).collect();
    assert_eq!(texts, ["old", "as loaded", "new"]);
}
