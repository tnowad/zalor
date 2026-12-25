//! Group administration for [`super::RealBackend`] (`docs/re/group-admin.md`):
//! [`zalor_model::AdminCommand`]s as Zalo calls, and the group controls other admins cause
//! (`act_type` `group`) as [`zalor_model::AdminEvent`]s.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `getmg-v2` + `link/detail` + `pending-mems/list` + `blockedmems/list` |
//! | `Rename`, `SetDescription` | `{group}/api/group/updateinfo` |
//! | `SetAvatar` | `{file}/api/group/upavatar`, then `getmg-v2` for the new picture |
//! | `SetDeputy` | `admins/add`, `admins/remove` |
//! | `TransferOwner` | `change-owner` |
//! | `Remove` | `kickout` |
//! | `Block`, `Unblock` | `blockedmems/add` (then `kickout`), `blockedmems/remove` |
//! | `UpdateSettings` | `setting/update` |
//! | `Review` | `pending-mems/review` |
//! | `EnableLink`, `DisableLink` | `link/new`, `link/disable` |
//! | `PreviewLink`, `JoinLink` | `link/ginfo`, `link/join` |
//! | `Leave`, `Disband` | `leave`, `disperse` |
//!
//! Nothing here was run against a real group (`docs/re/group-admin.md` §7 lists the checks).

mod events;
pub(in crate::real) use events::*;
use std::sync::Arc;

use serde_json::Value;
use zalo_client::api::group_admin::{
    self as api, AddDeputies, AnalyzeGroup, BlockMembers, ChangeGroupOwner, DisableGroupLink,
    DisperseGroup, GetGroupLink, GetLinkGroupInfo, JoinGroupLink, KickMembers, LeaveGroup,
    LinkDetail, ListBlockedMembers, ListPendingMembers, NewGroupLink, RemoveDeputies,
    ReviewPendingMembers, UnblockMembers, UpdateGroupInfo, UpdateGroupSettings,
};
use zalo_client::api::group_create::{clean_name, name_is_valid};
use zalo_client::api::{GetGroupInfo, GroupInfo, GroupSetting, IntOrStr, from_value_lenient};
use zalo_client::{Error, Transport};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::group_admin::{
    AdminFailure, AdminWhat, BlockedMember, GroupLink, GroupSettings, JoinOutcome, JoinRequest,
    LinkPreview, NOT_ALLOWED,
};
use zalor_model::group_stats::DayStats;
use zalor_model::{AdminCommand, AdminEvent, ClientEvent, ConvId, Profile, Timestamp, UserId};
use zalor_ui::i18n::t;

use super::{Live, group_create, map};

/// `act`s of `act_type` `group` that this module turns into events.
const ACTS: &[&str] = &[
    "join",
    "leave",
    "remove_member",
    "block_member",
    "unblock_member",
    "add_admin",
    "remove_admin",
    "update",
    "update_avatar",
    "update_setting",
    "new_link",
    "join_request",
    "join_accept",
    "join_reject",
    "change_owner",
    "disperse",
];

/// Starts the task for an admin command.
pub fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: AdminCommand) {
    tokio::spawn(run(live, command));
}

/// The answer to an admin command while signed out.
pub fn signed_out(command: &AdminCommand) -> ClientEvent {
    failure(
        command.conv(),
        command.what(),
        zalor_ui::i18n::t("err.signed_out").to_owned(),
    )
}

fn failure(conv: Option<&ConvId>, what: AdminWhat, reason: String) -> ClientEvent {
    ClientEvent::GroupAdmin(AdminEvent::Failed(AdminFailure {
        conv: conv.cloned(),
        what,
        reason,
    }))
}

/// Why a command failed, as the reason the UI shows: [`NOT_ALLOWED`] for error 166.
struct Failure(String);

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self(match e.api_code().map(zalo_client::ApiCode::code) {
            Some(api::ERR_NOT_ALLOWED) => NOT_ALLOWED.to_owned(),
            _ => e.to_string(),
        })
    }
}

fn group_of(conv: &ConvId) -> Option<String> {
    match map::parse_conv(conv) {
        Some((ThreadKind::Group, id)) => Some(id.to_owned()),
        _ => None,
    }
}

