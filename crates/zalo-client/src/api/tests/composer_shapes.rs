use super::*;
use crate::api::composer::*;

const NRETRY_Q: &[&str] = &["zpw_ver", "zpw_type", "nretry"];

fn extras() -> RichExtras {
    RichExtras {
        styles: vec![StyleWire {
            start: 0,
            len: 4,
            st: "b".into(),
        }],
        mentions: vec![MentionWire {
            pos: 5,
            len: 3,
            uid: "42".into(),
            kind: 0,
        }],
    }
}

#[tokio::test]
async fn group_mention() {
    // Source: PC `sendMentionMessage` and `sendQuoteMessage` (`compact-app-pc`): the group
    // forms carry `language`, the 1-1 quote does not.
    let call = SendGroupMention {
        grid: "g1".into(),
        message: "Chào @An".into(),
        client_id: 5,
        extras: extras(),
    };
    let (r, sent) = typed(&call, json!({"msgId": 9})).await;
    expect::<SendGroupMention>(
        &sent,
        NRETRY_Q,
        &[
            "grid",
            "message",
            "clientId",
            "mentionInfo",
            "language",
            "visibility",
            "ttl",
            "textProperties",
        ],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(
        p.get("mentionInfo"),
        Some(&json!(r#"[{"pos":5,"len":3,"uid":"42","type":0}]"#))
    );
    assert_eq!(
        p.get("textProperties"),
        Some(&json!(
            r#"{"styles":[{"start":0,"len":4,"st":"b"}],"ver":0}"#
        ))
    );
    assert_eq!(r.msg_id, "9");
}

#[tokio::test]
async fn styled_sends() {
    let (_, sent) = roundtrip(
        &SendGroupStyled {
            grid: "g1".into(),
            message: "hi".into(),
            client_id: 5,
            styles: extras().styles,
        },
        json!({"msgId": 1}),
    )
    .await;
    expect::<SendGroupStyled>(
        &sent,
        NRETRY_Q,
        &[
            "message",
            "clientId",
            "imei",
            "ttl",
            "visibility",
            "grid",
            "textProperties",
        ],
    );
    let (_, sent) = roundtrip(
        &SendUserStyled {
            toid: "u1".into(),
            message: "hi".into(),
            client_id: 5,
            styles: extras().styles,
        },
        json!({"msgId": 1}),
    )
    .await;
    expect::<SendUserStyled>(
        &sent,
        NRETRY_Q,
        &[
            "message",
            "clientId",
            "imei",
            "ttl",
            "toid",
            "textProperties",
        ],
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn quotes() {
    let quote = QuoteWire {
        owner: "7".into(),
        msg_id: "100".into(),
        cli_msg_id: "99".into(),
        msg_type: CLIENT_MSG_TEXT,
        ts: 1_700_000_000_000,
        text: "gốc".into(),
        attach: None,
        partial: None,
    };
    let (_, sent) = roundtrip(
        &SendGroupQuote {
            grid: "g1".into(),
            message: "trả lời".into(),
            client_id: 5,
            quote: quote.clone(),
            extras: extras(),
        },
        json!({"msgId": 1}),
    )
    .await;
    expect::<SendGroupQuote>(
        &sent,
        NRETRY_Q,
        &[
            "grid",
            "message",
            "clientId",
            "language",
            "qmsgOwner",
            "qmsgId",
            "qmsgCliId",
            "qmsgType",
            "qmsg",
            "qmsgTs",
            "visibility",
            "textProperties",
            "mentionInfo",
            "ttl",
        ],
    );
    // A reply to a selected part adds its range before `ttl`.
    let (_, sent) = roundtrip(
        &SendUserQuote {
            toid: "u1".into(),
            message: "ok".into(),
            client_id: 5,
            quote: QuoteWire {
                partial: Some((0, 2)),
                ..quote.clone()
            },
            extras: RichExtras::default(),
        },
        json!({"msgId": 1}),
    )
    .await;
    expect::<SendUserQuote>(
        &sent,
        NRETRY_Q,
        &[
            "toid",
            "message",
            "clientId",
            "qmsgOwner",
            "qmsgId",
            "qmsgCliId",
            "qmsgType",
            "qmsgTs",
            "qmsg",
            "imei",
            "qmsgPartialQuote",
            "ttl",
        ],
    );
    let sticker_quote = QuoteWire {
        msg_type: 4,
        text: String::new(),
        ..quote
    };
    let (_, sent) = roundtrip(
        &SendUserQuote {
            toid: "u1".into(),
            message: "ok".into(),
            client_id: 5,
            quote: sticker_quote,
            extras: RichExtras::default(),
        },
        json!({"msgId": 1}),
    )
    .await;
    expect::<SendUserQuote>(
        &sent,
        NRETRY_Q,
        &[
            "toid",
            "message",
            "clientId",
            "qmsgOwner",
            "qmsgId",
            "qmsgCliId",
            "qmsgType",
            "qmsgTs",
            "qmsg",
            "imei",
            "qmsgAttach",
            "ttl",
        ],
    );
}

#[tokio::test]
async fn sticker_catalogue_and_quick_messages() {
    let get: &[&str] = &["zpw_ver", "zpw_type", "params"];
    let (r, sent) = typed(
        &GetMyStickerPacks,
        json!({"sticker_cates": [1, 2], "version": 1}),
    )
    .await;
    expect::<GetMyStickerPacks>(&sent, get, &["imei"]);
    assert_eq!(r.sticker_cates.len(), 2);
    let (_, sent) = roundtrip(&GetPackStickers { cid: 10307 }, json!([])).await;
    expect::<GetPackStickers>(&sent, get, &["cid"]);
    assert_eq!(sent.plain_text.as_deref(), Some(r#"{"cid":"10307"}"#));
    let (_, sent) = roundtrip(&GetStickerPackInfo { cid: 3 }, json!({})).await;
    expect::<GetStickerPackInfo>(&sent, get, &["cid"]);
    let (_, sent) = roundtrip(
        &SearchStickers {
            keyword: "chào".into(),
            limit: 50,
        },
        json!([]),
    )
    .await;
    expect::<SearchStickers>(&sent, get, &["keyword", "limit", "srcType", "imei"]);
    let (_, sent) = roundtrip(&GetStickerSuggestKeywords, json!({"keywords": []})).await;
    expect::<GetStickerSuggestKeywords>(&sent, get, &["imei"]);
    let (_, sent) = roundtrip(
        &SuggestStickers {
            keyword: "hi".into(),
        },
        json!({}),
    )
    .await;
    expect::<SuggestStickers>(&sent, get, &["keyword", "gif", "guggy", "imei"]);
    let (_, sent) = roundtrip(&GetQuickMessages, json!({"items": []})).await;
    expect::<GetQuickMessages>(&sent, get, &["version", "lang", "imei"]);
}
