//! Contacts on the real client (`docs/re/contacts.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `recommendsv2/list` (requests received), `requested/list` (sent), `blocklistv2` |
//! | `LoadBlocked` | `blocklistv2` |
//! | `FindByPhone` | `friend/profile/get`, then `reqstatus` for the relation |
//! | `SendRequest` | `sendreq` |
//! | `Accept` / `Decline` / `Undo` | `accept` / `reject` / `undo` |
//! | `Block` / `Unblock` | `block` / `unblock` |
//! | `SetFeedBlocked` | `feed/block` (also after `sendreq`/`accept` with the box unticked) |
//! | `LoadDetails` | `getprofiles/v2`, `group/related` and `profile/avatar` |
//!
//! Realtime: the `fr` controls (`req_v2`, `reject`, `undo_req`, `add`, `remove`, `block`,
//! `unblock`) refresh the lists; a `req_v2` from someone else raises a request notice.
//! Birthdays come with every friend list ([`birthdays`]).

use std::sync::Arc;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::contact_tab::{
    DeleteGroupInvites, JoinFromInvites, ListGroupInvites, ReadContactTab, ReadRequests,
};
use zalo_client::api::contacts::{
    AcceptFriend, BlockFeed, BlockOa, BlockUser, DismissRecommendation, FindByUsername, FindUser,
    FoundUser, GetQrCodes, GetRequestStatus, ListBlocked, ListOnlineFriends, ListRecommendations,
    ListSentRequests, RejectFriend, RelatedGroups, RemoveFriend, SendFriendRequest, UnblockOa,
    UnblockUser, UndoFriendRequest, normalize_phone,
};
use zalo_client::api::profile_media::GetFullAvatar;
use zalo_client::api::{GetFriends, GroupInfo, Profile as ApiProfile};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    Birthday, BlockedUser, ClientEvent, ContactsCommand, ContactsEvent, ConvId, Details,
    FriendRequest, Gender, GroupInvitation, OfficialInfo, PersonCard, Relation, RequestSource,
    Resolution, Suggestion, Timestamp, UserId,
};

use super::{Live, map};

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

fn seconds(t: i64) -> Option<Timestamp> {
    (t > 0).then(|| Timestamp(t * 1000))
}

/// The friends' birthdays (`sdob`, else `dob`), for [`ContactsEvent::BirthdaysLoaded`].
pub(super) fn birthdays(friends: &[ApiProfile]) -> Vec<(UserId, Birthday)> {
    friends
        .iter()
        .filter_map(|p| {
            let b = Birthday::parse(&p.sdob, p.dob.as_i64().unwrap_or(0))?;
            Some((UserId::new(p.user_id.as_str()), b))
        })
        .collect()
}

/// The friends that are business accounts (a business package or an enterprise account).
pub(super) fn business(friends: &[ApiProfile]) -> Vec<UserId> {
    friends
        .iter()
        .filter(|p| {
            p.is_enterprise_account == 1 || p.biz_pkg.as_ref().is_some_and(|b| b.pkg_id > 0)
        })
        .map(|p| UserId::new(p.user_id.as_str()))
        .collect()
}

/// The groups `me` created.
pub(super) fn owned_groups(
    groups: &std::collections::BTreeMap<String, GroupInfo>,
    me: &str,
) -> Vec<ConvId> {
    groups
        .iter()
        .filter(|(_, g)| g.creator_id.as_str() == me)
        .map(|(id, _)| map::conv_id(ThreadKind::Group, id))
        .collect()
}

/// A profile's cover, unless it is Zalo's default picture.
pub(super) fn cover(url: &str) -> Option<String> {
    non_empty(url).filter(|u| !u.contains("cover.talk.zdn.vn/default"))
}

fn gender(g: i64) -> Option<Gender> {
    match g {
        0 => Some(Gender::Male),
        1 => Some(Gender::Female),
        _ => None,
    }
}

