use serde_json::json;

use super::*;
use crate::http::Target;

fn info() -> ClientInfo {
    let mut info = ClientInfo::new("imei-test", "box");
    info.language = "vi".into();
    info
}

fn json_of<C: ApiCall>(c: &C) -> String {
    c.params(&info()).unwrap().to_json()
}

#[test]
fn deputies_owner_kick_block_shapes() {
    let members = vec!["7".to_owned(), "8".to_owned()];
    let add = AddDeputies {
        grid: "g1".into(),
        members: members.clone(),
    };
    let req = add.request(&info());
    assert_eq!(req.method, Method::Get);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::Group, "/api/group/admins/add".into())
    );
    assert_eq!(
        json_of(&add),
        r#"{"grid":"g1","members":["7","8"],"imei":"imei-test"}"#
    );
    let remove = RemoveDeputies {
        grid: "g1".into(),
        members: members.clone(),
    };
    assert_eq!(RemoveDeputies::PATH, "/api/group/admins/remove");
    assert_eq!(json_of(&remove), json_of(&add));
    assert_eq!(
        json_of(&ChangeGroupOwner {
            grid: "g1".into(),
            new_owner: "7".into()
        }),
        r#"{"grid":"g1","newAdminId":"7","imei":"imei-test","language":"vi"}"#
    );
    let kick = KickMembers {
        grid: "g1".into(),
        members: members.clone(),
    };
    assert_eq!(KickMembers::METHOD, Method::Post);
    assert_eq!(
        json_of(&kick),
        r#"{"grid":"g1","members":["7","8"],"imei":"imei-test"}"#
    );
    let block = BlockMembers {
        grid: "g1".into(),
        members,
    };
    assert_eq!(json_of(&block), r#"{"grid":"g1","members":["7","8"]}"#);
    assert_eq!(UnblockMembers::PATH, "/api/group/blockedmems/remove");
}

#[test]
fn settings_send_every_switch_in_order() {
    let call = UpdateGroupSettings {
        grid: "g1".into(),
        settings: SettingsWire {
            block_name: true,
            join_appr: true,
            enable_msg_history: true,
            ..SettingsWire::default()
        },
    };
    assert_eq!(
        json_of(&call),
        concat!(
            r#"{"blockName":1,"signAdminMsg":0,"setTopicOnly":0,"enableMsgHistory":1,"#,
            r#""joinAppr":1,"lockCreatePost":0,"lockCreatePoll":0,"lockSendMsg":0,"#,
            r#""lockViewMember":0,"bannFeature":0,"dirtyMedia":0,"banDuration":0,"#,
            r#""blocked_members":[],"grid":"g1","imei":"imei-test"}"#
        )
    );
    assert_eq!(UpdateGroupSettings::COMMAND_ID, 11816);
}

#[test]
fn settings_read_from_a_group_info_entry() {
    let s = crate::api::GroupSetting {
        block_name: 1,
        lock_send_msg: 1,
        join_appr: 0,
        ..Default::default()
    };
    let w = SettingsWire::from_setting(&s);
    assert!(w.block_name && w.lock_send_msg && !w.join_appr);
}

