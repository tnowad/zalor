//! Group controls from the realtime stream, as admin events and notices.

use super::{
    ACTS, AdminEvent, Arc, ClientEvent, ControlEvent, ConvId, GroupLink, GroupSetting, JoinRequest,
    Live, Profile, ThreadKind, Timestamp, Transport, UserId, Value, from_api_setting,
    from_value_lenient, group_create, map,
};
use zalor_ui::system_line::phrase;

// ---- realtime -----------------------------------------------------------------------------------

/// Whether `c` is a group control this module reads.
pub fn handles(c: &ControlEvent) -> bool {
    c.act_type == "group" && ACTS.contains(&c.act.as_str())
}

/// A group control of another admin (or of the account on another device): the model's
/// events, and a system line for the acts the chat log has no line for yet.
pub fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    if !handles(c) {
        return;
    }
    let Some(conv_id) = zalo_client::content::group_event_group(&c.data) else {
        return;
    };
    let conv = map::conv_id(ThreadKind::Group, &conv_id);
    for event in events(&c.act, &c.data, &conv, &live.uid) {
        super::super::e2ee::group::on_admin_event(live, &event);
        live.emit(ClientEvent::GroupAdmin(event));
    }
    if let Some(text) = notice(live, &c.act, &c.data) {
        let key = c
            .action_id
            .clone()
            .unwrap_or_else(|| format!("{}-{}", c.ts.unwrap_or_default(), c.act));
        let actor = zalo_client::content::group_event_actor(&c.data);
        group_create::notice(live, &conv_id, &format!("adm:{key}"), &actor, text);
    }
}

pub(super) fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn id_of(v: &Value) -> String {
    match v.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if other.is_number() => other.to_string(),
        _ => String::new(),
    }
}

/// `updateMembers[]`: who, and the profile the entry carries.
pub(super) fn members_of(data: &Value) -> (Vec<UserId>, Vec<Profile>) {
    let mut users = Vec::new();
    let mut profiles = Vec::new();
    for m in data
        .get("updateMembers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = id_of(m);
        if id.is_empty() {
            continue;
        }
        let name = text_of(m, "dName");
        if !name.is_empty() {
            profiles.push(Profile {
                user_id: UserId::new(&id),
                display_name: name.to_owned(),
                avatar_url: Some(text_of(m, "avatar").to_owned()).filter(|a| !a.is_empty()),
            });
        }
        users.push(UserId::new(id));
    }
    (users, profiles)
}

