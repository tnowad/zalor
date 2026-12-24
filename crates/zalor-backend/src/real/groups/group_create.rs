//! New groups (docs/re/group-create.md): [`zalor_model::Command::CreateGroup`] (`group/create/v2`, then the
//! photo with `group/upavatar`), and groups the account was added to (the `join` group
//! control): both put the group in the chat list at once, from what is known, then refresh it
//! with `getmg-v2`.

use std::sync::Arc;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::GetGroupInfo;
use zalo_client::api::group_create::{
    CreateGroup, CreateGroupResp, MEMBER_FROM_PHONE, UploadGroupAvatar,
};
use zalo_client::compose::{ChatRow, empty_row};
use zalor_model::group_invite::InviteEvent;
use zalor_model::{ClientEvent, IncomingMessage, MessageBody, MsgId, NewGroup, Reactions, UserId};

use zalo_realtime::ThreadKind;

use super::map;
use super::{Live, photo};

/// Photos are cut down to this side before upload (the server keeps 160 px).
const AVATAR_SIDE: u32 = 640;
const AVATAR_MAX_BYTES: u64 = 1 << 20;

pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, group: NewGroup) {
    tokio::spawn(create(live, group));
}

/// A chat-list row for group `id`.
fn row(id: &str, name: &str, members: usize, avatar: &str) -> ChatRow {
    let mut r = empty_row(true, id, name);
    r.members = i64::try_from(members).ok();
    avatar.clone_into(&mut r.avatar);
    r
}

pub(in crate::real) fn notice<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    key: &str,
    sender: &str,
    text: String,
) {
    live.emit(ClientEvent::MessageReceived {
        conv: map::conv_id(ThreadKind::Group, group),
        message: IncomingMessage {
            server_id: MsgId::new(format!("ev:{key}")),
            local_id: None,
            sender: UserId::new(sender),
            ts: map::now(),
            body: MessageBody::Notice(text),
            reactions: Reactions::default(),
        },
    });
}

async fn create<T: Transport + 'static>(live: Arc<Live<T>>, group: NewGroup) {
    let names: Vec<&str> = group.member_names.iter().map(String::as_str).collect();
    let members: Vec<String> = group
        .members
        .iter()
        .map(|u| u.as_str().to_owned())
        .collect();
    let mut call = CreateGroup::new(&group.name, members, &names);
    for (member, kind) in call.members.iter().zip(&mut call.member_types) {
        if live.found_by_phone(member) {
            *kind = MEMBER_FROM_PHONE;
        }
    }
    let resp: CreateGroupResp = match live.api.call_api(&call, &live.codec).await {
        Ok(r) => r,
        Err(e) => {
            live.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.group_create", &[("e", &e.to_string())]),
            });
            return;
        }
    };
    let id = resp.group_id.clone();
    if id.is_empty() {
        live.emit(ClientEvent::Error {
            message: zalor_ui::i18n::t("err.group_no_id").to_owned(),
        });
        return;
    }
    live.names().insert_group(&id, &call.name);
    let added = if resp.success_members.is_empty() {
        call.members.len()
    } else {
        resp.success_members.len()
    };
    live.emit(ClientEvent::GroupCreated {
        conversation: map::conversation(&row(&id, &call.name, added + 1, "")),
        open: true,
    });
    if resp.exist_group {
        notice(
            &live,
            &id,
            &format!("exists:{id}"),
            &live.uid,
            zalor_ui::i18n::t("err.group_exists").to_owned(),
        );
    } else {
        notice(
            &live,
            &id,
            &format!("create:{id}"),
            &live.uid,
            zalor_ui::system_line::phrase(
                "event.created",
                &[("actor", &zalor_ui::system_line::phrase("event.you", &[]))],
            ),
        );
    }
    let failed: usize = resp
        .error_data
        .values()
        .filter_map(Value::as_array)
        .map(Vec::len)
        .sum();
    let refused = super::group_invite::refusals(&resp.error_data);
    if !refused.is_empty() {
        live.emit(ClientEvent::Invite(InviteEvent::Refused {
            conv: map::conv_id(ThreadKind::Group, &id),
            refused,
        }));
    }
    if failed > 0 {
        notice(
            &live,
            &id,
            &format!("create-errors:{id}"),
            &live.uid,
            format!("{failed} of the people you picked could not be added"),
        );
    }
    if let Some(bytes) = group.avatar
        && let Err(e) = upload_avatar(&live, &id, &bytes).await
    {
        live.emit(ClientEvent::Error {
            message: zalor_ui::i18n::tf("err.group_photo", &[("e", &e.clone())]),
        });
    }
    refresh(&live, &id, false).await;
}

