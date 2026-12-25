//! The composer's commands on zalo-client's unverified composer calls
//! (`zalo_client::api::composer`, docs/re/rich-text.md), plus the mapping of received formatted
//! text.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `SendRich` (group, mentions) | `group/mention` with `mentionInfo` (+ `textProperties`) |
//! | `SendRich` (group, styles only) | `group/sendmsg` with `textProperties` |
//! | `SendRich` (1-1) | `message/sms` with `textProperties` |
//! | `SendUrgent` | as `SendRich`, plus `metaData: {urgency}` |
//! | `SendRich` with a quote | `group/quote` / `message/quote` (`qmsg*`, styles, mentions) |
//! | `SendSticker` | `group/sticker` / `message/sticker` |
//! | `LoadGroupMembers` | `getmg-v2` (`memVerList`, admins, creator) + `social/group/members` |
//! | `LoadStickerPacks` | `sticker/personalized/list` + `sticker/category/detail` per pack |
//! | `LoadStickers` | `sticker/category/sticker_detail` |
//! | `SearchStickers` | `sticker/search` (pictures from the `webpc` URL by id) |
//! | `LoadQuickMessages` | `quickmessage/list` |

pub(super) mod emoji;
pub(super) mod gif;
pub(super) mod link;
pub(super) mod my_stickers;
pub(super) mod quick_manage;
mod rich;
mod send;
pub(super) mod sticker_store;
mod stickers;
use super::{composer, e2ee, emit_to, platform};
pub(in crate::real) use rich::*;
pub(in crate::real) use send::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use stickers::{
    load_pack_info, load_sticker, load_suggest_keywords, remember_recent, sticker_command,
    suggest_stickers,
};

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::composer::WithUrgency;
use zalo_client::api::composer::{
    GetMyStickerPacks, GetPackStickers, GetQuickMessages, GetStickerCatalogue, GetStickerDetail,
    GetStickerPackInfo, GetStickerSuggestKeywords, MentionWire, QuoteWire, RichExtras,
    SearchStickers, SendGroupMention, SendGroupQuote, SendGroupStyled, SendUserQuote,
    SendUserStyled, StickerDetail, StickerPackInfo, StyleWire, SuggestStickers,
    UpdateMyStickerPacks, parse_mentions, parse_rtf_content,
};
use zalo_client::api::unverified::{
    SendGroupSticker, SendSticker, StickerRef, StickerSource as WireSource,
};
use zalo_client::api::vanish::WithTtl;
use zalo_client::api::{GetGroupInfo, GroupMsg, SendResult};
use zalo_realtime::ThreadKind;
use zalor_model::sticker::PackEdit;
use zalor_model::{
    AdminEvent, ClientEvent, Command, ComposerLoad, ConvId, GroupMembers, LocalId, Mention,
    MentionKind, MsgId, Profile, QuickMessage, Quote, RichText, StickerInfo, StickerPack,
    StickerSource, StyleKind, TextStyle, Urgency, UrgencyConfig, UserId,
};

use super::map::now_ms;
use super::{Live, map};

/// `getmg-v2`'s `type` of a community (PC `GroupType.COMMUNITY`).
pub(in crate::real) const GROUP_TYPE_COMMUNITY: i64 = 2;

/// Sticker packs whose names and icons are fetched (the panel shows the first ones).
const MAX_PACKS: usize = 40;
/// Packs listed from the store.
const MAX_STORE_PACKS: usize = 600;
/// Stickers asked for per search.
const SEARCH_LIMIT: u32 = 40;

// ---- loads -------------------------------------------------------------------------------------

fn failed<T: Transport + 'static>(live: &Live<T>, what: ComposerLoad, e: impl std::fmt::Display) {
    log::warn!("composer load {what:?} failed: {e}");
    live.emit(ClientEvent::ComposerLoadFailed {
        what,
        reason: e.to_string(),
    });
}

async fn load_members<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, group: String) {
    let what = ComposerLoad::Members(conv.clone());
    let info = match live
        .api
        .call_api(&GetGroupInfo::all([&group]), &live.codec)
        .await
    {
        Ok(r) => r.grid_info_map.get(&group).cloned(),
        Err(e) => return failed(&live, what, e),
    };
    let Some(info) = info else {
        return failed(&live, what, "the group is not in getmg-v2's answer");
    };
    let mut uids: Vec<String> = info
        .mem_ver_list
        .iter()
        .filter_map(|e| e.split('_').next())
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
        .collect();
    if uids.is_empty() {
        uids = info
            .member_ids
            .iter()
            .map(|u| u.as_str().to_owned())
            .collect();
    }
    // Members whose `memVerList` version is stored are not asked for again.
    let profiles: Vec<Profile> = super::group_cache::members(&live, &info.mem_ver_list)
        .await
        .into_iter()
        .map(|(uid, p)| Profile {
            user_id: UserId::new(uid),
            display_name: p.name,
            avatar_url: (!p.avatar.is_empty()).then_some(p.avatar),
        })
        .collect();
    // The same answer carries the group's switches: who may send, pin, create polls and notes,
    // and whether admins' messages are highlighted. The composer and the log need them as soon
    // as the group is open, not only once the group tools are.
    if let Some(setting) = &info.setting {
        live.emit(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
            conv: conv.clone(),
            settings: super::group_admin::from_api_setting(setting),
        }));
    }
    live.emit(ClientEvent::GroupAdmin(AdminEvent::Community {
        conv: conv.clone(),
        community: info.kind == GROUP_TYPE_COMMUNITY,
    }));
    let owner = Some(info.creator_id.as_str())
        .filter(|c| !c.is_empty())
        .map(UserId::new);
    live.emit(ClientEvent::GroupMembersLoaded {
        conv,
        members: GroupMembers {
            members: uids.into_iter().map(UserId::new).collect(),
            admins: info
                .admin_ids
                .iter()
                .map(|a| UserId::new(a.as_str()))
                .collect(),
            owner,
        },
        profiles: profiles
            .into_iter()
            .filter(|p| !p.display_name.is_empty())
            .collect(),
    });
}

