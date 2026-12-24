//! The chat-list row menu's account-side settings on the real client
//! (`docs/re/chat-list-actions.md` §10 to §13).
//!
//! | What | Zalo call |
//! |---|---|
//! | mutes, read at sign-in | `GET social/profile/getmute` |
//! | mute / unmute | `POST social/profile/setmute` |
//! | nicknames, read at sign-in | `GET alias/list/v2` |
//! | set or clear a nickname | `GET alias/update` / `alias/remove` |
//! | the hidden-chat PIN | `hiddenconvers/get-all` (read with the chat list), `update-pin` |
//! | report | `POST social/profile/reportabuse` |
//!
//! Realtime: a `mute` control (`set` / `unset`) and an `alias` control from the account's other
//! devices. The writes are unverified (shapes from the PC bundle, none sent live).

use std::sync::Arc;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::row_actions::{
    MUTE_FOREVER, RemoveNickname, ReportAbuse, SetMute, UpdateHiddenPin, UpdateNickname,
    mute_change, mute_until_ms, nicknames,
};
use zalo_client::api::{GetMute, ListAliases, MuteList};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    ClientEvent, ConvId, ListEvent, MUTE_FOREVER as FOREVER_MS, MsgId, MuteEntry, UserId,
};
use zalor_ui::i18n::t;

use super::{Live, map};

/// The control `act_type`s of this module.
pub(in crate::real) const CONTROLS: [&str; 2] = ["mute", "alias"];

/// The conversations of a `getmute` answer that are muted at `now_ms`.
pub(in crate::real) fn mute_entries(list: &MuteList, now_ms: i64) -> Vec<MuteEntry> {
    let side = |entries: &[zalo_client::api::Mute], kind: ThreadKind| {
        entries
            .iter()
            .filter(|e| !e.id.as_str().is_empty())
            .filter_map(|e| {
                Some(MuteEntry {
                    conv: map::conv_id(kind, e.id.as_str()),
                    until_ms: mute_until_ms(e, now_ms)?,
                })
            })
            .collect::<Vec<_>>()
    };
    let mut all = side(&list.chat_entries, ThreadKind::User);
    all.extend(side(&list.group_chat_entries, ThreadKind::Group));
    all
}

/// Reads the account's mutes and hands them to the model (the settings apply them).
pub(in crate::real) async fn load_mutes<T: Transport + 'static>(live: &Live<T>) {
    // No server version exists for mutes (`getmute` has no version): always read, the stored
    // copy only serves a failed read.
    let list = match live.api.call_api(&GetMute, &live.codec).await {
        Ok(list) => {
            live.keep_mutes(&list);
            list
        }
        Err(e) => {
            log::warn!("cannot read the mutes: {e}");
            let Some(list) = live.stored_mutes() else {
                return;
            };
            list
        }
    };
    let entries = mute_entries(&list, map::now().millis());
    log::info!("mutes on the server: {}", entries.len());
    live.emit(ClientEvent::List(ListEvent::MutesLoaded(entries)));
}

/// Mirrors a mute decision on the server. `until_ms` is the end (`None`: unmute).
pub(in crate::real) async fn set_mute<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    until_ms: Option<i64>,
    now_ms: i64,
) {
    let Some((kind, id)) = map::parse_conv(conv) else {
        return;
    };
    let call = SetMute {
        to_id: id.to_owned(),
        group: kind == ThreadKind::Group,
        duration_secs: until_ms.map(|until| {
            if until == FOREVER_MS {
                MUTE_FOREVER
            } else {
                ((until - now_ms) / 1000).max(1)
            }
        }),
        start_time: now_ms / 1000,
    };
    if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
        log::warn!("cannot save the mute on the server: {e}");
        live.emit(ClientEvent::Error {
            message: t("mute.sync_failed").to_owned(),
        });
    }
}

/// Reads the nicknames and hands them to the model.
pub(in crate::real) async fn load_nicknames<T: Transport + 'static>(live: &Live<T>) {
    // Hook: the PC client skips this read when `extra_ver.alias` is not ahead of
    // `version_alias`, but only for the legacy `alias` flow; `alias/list/v2` (used here)
    // syncs by `updateTime` and periodically, and its request for "changes since" is not
    // verified. So: always read; the stored copy only serves a failed read.
    let list = match live
        .api
        .call_api(&ListAliases::default(), &live.codec)
        .await
    {
        Ok(list) => {
            live.keep_aliases(&list);
            list
        }
        Err(e) => {
            log::warn!("cannot read the nicknames: {e}");
            let Some(list) = live.stored_aliases() else {
                return;
            };
            list
        }
    };
    let all: Vec<(UserId, String)> = nicknames(&list.items)
        .into_iter()
        .map(|(id, nick)| (UserId::new(id), nick))
        .collect();
    log::info!("nicknames: {}", all.len());
    live.emit(ClientEvent::List(ListEvent::NicknamesLoaded(all)));
}