fn card_of_found(f: &FoundUser, typed: &str) -> PersonCard {
    PersonCard {
        user: UserId::new(f.uid.as_str()),
        name: f.name().to_owned(),
        avatar_url: non_empty(&f.avatar),
        phone: non_empty(f.phone_number.as_str()).or_else(|| non_empty(typed)),
        birthday: Birthday::parse(&f.sdob, f.dob.as_i64().unwrap_or(0)),
        gender: gender(f.gender),
        status: f.status.clone(),
    }
}

fn card_of_profile(p: &ApiProfile) -> PersonCard {
    PersonCard {
        user: UserId::new(p.user_id.as_str()),
        name: p.name().to_owned(),
        avatar_url: non_empty(&p.avatar),
        phone: non_empty(p.phone_number.as_str()),
        birthday: Birthday::parse(&p.sdob, p.dob.as_i64().unwrap_or(0)),
        gender: gender(p.gender),
        status: p.status.clone(),
    }
}

/// One `oaInfo` entry: `{label, value}` or a plain string.
fn oa_text(v: &Value) -> String {
    v.get("value")
        .unwrap_or(v)
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The Official Account half of a profile (`type >= 1`), and whether it is blocked.
fn official(p: &ApiProfile) -> Option<OfficialInfo> {
    let info = p.oa_info.as_ref();
    if p.kind < 1 && info.is_none() {
        return None;
    }
    Some(info.map_or_else(OfficialInfo::default, |i| OfficialInfo {
        description: oa_text(&i.description),
        category: oa_text(&i.category),
        website: oa_text(&i.website),
        hotline: oa_text(&i.hotline),
        address: oa_text(&i.address),
        open_time: oa_text(&i.open_time),
    }))
}

/// The group ids in a `group/related` answer. The shape is not known: the ids under the
/// person's key, else under `groups`/`data`, as strings, numbers or objects with an id.
pub(super) fn related_group_ids(v: &Value, uid: &str) -> Vec<String> {
    fn ids(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if !s.is_empty() => out.push(s.clone()),
            Value::Number(n) => out.push(n.to_string()),
            Value::Array(items) => items.iter().for_each(|i| ids(i, out)),
            Value::Object(o) => {
                if let Some(id) = ["groupId", "grid", "id"].iter().find_map(|k| o.get(*k)) {
                    ids(id, out);
                } else if let Some(inner) = ["groups", "grids", "group_ids"]
                    .iter()
                    .find_map(|k| o.get(*k))
                {
                    ids(inner, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(v) = v.get(uid) {
        ids(v, &mut out);
    } else if let Some(inner) = ["groupRelateds", "data", "groups", "related"]
        .iter()
        .find_map(|k| v.get(*k))
    {
        match inner.get(uid) {
            Some(v) => ids(v, &mut out),
            None => ids(inner, &mut out),
        }
    }
    out.sort();
    out.dedup();
    out
}

impl<T: Transport + 'static> Live<T> {
    fn contact(&self, event: ContactsEvent) {
        self.emit(ClientEvent::Contacts(event));
    }

    fn contact_failed(&self, user: &str, what: &str, e: &zalo_client::Error) {
        log::warn!("{what} failed: {e}");
        self.contact(ContactsEvent::ActionFailed {
            user: UserId::new(user),
            reason: format!("Could not {what}: {e}"),
        });
    }
}

/// Runs one [`ContactsCommand`] in its own task.
pub(super) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: ContactsCommand) {
    tokio::spawn(run(live, command));
}

#[allow(clippy::too_many_lines)] // one arm per command
async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: ContactsCommand) {
    let call_err = |u: &str, what: &str, e: &zalo_client::Error| live.contact_failed(u, what, e);
    match command {
        ContactsCommand::Load => {
            load_requests(&live, None).await;
            load_blocked(&live).await;
            load_onlines(&live).await;
            reload_friends(&live).await;
            load_invites(&live).await;
        }
        ContactsCommand::LoadInvites => load_invites(&live).await,
        ContactsCommand::Unfriend { user } => {
            let call = RemoveFriend {
                uid: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => {
                    live.contact(ContactsEvent::FriendshipChanged {
                        user,
                        friends: false,
                    });
                    reload_friends(&live).await;
                }
                Err(e) => call_err(user.as_str(), "remove this friend", &e),
            }
        }
        ContactsCommand::MarkRequestsSeen { users } => mark_requests_seen(&live, &users).await,
        ContactsCommand::AcceptInvite { group } => {
            let call = JoinFromInvites {
                grid: group.clone(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::InviteResolved {
                    group,
                    accepted: true,
                }),
                Err(e) => invite_failed(&live, group, "join the group", &e),
            }
        }
        ContactsCommand::DeclineInvite { group, block } => {
            let call = DeleteGroupInvites {
                grids: vec![group.clone()],
                block,
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::InviteResolved {
                    group,
                    accepted: false,
                }),
                Err(e) => invite_failed(&live, group, "decline the invitation", &e),
            }
        }
        ContactsCommand::LoadBlocked => load_blocked(&live).await,
        ContactsCommand::FindByPhone { phone } => find(&live, phone).await,
        ContactsCommand::LoadMyQr => {
            let me = live.uid.clone();
            let call = GetQrCodes {
                uids: vec![me.clone()],
            };
            match live.api.call_api(&call, &live.codec).await {
                Ok(codes) => match codes.get(&me).and_then(Value::as_str) {
                    Some(url) => live.contact(ContactsEvent::MyQr(url.to_owned())),
                    None => log::warn!("no QR code in the answer"),
                },
                Err(e) => live.emit(ClientEvent::Error {
                    message: format!("Could not load your QR code: {e}"),
                }),
            }
        }
        ContactsCommand::SetOaBlocked { user, blocked } => {
            let oaid = user.to_string();
            let answer = if blocked {
                let call = BlockOa { oaid };
                live.api.call_api_raw(&call, &live.codec).await
            } else {
                let call = UnblockOa { oaid };
                live.api.call_api_raw(&call, &live.codec).await
            };
            match answer {
                Ok(_) => live.contact(ContactsEvent::OaBlockChanged { user, blocked }),
                Err(e) => call_err(user.as_str(), "block this Official Account", &e),
            }
        }
        ContactsCommand::FindByUsername { username } => {
            let call = FindByUsername {
                username: username.clone(),
            };
            let found = live.api.call_api(&call, &live.codec).await;
            found_person(&live, username, "", found).await;
        }
        ContactsCommand::DismissSuggestion { user, src, kind } => {
            let call = DismissRecommendation {
                uid: user.to_string(),
                src,
                kind,
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::SuggestionDismissed { user }),
                Err(e) => call_err(user.as_str(), "dismiss this suggestion", &e),
            }
        }
        ContactsCommand::SendRequest {
            user,
            message,
            source,
            hide_activities,
        } => {
            let call = SendFriendRequest {
                to: user.to_string(),
                message,
                req_src: source.code(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => {
                    live.contact(ContactsEvent::RequestResolved {
                        user: user.clone(),
                        resolution: Resolution::Sent,
                        request: Some(FriendRequest {
                            user: user.clone(),
                            name: sent_name(&live, &user),
                            avatar_url: None,
                            message: call.message.clone(),
                            at: Some(map::now()),
                            source: Some(source),
                        }),
                    });
                    if hide_activities {
                        set_feed_blocked(&live, user, true).await;
                    }
                    load_requests(&live, None).await;
                }
                Err(e) => request_failed(&live, &user, "send the friend request", &e),
            }
        }
        ContactsCommand::Accept {
            user,
            hide_activities,
        } => {
            let call = AcceptFriend {
                from: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => {
                    live.contact(ContactsEvent::RequestResolved {
                        user: user.clone(),
                        resolution: Resolution::Accepted,
                        request: None,
                    });
                    if hide_activities {
                        set_feed_blocked(&live, user, true).await;
                    }
                    reload_friends(&live).await;
                }
                Err(e) => request_failed(&live, &user, "accept the friend request", &e),
            }
        }
        ContactsCommand::Decline { user } => {
            let call = RejectFriend {
                from: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::RequestResolved {
                    user,
                    resolution: Resolution::Declined,
                    request: None,
                }),
                Err(e) => call_err(user.as_str(), "decline the friend request", &e),
            }
        }
        ContactsCommand::Undo { user } => {
            let call = UndoFriendRequest {
                to: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::RequestResolved {
                    user,
                    resolution: Resolution::Undone,
                    request: None,
                }),
                Err(e) => call_err(user.as_str(), "cancel the friend request", &e),
            }
        }
        ContactsCommand::Block { user } => {
            let call = BlockUser {
                uid: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => {
                    live.contact(ContactsEvent::BlockChanged {
                        user: user.clone(),
                        blocked: true,
                        who: Some(BlockedUser {
                            name: sent_name(&live, &user),
                            user,
                            avatar_url: None,
                        }),
                    });
                    load_blocked(&live).await;
                }
                Err(e) => call_err(user.as_str(), "block this person", &e),
            }
        }
        ContactsCommand::Unblock { user } => {
            let call = UnblockUser {
                uid: user.to_string(),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => live.contact(ContactsEvent::BlockChanged {
                    user,
                    blocked: false,
                    who: None,
                }),
                Err(e) => call_err(user.as_str(), "unblock this person", &e),
            }
        }
        ContactsCommand::SetFeedBlocked { user, blocked } => {
            set_feed_blocked(&live, user, blocked).await;
        }
        ContactsCommand::LoadDetails { user } => details(&live, user).await,
    }
}

