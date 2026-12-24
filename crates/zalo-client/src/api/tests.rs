//! Request shapes and response parsing for every verified call, over the
//! scripted transport and the real [`SessionCodec`]: a fake server decrypts
//! the `params` the client sent and answers with a session-encrypted
//! envelope built to the catalogue's shape (`docs/re/web-api-catalog.md`
//! §4). When the redacted capture fixtures exist
//! (`tests/fixtures/captured/web-1/http_exchanges.jsonl`), the requests are
//! also compared with the captured key names and orders.

use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::{Value, json};
use zalo_proto::SessionCipher;

use super::*;
use crate::codec::Params;
use crate::hosts::HostMap;
use crate::http::{ClientInfo, HttpResponse, Method};
use crate::testing::ScriptedTransport;

const ENK: &str = "AAECAwQFBgcICQoLDA0ODw==";
const IMEI: &str = "imei-test";

fn host(d: DomainType) -> String {
    format!("https://{}.test", d.service_key().replace('_', "-"))
}

fn hosts() -> HostMap {
    let map: serde_json::Map<String, Value> = DomainType::ALL
        .iter()
        .map(|d| (d.service_key().to_owned(), json!([host(*d)])))
        .collect();
    HostMap::from_login(&json!({ "zpw_service_map_v3": map }))
}

fn info() -> ClientInfo {
    let mut info = ClientInfo::new(IMEI, "box");
    info.zpw_ver = 699;
    info.zpw_type = 30;
    info
}

/// What the fake server saw.
#[derive(Debug)]
pub(super) struct Sent {
    method: Method,
    /// `https://host/path`, no query.
    base: String,
    query: Vec<String>,
    form: Vec<String>,
    /// The decrypted `params`, keys in order.
    pub(super) plain: Option<Params>,
    plain_text: Option<String>,
}

/// Sends `call` through [`ApiClient::call_api_raw`] to a fake server that
/// answers `data` (inside a session-encrypted inner envelope).
async fn roundtrip<C: ApiCall>(call: &C, data: Value) -> (Value, Sent) {
    let cipher = SessionCipher::from_enk(ENK).unwrap();
    let seen: Arc<Mutex<Option<Sent>>> = Arc::default();
    let t = ScriptedTransport::new();
    let prefix = format!("{}{}", host(C::DOMAIN), C::PATH);
    let log = Arc::clone(&seen);
    t.push_fn(&prefix, move |req| {
        let params = req
            .url
            .query_pairs()
            .chain(
                req.form
                    .iter()
                    .flatten()
                    .map(|(k, v)| (k.as_str().into(), v.as_str().into())),
            )
            .find(|(k, _)| k == "params")
            .map(|(_, v)| v.into_owned());
        let plain_text = params.map(|p| cipher.decrypt(&p).expect("params decrypt"));
        let mut base = req.url.clone();
        base.set_query(None);
        *log.lock().unwrap() = Some(Sent {
            method: req.method,
            base: base.to_string(),
            query: req.url.query_pairs().map(|(k, _)| k.into_owned()).collect(),
            form: req.form.iter().flatten().map(|(k, _)| k.clone()).collect(),
            plain: plain_text.as_deref().map(|t| Params::from_json(t).unwrap()),
            plain_text,
        });
        let inner = json!({"error_code": 0, "error_message": "", "data": data});
        let body = json!({
            "error_code": 0,
            "error_message": "Successful.",
            "data": cipher.encrypt(&inner.to_string()),
        });
        Ok(HttpResponse {
            status: 200,
            body: body.to_string(),
        })
    });
    let client = ApiClient::new(t, info(), hosts());
    let codec = SessionCodec::from_enk(ENK).unwrap();
    let raw = client.call_api_raw(call, &codec).await.unwrap();
    assert_eq!(client.transport().remaining(), 0);
    let sent = seen.lock().unwrap().take().expect("request sent");
    (raw, sent)
}

/// `roundtrip` plus the typed parse.
pub(super) async fn typed<C: ApiCall>(call: &C, data: Value) -> (C::Response, Sent) {
    let (raw, sent) = roundtrip(call, data).await;
    let parsed = from_value_lenient(raw).expect("typed parse");
    (parsed, sent)
}

fn keys(p: Option<&Params>) -> Vec<&str> {
    p.map(|p| p.keys().collect()).unwrap_or_default()
}

/// Checks method, URL, query names, form names and plaintext key order.
pub(super) fn expect<C: ApiCall>(sent: &Sent, query: &[&str], plain: &[&str]) {
    assert_eq!(sent.method, C::METHOD, "{}", C::PATH);
    assert_eq!(sent.base, format!("{}{}", host(C::DOMAIN), C::PATH));
    assert_eq!(sent.query, query, "{}", C::PATH);
    let form: &[&str] = if C::METHOD == Method::Post && !plain.is_empty() {
        &["params"]
    } else {
        &[]
    };
    assert_eq!(sent.form, form, "{}", C::PATH);
    assert_eq!(keys(sent.plain.as_ref()), plain, "{}", C::PATH);
    if let Some(p) = &sent.plain
        && p.get("imei").is_some()
    {
        assert_eq!(p.get("imei"), Some(&json!(IMEI)));
    }
}

pub(super) const GET_Q: &[&str] = &["zpw_ver", "zpw_type", "params"];
pub(super) const POST_Q: &[&str] = &["zpw_ver", "zpw_type"];