fn ids(users: &[UserId]) -> Vec<String> {
    users.iter().map(|u| u.as_str().to_owned()).collect()
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: AdminCommand) {
    let what = command.what();
    let conv = command.conv().cloned();
    let result = match command {
        AdminCommand::PreviewLink { link } => preview(&live, &link).await,
        AdminCommand::JoinLink { link } => join(&live, &link).await,
        other => {
            let Some(group) = conv.as_ref().and_then(group_of) else {
                live.emit(failure(conv.as_ref(), what, "not a group".into()));
                return;
            };
            let conv = conv.clone().unwrap_or_else(|| ConvId::new(""));
            group_command(&live, &conv, &group, other).await
        }
    };
    if let Err(e) = result {
        log::warn!("group admin {what:?}: {}", e.0);
        live.emit(failure(conv.as_ref(), what, e.0));
    }
}

#[allow(clippy::too_many_lines)] // one arm per command
async fn group_command<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    group: &str,
    command: AdminCommand,
) -> Result<(), Failure> {
    let (api_, codec) = (&live.api, &live.codec);
    let grid = group.to_owned();
    let event = match command {
        AdminCommand::Load { .. } => return load(live, conv, group).await,
        AdminCommand::Analyze { .. } => {
            let answer = api_.call_api(&AnalyzeGroup { grid }, codec).await?;
            let days = api::analyze_days(&answer)
                .ok_or_else(|| Failure("no statistics in the answer".into()))?;
            let count = |v: &IntOrStr| v.as_i64().and_then(|n| u64::try_from(n).ok()).unwrap_or(0);
            AdminEvent::Analyzed {
                conv: conv.clone(),
                days: days
                    .iter()
                    .map(|d| DayStats {
                        time: d.time.as_i64().unwrap_or(0),
                        text: count(&d.txtmsg),
                        photo: count(&d.photomsg),
                        sticker: count(&d.stickermsg),
                        file: count(&d.filemsg),
                        total: count(&d.totalmsg),
                        active_users: count(&d.useractive),
                        new_users: count(&d.usernew),
                        left_users: count(&d.userleft),
                    })
                    .collect(),
            }
        }
        AdminCommand::Rename { name, .. } => {
            let name = clean_name(&name);
            if !name_is_valid(&name) {
                return Err(Failure(t("gadmin.err_name").to_owned()));
            }
            api_.call_api(
                &UpdateGroupInfo {
                    grid,
                    name: name.clone(),
                    description: None,
                },
                codec,
            )
            .await?;
            live.names().insert_group(group, &name);
            AdminEvent::Renamed {
                conv: conv.clone(),
                name,
            }
        }
        AdminCommand::SetDescription { description, .. } => {
            // `updateinfo` carries the name too: send the current one.
            let info = fetch_info(live, group).await?;
            api_.call_api(
                &UpdateGroupInfo {
                    grid,
                    name: info.name,
                    description: Some(description.clone()),
                },
                codec,
            )
            .await?;
            AdminEvent::DescriptionChanged {
                conv: conv.clone(),
                description,
            }
        }
        AdminCommand::SetAvatar { image, .. } => {
            group_create::upload_avatar(live, group, &image)
                .await
                .map_err(Failure)?;
            let info = fetch_info(live, group).await?;
            AdminEvent::AvatarChanged {
                conv: conv.clone(),
                url: Some(info.avt).filter(|a| !a.is_empty()),
            }
        }
        AdminCommand::SetDeputy { user, deputy, .. } => {
            let members = vec![user.as_str().to_owned()];
            if deputy {
                api_.call_api(&AddDeputies { grid, members }, codec).await?;
            } else {
                api_.call_api(&RemoveDeputies { grid, members }, codec)
                    .await?;
            }
            AdminEvent::RoleChanged {
                conv: conv.clone(),
                users: vec![user],
                deputy,
            }
        }
        AdminCommand::TransferOwner { user, .. } => {
            api_.call_api(
                &ChangeGroupOwner {
                    grid,
                    new_owner: user.as_str().to_owned(),
                },
                codec,
            )
            .await?;
            AdminEvent::OwnerChanged {
                conv: conv.clone(),
                owner: user,
            }
        }
        AdminCommand::Remove { users, .. } => {
            let done = kick(live, group, &users).await?;
            AdminEvent::MembersRemoved {
                conv: conv.clone(),
                users: done,
                blocked: false,
            }
        }
        AdminCommand::Block { users, .. } => {
            api_.call_api(
                &BlockMembers {
                    grid,
                    members: ids(&users),
                },
                codec,
            )
            .await?;
            // Blocking bars them from rejoining; whether it also removes them is not known
            // (docs/re/group-admin.md §3), so remove them too and ignore "not a member".
            if let Err(e) = kick(live, group, &users).await {
                log::debug!("kick after block: {}", e.0);
            }
            AdminEvent::MembersRemoved {
                conv: conv.clone(),
                users,
                blocked: true,
            }
        }
        AdminCommand::Unblock { users, .. } => {
            api_.call_api(
                &UnblockMembers {
                    grid,
                    members: ids(&users),
                },
                codec,
            )
            .await?;
            AdminEvent::Unblocked {
                conv: conv.clone(),
                users,
            }
        }
        AdminCommand::UpdateSettings { settings, .. } => {
            api_.call_api(
                &UpdateGroupSettings {
                    grid,
                    settings: wire(&settings),
                },
                codec,
            )
            .await?;
            AdminEvent::SettingsChanged {
                conv: conv.clone(),
                settings,
            }
        }
        AdminCommand::Review { users, approve, .. } => {
            let answer = api_
                .call_api(
                    &ReviewPendingMembers {
                        grid,
                        members: ids(&users),
                        approve,
                    },
                    codec,
                )
                .await?;
            // `{<uid>: status}`: 0 done, 170 not pending any more, 178 already a member.
            let done: Vec<UserId> = users
                .into_iter()
                .filter(|u| {
                    answer
                        .get(u.as_str())
                        .and_then(Value::as_i64)
                        .is_none_or(|s| matches!(s, 0 | 170 | 178))
                })
                .collect();
            AdminEvent::RequestsReviewed {
                conv: conv.clone(),
                users: done,
                approve,
            }
        }
        AdminCommand::EnableLink { .. } => {
            let detail = api_.call_api(&NewGroupLink { grid }, codec).await?;
            AdminEvent::LinkChanged {
                conv: conv.clone(),
                link: link_of(&detail, true),
            }
        }
        AdminCommand::DisableLink { .. } => {
            api_.call_api(&DisableGroupLink { grid }, codec).await?;
            AdminEvent::LinkChanged {
                conv: conv.clone(),
                link: GroupLink::default(),
            }
        }
        AdminCommand::Leave { silent, .. } => {
            api_.call_api(&LeaveGroup { grid, silent }, codec).await?;
            AdminEvent::Left { conv: conv.clone() }
        }
        AdminCommand::HandOverAndLeave { user, silent, .. } => {
            let call = ChangeGroupOwner {
                grid: grid.clone(),
                new_owner: user.as_str().to_owned(),
            };
            api_.call_api(&call, codec).await?;
            live.emit(ClientEvent::GroupAdmin(AdminEvent::OwnerChanged {
                conv: conv.clone(),
                owner: user,
            }));
            api_.call_api(&LeaveGroup { grid, silent }, codec).await?;
            AdminEvent::Left { conv: conv.clone() }
        }
        AdminCommand::Disband { .. } => {
            api_.call_api(&DisperseGroup { grid }, codec).await?;
            AdminEvent::Left { conv: conv.clone() }
        }
        AdminCommand::PreviewLink { .. } | AdminCommand::JoinLink { .. } => return Ok(()),
    };
    super::e2ee::group::on_admin_event(live, &event);
    live.emit(ClientEvent::GroupAdmin(event));
    Ok(())
}