/// Keeps `user` from the account's diary, or lets them see it again (`feed/block`).
async fn set_feed_blocked<T: Transport + 'static>(live: &Live<T>, user: UserId, blocked: bool) {
    let call = BlockFeed {
        uid: user.to_string(),
        block: blocked,
    };
    match live.api.call_api_raw(&call, &live.codec).await {
        Ok(_) => live.contact(ContactsEvent::FeedBlockChanged { user, blocked }),
        Err(e) => live.contact_failed(user.as_str(), "change who sees your diary", &e),
    }
}

/// A refused friend request: the server's code is what the UI explains.
fn request_failed<T: Transport + 'static>(
    live: &Live<T>,
    user: &UserId,
    what: &str,
    e: &zalo_client::Error,
) {
    match e {
        zalo_client::Error::Api { code, .. } => {
            log::warn!("could not {what}: {e}");
            live.contact(ContactsEvent::RequestFailed {
                user: user.clone(),
                code: code.code(),
            });
        }
        _ => live.contact_failed(user.as_str(), what, e),
    }
}

/// The name the account has for `user`, for rows made before the lists arrive.
fn sent_name<T: Transport + 'static>(live: &Live<T>, user: &UserId) -> String {
    live.names()
        .user(user.as_str())
        .map_or_else(|| user.to_string(), str::to_owned)
}

