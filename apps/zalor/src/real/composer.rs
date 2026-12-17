//! The composer's commands on zalo-client's unverified composer calls
//! (`zalo_client::api::composer`, docs/re/rich-text.md), plus the mapping of received formatted
//! text.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `SendRich` (group, mentions) | `group/mention` with `mentionInfo` (+ `textProperties`) |
//! | `SendRich` (group, styles only) | `group/sendmsg` with `textProperties` |
//! | `SendRich` (1-1) | `message/sms` with `textProperties` |
//! | `SendRich` with a quote | `group/quote` / `message/quote` (`qmsg*`, styles, mentions) |
//! | `SendSticker` | `group/sticker` / `message/sticker` |
//! | `LoadGroupMembers` | `getmg-v2` (`memVerList`, admins, creator) + `social/group/members` |
//! | `LoadStickerPacks` | `sticker/personalized/list` + `sticker/category/detail` per pack |
//! | `LoadStickers` | `sticker/category/sticker_detail` |
//! | `SearchStickers` | `sticker/search` (pictures from the `webpc` URL by id) |
//! | `LoadQuickMessages` | `quickmessage/list` |

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::composer::{
    GetMyStickerPacks, GetPackStickers, GetQuickMessages, GetStickerPackInfo, MentionWire,
    QuoteWire, RichExtras, SearchStickers, SendGroupMention, SendGroupQuote, SendGroupStyled,
    SendUserQuote, SendUserStyled, StickerDetail, StyleWire, parse_mentions, parse_rtf_content,
};
use zalo_client::api::unverified::{SendGroupSticker, SendSticker, StickerRef};
use zalo_client::api::{GetGroupInfo, GetGroupMembers, GroupMsg, SendResult};
use zalo_realtime::ThreadKind;
use zalor_model::{
    AdminEvent, ClientEvent, Command, ComposerLoad, ConvId, GroupMembers, LocalId, Mention,
    MentionKind, MsgId, Profile, QuickMessage, Quote, RichText, StickerInfo, StickerPack,
    StyleKind, TextStyle, UserId,
};

use super::{Live, map, sticker_store};

/// Sticker packs whose names and icons are fetched (the panel shows the first ones).
const MAX_PACKS: usize = 40;
/// Stickers asked for per search.
const SEARCH_LIMIT: u32 = 40;
/// Member profiles asked for per `social/group/members` call.
const MEMBERS_PER_CALL: usize = 100;

/// The still picture of sticker `id` when no detail is known (PC's fallback URL).
pub fn sticker_url_by_id(id: u64) -> String {
    format!("https://api.zalo.me/api/emoticon/sticker/webpc?size=130&eid={id}")
}

// ---- receive -----------------------------------------------------------------------------------

/// The styles and mentions of a formatted text (`content` `{action:"rtf"}`) or a text with
/// mentions. `None` for anything else; a plain text comes back without styles.
pub fn rich_text(m: &GroupMsg) -> Option<RichText> {
    let mentions: Vec<Mention> = parse_mentions(&m.extra)
        .into_iter()
        .map(|w| Mention {
            kind: if w.kind == 1 || w.uid == Mention::ALL_UID {
                MentionKind::All
            } else {
                MentionKind::User
            },
            uid: w.uid,
            pos: w.pos,
            len: w.len,
        })
        .collect();
    let (text, styles) = match parse_rtf_content(&m.content) {
        Some((title, props)) => (title, model_styles(&props.styles)),
        None => (m.text()?.to_owned(), Vec::new()),
    };
    Some(
        RichText {
            text,
            styles,
            mentions,
            quote: None,
        }
        .sanitized(),
    )
}

#[cfg(test)]
/// [`rich_text`] as a body: [`MessageBody::RichText`] when it has styles or mentions, else
/// [`MessageBody::Text`].
pub fn rich_body(m: &GroupMsg) -> Option<zalor_model::MessageBody> {
    let rich = rich_text(m)?;
    Some(if rich.is_plain() {
        zalor_model::MessageBody::Text(rich.text)
    } else {
        zalor_model::MessageBody::RichText(rich)
    })
}

