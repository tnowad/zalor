//! Template messages (docs/re/oa-templates.md). Shapes follow the official client's parsers;
//! values are made up.

use serde_json::json;

use super::{content, web};
use crate::content::{Content, Template, TemplateKind};
use crate::sync2::{SyncedConversation, SyncedMessage, to_group_msg};

fn template(c: Content) -> Template {
    match c {
        Content::Template(t) => t,
        other => panic!("not a template: {other:?}"),
    }
}

#[test]
fn oa_list_has_a_banner_header_and_rows() {
    let m = web(
        "chat.list.action",
        json!([
            {"type": "l.a.header.only", "title": "Đăng nhập mới", "description": "Trên máy tính\\nlúc 9:00",
             "thumb": "https://p.test/banner.jpg", "href": "https://zalo.test/a",
             "action": "action.open.logindevices", "params": "{\"data\":\"\"}"},
            {"type": "l.a.child.full", "title": "Xem thiết bị", "thumb": "https://p.test/i.png",
             "href": "https://zalo.test/devices", "action": "action.open.inapp"},
            {"type": "l.a.child.full", "title": "Popup", "action": "action.open.popup",
             "href": "https://zalo.test/x"},
            {"type": "l.a.unknown"}
        ]),
    );
    let t = template(content(&m));
    assert_eq!(t.kind, TemplateKind::OaList);
    let h = t.header.as_ref().unwrap();
    assert_eq!(h.title, "Đăng nhập mới");
    assert_eq!(h.thumb, "https://p.test/banner.jpg");
    // Phone-only actions do not open anything.
    assert_eq!(h.url, "");
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.rows[0].url, "https://zalo.test/devices");
    assert_eq!(t.rows[1].url, "");
    assert_eq!(t.preview, "Đăng nhập mới");
}

#[test]
fn oa_list_without_parts_is_unsupported() {
    assert_eq!(
        content(&web(
            "chat.list.action",
            json!([{"type": "l.a.header.only"}])
        )),
        Content::Unsupported {
            msg_type: "chat.list.action".into()
        }
    );
}

#[test]
fn synced_oa_messages_keep_every_part() {
    let conv = SyncedConversation {
        partition: "user/z".into(),
        global_id: "z".into(),
        group: false,
        thread_id: Some("2".into()),
        last_ts: 0,
        last_msg_id: "0".into(),
        responded_by_me: false,
        messages: Vec::new(),
    };
    let m = SyncedMessage {
        msg_id: "5".into(),
        cli_msg_id: "6".into(),
        uid_from: Some("2".into()),
        sender_gid: String::new(),
        ts: 1,
        msg_type: 15,
        status: 4,
        content: String::new(),
        meta: Some(json!({"attachs": [
            {"type": "l.a.header.only", "title": "Tiêu đề", "thumb": "https://p.test/b.jpg"},
            {"type": "l.a.child.full", "title": "Dòng", "href": "https://zalo.test/r", "action": ""}
        ]})),
    };
    let g = to_group_msg(&conv, &m, "me");
    assert_eq!(g.msg_type, "chat.list.action");
    let t = template(content(&g));
    assert_eq!(t.header.unwrap().title, "Tiêu đề");
    assert_eq!(t.rows[0].url, "https://zalo.test/r");
}

#[test]
fn ecard_has_background_avatar_and_buttons() {
    let m = web(
        "chat.ecard",
        json!({"title": "Chúc mừng sinh nhật", "description": "Lan", "href": "https://p.test/bg.jpg",
               "thumb": "https://p.test/av.jpg", "action": "show.profile", "type": "1",
               "params": {"layoutType": 1, "previewTxt": "Hôm nay là sinh nhật Lan",
                          "actions": [{"name": "Gửi lời chúc", "actionData": "{\"url\":\"https://zalo.test/w\"}"},
                                      {"name": "Nhắn tin"}]}}),
    );
    let t = template(content(&m));
    assert_eq!(t.kind, TemplateKind::Ecard);
    assert_eq!(t.avatar, "https://p.test/av.jpg");
    assert_eq!(t.header.as_ref().unwrap().thumb, "https://p.test/bg.jpg");
    assert_eq!(t.buttons.len(), 2);
    assert_eq!(t.buttons[0].url, "https://zalo.test/w");
    assert_eq!(t.buttons[1].url, "");
    assert_eq!(t.preview, "Hôm nay là sinh nhật Lan");
}

#[test]
fn widget_shows_its_text_with_highlights_and_actions() {
    let m = web(
        "chat.webcontent",
        json!({"params": {"customMsg": {
            "msg": {"vi": "%1$s đã mời bạn vào %2$s .", "en": "%1$s invited you to %2$s ."},
            "highLightsV2": [{"dpn": "Lan", "uid": "1", "type": 0}, {"dpn": "Nhóm A", "type": 0}],
            "actions": [{"actionType": 1, "actionLabelv2": {"vi": "Xem", "en": "View"},
                         "actionData": "https://zalo.test/g"}]},
            "item": {"data_url": "https://z.test/tpl"}}}),
    );
    let t = template(content(&m));
    assert_eq!(t.kind, TemplateKind::Widget);
    assert_eq!(t.preview, "Lan invited you to Nhóm A.");
    assert_eq!(t.buttons[0].label, "View");
    assert_eq!(t.buttons[0].url, "https://zalo.test/g");
    // The layout document the official client downloads and draws.
    assert_eq!(t.data_url, "https://z.test/tpl");

    // Nothing to show: unsupported, never JSON.
    assert_eq!(
        content(&web("chat.webcontent.v2", json!({"params": {}}))),
        Content::Unsupported {
            msg_type: "chat.webcontent.v2".into()
        }
    );
}

#[test]
fn system_lines_substitute_highlights() {
    let m = web(
        "webchat",
        json!({"action": "msginfo.actionlist", "title": "",
               "params": "{\"msg\":{\"en\":\"%1$s pinned a note\"},\"highLightsV2\":[{\"dpn\":\"Minh\"}]}"}),
    );
    assert_eq!(content(&m), Content::Notice("Minh pinned a note".into()));
}

#[test]
fn unknown_types_fall_back_to_a_generic_card() {
    let m = web(
        "chat.future.template",
        json!({"title": "Khuyến mãi", "description": "Mua 1 tặng 1", "thumb": "https://p.test/t.jpg",
               "href": "https://shop.test/x",
               "params": {"buttons": [{"label": "Mua ngay", "url": "https://shop.test/buy"},
                                      {"label": "Gọi", "data": "tel:123"}]}}),
    );
    let t = template(content(&m));
    assert_eq!(t.kind, TemplateKind::Generic);
    let h = t.header.unwrap();
    assert_eq!(
        (h.title.as_str(), h.url.as_str()),
        ("Khuyến mãi", "https://shop.test/x")
    );
    assert_eq!(t.buttons.len(), 2);
    assert_eq!(t.buttons[0].url, "https://shop.test/buy");
    assert_eq!(t.buttons[1].url, "");

    // No title, text, picture, link or button: still unsupported.
    assert_eq!(
        content(&web("chat.future.template", json!({"foo": 1}))),
        Content::Unsupported {
            msg_type: "chat.future.template".into()
        }
    );
}

#[test]
fn substitution_keeps_unknown_placeholders() {
    use crate::content::template::substitute;
    let h = json!([{"uid": "7"}]);
    assert_eq!(
        substitute("%1$s and %2$s at 100%", Some(&h), &|uid| format!("u{uid}")),
        "u7 and %2$s at 100%"
    );
}