fn profile_json(uid: &str, string_times: bool) -> Value {
    let t = |n: i64| {
        if string_times {
            json!(n.to_string())
        } else {
            json!(n)
        }
    };
    json!({
        "userId": uid, "username": "", "displayName": format!("Name {uid}"),
        "zaloName": "Zalo", "avatar": "https://a/x.jpg", "bgavatar": "", "cover": "",
        "gender": 0, "dob": t(0), "sdob": "", "status": "hi", "phoneNumber": "",
        "isFr": 1, "isBlocked": 0, "lastActionTime": t(1_700_000_000_000),
        "lastUpdateTime": t(1_700_000_000_001), "isActive": 1, "key": 3, "type": 1,
        "isActivePC": 1, "isActiveWeb": 0, "isValid": 1, "userKey": "k",
        "accountStatus": 0, "oaInfo": null, "user_mode": 0, "globalId": "GLOBAL",
        "bizPkg": {"label": null, "pkgId": 0}, "createdTs": t(5),
        "isEnterpriseAccount": 0, "oa_status": null, "brandNew": true
    })
}

fn group_msg_json(msg_id: &str, ts: &str, content: &Value) -> Value {
    json!({
        "actionId": "1", "msgId": msg_id, "cliMsgId": "1796495624494", "msgType": "webchat",
        "uidFrom": "0", "idTo": "g1", "dName": "Me", "ts": ts, "status": 1,
        "content": content, "notify": "1", "ttl": 0, "userId": "0", "uin": "0",
        "topOut": "0", "topOutTimeOut": "0", "topOutImprTimeOut": "0",
        "propertyExt": {"color": 0, "size": 0, "type": 0, "subType": 0,
                        "ext": "{\"shouldParseLinkOrContact\":0}"},
        "paramsExt": {"countUnread": 2, "containType": 0, "platformType": 1},
        "cmd": 521, "st": 3, "at": 5, "realMsgId": "0"
    })
}

#[tokio::test]
async fn get_me() {
    let (r, sent) = typed(
        &GetMe::default(),
        json!({"profile": profile_json("42", true)}),
    )
    .await;
    expect::<GetMe>(&sent, GET_Q, &["avatar_size", "imei"]);
    assert_eq!(sent.plain.unwrap().get("avatar_size"), Some(&json!(160)));
    assert_eq!(r.profile.user_id, "42");
    assert_eq!(r.profile.name(), "Name 42");
    assert_eq!(r.profile.last_action_time.as_i64(), Some(1_700_000_000_000));
    assert_eq!(r.profile.is_active_pc, 1);
    assert!(r.profile.oa_info.is_none());
    assert_eq!(r.profile.biz_pkg.as_ref().unwrap().pkg_id, 0);
    assert_eq!(r.profile.extra.get("brandNew"), Some(&json!(true)));
}

#[tokio::test]
async fn get_friends() {
    let data = json!([profile_json("1", false), profile_json("2", false)]);
    let (r, sent) = typed(&GetFriends::default(), data).await;
    expect::<GetFriends>(
        &sent,
        &["zpw_ver", "zpw_type", "params", "init", "nretry"],
        &[
            "incInvalid",
            "page",
            "count",
            "avatar_size",
            "actiontime",
            "imei",
        ],
    );
    assert_eq!(sent.plain.unwrap().get("count"), Some(&json!(20_000)));
    assert_eq!(r.len(), 2);
    // Ints here, strings in me-v2.
    assert_eq!(r[1].dob, IntOrStr::Int(0));
    assert_eq!(r[1].last_update_time.as_i64(), Some(1_700_000_000_001));
}

#[tokio::test]
async fn get_group_list_sends_no_params() {
    let data = json!({"version": "77", "gridVerMap": {"g1": "3", "g2": "9"}});
    let (r, sent) = typed(&GetGroupList, data).await;
    expect::<GetGroupList>(&sent, POST_Q, &[]);
    assert!(sent.plain.is_none());
    assert_eq!(r.version.as_u64(), Some(77));
    assert_eq!(r.grid_ver_map["g2"], "9");
}