/// Loads both request lists. `announce`: a person whose request just arrived, shown as news.
#[allow(clippy::too_many_lines)] // both lists, one mapping each
async fn load_requests<T: Transport + 'static>(live: &Arc<Live<T>>, announce: Option<&str>) {
    let (recs, sent) = tokio::join!(
        live.api.call_api(&ListRecommendations, &live.codec),
        live.api.call_api(&ListSentRequests, &live.codec),
    );
    let (recs, sent) = match (recs, sent) {
        (Ok(r), Ok(s)) => (Some(r), Some(s)),
        (Ok(r), Err(e)) => {
            log::warn!("cannot load sent friend requests: {e}");
            (Some(r), None)
        }
        (Err(e), Ok(s)) => {
            log::warn!("cannot load received friend requests: {e}");
            (None, Some(s))
        }
        (Err(e), Err(_)) => {
            live.emit(ClientEvent::Error {
                message: format!("Could not load friend requests: {e}"),
            });
            return;
        }
    };
    let received: Vec<FriendRequest> = recs
        .as_ref()
        .map(|r| {
            r.received()
                .into_iter()
                .map(|d| FriendRequest {
                    user: UserId::new(d.user_id.as_str()),
                    name: [&d.display_name, &d.zalo_name]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| d.user_id.to_string()),
                    avatar_url: non_empty(&d.avatar),
                    message: d
                        .recomm_info
                        .as_ref()
                        .map(|i| i.message.clone())
                        .unwrap_or_default(),
                    at: seconds(d.recomm_time.as_i64().unwrap_or(0)),
                    source: d
                        .recomm_info
                        .as_ref()
                        .and_then(|i| i.source.as_i64())
                        .and_then(RequestSource::from_code),
                })
                .collect()
        })
        .unwrap_or_default();
    let sent: Vec<FriendRequest> = sent
        .map(|m| {
            let mut v: Vec<FriendRequest> = m
                .into_values()
                .map(|s| FriendRequest {
                    user: UserId::new(s.user_id.as_str()),
                    name: [&s.display_name, &s.zalo_name]
                        .into_iter()
                        .find(|n| !n.is_empty())
                        .cloned()
                        .unwrap_or_else(|| s.user_id.to_string()),
                    avatar_url: non_empty(&s.avatar),
                    message: s
                        .f_req_info
                        .as_ref()
                        .map(|i| i.message.clone())
                        .unwrap_or_default(),
                    at: s.f_req_info.as_ref().and_then(|i| seconds(i.time)),
                    source: s
                        .f_req_info
                        .as_ref()
                        .and_then(|i| i.src.as_i64())
                        .and_then(RequestSource::from_code),
                })
                .collect();
            v.sort_by_key(|r| std::cmp::Reverse(r.at));
            v
        })
        .unwrap_or_default();
    if recs.is_none() {
        // Keep the received list the model has: only the sent half is known.
        return;
    }
    log::info!(
        "friend requests: {} received, {} sent",
        received.len(),
        sent.len()
    );
    let new = announce.and_then(|a| received.iter().find(|r| r.user.as_str() == a).cloned());
    let received_for_list: Vec<FriendRequest> = received
        .iter()
        .filter(|r| new.as_ref().is_none_or(|n| n.user != r.user))
        .cloned()
        .collect();
    if let Some(recs) = &recs {
        live.contact(ContactsEvent::SuggestionsLoaded(suggestions(recs)));
    }
    live.contact(ContactsEvent::RequestsLoaded {
        received: received_for_list,
        sent,
    });
    if let Some(recs) = &recs {
        live.contact(ContactsEvent::UnseenRequests(unseen_requests(recs)));
    }
    if let Some(request) = new {
        live.contact(ContactsEvent::RequestReceived(request));
    }
}

