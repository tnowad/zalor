//! Search by the words read in photos ([`crate::PhotoText`]) together with the filters.

use super::*;
use crate::search_syntax::Kind;
use crate::{
    Account, Attachment, AttachmentKind, ClientEvent, Conversation, ConversationKind, HistoryOp,
    IncomingMessage, Reactions,
};

const WORDS: &str = "hoá đơn https://a.vn";

/// A chat with one photo whose words were read.
fn state() -> (State, ConvId, MsgId) {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = ConvId::new("a");
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation {
        id: conv.clone(),
        kind: ConversationKind::Direct {
            peer: UserId::new("a"),
        },
        name: "An".into(),
        avatar_url: None,
        last_message: None,
        last_activity: Timestamp(1_000),
        unread: 0,
        marked_unread: false,
        pin_ts: None,
        tab: crate::ChatTab::default(),
        top_members: Vec::new(),
        stranger: false,
        special: crate::SpecialChat::None,
        rev: 0,
    }]));
    let msg = MsgId::new("10");
    s.apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: IncomingMessage {
            server_id: msg.clone(),
            local_id: None,
            sender: UserId::new("a"),
            ts: Timestamp(1_000),
            body: MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 10,
                    height: 10,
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
            }),
            reactions: Reactions::default(),
        },
    });
    s.set_photo_search(true);
    s.load_photo_texts(Vec::new());
    s.add_photo_text(&conv, &msg, WORDS, true);
    (s, conv, msg)
}

fn found(s: &State, raw: &str, kind: Option<Kind>) -> Vec<String> {
    let filter = Filter {
        kind,
        ..Filter::default()
    };
    search_filtered(s, raw, &filter)
        .messages
        .into_iter()
        .map(|h| h.snippet)
        .collect()
}

fn marked(snippets: &[String]) -> bool {
    matches!(snippets, [one] if one.starts_with(PHOTO_MARK))
}

#[test]
fn filters_alone_do_not_list_a_photo_for_its_words() {
    let (s, ..) = state();
    // The photo passes the filter as a message, not as text that was read in it.
    let hits = found(&s, "", Some(Kind::Photo));
    assert!(hits.iter().all(|h| !h.starts_with(PHOTO_MARK)), "{hits:?}");
    assert!(found(&s, "", Some(Kind::Link)).is_empty());
}

#[test]
fn a_kind_filter_takes_a_photo_hit_as_a_photo() {
    let (s, ..) = state();
    assert!(marked(&found(&s, "hoa don", None)));
    assert!(marked(&found(&s, "hoa don", Some(Kind::Photo))));
    // An address inside a picture is no link message.
    assert!(found(&s, "hoa don", Some(Kind::Link)).is_empty());
}

#[test]
fn a_recalled_or_deleted_photo_is_not_found_by_its_words() {
    for recall in [false, true] {
        let (mut s, conv, msg) = state();
        let op = if recall {
            HistoryOp::Recall { conv, msg }
        } else {
            HistoryOp::Delete { conv, msg }
        };
        s.log_history(op);
        assert!(found(&s, "hoa don", None).is_empty(), "recall: {recall}");
    }
}