#[tokio::test]
async fn get_group_info() {
    let info = json!({
        "groupId": "g1", "name": "Team", "desc": "", "type": 1, "creatorId": "7",
        "version": "3", "avt": "", "fullAvt": "", "memberIds": [], "adminIds": [],
        "currentMems": [], "updateMems": [], "memVerList": ["7_0", "8_1"], "admins": [],
        "hasMoreMember": 1, "subType": 0, "totalMember": 2, "maxMember": 1000,
        "setting": {"blockName": 0, "signAdminMsg": 1, "addMemberOnly": 0,
                    "setTopicOnly": 0, "enableMsgHistory": 1, "lockCreatePost": 0,
                    "lockCreatePoll": 0, "joinAppr": 0, "bannFeature": 0, "dirtyMedia": 0,
                    "banDuration": 0, "lockSendMsg": 0, "lockViewMember": 0},
        "createdTime": 1_600_000_000_000_i64, "visibility": 0, "globalId": "G", "e2ee": 0,
        "status": 0, "pendingApprove": {"time": 0, "uids": null},
        "extraInfo": {"enable_media_store": 1}
    });
    let data = json!({"removedsGroup": [], "unchangedsGroup": [], "gridInfoMap": {"g1": info}});
    let call = GetGroupInfo::all(["g2", "g1"]);
    let (r, sent) = typed(&call, data).await;
    expect::<GetGroupInfo>(&sent, POST_Q, &["gridVerMap"]);
    // A JSON string, ids in the caller's order.
    assert_eq!(
        sent.plain.unwrap().get("gridVerMap"),
        Some(&json!(r#"{"g2":0,"g1":0}"#))
    );
    let g = &r.grid_info_map["g1"];
    assert_eq!((g.name.as_str(), g.total_member), ("Team", 2));
    assert_eq!(g.mem_ver_list, ["7_0", "8_1"]);
    assert_eq!(g.setting.as_ref().unwrap().enable_msg_history, 1);
}

#[tokio::test]
async fn get_group_members() {
    let call = GetGroupMembers {
        friend_pversion_map: vec!["7_0".into(), "8_0".into()],
    };
    let data = json!({
        "profiles": {"7": {"displayName": "Seven", "zaloName": "S", "avatar": "",
                           "accountStatus": 0, "type": 1, "lastUpdateTime": 17, "globalId": "G7",
                           "id": "7"}},
        "unchangeds_profile": []
    });
    let (r, sent) = typed(&call, data).await;
    expect::<GetGroupMembers>(&sent, POST_Q, &["friend_pversion_map"]);
    assert_eq!(
        sent.plain.unwrap().get("friend_pversion_map"),
        Some(&json!(["7_0", "8_0"]))
    );
    assert_eq!(r.profiles["7"].display_name, "Seven");
    assert_eq!(r.profiles["7"].id, "7");
}

#[tokio::test]
async fn get_profiles_v2() {
    let data = json!({
        "unchanged_profiles": {}, "phonebook_version": 4,
        "changed_profiles": {"5": profile_json("5", true)}
    });
    let (r, sent) = typed(&GetProfilesV2::for_uids(&["5"]), data).await;
    expect::<GetProfilesV2>(
        &sent,
        POST_Q,
        &[
            "phonebook_version",
            "friend_pversion_map",
            "avatar_size",
            "language",
            "show_online_status",
            "imei",
        ],
    );
    let p = sent.plain.unwrap();
    assert_eq!(p.get("friend_pversion_map"), Some(&json!(["5_0"])));
    assert_eq!(p.get("language"), Some(&json!("vi")));
    assert_eq!(r.phonebook_version, 4);
    assert_eq!(r.changed_profiles["5"].user_id, "5");
}

#[tokio::test]
async fn get_last_online() {
    let (r, sent) = typed(
        &GetLastOnline::user("9"),
        json!({"lastOnline": "1700000000000", "settings": {"show_online_status": 1}}),
    )
    .await;
    expect::<GetLastOnline>(&sent, GET_Q, &["uid", "conv_type", "imei"]);
    let plain = sent.plain.unwrap();
    assert_eq!(plain.get("uid"), Some(&json!("9")));
    assert_eq!(plain.get("conv_type"), Some(&json!(LAST_ONLINE_USER)));
    assert_eq!(r.millis(), Some(1_700_000_000_000));
    // Hidden: no positive time.
    let (r, _) = typed(&GetLastOnline::user("9"), json!({"lastOnline": 0})).await;
    assert_eq!(r.millis(), None);
}

#[tokio::test]
async fn get_mini_profiles() {
    let data = json!({"9": {"userId": 9, "avatar": "", "globalId": "G9", "type": 1,
                            "bizPkg": {"label": null, "pkgId": 0}, "oaInfo": null,
                            "zaloName": "Nine"}});
    let (r, sent) = typed(&GetMiniProfiles::new(vec!["9".into()]), data).await;
    expect::<GetMiniProfiles>(
        &sent,
        POST_Q,
        &["friend_ids", "avatar_size", "incInvalid", "srcReq"],
    );
    assert_eq!(r["9"].user_id, "9");
    assert_eq!(r["9"].zalo_name, "Nine");
}

#[test]
fn last_msgs_cursor_keys_follow_the_preload_cache() {
    use crate::api::conversation::thread_key;
    assert_eq!(thread_key("123", false), "123_0");
    assert_eq!(thread_key("456", true), "456_1");
    let req = GetLastMsgs::with_local_ids([("1", false, "10"), ("2", true, "20"), ("", true, "9")]);
    assert_eq!(
        req.thread_id_local_msg_id,
        [("1_0".into(), "10".into()), ("2_1".into(), "20".into())]
    );
    // The default request is still the empty map.
    assert!(GetLastMsgs::default().thread_id_local_msg_id.is_empty());
}

#[tokio::test]
async fn get_last_msgs() {
    let data = json!({
        "lastActionId": "100", "lastActionIdOther": "0", "more": 0,
        "msgs": [], "groupMsgs": [group_msg_json("500", "1700000000000", &json!("hello"))],
        "pageMsgs": [],
        "clearUnreads": [{"actionId": "1", "idTo": "g1", "lastMsgId": "499", "isGroup": 1,
                          "type": 0}],
        "clearUnreadsReact": []
    });
    let (r, sent) = typed(&GetLastMsgs::default(), data).await;
    expect::<GetLastMsgs>(&sent, GET_Q, &["threadIdLocalMsgId", "imei"]);
    assert_eq!(
        sent.plain.unwrap().get("threadIdLocalMsgId"),
        Some(&json!("{}"))
    );
    assert_eq!(r.group_msgs[0].text(), Some("hello"));
    assert_eq!(r.group_msgs[0].count_unread(), Some(2));
    assert_eq!(r.clear_unreads[0].last_msg_id.as_u64(), Some(499));
}

#[tokio::test]
async fn list_pinned_and_hidden() {
    let (r, sent) = typed(
        &ListPinned,
        json!({"otherTabConvs": [], "conversations": ["g1", 5], "version": 2}),
    )
    .await;
    expect::<ListPinned>(&sent, GET_Q, &["imei"]);
    assert_eq!(r.conversations, ["g1", "5"]);
    assert_eq!(r.version, 2);

    let (r, sent) = typed(&ListHidden, json!({"pin": null, "threads": []})).await;
    expect::<ListHidden>(&sent, GET_Q, &["imei"]);
    assert!(r.pin.is_none() && r.threads.is_empty());
}

/// Pin ids: `g`/`u` prefixes, `"m1"` skipped, the other tab after the focused one.
#[tokio::test]
async fn pinned_ids_and_hidden_threads() {
    let (r, _) = typed(
        &ListPinned,
        json!({"otherTabConvs": ["u7", "g1"], "conversations": ["g1", "m1", "u42", 9],
               "version": 3}),
    )
    .await;
    assert_eq!(
        r.ids(),
        [
            (true, "1".to_owned()),
            (false, "42".to_owned()),
            (false, "9".to_owned()),
            (false, "7".to_owned()),
        ]
    );
    let (r, _) = typed(
        &ListHidden,
        json!({"pin": "x", "threads": [{"thread_id": 5, "is_group": 1},
                                       {"thread_id": "6", "is_group": 0}]}),
    )
    .await;
    assert_eq!(r.threads.len(), 2);
    assert_eq!(
        (r.threads[0].thread_id.as_str(), r.threads[0].is_group),
        ("5", 1)
    );
}

#[tokio::test]
async fn list_archived_on_the_label_host() {
    let (r, sent) = typed(
        &ListArchived::default(),
        json!({"items": [{"id": "11", "type": 1}, {"id": 22, "type": 0}], "version": 4}),
    )
    .await;
    expect::<ListArchived>(&sent, GET_Q, &["version", "imei"]);
    assert_eq!(sent.plain.unwrap().get("version"), Some(&json!(0)));
    assert_eq!(ListArchived::DOMAIN, crate::hosts::DomainType::Label);
    let keys: Vec<_> = r.items.iter().map(ArchivedItem::key).collect();
    assert_eq!(keys, [(true, "11".to_owned()), (false, "22".to_owned())]);
    assert_eq!(r.version, 4);
}

#[tokio::test]
async fn unread_marks() {
    let (r, sent) = typed(
        &GetUnreadMarks,
        json!({"data": "{\"convsGroup\":[{\"id\":\"3\",\"cliMsgId\":\"1\",\"fromUid\":\"2\",\"ts\":5}],\"convsUser\":[{\"id\":\"4\"}]}",
               "status": 0}),
    )
    .await;
    expect::<GetUnreadMarks>(&sent, GET_Q, &[]);
    let keys: Vec<_> = r.data.keys().collect();
    assert_eq!(keys, [(true, "3".to_owned()), (false, "4".to_owned())]);
}

#[tokio::test]
async fn get_mute() {
    let mute = json!({"id": "g1", "duration": -1, "startTime": 1, "systemTime": 2,
                      "currentTime": 3, "muteMode": 1, "advanced": null});
    let (r, sent) = typed(
        &GetMute,
        json!({"chatEntries": [], "groupChatEntries": [mute]}),
    )
    .await;
    expect::<GetMute>(&sent, GET_Q, &["imei"]);
    assert_eq!(r.group_chat_entries[0].id, "g1");
    assert_eq!(r.group_chat_entries[0].duration, -1);
}

#[tokio::test]
async fn list_aliases() {
    let data = json!({"items": [{"userId": "3", "alias": "Mom"}], "updateTime": "12",
                      "hasMore": 0});
    let (r, sent) = typed(&ListAliases::default(), data).await;
    expect::<ListAliases>(
        &sent,
        &["zpw_ver", "zpw_type", "params", "nretry"],
        &["page", "count", "src", "imei"],
    );
    assert_eq!(r.items[0].alias, "Mom");
    assert_eq!(r.update_time.as_u64(), Some(12));
}

#[tokio::test]
async fn decrypt_global_ids() {
    let call = DecryptGlobalIds {
        global_uids: vec!["GA".into(), "GB".into()],
    };
    let (r, sent) = typed(&call, json!({"data": {"GA": "1", "GB": 2}})).await;
    expect::<DecryptGlobalIds>(&sent, GET_Q, &["globalUids"]);
    assert_eq!(
        sent.plain.unwrap().get("globalUids"),
        Some(&json!(r#"["GA","GB"]"#))
    );
    assert_eq!(r.data["GB"], "2");
}

#[tokio::test]
async fn get_group_recent_newest() {
    assert_eq!(NEWEST_MSG_ID, (1_u64 << 63).to_string());
    let page = json!({
        "error": 0, "lastMsgId": "501", "minMsgId": "500", "maxMsgId": "501",
        "msgJumpId": "0", "hasMore": 1, "isOld": 0, "isFiltered": 0, "rootMsgId": null,
        "isRootDel": 0,
        "groupMsgs": [group_msg_json("500", "1700000000000", &json!("a")),
                      group_msg_json("501", "1700000001000",
                                     &json!({"title": "photo", "href": "https://x"}))],
        "tsJoinGroup": null, "isFilteredByPhase": 0, "isFilteredByTimeJoin": 0
    });
    // `data` is a JSON string.
    let (r, sent) = typed(&GetGroupRecent::newest("g1", 50), json!(page.to_string())).await;
    expect::<GetGroupRecent>(
        &sent,
        &["zpw_ver", "zpw_type", "params", "nretry"],
        &["groupId", "globalMsgId", "count", "msgIds", "imei", "src"],
    );
    let p = sent.plain.unwrap();
    assert_eq!(p.get("globalMsgId"), Some(&json!("9223372036854775808")));
    assert_eq!(p.get("count"), Some(&json!(50)));
    assert_eq!(p.get("msgIds"), Some(&json!([])));
    assert_eq!(p.get("src"), Some(&json!(1)));
    assert_eq!(r.has_more, 1);
    assert_eq!(r.min_msg_id, "500");
    assert_eq!(r.group_msgs.len(), 2);
    assert_eq!(r.group_msgs[1].preview(), "[webchat] photo");
    assert_eq!(r.group_msgs[1].ts_ms(), Some(1_700_000_001_000));

    let before = GetGroupRecent::before("g1", "500", 20);
    assert_eq!(before.global_msg_id, "500");
    assert_eq!(before.count, 20);
}

#[tokio::test]
async fn send_group_text() {
    let call = SendGroupText {
        client_id: 1_796_495_624_494,
        ..SendGroupText::new("g1", "xin chào")
    };
    let (r, sent) = typed(&call, json!({"msgId": "7000"})).await;
    expect::<SendGroupText>(
        &sent,
        &["zpw_ver", "zpw_type", "nretry"],
        &["message", "clientId", "imei", "ttl", "visibility", "grid"],
    );
    assert_eq!(
        sent.plain_text.as_deref(),
        Some(
            r#"{"message":"xin chào","clientId":1796495624494,"imei":"imei-test","ttl":0,"visibility":0,"grid":"g1"}"#
        )
    );
    assert_eq!(r.msg_id.as_u64(), Some(7000));
    assert!(SendGroupText::new("g", "m").client_id > 1_700_000_000_000);
}

#[tokio::test]
async fn group_typing() {
    let (r, sent) = roundtrip(&GroupTyping { grid: "g1".into() }, Value::Null).await;
    expect::<GroupTyping>(&sent, POST_Q, &["grid", "imei"]);
    assert_eq!(r, Value::Null);
}

#[tokio::test]
async fn group_delivered() {
    let echo: GroupMsg =
        from_value_lenient(group_msg_json("7000", "1700000000000", &json!("hi"))).unwrap();
    let call = GroupDelivered::delivered("g1", std::slice::from_ref(&echo));
    let (r, sent) = roundtrip(&call, json!("")).await;
    expect::<GroupDelivered>(&sent, POST_Q, &["msgInfos", "imei"]);
    assert_eq!(
        sent.plain.unwrap().get("msgInfos"),
        Some(&json!(
            r#"{"seen":0,"data":[{"cmi":"1796495624494","gmi":"7000","si":"0","di":"g1","mt":"webchat","st":3,"at":5,"cmd":521,"ts":"1700000000000"}],"grid":"g1"}"#
        ))
    );
    assert_eq!(r, json!(""));
}

#[tokio::test]
async fn subtab_seen() {
    let (r, sent) = typed(&SubtabSeen::new("7000"), json!({"status": 0})).await;
    expect::<SubtabSeen>(
        &sent,
        &["zpw_ver", "zpw_type", "nretry"],
        &["msgInfos", "imei"],
    );
    assert_eq!(
        sent.plain.unwrap().get("msgInfos"),
        Some(&json!(r#"{"seens":[{"sct":1,"id":-1,"msgId":"7000"}]}"#))
    );
    assert_eq!(r.status, 0);
}

#[tokio::test]
async fn server_errors_surface_as_api_errors() {
    let t = ScriptedTransport::new();
    t.push_ok(
        &host(DomainType::Group),
        200,
        r#"{"error_code":114,"error_message":"Tham số không hợp lệ","data":null}"#,
    );
    let client = ApiClient::new(t, info(), hosts());
    let codec = SessionCodec::from_enk(ENK).unwrap();
    let e = client
        .call_api(&SendGroupText::new("g1", "x"), &codec)
        .await
        .unwrap_err();
    assert_eq!(e.api_code(), Some(crate::ApiCode::Other(114)));
}

#[test]
fn command_ids_match_the_endpoint_table() {
    fn check<C: ApiCall>() {
        let e = crate::endpoints::by_command(C::COMMAND_ID)
            .unwrap_or_else(|| panic!("{} not in table", C::COMMAND_ID));
        assert_eq!(
            (e.domain, e.path),
            (C::DOMAIN, C::PATH),
            "{}",
            C::COMMAND_ID
        );
    }
    check::<GetMe>();
    check::<GetLastOnline>();
    check::<GetFriends>();
    check::<GetGroupList>();
    check::<GetGroupInfo>();
    check::<GetGroupMembers>();
    check::<GetProfilesV2>();
    check::<GetMiniProfiles>();
    check::<GetLastMsgs>();
    check::<ListPinned>();
    check::<ListHidden>();
    check::<ListArchived>();
    check::<GetUnreadMarks>();
    check::<GetMute>();
    check::<ListAliases>();
    check::<DecryptGlobalIds>();
    check::<GetGroupRecent>();
    check::<SendGroupText>();
    check::<GroupTyping>();
    check::<GroupDelivered>();
    // Web-only, not in the desktop table.
    assert!(crate::endpoints::by_command(SubtabSeen::COMMAND_ID).is_none());
    #[cfg(feature = "unverified-api")]
    {
        use super::pins::*;
        use super::unverified::*;
        check::<SendText>();
        check::<UserTyping>();
        check::<SendSticker>();
        check::<SendGroupSticker>();
        check::<React>();
        check::<GroupReact>();
        check::<Undo>();
        check::<GroupUndo>();
        check::<SeenV2>();
        check::<UserDelivered>();

        check::<GetGroupPins>();
        check::<PinGroupMessage>();
        check::<UnpinGroupTopic>();
        check::<GetFriendPins>();
        check::<PinFriendMessage>();
        check::<UnpinFriendTopics>();
    }
}

// --- Captured fixtures (web-1) -------------------------------------------

/// `request_plain` is usually an object (key order kept) but may be a bare
/// string or null.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Plain {
    Object(Params),
    Other(Value),
}

#[derive(Debug, Deserialize)]
struct Exchange {
    method: String,
    path: String,
    #[serde(default)]
    query_keys: Vec<String>,
    #[serde(default)]
    form_keys: Vec<String>,
    request_plain: Option<Plain>,
    response_plain: Option<Value>,
}

fn captured() -> Option<Vec<Exchange>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/captured/web-1/http_exchanges.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipping: {} not present", path.display());
        return None;
    };
    Some(
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect(),
    )
}

/// Query fields the web sends that zalor deliberately does not
/// (`me-v2` `os`/`browser`, see [`GetMe`]).
const WEB_ONLY_QUERY: &[&str] = &["os", "browser"];

/// The keys of a JSON text in the order they appear (nested ones included).
fn key_sequence(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = json.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b'"' {
                if bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            if bytes.get(j + 1) == Some(&b':') {
                out.push(json[start..j].to_owned());
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Compares our request for `call` with the first captured exchange on the
/// same path, and parses the captured response if one was recorded.
async fn against_capture<C: ApiCall>(all: &[Exchange], call: &C, json_string_fields: &[&str])
where
    C::Response: std::fmt::Debug,
{
    let Some(x) = all.iter().find(|x| x.path == C::PATH) else {
        eprintln!("{}: not in the capture, skipped", C::PATH);
        return;
    };
    let (_, sent) = roundtrip(call, Value::Null).await;
    let method = match C::METHOD {
        Method::Get => "GET",
        Method::Post => "POST",
    };
    assert_eq!(x.method, method, "{}", C::PATH);
    let captured_query: Vec<&str> = x
        .query_keys
        .iter()
        .map(String::as_str)
        .filter(|k| !WEB_ONLY_QUERY.contains(k))
        .collect();
    assert_eq!(sent.query, captured_query, "{} query", C::PATH);
    assert_eq!(sent.form, x.form_keys, "{} form", C::PATH);
    match &x.request_plain {
        Some(Plain::Object(p)) => {
            let ours = sent.plain.as_ref().expect("we sent params");
            assert_eq!(
                keys(Some(ours)),
                p.keys().collect::<Vec<_>>(),
                "{} plaintext keys",
                C::PATH
            );
            for field in json_string_fields {
                let theirs = p.get(field).and_then(Value::as_str).unwrap();
                let mine = ours.get(field).and_then(Value::as_str).unwrap();
                assert_eq!(
                    key_sequence(mine),
                    key_sequence(theirs),
                    "{} {field} keys",
                    C::PATH
                );
            }
        }
        Some(Plain::Other(Value::Null)) | None => {
            // getlg/v4 sends none; subtab/seen's plaintext was not linked.
            if C::PATH == GetGroupList::PATH {
                assert!(sent.plain.is_none());
            }
        }
        Some(Plain::Other(v)) => panic!("{}: unexpected plaintext {v}", C::PATH),
    }
    if let Some(resp) = &x.response_plain {
        // Either the decrypted envelope or its `data`.
        let data = match resp.get("error_code") {
            Some(_) => resp.get("data").cloned().unwrap_or(Value::Null),
            None => resp.clone(),
        };
        let parsed: C::Response = from_value_lenient(data)
            .unwrap_or_else(|e| panic!("{}: captured response: {e}", C::PATH));
        eprintln!("{}: parsed captured response: {parsed:?}", C::PATH);
    }
}

#[tokio::test]
async fn requests_match_the_capture() {
    let Some(all) = captured() else { return };
    let echo: GroupMsg =
        from_value_lenient(group_msg_json("7000", "1700000000000", &json!("hi"))).unwrap();
    against_capture(&all, &GetMe::default(), &[]).await;
    against_capture(&all, &GetFriends::default(), &[]).await;
    against_capture(&all, &GetGroupList, &[]).await;
    against_capture(&all, &GetGroupInfo::all(["g1"]), &[]).await;
    against_capture(
        &all,
        &GetGroupMembers {
            friend_pversion_map: vec!["1_0".into()],
        },
        &[],
    )
    .await;
    against_capture(&all, &GetProfilesV2::for_uids(&["1"]), &[]).await;
    against_capture(&all, &GetMiniProfiles::new(vec!["1".into()]), &[]).await;
    against_capture(&all, &GetLastMsgs::default(), &["threadIdLocalMsgId"]).await;
    against_capture(&all, &ListPinned, &[]).await;
    against_capture(&all, &ListHidden, &[]).await;
    against_capture(&all, &GetMute, &[]).await;
    against_capture(&all, &ListAliases::default(), &[]).await;
    against_capture(
        &all,
        &DecryptGlobalIds {
            global_uids: vec!["G".into()],
        },
        &[],
    )
    .await;
    against_capture(&all, &GetGroupRecent::newest("g1", 50), &[]).await;
    against_capture(&all, &SendGroupText::new("g1", "x"), &[]).await;
    against_capture(&all, &GroupTyping { grid: "g1".into() }, &[]).await;
    against_capture(
        &all,
        &GroupDelivered::delivered("g1", &[echo]),
        &["msgInfos"],
    )
    .await;
    against_capture(&all, &SubtabSeen::new("1"), &[]).await;
}

#[test]
fn captured_constants_match() {
    let Some(all) = captured() else { return };
    let plain = |path: &str| {
        all.iter()
            .find(|x| x.path == path)
            .and_then(|x| match &x.request_plain {
                Some(Plain::Object(p)) => Some(p.clone()),
                _ => None,
            })
    };
    if let Some(p) = plain(GetFriends::PATH) {
        assert_eq!(p.get("count"), Some(&json!(20_000)));
        assert_eq!(p.get("incInvalid"), Some(&json!(1)));
        assert_eq!(p.get("avatar_size"), Some(&json!(AVATAR_SIZE)));
    }
    if let Some(p) = plain(GetGroupRecent::PATH) {
        assert_eq!(p.get("count"), Some(&json!(50)));
        assert_eq!(p.get("src"), Some(&json!(1)));
    }
    if let Some(p) = plain(SendGroupText::PATH) {
        assert_eq!(p.get("ttl"), Some(&json!(0)));
        assert_eq!(p.get("visibility"), Some(&json!(0)));
    }
    if let Some(p) = plain(GetMiniProfiles::PATH) {
        assert_eq!(p.get("srcReq"), Some(&json!(5)));
    }
    if let Some(p) = plain(GetLastMsgs::PATH) {
        assert_eq!(p.get("threadIdLocalMsgId"), Some(&json!("{}")));
    }
}

// --- Unverified calls (request shapes from the PC bundle, not captured) ---

#[cfg(feature = "unverified-api")]
mod chat_action_shapes;
#[cfg(feature = "unverified-api")]
mod pin_shapes;
#[cfg(feature = "unverified-api")]
mod quick_message_shapes;
#[cfg(feature = "unverified-api")]
mod row_shapes;
#[cfg(feature = "unverified-api")]
mod todo_shapes;

#[cfg(feature = "unverified-api")]
mod unverified_shapes {
    use super::*;
    use crate::api::unverified::*;

    #[tokio::test]
    async fn send_text() {
        let call = SendText {
            client_id: 5,
            ..SendText::new("u1", "hi")
        };
        let (r, sent) = typed(&call, json!({"msgId": 9})).await;
        expect::<SendText>(
            &sent,
            &["zpw_ver", "zpw_type", "nretry"],
            &["message", "clientId", "imei", "ttl", "toid"],
        );
        assert_eq!(r.msg_id, "9");
    }

    #[tokio::test]
    async fn stickers() {
        let s = StickerRef {
            id: 1,
            cate_id: 2,
            kind: 7,
        };
        let sticker_keys = [
            "stickerId",
            "cateId",
            "type",
            "clientId",
            "imei",
            "zsource",
            "ttl",
        ];
        let (_, sent) = roundtrip(
            &SendSticker {
                sticker: s,
                source: StickerSource::default(),
                client_id: 5,
                toid: "u1".into(),
            },
            json!({"msgId": "1"}),
        )
        .await;
        let nretry = ["zpw_ver", "zpw_type", "nretry"];
        expect::<SendSticker>(&sent, &nretry, &[&sticker_keys[..], &["toid"]].concat());
        let (_, sent) = roundtrip(
            &SendGroupSticker {
                sticker: s,
                source: StickerSource::default(),
                client_id: 5,
                grid: "g1".into(),
            },
            json!({"msgId": "1"}),
        )
        .await;
        expect::<SendGroupSticker>(&sent, &nretry, &[&sticker_keys[..], &["grid"]].concat());
        assert_eq!(sent.plain.as_ref().unwrap().get("ttl"), Some(&json!(0)));
        assert_eq!(
            sent.plain.as_ref().unwrap().get("zsource"),
            Some(&json!(101))
        );
        // A suggested sticker carries the typed keyword between `zsource` and `ttl`, a panel
        // pick its panel's source (STICKER_EMOJI_PANEL, 105).
        let (_, sent) = roundtrip(
            &SendSticker {
                sticker: s,
                source: StickerSource {
                    zsource: 105,
                    suggest_keyword: Some("hello".into()),
                },
                client_id: 5,
                toid: "u1".into(),
            },
            json!({"msgId": "1"}),
        )
        .await;
        let mut keys = sticker_keys.to_vec();
        keys.insert(6, "suggestKeyword");
        expect::<SendSticker>(&sent, &nretry, &[&keys[..], &["toid"]].concat());
        let plain = sent.plain.as_ref().unwrap();
        assert_eq!(plain.get("zsource"), Some(&json!(105)));
        assert_eq!(plain.get("suggestKeyword"), Some(&json!("hello")));
    }

    #[tokio::test]
    async fn typing_reactions_and_undo() {
        let (_, sent) = roundtrip(&UserTyping::new("u1"), Value::Null).await;
        expect::<UserTyping>(&sent, POST_Q, &["toid", "destType", "imei"]);
        assert_eq!(
            sent.plain.as_ref().unwrap().get("destType"),
            Some(&json!(DEST_TYPE_USER))
        );
        assert_eq!(DEST_TYPE_USER, 3);

        let target = msg_ref(&"10".into(), &"11".into(), ClientMsgType::Photo).unwrap();
        let reaction = Reaction {
            icon: "/-heart".into(),
            r_type: 5,
            source: 6,
        };
        let (r, sent) = typed(
            &React {
                target: target.clone(),
                reaction: reaction.clone(),
                client_id: 5,
                toid: "u1".into(),
            },
            json!({"msgIds": "[10]"}),
        )
        .await;
        expect::<React>(&sent, POST_Q, &["react_list", "toid"]);
        assert_eq!(r.msg_ids, json!("[10]"));
        // The item keeps PC's `message, clientId` order; the inner `message`
        // JSON keeps PC's order, `gMsgID` a string, `msgType` the target's
        // client type.
        assert_eq!(
            sent.plain_text.as_deref(),
            Some(
                r#"{"react_list":[{"message":"{\"rMsg\":[{\"gMsgID\":\"10\",\"cMsgID\":11,\"msgType\":2}],\"rIcon\":\"/-heart\",\"rType\":5,\"source\":6}","clientId":5}],"toid":"u1"}"#
            )
        );
        let (_, sent) = roundtrip(
            &GroupReact {
                target,
                reaction,
                client_id: 5,
                grid: "g1".into(),
            },
            json!({}),
        )
        .await;
        expect::<GroupReact>(&sent, POST_Q, &["react_list", "grid", "imei"]);
        assert!(
            sent.plain_text
                .as_deref()
                .unwrap()
                .starts_with(r#"{"react_list":[{"message":"#)
        );
        assert!(
            sent.plain_text
                .as_deref()
                .unwrap()
                .contains(r#","clientId":5}],"grid":"g1""#)
        );

        let (r, sent) = typed(
            &Undo {
                msg_id: "10".into(),
                client_id: 5,
                cli_msg_id_undo: "11".into(),
                toid: "u1".into(),
            },
            json!({"status": 0}),
        )
        .await;
        expect::<Undo>(
            &sent,
            POST_Q,
            &["msgId", "toid", "clientId", "cliMsgIdUndo"],
        );
        assert_eq!(r.status, 0);
        let (_, sent) = roundtrip(
            &GroupUndo {
                msg_id: "10".into(),
                client_id: 5,
                cli_msg_id_undo: "11".into(),
                grid: "g1".into(),
            },
            json!({"status": 0}),
        )
        .await;
        expect::<GroupUndo>(
            &sent,
            POST_Q,
            &[
                "msgId",
                "grid",
                "clientId",
                "visibility",
                "cliMsgIdUndo",
                "imei",
            ],
        );
        assert!(is_undo_refused(&crate::Error::api(211, "x", None)));
        assert!(!is_undo_refused(&crate::Error::api(212, "x", None)));
    }

    #[test]
    fn client_msg_types() {
        let codes: Vec<_> = ["webchat", "chat.photo", "chat.sticker", "share.file"]
            .iter()
            .map(|t| ClientMsgType::from_wire(t).unwrap().code())
            .collect();
        assert_eq!(codes, [1, 2, 4, 19]);
        assert_eq!(ClientMsgType::from_wire("chat.recommended"), None);
        let m = UserMsg {
            msg_id: "7".into(),
            cli_msg_id: "8".into(),
            msg_type: "chat.sticker".into(),
            ..Default::default()
        };
        let t = ReactTarget::for_message(&m).unwrap();
        assert_eq!((t.msg_id.as_str(), t.cli_msg_id), ("7", 8));
        assert_eq!(t.msg_type, ClientMsgType::Sticker);
        assert!(msg_ref(&"".into(), &"x".into(), ClientMsgType::Text).is_none());
    }

    fn peer_msg(n: u64) -> UserMsg {
        UserMsg {
            msg_id: n.into(),
            cli_msg_id: (n + 1).into(),
            msg_type: "webchat".into(),
            uid_from: "u1".into(),
            id_to: "me".into(),
            ts: "1700".into(),
            cmd: 501,
            st: 3,
            at: 5,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn seen_v2() {
        let mut own = peer_msg(20);
        own.id_to = "u1".into();
        own.extra
            .insert("originMsgType".into(), json!("chat.photo"));
        let calls = SeenV2::batches("u1", &[peer_msg(10), own]);
        assert_eq!(calls.len(), 1);
        let (_, sent) = roundtrip(&calls[0], json!({})).await;
        expect::<SeenV2>(
            &sent,
            &["zpw_ver", "zpw_type", "nretry"],
            &["msgInfos", "imei"],
        );
        let plain = sent.plain.as_ref().unwrap();
        assert_eq!(
            plain.get("msgInfos"),
            Some(&json!(
                r#"{"data":[{"cmi":"11","gmi":"10","si":"u1","di":"me","mt":"webchat","st":3,"at":5,"cmd":501,"ts":"1700"},{"cmi":"21","gmi":"20","si":"u1","di":"0","mt":"chat.photo","st":3,"at":5,"cmd":501,"ts":"1700"}],"senderId":"u1"}"#
            ))
        );
        assert!(plain.get("imei").is_some());

        let many: Vec<_> = (0..=(MAX_SEEN_ITEMS as u64)).map(peer_msg).collect();
        let calls = SeenV2::batches("u1", &many);
        let sizes: Vec<_> = calls.iter().map(|c| c.msg_infos.data.len()).collect();
        assert_eq!(sizes, [MAX_SEEN_ITEMS, 1]);
    }

    #[tokio::test]
    async fn user_delivered() {
        let (_, sent) = roundtrip(&UserDelivered::delivered(&[peer_msg(10)]), json!({})).await;
        expect::<UserDelivered>(&sent, POST_Q, &["msgInfos"]);
        assert_eq!(
            sent.plain.as_ref().unwrap().get("msgInfos"),
            Some(&json!(
                r#"{"seen":0,"data":[{"cmi":"11","gmi":"10","si":"u1","di":"me","mt":"webchat","st":3,"at":5,"cmd":501,"ts":"1700"}]}"#
            ))
        );
    }
}

#[cfg(feature = "unverified-api")]
mod composer_shapes {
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
}