/// The "people you may know" entries.
fn suggestions(recs: &zalo_client::api::contacts::Recommendations) -> Vec<Suggestion> {
    recs.suggested()
        .map(|d| Suggestion {
            user: UserId::new(d.user_id.as_str()),
            name: [&d.display_name, &d.zalo_name]
                .into_iter()
                .find(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| d.user_id.to_string()),
            avatar_url: non_empty(&d.avatar),
            src: d.recomm_src,
            kind: d.recomm_type,
        })
        .collect()
}

/// The people whose request received the server still counts as not looked at.
pub(super) fn unseen_requests(recs: &zalo_client::api::contacts::Recommendations) -> Vec<UserId> {
    recs.received()
        .into_iter()
        .filter(|d| d.is_seen_friend_req.as_i64().unwrap_or(0) == 0)
        .map(|d| UserId::new(d.user_id.as_str()))
        .collect()
}

/// Tells the server the requests of `users` were looked at, and that the contact tab was opened
/// (the PC does both when its "Friend requests" tab opens).
async fn mark_requests_seen<T: Transport + 'static>(live: &Arc<Live<T>>, users: &[UserId]) {
    let seen = ReadRequests {
        uids_seen: users.iter().map(ToString::to_string).collect(),
    };
    if let Err(e) = live.api.call_api_raw(&seen, &live.codec).await {
        log::warn!("cannot mark the friend requests as seen: {e}");
    }
    let tab = ReadContactTab {
        ts: map::now().millis(),
    };
    if let Err(e) = live.api.call_api_raw(&tab, &live.codec).await {
        log::warn!("cannot mark the contact tab as read: {e}");
    }
}

