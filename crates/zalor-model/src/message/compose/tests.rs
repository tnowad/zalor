use super::*;

use crate::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, DeliveryStatus, LocalId,
    MessageBody, MsgId, State, Timestamp, UserId,
};

fn state() -> (State, ConvId) {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
    let g = ConvId::new("g:1");
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        g.clone(),
        ConversationKind::Group { member_count: 2 },
        "Nhóm",
    )]));
    (s, g)
}

fn quote() -> Quote {
    Quote {
        msg: MsgId::new("9"),
        cli_msg_id: 0,
        owner: UserId::new("7"),
        ts: Timestamp(1),
        msg_type: 1,
        text: "gốc".into(),
        preview: "gốc".into(),
        partial: None,
    }
}

#[test]
fn plain_text_without_quote_goes_as_send_text() {
    let (mut s, g) = state();
    let c = s.send_rich(&g, RichText::plain("chào"), None, Timestamp(10));
    assert!(matches!(c, Some(Command::SendText { .. })), "{c:?}");
}

#[test]
fn rich_send_retry_keeps_styles_and_quote() {
    let (mut s, g) = state();
    let text = RichText {
        quick_replies: Vec::new(),
        text: "@An ơi".into(),
        styles: vec![TextStyle {
            start: 4,
            len: 2,
            kind: StyleKind::Bold,
        }],
        mentions: vec![Mention {
            uid: "7".into(),
            pos: 0,
            len: 3,
            kind: MentionKind::User,
        }],
        quote: None,
        urgency: None,
    };
    let Some(Command::SendRich {
        local_id,
        text: sent,
        quote: q,
        ..
    }) = s.send_rich(&g, text.clone(), Some(quote()), Timestamp(10))
    else {
        panic!("expected SendRich");
    };
    assert_eq!(sent, text);
    assert_eq!(q, Some(quote()));
    let m = s.messages(&g).unwrap().last().unwrap();
    // The pending row shows the quote; the send carries the wire quote separately.
    let MessageBody::RichText(shown) = &m.body else {
        panic!("a reply is rich text");
    };
    assert_eq!(
        shown.quote.as_ref().map(|q| q.text.as_str()),
        Some(quote().preview.as_str())
    );
    assert_eq!(
        RichText {
            quote: None,
            ..shown.clone()
        },
        text
    );
    assert_eq!(m.body.preview_text(), "@An ơi");
    s.apply(ClientEvent::SendFailed {
        conv: g.clone(),
        local_id,
        reason: "x".into(),
    });
    let Some(Command::SendRich {
        text: again,
        quote: q,
        ..
    }) = s.retry_send(&g, local_id)
    else {
        panic!("expected a SendRich retry");
    };
    assert_eq!((again, q), (text, Some(quote())));
    assert_eq!(
        s.messages(&g).unwrap().last().unwrap().status,
        DeliveryStatus::Pending
    );
}

#[test]
fn sticker_send_and_retry() {
    let (mut s, g) = state();
    let sticker = StickerInfo {
        id: 5,
        cate_id: 6,
        kind: 7,
        url: Some("https://s/5".into()),
        ..StickerInfo::default()
    };
    let Some(Command::SendSticker { local_id, .. }) = s.send_sticker(
        &g,
        sticker.clone(),
        crate::sticker::StickerSource::Panel,
        Timestamp(10),
    ) else {
        panic!("expected SendSticker");
    };
    assert!(matches!(
        s.messages(&g).unwrap().last().unwrap().body,
        MessageBody::Sticker(crate::Sticker { id: 5, .. })
    ));
    s.apply(ClientEvent::SendFailed {
        conv: g.clone(),
        local_id,
        reason: "x".into(),
    });
    assert_eq!(
        s.retry_send(&g, local_id),
        Some(Command::SendSticker {
            conv: g.clone(),
            local_id,
            sticker,
            source: crate::sticker::StickerSource::Panel,
        })
    );
    assert_eq!(s.retry_send(&g, LocalId(1)), None);
}

#[test]
fn composer_loads_are_asked_once_and_retried_after_failure() {
    let (mut s, g) = state();
    assert_eq!(
        s.request_group_members(&g),
        Some(Command::LoadGroupMembers { conv: g.clone() })
    );
    assert_eq!(s.request_group_members(&g), None);
    assert_eq!(s.request_sticker_packs(), Some(Command::LoadStickerPacks));
    assert_eq!(s.request_sticker_packs(), None);
    s.apply(ClientEvent::ComposerLoadFailed {
        what: ComposerLoad::StickerPacks,
        reason: "x".into(),
    });
    assert_eq!(s.request_sticker_packs(), Some(Command::LoadStickerPacks));
    assert_eq!(
        s.request_sticker_pack(3),
        Some(Command::LoadStickers { pack: 3 })
    );
    assert_eq!(s.request_sticker_pack(3), None);
    assert_eq!(
        s.search_stickers(" mèo "),
        Some(Command::SearchStickers {
            keyword: "mèo".into()
        })
    );
    assert_eq!(s.search_stickers("mèo"), None);
    assert_eq!(s.composer().sticker_search(), Some(("mèo", None)));
    s.apply(ClientEvent::StickerSearchLoaded {
        keyword: "mèo".into(),
        stickers: vec![StickerInfo {
            id: 1,
            cate_id: 2,
            kind: 7,
            url: None,
            ..StickerInfo::default()
        }],
    });
    assert_eq!(s.composer().sticker_search().unwrap().1.unwrap().len(), 1);
    s.apply(ClientEvent::StickersLoaded {
        pack: 3,
        stickers: vec![],
    });
    assert_eq!(s.composer().pack_stickers(3).unwrap().count(), 0);
    assert_eq!(s.request_quick_messages(), Some(Command::LoadQuickMessages));
    // 1-1 chats have no members to load.
    assert_eq!(s.request_group_members(&ConvId::new("u:1")), None);
}