/// Wire styles (codes joined by `,`) as one model style per known code.
pub fn model_styles(wire: &[StyleWire]) -> Vec<TextStyle> {
    wire.iter()
        .flat_map(|w| {
            w.codes().filter_map(|c| {
                StyleKind::parse(c).map(|kind| TextStyle {
                    start: w.start,
                    len: w.len,
                    kind,
                })
            })
        })
        .collect()
}

// ---- send --------------------------------------------------------------------------------------

/// Model styles as wire entries: one per range, its codes joined by `,` (as PC sends them),
/// ordered by start.
pub fn wire_styles(styles: &[TextStyle]) -> Vec<StyleWire> {
    let mut by_range: BTreeMap<(u32, u32), Vec<String>> = BTreeMap::new();
    for s in styles {
        by_range
            .entry((s.start, s.len))
            .or_default()
            .push(s.kind.code());
    }
    by_range
        .into_iter()
        .map(|((start, len), codes)| StyleWire {
            start,
            len,
            st: codes.join(","),
        })
        .collect()
}

pub fn wire_mentions(mentions: &[Mention]) -> Vec<MentionWire> {
    mentions
        .iter()
        .map(|m| MentionWire {
            pos: m.pos,
            len: m.len,
            uid: m.uid.clone(),
            kind: m.wire_type(),
        })
        .collect()
}

/// `qmsgAttach` for a quoted non-text message, from its item as received: the content object
/// with the URL keys PC/zca-js add (`thumbUrl`, `oriUrl`, `normalUrl`).
fn quote_attach(m: &GroupMsg) -> Option<String> {
    let mut obj = m.content.as_object()?.clone();
    let get = |obj: &serde_json::Map<String, Value>, k: &str| {
        obj.get(k).and_then(Value::as_str).map(str::to_owned)
    };
    if let Some(thumb) = get(&obj, "thumb") {
        obj.insert("thumbUrl".into(), thumb.into());
    }
    if let Some(href) = get(&obj, "href") {
        obj.insert("oriUrl".into(), href.clone().into());
        obj.insert("normalUrl".into(), href.into());
    }
    serde_json::to_string(&obj).ok()
}

fn quote_wire<T: Transport + 'static>(live: &Live<T>, group: Option<&str>, q: &Quote) -> QuoteWire {
    let recent = group.and_then(|g| live.find_recent(g, q.msg.as_str()));
    let owner = q.owner.as_str();
    QuoteWire {
        owner: if owner == live.uid {
            live.uid.clone()
        } else {
            owner.to_owned()
        },
        msg_id: q.msg.as_str().to_owned(),
        cli_msg_id: recent
            .as_ref()
            .map(|m| m.cli_msg_id.as_str().to_owned())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| q.cli_msg_id.to_string()),
        msg_type: q.msg_type,
        ts: q.ts.millis(),
        text: q.text.clone(),
        attach: recent
            .as_ref()
            .filter(|_| q.msg_type != zalo_client::api::composer::CLIENT_MSG_TEXT)
            .and_then(quote_attach),
    }
}

fn ack<T: Transport + 'static>(
    live: &Live<T>,
    conv: ConvId,
    local_id: LocalId,
    result: zalo_client::Result<SendResult>,
) {
    live.emit(match result {
        Ok(sent) if !sent.msg_id.is_empty() => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        },
        Ok(_) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason: "the server returned no message id".into(),
        },
        Err(e) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason: e.to_string(),
        },
    });
}

fn e2ee_ack<T: Transport + 'static>(
    live: &Live<T>,
    conv: ConvId,
    local_id: LocalId,
    result: Result<MsgId, String>,
) {
    live.emit(match result {
        Ok(server_id) => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id,
            ts: map::now(),
        },
        Err(reason) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason,
        },
    });
}