/// The group invitations of the account's box, as the model lists them.
pub(super) fn group_invitations(
    invites: &zalo_client::api::contact_tab::GroupInvites,
    now_ms: i64,
) -> Vec<GroupInvitation> {
    invites
        .invitations
        .iter()
        .filter(|i| !i.group_info.group_id.as_str().is_empty())
        .filter(|i| i.expired_ts.as_i64().is_none_or(|e| e <= 0 || e > now_ms))
        .map(|i| GroupInvitation {
            group: i.group_info.group_id.to_string(),
            name: i.group_info.name.clone(),
            avatar_url: non_empty(&i.group_info.avt),
            inviter: i.inviter_info.name().to_owned(),
            members: u32::try_from(i.group_info.total_member).unwrap_or(0),
            expires: i.expired_ts.as_i64().filter(|e| *e > 0).map(Timestamp),
        })
        .collect()
}

async fn load_invites<T: Transport + 'static>(live: &Arc<Live<T>>) {
    match live
        .api
        .call_api(&ListGroupInvites::default(), &live.codec)
        .await
    {
        Ok(invites) => {
            let list = group_invitations(&invites, map::now().millis());
            log::info!("group invitations: {}", list.len());
            live.contact(ContactsEvent::InvitesLoaded(list));
        }
        Err(e) => log::warn!("cannot load the group invitations: {e}"),
    }
}

fn invite_failed<T: Transport + 'static>(
    live: &Live<T>,
    group: String,
    what: &str,
    e: &zalo_client::Error,
) {
    log::warn!("could not {what}: {e}");
    live.contact(ContactsEvent::InviteFailed {
        group,
        reason: format!("Could not {what}: {e}"),
    });
}

async fn load_blocked<T: Transport + 'static>(live: &Arc<Live<T>>) {
    match live
        .api
        .call_api(&ListBlocked::default(), &live.codec)
        .await
    {
        Ok(list) => {
            log::info!("blocked: {}", list.profiles.len());
            live.contact(ContactsEvent::BlockedLoaded(
                list.profiles
                    .into_iter()
                    .filter(|b| !b.user_id.as_str().is_empty())
                    .map(|b| BlockedUser {
                        name: [&b.display_name, &b.zalo_name]
                            .into_iter()
                            .find(|s| !s.is_empty())
                            .cloned()
                            .unwrap_or_else(|| b.user_id.to_string()),
                        user: UserId::new(b.user_id.as_str()),
                        avatar_url: non_empty(&b.avatar),
                    })
                    .collect(),
            ));
        }
        Err(e) => log::warn!("cannot load the block list: {e}"),
    }
}

async fn load_onlines<T: Transport + 'static>(live: &Arc<Live<T>>) {
    match live.api.call_api(&ListOnlineFriends, &live.codec).await {
        Ok(answer) => live.contact(ContactsEvent::OnlineFriends(
            answer
                .onlines
                .iter()
                .filter(|f| !f.user_id.as_str().is_empty())
                .map(|f| UserId::new(f.user_id.as_str()))
                .collect(),
        )),
        Err(e) => log::warn!("cannot load the friends online: {e}"),
    }
}

/// Fetches the friend list again (after one was added) and emits profiles and birthdays.
async fn reload_friends<T: Transport + 'static>(live: &Arc<Live<T>>) {
    match live.api.call_api(&GetFriends::default(), &live.codec).await {
        Ok(friends) => {
            live.names().learn_profiles(&friends);
            live.emit(ClientEvent::ProfilesLoaded(
                friends.iter().map(map::profile).collect(),
            ));
            live.contact(ContactsEvent::BirthdaysLoaded(birthdays(&friends)));
            live.contact(ContactsEvent::BusinessFriends(business(&friends)));
        }
        Err(e) => log::warn!("cannot reload friends: {e}"),
    }
}

async fn find<T: Transport + 'static>(live: &Arc<Live<T>>, typed: String) {
    let Some(phone) = normalize_phone(&typed) else {
        return live.contact(ContactsEvent::LookupFailed {
            phone: typed,
            reason: "Enter a valid phone number.".into(),
        });
    };
    let found = live.api.call_api(&FindUser::new(phone), &live.codec).await;
    let number = typed.clone();
    found_person(live, typed, &number, found).await;
}

