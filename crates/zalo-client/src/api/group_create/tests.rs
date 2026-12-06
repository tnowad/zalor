use serde_json::json;

use super::*;
use crate::http::Target;

fn info() -> ClientInfo {
    let mut info = ClientInfo::new("imei-test", "box");
    info.language = "vi".into();
    info
}

#[test]
fn create_request_shape() {
    let mut call = CreateGroup::new(" Nhóm bạn! ", vec!["1".into(), "2".into()], &[]);
    call.client_id = 1_700_000_000_000;
    assert_eq!(call.name, "Nhóm bạn");
    let req = call.request(&info());
    assert_eq!(req.method, Method::Get);
    assert!(!req.retry_on_status, "a create is never sent twice");
    assert_eq!(
        req.target,
        Target::Domain(DomainType::Group, "/api/group/create/v2".into())
    );
    // The bundle's field order.
    assert_eq!(
        req.params.unwrap().to_json(),
        r#"{"clientId":1700000000000,"gname":"Nhóm bạn","gdesc":null,"members":["1","2"],"memberTypes":[-1,-1],"nameChanged":1,"createLink":1,"clientLang":"vi","imei":"imei-test"}"#
    );
}

#[test]
fn unnamed_groups_are_named_after_members() {
    let call = CreateGroup::new("  ", vec!["1".into(), "2".into()], &["Lan", "Minh#"]);
    assert_eq!(call.name, "Lan, Minh");
    assert!(!call.name_changed);
    let p = call.params(&info()).unwrap().to_json();
    assert!(p.contains(r#""nameChanged":0"#));

    assert_eq!(default_name(&[]), "New group");
    let long: Vec<String> = (0..10).map(|i| format!("Người số {i}")).collect();
    let names: Vec<&str> = long.iter().map(String::as_str).collect();
    let name = default_name(&names);
    assert!(name.ends_with("...."));
    assert_eq!(name.chars().count(), MAX_NAME_CHARS + 4);
}

#[test]
fn name_validation() {
    assert!(name_is_valid("Gia đình 2026"));
    assert!(!name_is_valid("a@b"));
    assert_eq!(clean_name("~*Hi^$ "), "Hi");
}

#[test]
fn response_parses() {
    let resp: CreateGroupResp = serde_json::from_value(json!({
        "groupId": "123", "sucessMembers": ["1"], "existGroup": false,
        "error_data": {"175": ["2"]}
    }))
    .unwrap();
    assert_eq!(resp.group_id, "123");
    assert_eq!(resp.success_members, ["1"]);
    assert_eq!(resp.error_data["175"], json!(["2"]));
}

#[test]
fn avatar_upload_shape() {
    let up = UploadGroupAvatar {
        group_id: "123".into(),
        self_uid: "9".into(),
        width: 640,
        height: 480,
        jpeg: vec![0xff, 0xd8],
    };
    let req = up.request(&info());
    assert_eq!(req.method, Method::Post);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::File, "/api/group/upavatar".into())
    );
    let p = req.params.clone().unwrap().to_json();
    assert!(p.starts_with(r#"{"grid":"123","avatarSize":160,"clientId":"9"#));
    assert!(p.ends_with(r#""originWidth":640,"originHeight":480,"imei":"imei-test"}"#));
    assert!(req.multipart.is_some());
}