#[test]
fn utf16_offsets_count_surrogate_pairs() {
    let s = "Chào 👋 bạn";
    assert_eq!(utf16_len(s), 11);
    let wave = s.find('👋').unwrap();
    assert_eq!(byte_to_utf16(s, wave), 5);
    assert_eq!(byte_to_utf16(s, wave + 4), 7);
    assert_eq!(utf16_to_byte(s, 5), wave);
    assert_eq!(utf16_to_byte(s, 6), wave + 4, "mid-pair rounds up");
    assert_eq!(utf16_to_byte(s, 7), wave + 4);
    assert_eq!(utf16_to_byte(s, 99), s.len());
}

#[test]
fn style_codes_round_trip() {
    for kind in [
        StyleKind::Bold,
        StyleKind::Italic,
        StyleKind::Underline,
        StyleKind::Strike,
        StyleKind::Color(0x00db_342e),
        StyleKind::Size(18),
        StyleKind::BulletList,
        StyleKind::NumberedList,
        StyleKind::Indent(20),
    ] {
        assert_eq!(StyleKind::parse(&kind.code()), Some(kind));
    }
    assert_eq!(StyleKind::Color(0x0015_a85f).code(), "c_15a85f");
    assert_eq!(StyleKind::parse("c_zz0000"), None);
    assert_eq!(StyleKind::parse("x"), None);
}

#[test]
fn received_sticker_detail_is_asked_once_and_kept() {
    let (mut s, _) = state();
    assert_eq!(
        s.request_sticker(6, 5),
        Some(Command::LoadSticker { cate_id: 6, id: 5 })
    );
    assert_eq!(s.request_sticker(6, 5), None);
    s.apply(ClientEvent::ComposerLoadFailed {
        what: ComposerLoad::Sticker(5),
        reason: "x".into(),
    });
    assert!(s.request_sticker(6, 5).is_some(), "retried after a failure");
    s.apply(ClientEvent::StickerLoaded(StickerInfo {
        id: 5,
        cate_id: 6,
        total_frames: 8,
        ..StickerInfo::default()
    }));
    assert_eq!(s.composer().sticker(5).unwrap().total_frames, 8);
    assert_eq!(s.request_sticker(6, 5), None, "known now");
}

#[test]
fn typing_a_keyword_asks_for_suggestions_once() {
    let (mut s, _) = state();
    assert_eq!(
        s.suggest_stickers_for(&ConvId::new("u:1"), "hello"),
        [Command::LoadSuggestKeywords]
    );
    assert!(
        s.suggest_stickers_for(&ConvId::new("u:1"), "hello")
            .is_empty(),
        "keywords asked once"
    );
    s.apply(ClientEvent::SuggestKeywordsLoaded {
        keywords: vec!["hello".into()],
        max_words: 2,
    });
    assert!(s.suggest_stickers_for(&ConvId::new("u:1"), "hi").is_empty());
    assert_eq!(
        s.suggest_stickers_for(&ConvId::new("u:1"), "Hello"),
        [Command::SuggestStickers {
            keyword: "hello".into()
        }]
    );
    assert!(
        s.suggest_stickers_for(&ConvId::new("u:1"), "hello")
            .is_empty(),
        "asked once"
    );
    assert!(s.composer().suggested_stickers("hello").is_empty());
    let stickers: Vec<StickerInfo> = (1..=6)
        .map(|id| StickerInfo {
            id,
            ..StickerInfo::default()
        })
        .collect();
    s.apply(ClientEvent::StickerSuggestionsLoaded {
        keyword: "hello".into(),
        stickers,
    });
    let ids: Vec<u64> = s
        .composer()
        .suggested_stickers("hello")
        .iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, [1, 2, 3, 4], "the first four are shown");
    assert_eq!(s.composer().suggestion_keyword("hello there"), None);
}

#[test]
fn sending_moves_the_sticker_to_the_front_of_the_recent_list() {
    let (mut s, g) = state();
    for id in [1, 2, 1] {
        let sticker = StickerInfo {
            id,
            ..StickerInfo::default()
        };
        s.send_sticker(
            &g,
            sticker,
            crate::sticker::StickerSource::Panel,
            Timestamp(10),
        );
    }
    let ids: Vec<u64> = s
        .composer()
        .recent_stickers()
        .iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, [1, 2]);
}

#[test]
fn sanitize_drops_out_of_range_entries() {
    let r = RichText {
        quick_replies: Vec::new(),
        text: "abc".into(),
        styles: vec![
            TextStyle {
                start: 0,
                len: 3,
                kind: StyleKind::Bold,
            },
            TextStyle {
                start: 2,
                len: 5,
                kind: StyleKind::Italic,
            },
        ],
        mentions: vec![Mention {
            uid: "1".into(),
            pos: 0,
            len: 0,
            kind: MentionKind::User,
        }],
        quote: None,
        urgency: None,
    }
    .sanitized();
    assert_eq!(r.styles.len(), 1);
    assert!(r.mentions.is_empty());
}