fn client_id(local_id: LocalId) -> i64 {
    // The model's local ids are millisecond timestamps, the shape of Zalo's clientId.
    i64::try_from(local_id.0).unwrap_or(i64::MAX)
}

/// [`send_rich`] in an E2EE chat: the same text, styles and quote, encrypted per device.
async fn send_rich_e2ee<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    message: &str,
    styles: Vec<StyleWire>,
    quote: Option<Quote>,
) -> Result<MsgId, String> {
    let props = (!styles.is_empty())
        .then(|| zalo_client::api::composer::TextProperties { styles, ver: 0 }.to_json());
    let Some(q) = quote else {
        return super::e2ee::send_styled(live, peer, client_id, message, props.as_deref()).await;
    };
    let w = quote_wire(live, None, &q);
    let fields = zalo_e2ee::outgoing::QuoteFields {
        msg: w.text.clone(),
        attach: w.attach.clone().unwrap_or_default(),
        owner_name: String::new(),
        owner_global_id: String::new(),
        msg_id: w.msg_id.clone(),
        cli_msg_id: w.cli_msg_id.clone(),
        msg_type: w.msg_type,
        ts: w.ts,
    };
    super::e2ee::attach::send_quote(
        live,
        peer,
        client_id,
        message,
        props.as_deref(),
        &w.owner,
        fields,
    )
    .await
}

async fn send_rich<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    text: RichText,
    quote: Option<Quote>,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    let api = &live.api;
    let codec = &live.codec;
    let client_id = client_id(local_id);
    let styles = wire_styles(&text.styles);
    let message = text.text.clone();
    if kind == ThreadKind::User && super::e2ee::attach::is_peer(&live, &id) {
        let result = send_rich_e2ee(&live, &id, client_id, &message, styles, quote).await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    let result = match (kind, quote) {
        (ThreadKind::Group, Some(q)) => {
            let call = SendGroupQuote {
                quote: quote_wire(&live, Some(&id), &q),
                grid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: wire_mentions(&text.mentions),
                },
            };
            api.call_api(&call, codec).await
        }
        (ThreadKind::User, Some(q)) => {
            let call = SendUserQuote {
                quote: quote_wire(&live, None, &q),
                toid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: Vec::new(),
                },
            };
            api.call_api(&call, codec).await
        }
        (ThreadKind::Group, None) if !text.mentions.is_empty() => {
            let call = SendGroupMention {
                grid: id,
                message,
                client_id,
                extras: RichExtras {
                    styles,
                    mentions: wire_mentions(&text.mentions),
                },
            };
            api.call_api(&call, codec).await
        }
        (ThreadKind::Group, None) => {
            let call = SendGroupStyled {
                grid: id,
                message,
                client_id,
                styles,
            };
            api.call_api(&call, codec).await
        }
        (ThreadKind::User, None) => {
            let call = SendUserStyled {
                toid: id,
                message,
                client_id,
                styles,
            };
            api.call_api(&call, codec).await
        }
    };
    ack(&live, conv, local_id, result);
}