/// Turns a lookup's answer into the card. `typed` names the lookup; `phone` is shown when the
/// profile has no number of its own (empty for a username).
async fn found_person<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    typed: String,
    phone: &str,
    found: Result<FoundUser, zalo_client::Error>,
) {
    let found = match found {
        Ok(f) => f,
        Err(e) => {
            log::warn!("lookup failed: {e}");
            return live.contact(ContactsEvent::LookupFailed {
                phone: typed,
                reason: e.to_string(),
            });
        }
    };
    if found.uid.as_str().is_empty() || found.uid.as_str() == "0" {
        return live.contact(ContactsEvent::LookupDone {
            phone: typed,
            card: None,
            relation: Relation::Stranger,
        });
    }
    let card = card_of_found(&found, phone);
    let relation = if found.is_fr == 1 {
        Relation::Friend
    } else {
        match live
            .api
            .call_api(
                &GetRequestStatus {
                    uid: found.uid.to_string(),
                },
                &live.codec,
            )
            .await
        {
            Ok(s) if s.is_friend == 1 => Relation::Friend,
            Ok(s) if s.is_requested == 1 => Relation::RequestSent,
            Ok(s) if s.is_requesting == 1 => Relation::RequestReceived,
            Ok(_) => Relation::Stranger,
            Err(e) => {
                log::debug!("request status unavailable: {e}");
                Relation::Stranger
            }
        }
    };
    live.names().insert_user(found.uid.as_str(), &card.name);
    live.contact(ContactsEvent::LookupDone {
        phone: typed,
        card: Some(card),
        relation,
    });
}

async fn details<T: Transport + 'static>(live: &Arc<Live<T>>, user: UserId) {
    let uid = user.to_string();
    let related_call = RelatedGroups {
        friend_ids: vec![uid.clone()],
    };
    let full_call = GetFullAvatar { uid: uid.clone() };
    let (profiles, related, full) = tokio::join!(
        live.profile_for_details(&uid),
        live.api.call_api_raw(&related_call, &live.codec),
        live.api.call_api(&full_call, &live.codec),
    );
    let full_avatar = match full {
        Ok(f) => non_empty(&f.full_avatar),
        Err(e) => {
            log::debug!("full-size picture unavailable: {e}");
            None
        }
    };
    let profile = match profiles {
        Ok(p) => p,
        Err(e) => {
            log::debug!("profile details unavailable: {e}");
            None
        }
    };
    let card = profile.as_ref().map(card_of_profile);
    let official = profile.as_ref().and_then(official);
    if official.is_some() && profile.as_ref().is_some_and(|p| p.is_blocked == 1) {
        live.contact(ContactsEvent::OaBlockChanged {
            user: user.clone(),
            blocked: true,
        });
    }
    let cover_url = profile.as_ref().and_then(|p| cover(&p.cover));
    let username = profile
        .as_ref()
        .map(|p| p.username.clone())
        .unwrap_or_default();
    let relation = if profile.is_some_and(|p| p.is_fr == 1) {
        Relation::Friend
    } else {
        Relation::Stranger
    };
    let mutual_groups = match related {
        Ok(v) => related_group_ids(&v, &uid)
            .iter()
            .map(|g| map::conv_id(ThreadKind::Group, g))
            .collect(),
        Err(e) => {
            log::debug!("related groups unavailable: {e}");
            Vec::new()
        }
    };
    live.contact(ContactsEvent::DetailsLoaded {
        user,
        details: Details {
            card,
            mutual_groups,
            relation,
            loaded: true,
            official,
            cover_url,
            full_avatar,
            username,
        },
    });
}

/// Whether [`control`] handles `c`.
pub(super) fn handles(c: &ControlEvent) -> bool {
    c.act_type == "fr" || c.act_type == "contact_tab"
}

