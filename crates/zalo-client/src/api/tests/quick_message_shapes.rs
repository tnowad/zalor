//! Quick-message manager calls (`api::quick_messages`): request shapes from the PC bundle.

use super::*;
use crate::api::quick_messages::*;

#[tokio::test]
async fn create_sends_keyword_message_type_imei() {
    let call = CreateQuickMessage {
        keyword: "chao".into(),
        content: "  Xin chào!  ".into(),
    };
    let (r, sent) = typed(
        &call,
        json!({"item": {"id": 9, "keyword": "chao", "type": 0,
                        "message": {"title": "Xin chào!", "params": ""}}, "version": 4}),
    )
    .await;
    expect::<CreateQuickMessage>(&sent, GET_Q, &["keyword", "message", "type", "imei"]);
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("keyword"), Some(&json!("chao")));
    assert_eq!(
        p.get("message"),
        Some(&json!({"title": "Xin chào!", "params": ""}))
    );
    assert_eq!(p.get("type"), Some(&json!(0)));
    assert_eq!(r.item.unwrap().keyword, "chao");
}

#[tokio::test]
async fn update_sends_the_item_id_and_keeps_media() {
    let media = json!({"items": [{"photoId": 1}]});
    let call = UpdateQuickMessage {
        id: "9".into(),
        keyword: "hi".into(),
        content: "Hello".into(),
        media: Some(media.clone()),
    };
    let (_, sent) = typed(&call, json!({"version": 5})).await;
    expect::<UpdateQuickMessage>(
        &sent,
        GET_Q,
        &["itemId", "keyword", "message", "media", "type"],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("itemId"), Some(&json!(9)));
    assert_eq!(p.get("media"), Some(&media));
    assert_eq!(p.get("type"), Some(&json!(1)));

    let call = UpdateQuickMessage {
        media: None,
        ..call
    };
    let (_, sent) = typed(&call, json!({})).await;
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("media"), Some(&Value::Null));
    assert_eq!(p.get("type"), Some(&json!(0)));
}

#[tokio::test]
async fn delete_sends_the_id_list() {
    let call = DeleteQuickMessages {
        ids: vec!["9".into(), "12".into()],
    };
    let (r, sent) = typed(&call, json!({"items": [9, 12], "version": 6})).await;
    expect::<DeleteQuickMessages>(&sent, GET_Q, &["itemIds"]);
    assert_eq!(sent.plain.unwrap().get("itemIds"), Some(&json!([9, 12])));
    assert_eq!(r.version, json!(6));
}