/// Tells the model about the PIN the chat list's `hiddenconvers/get-all` answer carries: its hash,
/// or none. Nothing when the call failed (`Null`), so the model keeps not knowing.
pub(in crate::real) fn announce_pin<T: Transport + 'static>(live: &Live<T>, hidden: &Value) {
    if hidden.is_null() {
        return;
    }
    let pin = hidden
        .get("pin")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(str::to_owned);
    live.emit(ClientEvent::List(ListEvent::HiddenPin(pin)));
}

/// Starts the reads that follow the chat list's load.
pub(in crate::real) fn after_load<T: Transport + 'static>(live: &Arc<Live<T>>, hidden: &Value) {
    announce_pin(live, hidden);
    let live = live.clone();
    tokio::spawn(async move {
        tokio::join!(
            load_mutes(&live),
            load_nicknames(&live),
            super::vanish::load(&live),
            super::conv_notices::load_block_sharing(&live)
        );
    });
}

/// Gives a friend a nickname, or takes it away (empty).
pub(in crate::real) async fn set_nickname<T: Transport + 'static>(
    live: &Live<T>,
    user: &UserId,
    nickname: &str,
) -> Result<(), String> {
    let result = if nickname.is_empty() {
        live.api
            .call_api_raw(
                &RemoveNickname {
                    friend_id: user.to_string(),
                },
                &live.codec,
            )
            .await
    } else {
        live.api
            .call_api_raw(
                &UpdateNickname {
                    friend_id: user.to_string(),
                    alias: nickname.to_owned(),
                },
                &live.codec,
            )
            .await
    };
    result.map(drop).map_err(|e| e.to_string())
}

/// Sets the hidden-chat PIN (the MD5 hex `hash`); on success the model learns the new PIN.
pub(in crate::real) async fn set_hidden_pin<T: Transport + 'static>(
    live: &Live<T>,
    hash: String,
) -> Result<(), String> {
    live.api
        .call_api_raw(
            &UpdateHiddenPin {
                new_pin: hash.clone(),
            },
            &live.codec,
        )
        .await
        .map_err(|e| e.to_string())?;
    live.emit(ClientEvent::List(ListEvent::HiddenPin(Some(hash))));
    Ok(())
}

/// Reports the person or group of `conv`.
pub(in crate::real) async fn report<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    reason: i64,
    text: String,
) -> Result<(), String> {
    let (kind, id) = map::parse_conv(conv).ok_or_else(|| format!("{conv:?} cannot be reported"))?;
    live.api
        .call_api_raw(
            &ReportAbuse {
                to_id: id.to_owned(),
                group: kind == ThreadKind::Group,
                reason,
                content: text,
            },
            &live.codec,
        )
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The newer report form, with one message of the person attached.
pub(in crate::real) async fn report_message<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    msg: MsgId,
    quoted: String,
    reason: i64,
    text: String,
) -> Result<(), String> {
    let (kind, id) = map::parse_conv(conv).ok_or_else(|| format!("{conv:?} cannot be reported"))?;
    if kind != ThreadKind::User {
        return Err("only a person's message can be reported".to_owned());
    }
    let request = zalo_client::api::report::ReportMessage {
        to_id: id.to_owned(),
        reason,
        content: text,
        msg_id: msg.as_str().to_owned(),
        message: quoted,
    }
    .request(&live.codec)
    .map_err(|e| e.to_string())?;
    live.api
        .call(&request, &live.codec)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

/// A `mute` or `alias` control from another device.
pub(in crate::real) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    match c.act_type.as_str() {
        "mute" => match mute_change(&c.act, &c.data, map::now().millis()) {
            Some(change) => {
                let kind = if change.group {
                    ThreadKind::Group
                } else {
                    ThreadKind::User
                };
                live.emit(ClientEvent::List(ListEvent::MuteChanged {
                    conv: map::conv_id(kind, &change.to_id),
                    until_ms: change.until_ms,
                }));
            }
            None => log::debug!("a mute control that could not be read: {}", c.act),
        },
        "alias" => {
            let live = live.clone();
            tokio::spawn(async move { load_nicknames(&live).await });
        }
        _ => {}
    }
}