pub(in crate::real) async fn upload_avatar<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let bytes = bytes.to_vec();
    // The picture can be a very large one: not on the backend's own thread.
    let (img, jpeg) = tokio::task::spawn_blocking(move || {
        let img = zalor_ui::picture::decode_own(&bytes).map_err(|e| e.to_string())?;
        let img = photo::fit(img, AVATAR_SIDE);
        let jpeg = photo::encode_jpeg_under(&img, AVATAR_MAX_BYTES)?;
        Ok::<_, String>((img, jpeg))
    })
    .await
    .map_err(|e| e.to_string())??;
    let up = UploadGroupAvatar {
        group_id: group.to_owned(),
        self_uid: live.uid.clone(),
        width: img.width(),
        height: img.height(),
        jpeg,
    };
    live.api
        .call(&up.request(live.api.info()), &live.codec)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Fetches group `id` (`getmg-v2`) and updates its row: name, photo, member count.
pub(in crate::real) async fn refresh<T: Transport + 'static>(live: &Live<T>, id: &str, open: bool) {
    let info = match live
        .api
        .call_api(&GetGroupInfo::all([id]), &live.codec)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            log::debug!("group info after create/join: {e}");
            return;
        }
    };
    let Some(g) = info.grid_info_map.get(id) else {
        return;
    };
    let members = usize::try_from(g.total_member).unwrap_or(0);
    live.names().insert_group(id, &g.name);
    live.emit(ClientEvent::GroupCreated {
        conversation: map::conversation(&row(id, &g.name, members, &g.avt)),
        open,
    });
}

/// The `join` group control (`act_type` `group`): when it adds the account (or the account
/// created the group), the group joins the chat list from the event's own data. Returns the
/// group when the event was about the account joining: the caller then calls
/// [`refresh_later`] once the event's own effects (member joins, the system line) are emitted,
/// so the server's member count lands after them and is not counted twice.
pub(in crate::real) fn joined<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    data: &Value,
) -> Option<String> {
    let group = zalo_client::content::group_event_group(data)?;
    let me = live.uid.as_str();
    let ids: Vec<String> = data
        .get("updateMembers")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(member_id).collect())
        .unwrap_or_default();
    let creator = data.get("creatorId").and_then(id_of).unwrap_or_default();
    if !(ids.iter().any(|i| i == me) || creator == me) {
        return None;
    }
    let name = data
        .get("groupName")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let total = data
        .get("totalMembers")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(ids.len());
    let known = live.names().group(&group).is_some();
    if !name.is_empty() {
        live.names().insert_group(&group, name);
    }
    if !known {
        let shown = if name.is_empty() {
            group.as_str()
        } else {
            name
        };
        live.emit(ClientEvent::GroupCreated {
            conversation: map::conversation(&row(&group, shown, total, "")),
            open: false,
        });
    }
    Some(group)
}

/// Reads the group joined in [`joined`] and updates its row, in the background.
pub(in crate::real) fn refresh_later<T: Transport + 'static>(live: &Arc<Live<T>>, group: String) {
    let live = live.clone();
    tokio::spawn(async move { refresh(&live, &group, false).await });
}

fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn member_id(m: &Value) -> Option<String> {
    m.get("id").and_then(id_of).or_else(|| id_of(m))
}