/// Removes `users`; those the server refused stay out of the answer.
async fn kick<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    users: &[UserId],
) -> Result<Vec<UserId>, Failure> {
    let answer = live
        .api
        .call_api(
            &KickMembers {
                grid: group.to_owned(),
                members: ids(users),
            },
            &live.codec,
        )
        .await?;
    let refused: Vec<&str> = answer
        .error_members
        .iter()
        .map(zalo_client::api::NumStr::as_str)
        .collect();
    Ok(users
        .iter()
        .filter(|u| !refused.contains(&u.as_str()))
        .cloned()
        .collect())
}

async fn fetch_info<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
) -> Result<GroupInfo, Failure> {
    let resp = live
        .api
        .call_api(&GetGroupInfo::all([group]), &live.codec)
        .await?;
    resp.grid_info_map
        .get(group)
        .cloned()
        .ok_or_else(|| Failure("the group is not in getmg-v2's answer".into()))
}

/// Settings, description, link, join requests and blocked people.
async fn load<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    group: &str,
) -> Result<(), Failure> {
    let info = fetch_info(live, group).await?;
    let settings = info
        .setting
        .as_ref()
        .map(from_api_setting)
        .unwrap_or_default();
    // The link, requests and blocked list are the admins' business: for a member they answer
    // error 166, which only means "nothing to show".
    let link = live
        .api
        .call_api(
            &GetGroupLink {
                grid: group.to_owned(),
            },
            &live.codec,
        )
        .await
        .map_err(|e| log::debug!("group link: {e}"))
        .ok()
        .map(|d| link_of(&d, d.enabled == 1));
    let mut profiles = Vec::new();
    let pending = match live
        .api
        .call_api(
            &ListPendingMembers {
                grid: group.to_owned(),
            },
            &live.codec,
        )
        .await
    {
        Ok(list) => list
            .users
            .into_iter()
            .map(|u| {
                let avatar_url = Some(u.avatar).filter(|a| !a.is_empty());
                profiles.push(Profile {
                    user_id: UserId::new(u.uid.as_str()),
                    display_name: u.dpn.clone(),
                    avatar_url: avatar_url.clone(),
                });
                JoinRequest {
                    user: UserId::new(u.uid.as_str()),
                    name: u.dpn,
                    avatar_url,
                }
            })
            .collect(),
        Err(e) => {
            log::debug!("pending members: {e}");
            Vec::new()
        }
    };
    let blocked = match live
        .api
        .call_api(&ListBlockedMembers::first(group), &live.codec)
        .await
    {
        Ok(list) => list
            .blocked_members
            .into_iter()
            .map(|b| {
                let name = if b.d_name.is_empty() {
                    b.zalo_name
                } else {
                    b.d_name
                };
                let avatar_url = Some(b.avatar).filter(|a| !a.is_empty());
                profiles.push(Profile {
                    user_id: UserId::new(b.id.as_str()),
                    display_name: name.clone(),
                    avatar_url: avatar_url.clone(),
                });
                BlockedMember {
                    user: UserId::new(b.id.as_str()),
                    name,
                    avatar_url,
                }
            })
            .collect(),
        Err(e) => {
            log::debug!("blocked members: {e}");
            Vec::new()
        }
    };
    profiles.retain(|p| !p.display_name.is_empty());
    live.emit(ClientEvent::GroupAdmin(AdminEvent::Loaded {
        conv: conv.clone(),
        description: info.desc,
        settings,
        link,
        pending,
        blocked,
        profiles,
    }));
    Ok(())
}