async fn send_sticker<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    sticker: StickerInfo,
) {
    let Some((kind, id)) = map::parse_conv(&conv).map(|(k, i)| (k, i.to_owned())) else {
        return;
    };
    let sticker_ref = StickerRef {
        id: i64::try_from(sticker.id).unwrap_or_default(),
        cate_id: i64::try_from(sticker.cate_id).unwrap_or_default(),
        kind: sticker.kind,
    };
    let client_id = client_id(local_id);
    if kind == ThreadKind::User && super::e2ee::attach::is_peer(&live, &id) {
        let result = super::e2ee::attach::send_sticker(
            &live,
            &id,
            client_id,
            sticker_ref.id,
            sticker_ref.cate_id,
            sticker_ref.kind,
        )
        .await;
        return e2ee_ack(&live, conv, local_id, result);
    }
    let result = match kind {
        ThreadKind::Group => {
            let call = SendGroupSticker {
                sticker: sticker_ref,
                client_id,
                grid: id,
            };
            live.api.call_api(&call, &live.codec).await
        }
        ThreadKind::User => {
            let call = SendSticker {
                sticker: sticker_ref,
                client_id,
                toid: id,
            };
            live.api.call_api(&call, &live.codec).await
        }
    };
    ack(&live, conv, local_id, result);
}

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
    let mut profiles = Vec::new();
    for chunk in info.mem_ver_list.chunks(MEMBERS_PER_CALL) {
        let call = GetGroupMembers {
            friend_pversion_map: chunk.to_vec(),
        };
        match live.api.call_api(&call, &live.codec).await {
            Ok(r) => profiles.extend(r.profiles.into_iter().map(|(uid, p)| {
                let name = if p.display_name.is_empty() {
                    p.zalo_name.clone()
                } else {
                    p.display_name.clone()
                };
                Profile {
                    user_id: UserId::new(uid),
                    display_name: name,
                    avatar_url: (!p.avatar.is_empty()).then(|| p.avatar.clone()),
                }
            })),
            Err(e) => log::warn!("member profiles of {group}: {e}"),
        }
    }
    // The same answer carries the group's switches: who may send, pin, create polls and notes,
    // and whether admins' messages are highlighted. The composer and the log need them as soon
    // as the group is open, not only once the group tools are.
    if let Some(setting) = &info.setting {
        live.emit(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
            conv: conv.clone(),
            settings: super::group_admin::from_api_setting(setting),
        }));
    }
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

fn sticker_info(d: &StickerDetail) -> Option<StickerInfo> {
    let id = d.id.as_u64()?;
    Some(StickerInfo {
        id,
        cate_id: d.cate_id.as_u64().unwrap_or_default(),
        kind: d.kind,
        url: Some(
            d.still_url()
                .map_or_else(|| sticker_url_by_id(id), str::to_owned),
        ),
        sprite_url: Some(d.sticker_sprite_url.clone()).filter(|s| !s.is_empty()),
        text: d.text.clone(),
    })
}

/// The stored sticker store of this session's account (empty without a data directory).
fn sticker_store<T>(live: &Live<T>) -> sticker_store::StickerStore {
    live.sync_root
        .as_deref()
        .map(|root| sticker_store::load(root, &live.uid))
        .unwrap_or_default()
}

fn save_sticker_store<T>(live: &Live<T>, store: &sticker_store::StickerStore) {
    if let Some(root) = live.sync_root.as_deref() {
        sticker_store::save(root, &live.uid, store);
    }
}

fn now_ms() -> u64 {
    u64::try_from(map::now().millis()).unwrap_or(0)
}

async fn load_packs<T: Transport + 'static>(live: Arc<Live<T>>) {
    let mine = match live.api.call_api(&GetMyStickerPacks, &live.codec).await {
        Ok(r) => r,
        Err(e) => return failed(&live, ComposerLoad::StickerPacks, e),
    };
    // The list version stands in for `ver_sticker_cate_list`: an unchanged list under a day
    // old is shown from the store, without the per-pack calls.
    let list_version = mine.version.to_string();
    let mut store = sticker_store(&live);
    if let Some(stored) = store.packs_fresh(&list_version, now_ms()) {
        let packs = stored
            .iter()
            .map(|p| StickerPack {
                id: p.id,
                name: p.name.clone(),
                icon_url: p.icon_url.clone(),
            })
            .collect();
        return live.emit(ClientEvent::StickerPacksLoaded(packs));
    }
    let ids: Vec<u64> = mine
        .sticker_cates
        .iter()
        .filter_map(zalo_client::api::NumStr::as_u64)
        .take(MAX_PACKS)
        .collect();
    let tasks: Vec<_> = ids
        .iter()
        .map(|&cid| {
            let live = Arc::clone(&live);
            tokio::spawn(async move {
                live.api
                    .call_api(&GetStickerPackInfo { cid }, &live.codec)
                    .await
            })
        })
        .collect();
    let mut packs = Vec::new();
    for (cid, task) in ids.into_iter().zip(tasks) {
        let info = task.await.ok().and_then(Result::ok);
        let name = info
            .as_ref()
            .map(|i| i.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Pack {cid}"));
        let icon_url = info.and_then(|i| {
            [i.icon_url, i.thumb_url, i.icon_preview]
                .into_iter()
                .find(|u| !u.is_empty())
        });
        packs.push(StickerPack {
            id: cid,
            name,
            icon_url,
        });
    }
    store.set_packs(
        &list_version,
        packs
            .iter()
            .map(|p| sticker_store::StoredPack {
                id: p.id,
                name: p.name.clone(),
                icon_url: p.icon_url.clone(),
            })
            .collect(),
        now_ms(),
    );
    save_sticker_store(&live, &store);
    live.emit(ClientEvent::StickerPacksLoaded(packs));
}