/// The model events of a group control (`act`, `data`) of group `conv`, as seen by `me`.
///
/// The shapes are zca-js' `GroupEvent` (`TGroupEventBase`, `TGroupEventJoinRequest`) and PC's
/// handlers (`docs/re/group-admin.md` §6). `change_owner` and `disperse` are not in either:
/// their names and shapes are **I**.
#[allow(clippy::too_many_lines)] // one arm per act
pub fn events(act: &str, data: &Value, conv: &ConvId, me: &str) -> Vec<AdminEvent> {
    let conv = conv.clone();
    let (users, profiles) = members_of(data);
    let mine = users.iter().any(|u| u.as_str() == me);
    match act {
        "join" => vec![AdminEvent::MembersJoined {
            conv,
            users,
            profiles,
        }],
        "leave" if mine && users.len() == 1 => vec![AdminEvent::Left { conv }],
        "leave" => vec![AdminEvent::MembersRemoved {
            conv,
            users,
            blocked: false,
        }],
        "remove_member" | "block_member" => vec![AdminEvent::MembersRemoved {
            conv,
            users,
            blocked: act == "block_member",
        }],
        "unblock_member" => vec![AdminEvent::Unblocked { conv, users }],
        "add_admin" | "remove_admin" => vec![AdminEvent::RoleChanged {
            conv,
            users,
            deputy: act == "add_admin",
        }],
        "update" => {
            let mut out = Vec::new();
            let name = text_of(data, "groupName");
            if !name.is_empty() {
                out.push(AdminEvent::Renamed {
                    conv: conv.clone(),
                    name: name.to_owned(),
                });
            }
            let owner = text_of(data, "creatorId");
            if !owner.is_empty() {
                out.push(AdminEvent::OwnerChanged {
                    conv,
                    owner: UserId::new(owner),
                });
            }
            out
        }
        "update_avatar" => {
            let url = [text_of(data, "avt"), text_of(data, "fullAvt")]
                .into_iter()
                .find(|u| !u.is_empty())
                .map(str::to_owned);
            vec![AdminEvent::AvatarChanged { conv, url }]
        }
        "update_setting" => data
            .get("groupSetting")
            .filter(|s| s.is_object())
            .and_then(|s| from_value_lenient::<GroupSetting>(s.clone()).ok())
            .map(|s| AdminEvent::SettingsChanged {
                conv,
                settings: from_api_setting(&s),
            })
            .into_iter()
            .collect(),
        "new_link" => {
            let info = data.get("info").cloned().unwrap_or(Value::Null);
            let url = Some(text_of(&info, "group_link").to_owned()).filter(|l| !l.is_empty());
            let expires = info
                .get("link_expired_time")
                .and_then(Value::as_i64)
                .filter(|e| *e > 0)
                .map(Timestamp);
            vec![AdminEvent::LinkChanged {
                conv,
                link: GroupLink {
                    enabled: url.is_some(),
                    url,
                    expires,
                },
            }]
        }
        "join_request" => {
            let requests: Vec<JoinRequest> = data
                .get("uids")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|u| {
                    u.as_str()
                        .map(str::to_owned)
                        .or_else(|| Some(u.to_string()))
                })
                .map(|u| JoinRequest {
                    user: UserId::new(u),
                    name: String::new(),
                    avatar_url: None,
                })
                .collect();
            vec![AdminEvent::JoinRequested { conv, requests }]
        }
        "join_accept" | "join_reject" => vec![AdminEvent::RequestsReviewed {
            conv,
            users,
            approve: act == "join_accept",
        }],
        "change_owner" => users
            .into_iter()
            .next()
            .or_else(|| {
                Some(text_of(data, "newAdminId"))
                    .filter(|s| !s.is_empty())
                    .map(UserId::new)
            })
            .map(|owner| AdminEvent::OwnerChanged { conv, owner })
            .into_iter()
            .collect(),
        "disperse" => vec![AdminEvent::Disbanded { conv }],
        _ => Vec::new(),
    }
}

/// The system line of an act the chat log has no line for (`group_event_text` covers the rest).
pub(super) fn notice<T: Transport + 'static>(
    live: &Live<T>,
    act: &str,
    data: &Value,
) -> Option<String> {
    let names = live.names();
    let name = |uid: &str| {
        if uid == live.uid {
            phrase("gadmin.you", &[])
        } else {
            names
                .user(uid)
                .filter(|n| !n.is_empty())
                .map_or_else(|| phrase("gadmin.someone", &[]), str::to_owned)
        }
    };
    let actor = name(&zalo_client::content::group_event_actor(data));
    let (users, _) = members_of(data);
    let list = users
        .iter()
        .map(|u| name(u.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    Some(match act {
        "change_owner" => {
            let new = users
                .first()
                .map_or_else(|| name(text_of(data, "newAdminId")), |u| name(u.as_str()));
            phrase("gadmin.line_owner", &[("actor", &actor), ("name", &new)])
        }
        "disperse" => phrase("gadmin.line_disband", &[]),
        "join_accept" => phrase("gadmin.line_accept", &[("actor", &actor), ("names", &list)]),
        "join_reject" => phrase("gadmin.line_reject", &[("actor", &actor), ("names", &list)]),
        "unblock_member" => phrase(
            "gadmin.line_unblock",
            &[("actor", &actor), ("names", &list)],
        ),
        _ => return None,
    })
}