async fn preview<T: Transport + 'static>(live: &Live<T>, text: &str) -> Result<(), Failure> {
    let link = zalor_model::group_admin::parse_group_link(text)
        .ok_or_else(|| Failure(t("gadmin.err_link").to_owned()))?;
    let info = live
        .api
        .call_api(&GetLinkGroupInfo { link: link.clone() }, &live.codec)
        .await?;
    live.outbox.knows_link(&link, info.group_id.as_str());
    live.emit(ClientEvent::GroupAdmin(AdminEvent::LinkPreviewed(
        LinkPreview {
            link,
            name: info.name,
            description: info.desc,
            members: u32::try_from(info.total_member).unwrap_or(0),
            avatar_url: Some(info.avt).filter(|a| !a.is_empty()),
        },
    )));
    Ok(())
}

async fn join<T: Transport + 'static>(live: &Arc<Live<T>>, text: &str) -> Result<(), Failure> {
    let link = zalor_model::group_admin::parse_group_link(text)
        .ok_or_else(|| Failure(t("gadmin.err_link").to_owned()))?;
    let outcome = match live
        .api
        .call_api(&JoinGroupLink { link: link.clone() }, &live.codec)
        .await
    {
        Ok(_) => JoinOutcome::Joined,
        Err(e) => match e.api_code().map(zalo_client::ApiCode::code) {
            Some(api::ERR_NEEDS_APPROVAL) => JoinOutcome::Waiting,
            Some(api::ERR_NOT_ALLOWED | api::ERR_BLOCKED) => JoinOutcome::Blocked,
            _ => return Err(e.into()),
        },
    };
    if outcome == JoinOutcome::Joined && live.outbox.joined(&link) {
        super::group_cache::check_versions(live).await;
    }
    live.emit(ClientEvent::GroupAdmin(AdminEvent::Joined {
        link,
        outcome,
    }));
    Ok(())
}