/// The two ends of a request control (`fromUid`, `toUid`; PC `_preFormatData`).
fn ends(d: &Value) -> (Option<String>, Option<String>) {
    let get = |k: &str| {
        d.get(k).and_then(|v| match v {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    };
    (get("fromUid"), get("toUid"))
}

/// An `fr` control: friend events (shapes from the PC bundle and zca-js; unverified).
pub(super) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    if c.act_type == "contact_tab" {
        // Another device opened the contact tab: its requests were looked at there.
        live.contact(ContactsEvent::UnseenRequests(Vec::new()));
        return;
    }
    let live = live.clone();
    let (from, to) = ends(&c.data);
    let me = live.uid.clone();
    let other = if from.as_deref() == Some(me.as_str()) {
        to.clone()
    } else {
        from.clone()
    };
    let act = c.act.clone();
    log::info!("friend event: {act}");
    tokio::spawn(async move {
        match act.as_str() {
            "req_v2" | "req" => {
                let incoming = from.filter(|f| *f != me);
                load_requests(&live, incoming.as_deref()).await;
            }
            "reject" | "undo_req" => load_requests(&live, None).await,
            "add" => {
                if let Some(user) = other {
                    live.contact(ContactsEvent::FriendshipChanged {
                        user: UserId::new(user),
                        friends: true,
                    });
                }
                load_requests(&live, None).await;
                reload_friends(&live).await;
            }
            "remove" => {
                if let Some(user) = other {
                    live.contact(ContactsEvent::FriendshipChanged {
                        user: UserId::new(user),
                        friends: false,
                    });
                }
            }
            "block" | "unblock" => load_blocked(&live).await,
            _ => log::debug!("friend event not handled: {act}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn birthdays_come_from_the_friend_list() {
        let friends: Vec<ApiProfile> = serde_json::from_value(json!([
            {"userId": "1", "sdob": "05/03/1990", "dob": 0},
            {"userId": "2", "sdob": "", "dob": 636_595_200},
            {"userId": "3", "sdob": "", "dob": 0}
        ]))
        .unwrap();
        let list = birthdays(&friends);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0, UserId::new("1"));
        assert_eq!(list[1].1.day, 5);
    }

    #[test]
    fn related_groups_are_read_from_a_few_shapes() {
        let by_user = json!({"7": [{"groupId": "1"}, 2, "3"]});
        assert_eq!(related_group_ids(&by_user, "7"), ["1", "2", "3"]);
        // Verified live: `{groupRelateds: {<uid>: ["<gid>", ...]}}`.
        let live = json!({"groupRelateds": {"7": ["11", "12"]}});
        assert_eq!(related_group_ids(&live, "7"), ["11", "12"]);
        let wrapped = json!({"data": {"7": {"groups": ["5", "5"]}}});
        assert_eq!(related_group_ids(&wrapped, "7"), ["5"]);
        assert!(related_group_ids(&json!({}), "7").is_empty());
    }

    #[test]
    fn suggestions_are_the_type_one_items() {
        let recs = serde_json::from_value(json!({"recommItems": [
            {"recommItemType": 1, "dataInfo": {"userId": "5", "zaloName": "An", "recommType": 1, "recommSrc": 7}},
            {"recommItemType": 1, "dataInfo": {"userId": "6", "recommType": 2}}
        ]}))
        .unwrap();
        let list = suggestions(&recs);
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].name.as_str(), list[0].src, list[0].kind),
            ("An", 7, 1)
        );
    }

    #[test]
    fn official_accounts_are_told_by_type_and_info() {
        let oa: ApiProfile = serde_json::from_value(json!({
            "userId": "9", "type": 1,
            "oaInfo": {"description": {"label": "D", "value": " News "}, "website": "https://x.test"}
        }))
        .unwrap();
        let info = official(&oa).unwrap();
        assert_eq!(info.description, "News");
        assert_eq!(info.website, "https://x.test");
        let person: ApiProfile = serde_json::from_value(json!({"userId": "1", "type": 0})).unwrap();
        assert_eq!(official(&person), None);
    }

    #[test]
    fn friend_controls_name_both_ends() {
        let d = json!({"fromUid": "1", "toUid": 2});
        assert_eq!(ends(&d), (Some("1".into()), Some("2".into())));
        assert_eq!(ends(&json!("x")), (None, None));
    }
}
