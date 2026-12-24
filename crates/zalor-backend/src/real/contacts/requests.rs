//! Friend requests, suggestions and group invitations.

use super::{
    Arc, ClientEvent, ContactsEvent, FriendRequest, GroupInvitation, ListGroupInvites,
    ListRecommendations, ListSentRequests, Live, ReadContactTab, ReadRequests, RequestSource,
    Suggestion, Timestamp, Transport, UserId, map, non_empty, seconds,
};

/// A refused friend request: the server's code is what the UI explains.
pub(super) fn request_failed<T: Transport + 'static>(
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
pub(super) fn sent_name<T: Transport + 'static>(live: &Live<T>, user: &UserId) -> String {
    live.names()
        .user(user.as_str())
        .map_or_else(|| user.to_string(), str::to_owned)
}

/// Loads both request lists. `announce`: a person whose request just arrived, shown as news.
#[allow(clippy::too_many_lines)] // both lists, one mapping each
pub(super) async fn load_requests<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    announce: Option<&str>,
) {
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
                message: zalor_ui::i18n::tf("err.friend_requests", &[("e", &e.to_string())]),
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
pub(super) fn suggestions(recs: &zalo_client::api::contacts::Recommendations) -> Vec<Suggestion> {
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
pub(in crate::real) fn unseen_requests(
    recs: &zalo_client::api::contacts::Recommendations,
) -> Vec<UserId> {
    recs.received()
        .into_iter()
        .filter(|d| d.is_seen_friend_req.as_i64().unwrap_or(0) == 0)
        .map(|d| UserId::new(d.user_id.as_str()))
        .collect()
}

/// Tells the server the requests of `users` were looked at, and that the contact tab was opened
/// (the PC does both when its "Friend requests" tab opens).
pub(super) async fn mark_requests_seen<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    users: &[UserId],
) {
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
pub(in crate::real) fn group_invitations(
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

pub(super) async fn load_invites<T: Transport + 'static>(live: &Arc<Live<T>>) {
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

pub(super) fn invite_failed<T: Transport + 'static>(
    live: &Live<T>,
    group: String,
    what: &str,
    e: &zalo_client::Error,
) {
    log::warn!("could not {what}: {e}");
    live.contact(ContactsEvent::InviteFailed {
        group,
        reason: crate::real::phrases::could_not(what, e),
    });
}