// ---- mapping ------------------------------------------------------------------------------------

fn wire(s: &GroupSettings) -> api::SettingsWire {
    api::SettingsWire {
        block_name: s.block_name,
        sign_admin_msg: s.sign_admin_msg,
        set_topic_only: s.set_topic_only,
        enable_msg_history: s.enable_msg_history,
        join_appr: s.join_appr,
        lock_create_post: s.lock_create_post,
        lock_create_poll: s.lock_create_poll,
        lock_send_msg: s.lock_send_msg,
        lock_view_member: s.lock_view_member,
    }
}

pub(in crate::real) fn from_api_setting(s: &GroupSetting) -> GroupSettings {
    let w = api::SettingsWire::from_setting(s);
    GroupSettings {
        block_name: w.block_name,
        sign_admin_msg: w.sign_admin_msg,
        set_topic_only: w.set_topic_only,
        enable_msg_history: w.enable_msg_history,
        join_appr: w.join_appr,
        lock_create_post: w.lock_create_post,
        lock_create_poll: w.lock_create_poll,
        lock_send_msg: w.lock_send_msg,
        lock_view_member: w.lock_view_member,
    }
}

/// The model's link from an answer: `enabled` only when the server says so and gave a link.
fn link_of(d: &LinkDetail, enabled: bool) -> GroupLink {
    let url = d.link.clone().filter(|l| !l.is_empty());
    let expires = d.expiration_date.as_i64().filter(|e| *e > 0).map(Timestamp);
    GroupLink {
        enabled: enabled && url.is_some(),
        url,
        expires,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn conv() -> ConvId {
        ConvId::new("g:9")
    }

    #[allow(clippy::needless_pass_by_value)] // the fixtures are built in place
    fn run(act: &str, data: Value) -> Vec<AdminEvent> {
        events(act, &data, &conv(), "me")
    }

    fn data() -> Value {
        json!({
            "groupId": "9", "sourceId": "o", "creatorId": "o", "groupName": "Team",
            "updateMembers": [{"id": "7", "dName": "Bảo", "avatar": "https://a/7"}],
        })
    }

    #[test]
    fn role_changes() {
        assert_eq!(
            run("add_admin", data()),
            [AdminEvent::RoleChanged {
                conv: conv(),
                users: vec![UserId::new("7")],
                deputy: true
            }]
        );
        let [AdminEvent::RoleChanged { deputy, .. }] = &run("remove_admin", data())[..] else {
            panic!()
        };
        assert!(!deputy);
    }

    #[test]
    fn removal_block_and_leave() {
        let [AdminEvent::MembersRemoved { blocked, users, .. }] = &run("block_member", data())[..]
        else {
            panic!()
        };
        assert!(blocked);
        assert_eq!(users, &[UserId::new("7")]);
        let [AdminEvent::MembersRemoved { blocked, .. }] = &run("remove_member", data())[..] else {
            panic!()
        };
        assert!(!blocked);
        // Somebody else leaving shrinks the roster; the account leaving elsewhere ends the chat.
        assert!(matches!(
            &run("leave", data())[..],
            [AdminEvent::MembersRemoved { .. }]
        ));
        let mine = json!({"groupId": "9", "updateMembers": [{"id": "me", "dName": "Tôi"}]});
        assert_eq!(run("leave", mine), [AdminEvent::Left { conv: conv() }]);
    }

    #[test]
    fn a_join_brings_profiles() {
        let [
            AdminEvent::MembersJoined {
                users, profiles, ..
            },
        ] = &run("join", data())[..]
        else {
            panic!()
        };
        assert_eq!(users.len(), 1);
        assert_eq!(profiles[0].display_name, "Bảo");
        assert_eq!(profiles[0].avatar_url.as_deref(), Some("https://a/7"));
    }

    #[test]
    fn settings_from_the_control() {
        let d = json!({"groupId": "9", "groupSetting": {
            "blockName": 1, "signAdminMsg": 0, "setTopicOnly": 1, "enableMsgHistory": 1,
            "joinAppr": 1, "lockCreatePost": 0, "lockCreatePoll": 1, "lockSendMsg": 0,
            "lockViewMember": 0
        }});
        let [AdminEvent::SettingsChanged { settings, .. }] = &run("update_setting", d)[..] else {
            panic!()
        };
        assert!(settings.block_name && settings.set_topic_only && settings.join_appr);
        assert!(settings.enable_msg_history && settings.lock_create_poll);
        assert!(!settings.lock_send_msg && !settings.sign_admin_msg);
        // Without the setting object there is nothing to apply.
        assert!(run("update_setting", json!({"groupId": "9"})).is_empty());
    }

    #[test]
    fn link_changes() {
        let d = json!({"groupId": "9", "info": {"group_link": "https://zalo.me/g/n", "link_expired_time": 0}});
        let [AdminEvent::LinkChanged { link, .. }] = &run("new_link", d)[..] else {
            panic!()
        };
        assert!(link.enabled);
        assert_eq!(link.url.as_deref(), Some("https://zalo.me/g/n"));
        assert!(link.expires.is_none());
        let [AdminEvent::LinkChanged { link, .. }] = &run("new_link", json!({"groupId": "9"}))[..]
        else {
            panic!()
        };
        assert!(!link.enabled && link.url.is_none());
    }

    #[test]
    fn join_requests_and_reviews() {
        let d = json!({"groupId": "9", "uids": ["11", 12], "totalPending": 2});
        let [AdminEvent::JoinRequested { requests, .. }] = &run("join_request", d)[..] else {
            panic!()
        };
        let users: Vec<&str> = requests.iter().map(|r| r.user.as_str()).collect();
        assert_eq!(users, ["11", "12"]);
        let [AdminEvent::RequestsReviewed { approve, .. }] = &run("join_accept", data())[..] else {
            panic!()
        };
        assert!(approve);
        let [AdminEvent::RequestsReviewed { approve, .. }] = &run("join_reject", data())[..] else {
            panic!()
        };
        assert!(!approve);
    }

    #[test]
    fn renames_owner_changes_avatar_and_disband() {
        let events = run("update", data());
        assert!(matches!(&events[0], AdminEvent::Renamed { name, .. } if name == "Team"));
        assert!(
            matches!(&events[1], AdminEvent::OwnerChanged { owner, .. } if owner.as_str() == "o")
        );
        let d = json!({"groupId": "9", "fullAvt": "https://cdn/full", "avt": "https://cdn/s"});
        assert_eq!(
            run("update_avatar", d),
            [AdminEvent::AvatarChanged {
                conv: conv(),
                url: Some("https://cdn/s".into())
            }]
        );
        assert_eq!(
            run("disperse", json!({"groupId": "9"})),
            [AdminEvent::Disbanded { conv: conv() }]
        );
        let owner = json!({"groupId": "9", "newAdminId": "5"});
        assert!(
            matches!(&run("change_owner", owner)[..], [AdminEvent::OwnerChanged { owner, .. }] if owner.as_str() == "5")
        );
        assert!(run("something_else", data()).is_empty());
    }

    #[test]
    fn the_acts_this_module_reads() {
        let c = |act_type: &str, act: &str| ControlEvent {
            act_type: act_type.into(),
            act: act.into(),
            data: Value::Null,
            action_id: None,
            control_id: None,
            ts: None,
            kind: zalo_realtime::ControlKind::Other,
            raw: Value::Null,
        };
        assert!(handles(&c("group", "add_admin")));
        assert!(handles(&c("group", "disperse")));
        assert!(!handles(&c("group", "new_pin_topic")));
        assert!(!handles(&c("fr", "add_admin")));
    }
}