async fn load_pack<T: Transport + 'static>(live: Arc<Live<T>>, pack: u64) {
    let mut store = sticker_store(&live);
    if let Some(stored) = store.pack_fresh(pack, now_ms()) {
        let stickers = stored.iter().map(stored_info).collect();
        return live.emit(ClientEvent::StickersLoaded { pack, stickers });
    }
    match live
        .api
        .call_api(&GetPackStickers { cid: pack }, &live.codec)
        .await
    {
        Ok(list) => {
            let items: Vec<sticker_store::StoredSticker> = list
                .iter()
                .filter_map(|d| {
                    let i = sticker_info(d)?;
                    Some(sticker_store::StoredSticker {
                        id: i.id,
                        cate_id: i.cate_id,
                        kind: i.kind,
                        url: i.url,
                        sprite_url: i.sprite_url,
                        text: i.text,
                        checksum: d.checksum.clone(),
                    })
                })
                .collect();
            let stickers = items.iter().map(stored_info).collect();
            store.set_pack(pack, items, now_ms());
            save_sticker_store(&live, &store);
            live.emit(ClientEvent::StickersLoaded { pack, stickers });
        }
        Err(e) => failed(&live, ComposerLoad::Stickers(pack), e),
    }
}

/// A stored sticker as the model's; its sprite sheet's checksum is registered for
/// [`sticker_store::download_verified`] on the way.
fn stored_info(s: &sticker_store::StoredSticker) -> StickerInfo {
    if let Some(url) = &s.sprite_url {
        sticker_store::checks().register(url, &s.checksum);
    }
    StickerInfo {
        id: s.id,
        cate_id: s.cate_id,
        kind: s.kind,
        url: s.url.clone(),
        sprite_url: s.sprite_url.clone(),
        text: s.text.clone(),
    }
}

async fn search<T: Transport + 'static>(live: Arc<Live<T>>, keyword: String) {
    let call = SearchStickers {
        keyword: keyword.clone(),
        limit: SEARCH_LIMIT,
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(hits) => live.emit(ClientEvent::StickerSearchLoaded {
            keyword,
            stickers: hits
                .iter()
                .filter_map(|h| {
                    let id = h.sticker_id.as_u64()?;
                    Some(StickerInfo {
                        id,
                        cate_id: h.cate_id.as_u64().unwrap_or_default(),
                        kind: h.kind,
                        url: Some(sticker_url_by_id(id)),
                        sprite_url: None,
                        text: String::new(),
                    })
                })
                .collect(),
        }),
        Err(e) => failed(&live, ComposerLoad::Search(keyword), e),
    }
}

async fn load_quick<T: Transport + 'static>(live: Arc<Live<T>>) {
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
                })
            })
            .collect(),
    ));
}

