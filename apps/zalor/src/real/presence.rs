//! Presence on the wire: typing, read receipts and last-online (`docs/re/presence.md`).
//!
//! - realtime events become model events ([`realtime_events`]);
//! - the model's `SendTyping`, `LoadLastOnline` and 1-1 `MarkRead` become calls;
//! - the friend list seeds the last-online times ([`friend_activity`]).

use std::sync::Arc;

use zalo_client::api::unverified::{SeenV2, UserDelivered, UserTyping};
use zalo_client::api::{GetLastOnline, GroupMsg, GroupTyping, Profile as ApiProfile};
use zalo_client::compose::is_self;
use zalo_client::Transport;
use zalo_realtime::{RealtimeEvent, ThreadKind, TypingActivity};
use zalor_model::{Activity, ClientEvent, ConvId, MsgId, Timestamp, UserId};

use super::{Live, map};

/// Most recently seen 1-1 messages kept per peer for read receipts is bounded by
/// [`super::RECENT_MESSAGES`]; one `seenv2` request carries at most this many.
const SEEN_BATCH: usize = zalo_client::api::unverified::MAX_SEEN_ITEMS;

/// Model events for a receipt, typing or online-status event; empty for any other event.
pub(super) fn realtime_events(
    event: &RealtimeEvent,
    self_uid: &str,
    now: Timestamp,
) -> Vec<ClientEvent> {
    match event {
        RealtimeEvent::Delivered(d) => {
            let (Some(thread), Some(msg)) = (&d.thread_id, &d.msg_id) else {
                return Vec::new();
            };
            let conv = map::conv_id(d.thread, thread);
            let seen = d.seen || !d.seen_uids.is_empty();
            let mut out = vec![ClientEvent::Receipt {
                conv: conv.clone(),
                msg: MsgId::new(msg),
                seen,
            }];
            if seen {
                out.extend(seen_events(
                    d.thread,
                    conv,
                    thread,
                    msg,
                    &d.seen_uids,
                    self_uid,
                    now,
                ));
            }
            out
        }
        RealtimeEvent::Seen(s) => {
            let (Some(thread), Some(msg)) = (&s.thread_id, &s.msg_id) else {
                return Vec::new();
            };
            let conv = map::conv_id(s.thread, thread);
            let mut out = vec![ClientEvent::Receipt {
                conv: conv.clone(),
                msg: MsgId::new(msg),
                seen: true,
            }];
            out.extend(seen_events(
                s.thread,
                conv,
                thread,
                msg,
                &s.seen_uids,
                self_uid,
                now,
            ));
            out
        }
        RealtimeEvent::Typing(t) => {
            let conv = map::conv_id(t.thread, &t.thread_id);
            let user = UserId::new(&t.uid);
            let started = |activity, client_id| ClientEvent::Typing {
                conv: conv.clone(),
                user: user.clone(),
                activity,
                client_id,
                at: now,
            };
            match &t.activity {
                TypingActivity::Typing => vec![started(Activity::Typing, None)],
                TypingActivity::SendingFile { folder, client_id } => vec![started(
                    if *folder {
                        Activity::SendingFolder
                    } else {
                        Activity::SendingFile
                    },
                    client_id.clone(),
                )],
                TypingActivity::FileCancelled { client_id } => vec![ClientEvent::TypingStopped {
                    conv: conv.clone(),
                    user: user.clone(),
                    client_id: client_id.clone(),
                }],
                TypingActivity::Other => Vec::new(),
            }
        }
        RealtimeEvent::OnlineStatus(o) => vec![ClientEvent::LastOnline {
            users: vec![(UserId::new(&o.uid), Timestamp(o.last_online))],
        }],
        _ => Vec::new(),
    }
}

/// Who has read `msg`: the listed members, or the peer of a 1-1 chat when none are listed. Each
/// of them is also a sign of life (the official client updates their last action time).
fn seen_events(
    thread: ThreadKind,
    conv: ConvId,
    thread_id: &str,
    msg: &str,
    seen_uids: &[String],
    self_uid: &str,
    now: Timestamp,
) -> Vec<ClientEvent> {
    let mut users: Vec<UserId> = seen_uids
        .iter()
        .filter(|u| !is_self(u, self_uid))
        .map(UserId::new)
        .collect();
    if users.is_empty() && thread == ThreadKind::User {
        users.push(UserId::new(thread_id));
    }
    if users.is_empty() {
        return Vec::new();
    }
    let active = users.iter().map(|u| (u.clone(), now)).collect();
    vec![
        ClientEvent::SeenBy {
            conv,
            msg: MsgId::new(msg),
            users,
        },
        ClientEvent::LastOnline { users: active },
    ]
}

/// The friends' last action times (ms), for the header's "Active 5 minutes ago". A zero or
/// missing time (the friend hides it) is left out.
pub(super) fn friend_activity(friends: &[ApiProfile]) -> Vec<(UserId, Timestamp)> {
    friends
        .iter()
        .filter_map(|p| {
            let at = p.last_action_time.as_i64().filter(|t| *t > 0)?;
            Some((UserId::new(p.user_id.as_str()), Timestamp(at)))
        })
        .collect()
}

/// `POST message/typing` or `group/typing`. Failures only matter for the log.
pub(super) async fn send_typing<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId) {
    let result = match map::parse_conv(&conv) {
        Some((ThreadKind::Group, grid)) => {
            let call = GroupTyping { grid: grid.into() };
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
        Some((ThreadKind::User, uid)) => {
            let call = UserTyping::new(uid);
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
        None => return,
    };
    if let Err(e) = result {
        log::debug!("typing call for {conv} failed: {e}");
    }
}

/// Reads the peer's last-online time (`GET profile/lastOnline`) and reports it.
pub(super) async fn load_last_online<T: Transport + 'static>(live: Arc<Live<T>>, user: UserId) {
    match live
        .api
        .call_api(&GetLastOnline::user(user.as_str()), &live.codec)
        .await
    {
        Ok(found) => match found.millis() {
            Some(ms) => live.emit(ClientEvent::LastOnline {
                users: vec![(user, Timestamp(ms))],
            }),
            None => log::debug!("last online: the server gave no time"),
        },
        Err(e) => log::debug!("last online lookup failed: {e}"),
    }
}

/// `deliveredv2` for 1-1 messages that arrived (`seen` 0, no `imei`).
pub(super) async fn send_user_delivered<T: Transport + 'static>(
    live: &Live<T>,
    msgs: &[GroupMsg],
) {
    if msgs.is_empty() {
        return;
    }
    let call = UserDelivered::delivered(msgs);
    if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
        log::warn!("1-1 delivery receipt failed: {e}");
    }
}

/// `seenv2` for the 1-1 messages `peer` sent up to `up_to`, newest [`SEEN_BATCH`] at most.
pub(super) async fn mark_user_read<T: Transport + 'static>(
    live: Arc<Live<T>>,
    peer: String,
    up_to: MsgId,
) {
    let msgs = live.unacked_from(&peer, up_to.as_str());
    if msgs.is_empty() {
        log::debug!("no read receipt for the 1-1 chat with {peer}: no message to acknowledge");
        return;
    }
    for call in SeenV2::batches(&peer, &msgs) {
        if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
            log::warn!("1-1 read receipt failed: {e}");
        }
    }
    debug_assert!(msgs.len() <= SEEN_BATCH * 4);
}