pub(super) async fn load_quick<T: Transport + 'static>(live: Arc<Live<T>>) {
    // Hook: `quickmessage/list` takes the stored `version` and the PC client sends it
    // (`<uid>__QM__lastUpdate`), but what the server answers for "unchanged" is not verified,
    // so the list is read in full and the stored copy only serves a failed read.
    let list = match live.api.call_api(&GetQuickMessages, &live.codec).await {
        Ok(list) => {
            live.keep_quick(&list);
            list
        }
        Err(e) => match live.stored_quick() {
            Some(list) => {
                log::warn!("quick messages: using the stored copy: {e}");
                list
            }
            None => return failed(&live, ComposerLoad::QuickMessages, e),
        },
    };
    live.emit(ClientEvent::QuickMessagesLoaded(
        list.items
            .into_iter()
            .filter_map(|i| {
                Some(QuickMessage {
                    id: i.id.as_u64()?,
                    keyword: i.keyword,
                    text: i.message.title,
                    media: i.media.as_ref().is_some_and(|m| !m.is_null()),
                })
            })
            .collect(),
    ));
}

/// Runs a composer command (the composer arm of `Runner::command`).
#[expect(clippy::too_many_lines, reason = "one arm per command")]
pub fn command<T: Transport + 'static>(
    live: Option<Arc<Live<T>>>,
    emit: impl Fn(ClientEvent),
    command: Command,
) {
    let Some(live) = live else {
        match command {
            Command::SendRich { conv, local_id, .. }
            | Command::SendUrgent { conv, local_id, .. }
            | Command::SendSticker { conv, local_id, .. } => {
                emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                });
            }
            Command::LoadGroupMembers { .. }
            | Command::LoadStickerPacks
            | Command::SetFavoriteStickers(_)
            | Command::LoadStickerStore
            | Command::EditStickerPacks(_)
            | Command::LoadStickers { .. }
            | Command::SearchStickers { .. }
            | Command::LoadSticker { .. }
            | Command::LoadStickerPackInfo { .. }
            | Command::LoadSuggestKeywords
            | Command::SuggestStickers { .. }
            | Command::LoadQuickMessages
            | Command::MyStickers(_) => {}
            Command::SaveQuickMessage { id, .. } => emit(ClientEvent::QuickMessageChanged {
                op: if id.is_some() {
                    zalor_model::QuickOp::Update
                } else {
                    zalor_model::QuickOp::Create
                },
                error: Some(zalor_model::QuickError::Failed(String::new())),
            }),
            Command::DeleteQuickMessage { .. } => emit(ClientEvent::QuickMessageChanged {
                op: zalor_model::QuickOp::Delete,
                error: Some(zalor_model::QuickError::Failed(String::new())),
            }),
            other => log::warn!("not a composer command: {other:?}"),
        }
        return;
    };
    match command {
        Command::SendRich {
            conv,
            local_id,
            text,
            quote,
        } => {
            tokio::spawn(send_rich(live, conv, local_id, text, quote, None));
        }
        Command::SendUrgent {
            conv,
            local_id,
            text,
            quote,
            urgency,
        } => {
            tokio::spawn(send_rich(live, conv, local_id, text, quote, Some(urgency)));
        }
        Command::SendSticker {
            conv,
            local_id,
            sticker,
            source,
        } => {
            tokio::spawn(send_sticker(live, conv, local_id, sticker, source));
        }
        Command::LoadSticker { cate_id, id } => {
            tokio::spawn(load_sticker(live, cate_id, id));
        }
        Command::LoadStickerPackInfo { id } => {
            tokio::spawn(load_pack_info(live, id));
        }
        Command::LoadSuggestKeywords => {
            tokio::spawn(load_suggest_keywords(live));
        }
        Command::SuggestStickers { keyword } => {
            tokio::spawn(suggest_stickers(live, keyword));
        }
        Command::LoadGroupMembers { conv } => {
            if let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) {
                let group = group.to_owned();
                tokio::spawn(load_members(live, conv, group));
            }
        }
        c @ (Command::LoadStickerPacks
        | Command::LoadStickers { .. }
        | Command::SearchStickers { .. }
        | Command::SetFavoriteStickers(_)
        | Command::LoadStickerStore
        | Command::EditStickerPacks(_)) => sticker_command(live, c),
        Command::LoadQuickMessages => {
            tokio::spawn(load_quick(live));
        }
        Command::SaveQuickMessage { id, keyword, text } => {
            tokio::spawn(super::quick_manage::save(live, id, keyword, text));
        }
        Command::DeleteQuickMessage { id } => {
            tokio::spawn(super::quick_manage::delete(live, id));
        }
        Command::MyStickers(c) => my_stickers::command(&live, c),
        other => log::warn!("not a composer command: {other:?}"),
    }
}