/// Runs a composer command (the composer arm of `Runner::command`).
pub fn command<T: Transport + 'static>(
    live: Option<Arc<Live<T>>>,
    emit: impl Fn(ClientEvent),
    command: Command,
) {
    let Some(live) = live else {
        match command {
            Command::SendRich { conv, local_id, .. }
            | Command::SendSticker { conv, local_id, .. } => {
                emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: "not signed in".into(),
                });
            }
            Command::LoadGroupMembers { .. }
            | Command::LoadStickerPacks
            | Command::LoadStickers { .. }
            | Command::SearchStickers { .. }
            | Command::LoadQuickMessages => {}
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
            tokio::spawn(send_rich(live, conv, local_id, text, quote));
        }
        Command::SendSticker {
            conv,
            local_id,
            sticker,
        } => {
            tokio::spawn(send_sticker(live, conv, local_id, sticker));
        }
        Command::LoadGroupMembers { conv } => {
            if let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) {
                let group = group.to_owned();
                tokio::spawn(load_members(live, conv, group));
            }
        }
        Command::LoadStickerPacks => {
            tokio::spawn(load_packs(live));
        }
        Command::LoadStickers { pack } => {
            tokio::spawn(load_pack(live, pack));
        }
        Command::SearchStickers { keyword } => {
            tokio::spawn(search(live, keyword));
        }
        Command::LoadQuickMessages => {
            tokio::spawn(load_quick(live));
        }
        other => log::warn!("not a composer command: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zalor_model::MessageBody;

    fn msg(v: Value) -> GroupMsg {
        zalo_client::api::from_value_lenient(v).unwrap()
    }

    #[test]
    fn rtf_and_mentions_map_to_rich_text() {
        let m = msg(json!({
            "msgId": "1", "cliMsgId": "2", "msgType": "webchat", "uidFrom": "7", "ts": "1",
            "content": {"action": "rtf", "title": "Chào @An nhé",
                        "params": "{\"styles\":[{\"start\":0,\"len\":4,\"st\":\"b,c_db342e\"},{\"start\":9,\"len\":3,\"st\":\"zz\"}],\"ver\":1}"},
            "mentions": [{"uid": "42", "pos": 5, "len": 3, "type": 0}]
        }));
        let Some(MessageBody::RichText(r)) = rich_body(&m) else {
            panic!("{:?}", rich_body(&m));
        };
        assert_eq!(r.text, "Chào @An nhé");
        let codes: Vec<String> = r.styles.iter().map(|s| s.kind.code()).collect();
        assert_eq!(codes, ["b", "c_db342e"], "unknown codes are dropped");
        assert_eq!(r.mentions[0].uid, "42");
        assert_eq!(r.mentions[0].kind, MentionKind::User);

        let plain = msg(json!({"msgId": "1", "content": "xin chào", "msgType": "webchat"}));
        assert_eq!(
            rich_body(&plain),
            Some(MessageBody::Text("xin chào".into()))
        );
        let sticker = msg(json!({"msgId": "1", "content": {"id": 1}, "msgType": "chat.sticker"}));
        assert_eq!(rich_body(&sticker), None);
    }

    #[test]
    fn styles_on_one_range_are_joined_like_pc() {
        let styles = [
            TextStyle {
                start: 4,
                len: 2,
                kind: StyleKind::Italic,
            },
            TextStyle {
                start: 0,
                len: 4,
                kind: StyleKind::Bold,
            },
            TextStyle {
                start: 0,
                len: 4,
                kind: StyleKind::Color(0x0015_a85f),
            },
        ];
        let wire = wire_styles(&styles);
        assert_eq!(
            wire,
            vec![
                StyleWire {
                    start: 0,
                    len: 4,
                    st: "b,c_15a85f".into()
                },
                StyleWire {
                    start: 4,
                    len: 2,
                    st: "i".into()
                },
            ]
        );
        assert_eq!(model_styles(&wire).len(), 3);
    }

    #[test]
    fn mentions_go_out_with_all_as_type_1() {
        let w = wire_mentions(&[Mention {
            uid: Mention::ALL_UID.into(),
            pos: 0,
            len: 4,
            kind: MentionKind::All,
        }]);
        assert_eq!(w[0].kind, 1);
        assert_eq!(w[0].uid, "-1");
    }
}