#[test]
fn link_calls() {
    let get = GetGroupLink { grid: "g1".into() };
    assert_eq!(json_of(&get), r#"{"grid":"g1","imei":"imei-test"}"#);
    assert_eq!(GetGroupLink::PATH, "/api/group/link/detail");
    assert_eq!(NewGroupLink::PATH, "/api/group/link/new");
    assert_eq!(
        json_of(&DisableGroupLink { grid: "g1".into() }),
        r#"{"grid":"g1"}"#
    );
    assert_eq!(
        json_of(&JoinGroupLink {
            link: "https://zalo.me/g/abc".into()
        }),
        r#"{"link":"https://zalo.me/g/abc","clientLang":"vi"}"#
    );
    assert_eq!(
        json_of(&GetLinkGroupInfo {
            link: "https://zalo.me/g/abc".into()
        }),
        r#"{"link":"https://zalo.me/g/abc","avatar_size":120,"member_avatar_size":120,"mpage":1}"#
    );
    let d: LinkDetail = crate::api::from_value_lenient(json!({
        "link": "https://zalo.me/g/abc", "expiration_date": 0, "enabled": 1
    }))
    .unwrap();
    assert_eq!(d.link.as_deref(), Some("https://zalo.me/g/abc"));
    assert_eq!(d.enabled, 1);
    let off: LinkDetail = crate::api::from_value_lenient(json!({"enabled": 0})).unwrap();
    assert!(off.link.is_none());
}

#[test]
fn link_parsing() {
    for ok in [
        "https://zalo.me/g/abcxyz",
        "  http://zalo.me/g/abcxyz/ ",
        "zalo.me/g/abcxyz?x=1",
        "https://www.zalo.me/g/abcxyz#top",
    ] {
        assert_eq!(
            parse_group_link(ok).as_deref(),
            Some("https://zalo.me/g/abcxyz"),
            "{ok}"
        );
    }
    for bad in [
        "",
        "https://zalo.me/",
        "https://example.com/g/abc",
        "zalo.me/g/",
        "zalo.me/g/a b",
    ] {
        assert_eq!(parse_group_link(bad), None, "{bad}");
    }
}

#[test]
fn pending_and_blocked_lists() {
    assert_eq!(
        json_of(&ListPendingMembers { grid: "g1".into() }),
        r#"{"grid":"g1","imei":"imei-test"}"#
    );
    assert_eq!(
        json_of(&ListBlockedMembers::first("g1")),
        r#"{"grid":"g1","page":1,"count":50,"imei":"imei-test"}"#
    );
    assert_eq!(
        json_of(&ReviewPendingMembers {
            grid: "g1".into(),
            members: vec!["5".into()],
            approve: false
        }),
        r#"{"grid":"g1","members":["5"],"isApprove":0}"#
    );
    let p: PendingList = crate::api::from_value_lenient(json!({
        "time": 5, "users": [{"uid": "5", "dpn": "An", "avatar": "u", "user_submit": null}]
    }))
    .unwrap();
    assert_eq!(p.users[0].uid.as_str(), "5");
    assert_eq!(p.users[0].dpn, "An");
    let b: BlockedList = crate::api::from_value_lenient(json!({
        "blocked_members": [{"id": 9, "dName": "Bình", "zaloName": "b", "avatar": ""}], "has_more": 0
    }))
    .unwrap();
    assert_eq!(b.blocked_members[0].id.as_str(), "9");
}

#[test]
fn info_leave_disperse_shapes() {
    let rename = UpdateGroupInfo {
        grid: "g1".into(),
        name: "Nhóm".into(),
        description: None,
    };
    assert_eq!(
        json_of(&rename),
        r#"{"grid":"g1","gname":"Nhóm","imei":"imei-test"}"#
    );
    let desc = UpdateGroupInfo {
        description: Some("mô tả".into()),
        ..rename
    };
    assert_eq!(
        json_of(&desc),
        r#"{"grid":"g1","gname":"Nhóm","gdesc":"mô tả","imei":"imei-test"}"#
    );
    assert_eq!(
        json_of(&LeaveGroup {
            grid: "g1".into(),
            silent: true
        }),
        r#"{"grids":["g1"],"imei":"imei-test","silent":1,"language":"vi"}"#
    );
    assert_eq!(
        json_of(&DisperseGroup { grid: "g1".into() }),
        r#"{"imei":"imei-test","grid":"g1"}"#
    );
    assert_eq!(DisperseGroup::METHOD, Method::Post);
    let k: KickResult = crate::api::from_value_lenient(json!({"errorMembers": ["3"]})).unwrap();
    assert_eq!(k.error_members.len(), 1);
}
