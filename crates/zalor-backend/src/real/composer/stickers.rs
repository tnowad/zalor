//! The sticker picker: packs, favourites, search and suggestions.

use super::{
    Arc, ClientEvent, Command, ComposerLoad, GetMyStickerPacks, GetPackStickers,
    GetStickerCatalogue, GetStickerDetail, GetStickerPackInfo, GetStickerSuggestKeywords, Live,
    MAX_PACKS, MAX_STORE_PACKS, PackEdit, SEARCH_LIMIT, SearchStickers, StickerDetail, StickerInfo,
    StickerPack, StickerPackInfo, SuggestStickers, Transport, UpdateMyStickerPacks, failed, now_ms,
    sticker_store, sticker_url_by_id,
};

pub(super) fn sticker_info(d: &StickerDetail) -> Option<StickerInfo> {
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
        total_frames: u32::try_from(d.total_frames).unwrap_or(0),
        interval_ms: u32::try_from(d.duration).unwrap_or(0),
        fkey: d.fkey.and_then(|k| u32::try_from(k).ok()).unwrap_or(0),
    })
}

/// The stored form of `info`; `checksum` is the sprite sheet's MD5 (empty when none).
pub(super) fn to_stored(i: &StickerInfo, checksum: &str) -> sticker_store::StoredSticker {
    sticker_store::StoredSticker {
        id: i.id,
        cate_id: i.cate_id,
        kind: i.kind,
        url: i.url.clone(),
        sprite_url: i.sprite_url.clone(),
        text: i.text.clone(),
        total_frames: i.total_frames,
        interval_ms: i.interval_ms,
        fkey: i.fkey,
        checksum: checksum.to_owned(),
    }
}

/// Saves the favourites, keeping the checksums the store knows.
pub(super) fn save_favorites<T>(live: &Live<T>, list: &[StickerInfo]) {
    let mut store = sticker_store(live);
    let items = list
        .iter()
        .map(|i| {
            let sum = store
                .find(i.id)
                .or_else(|| store.recent().iter().find(|s| s.id == i.id))
                .or_else(|| store.favorites().iter().find(|s| s.id == i.id))
                .map(|s| s.checksum.clone())
                .unwrap_or_default();
            to_stored(i, &sum)
        })
        .collect::<Vec<_>>();
    if let Some(root) = live.sync_root.as_deref() {
        let kept = items.clone();
        live.fence
            .write(|| super::my_stickers::save_favorites(root, &live.uid, kept));
    }
    // Also where earlier versions look.
    store.set_favorites(items);
    save_sticker_store(live, &store);
}

/// The store: the catalogue's JSON file, or its inline copy when that cannot be read.
pub(super) async fn load_store<T: Transport + 'static>(live: Arc<Live<T>>) {
    let catalogue = match live.api.call_api(&GetStickerCatalogue, &live.codec).await {
        Ok(c) => c,
        Err(e) => return failed(&live, ComposerLoad::StickerStore, e),
    };
    let mut list = None;
    let url = catalogue.data_url.replacen("http://", "https://", 1);
    if url.starts_with("https://") {
        let cache = super::super::media_cache::MediaCache::global();
        list = super::super::fetch_body(&live, cache, &url, &url)
            .await
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok());
    }
    let packs: Vec<StickerPack> = catalogue
        .packs(list.as_ref().unwrap_or(&catalogue.data))
        .into_iter()
        .filter_map(|info| {
            let id = info.id.as_u64()?;
            Some(store_pack(id, Some(info)))
        })
        .take(MAX_STORE_PACKS)
        .collect();
    if packs.is_empty() {
        return failed(&live, ComposerLoad::StickerStore, "the store list is empty");
    }
    live.emit(ClientEvent::StickerStoreLoaded(packs));
}

/// A pack as the model shows it, from what is known about it.
pub(super) fn store_pack(id: u64, info: Option<StickerPackInfo>) -> StickerPack {
    let name = info
        .as_ref()
        .map(|i| i.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Pack {id}"));
    let total = info
        .as_ref()
        .map_or(0, |i| usize::try_from(i.total_image).unwrap_or(0));
    let icon_url = info.and_then(|i| {
        [i.icon_url, i.thumb_url, i.icon_preview]
            .into_iter()
            .find(|u| !u.is_empty())
    });
    StickerPack {
        id,
        name,
        icon_url,
        total,
    }
}

/// Applies `edit` to the server's pack list as it is now, then reads it again.
pub(super) async fn edit_packs<T: Transport + 'static>(live: Arc<Live<T>>, edit: PackEdit) {
    let mine = match live.api.call_api(&GetMyStickerPacks, &live.codec).await {
        Ok(r) => r,
        Err(e) => return failed(&live, ComposerLoad::PackEdit, e),
    };
    let mut ids: Vec<u64> = mine
        .sticker_cates
        .iter()
        .filter_map(zalo_client::api::NumStr::as_u64)
        .collect();
    // An entry that is not read would be dropped from the account by the update.
    if ids.len() != mine.sticker_cates.len() {
        return failed(&live, ComposerLoad::PackEdit, "unreadable pack list");
    }
    if edit.apply(&mut ids) {
        let update = UpdateMyStickerPacks {
            version: mine.version,
            cates: ids,
        };
        if let Err(e) = live.api.call_api(&update, &live.codec).await {
            return failed(&live, ComposerLoad::PackEdit, e);
        }
    }
    // The stored list is dropped: the order can change without the version doing so.
    let mut store = sticker_store(&live);
    store.forget_pack_list();
    save_sticker_store(&live, &store);
    load_packs(live).await;
}

/// Puts `sticker` first among the account's recently used stickers on disk.
pub(super) fn remember_recent<T>(live: &Live<T>, sticker: &StickerInfo) {
    let mut store = sticker_store(live);
    let mut recent: Vec<StickerInfo> = store.recent().iter().map(stored_info).collect();
    zalor_model::sticker::push_recent(&mut recent, sticker);
    let sum = |id: u64| {
        store
            .find(id)
            .or_else(|| store.recent().iter().find(|s| s.id == id))
            .map(|s| s.checksum.clone())
            .unwrap_or_default()
    };
    let items = recent.iter().map(|i| to_stored(i, &sum(i.id))).collect();
    store.set_recent(items);
    save_sticker_store(live, &store);
}

/// The stored sticker store of this session's account (empty without a data directory).
pub(super) fn sticker_store<T>(live: &Live<T>) -> sticker_store::StickerStore {
    live.sync_root
        .as_deref()
        .map(|root| sticker_store::load(root, &live.uid))
        .unwrap_or_default()
}

pub(super) fn save_sticker_store<T>(live: &Live<T>, store: &sticker_store::StickerStore) {
    if let Some(root) = live.sync_root.as_deref() {
        live.fence
            .write(|| sticker_store::save(root, &live.uid, store));
    }
}

pub(super) async fn load_packs<T: Transport + 'static>(live: Arc<Live<T>>) {
    // The recently used stickers are local: the Recent tab does not wait for the network.
    let recent: Vec<StickerInfo> = sticker_store(&live)
        .recent()
        .iter()
        .map(stored_info)
        .collect();
    live.emit(ClientEvent::RecentStickersLoaded(recent));
    let favorites = live
        .sync_root
        .as_deref()
        .and_then(|root| super::my_stickers::kept(root, &live.uid).favorites)
        .unwrap_or_else(|| sticker_store(&live).favorites().to_vec())
        .iter()
        .map(stored_info)
        .collect();
    live.emit(ClientEvent::FavoriteStickersLoaded(favorites));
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
                total: p.total,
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
        packs.push(store_pack(cid, task.await.ok().and_then(Result::ok)));
    }
    store.set_packs(
        &list_version,
        packs
            .iter()
            .map(|p| sticker_store::StoredPack {
                id: p.id,
                name: p.name.clone(),
                icon_url: p.icon_url.clone(),
                total: p.total,
            })
            .collect(),
        now_ms(),
    );
    save_sticker_store(&live, &store);
    live.emit(ClientEvent::StickerPacksLoaded(packs));
}

pub(super) async fn load_pack<T: Transport + 'static>(live: Arc<Live<T>>, pack: u64) {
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
                .filter_map(|d| Some(to_stored(&sticker_info(d)?, &d.checksum)))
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
pub(super) fn stored_info(s: &sticker_store::StoredSticker) -> StickerInfo {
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
        total_frames: s.total_frames,
        interval_ms: s.interval_ms,
        fkey: s.fkey,
    }
}

/// The stickers `(cate_id, id, type)` as catalogue stickers: those the store knows, the rest
/// asked for in parallel (`getStickerIfNotExist`); one that cannot be asked for is shown as the
/// still picture by id.
pub(super) async fn resolve_stickers<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    wanted: Vec<(u64, u64, i64)>,
) -> Vec<StickerInfo> {
    let mut store = sticker_store(live);
    let mut tasks = Vec::new();
    for &(cate_id, id, kind) in &wanted {
        if let Some(stored) = store.find(id) {
            tasks.push((cate_id, id, kind, None, Some(stored_info(stored))));
            continue;
        }
        let live = Arc::clone(live);
        let task = tokio::spawn(async move {
            live.api
                .call_api(&GetStickerDetail { sid: id }, &live.codec)
                .await
        });
        tasks.push((cate_id, id, kind, Some(task), None));
    }
    let mut found = Vec::new();
    let mut changed = false;
    for (cate_id, id, kind, task, known) in tasks {
        let mut info = known;
        if let Some(task) = task
            && let Some(detail) = task.await.ok().and_then(Result::ok)
            && let Some(i) = sticker_info(&detail)
        {
            let stored = to_stored(&i, &detail.checksum);
            info = Some(stored_info(&stored));
            store.set_single(stored);
            changed = true;
        }
        found.push(info.unwrap_or_else(|| StickerInfo {
            id,
            cate_id,
            kind,
            url: Some(sticker_url_by_id(id)),
            ..StickerInfo::default()
        }));
    }
    if changed {
        save_sticker_store(live, &store);
    }
    found
}

pub(super) fn hit_ids(hits: &[zalo_client::api::composer::StickerHit]) -> Vec<(u64, u64, i64)> {
    hits.iter()
        .filter_map(|h| {
            Some((
                h.cate_id.as_u64().unwrap_or_default(),
                h.sticker_id.as_u64()?,
                h.kind,
            ))
        })
        .collect()
}

pub(super) async fn search<T: Transport + 'static>(live: Arc<Live<T>>, keyword: String) {
    let call = SearchStickers {
        keyword: keyword.clone(),
        limit: SEARCH_LIMIT,
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(hits) => {
            let stickers = resolve_stickers(&live, hit_ids(&hits)).await;
            live.emit(ClientEvent::StickerSearchLoaded { keyword, stickers });
        }
        Err(e) => failed(&live, ComposerLoad::Search(keyword), e),
    }
}

/// One sticker's detail for a message that shows it. A failure shows the still picture by id
/// (and is not asked again).
pub(super) async fn load_sticker<T: Transport + 'static>(
    live: Arc<Live<T>>,
    cate_id: u64,
    id: u64,
) {
    let stickers = resolve_stickers(&live, vec![(cate_id, id, 0)]).await;
    for s in stickers {
        live.emit(ClientEvent::StickerLoaded(s));
    }
}

/// A pack's name and size, for the dialog a sticker message opens. An empty answer means the
/// pack does not exist.
pub(super) async fn load_pack_info<T: Transport + 'static>(live: Arc<Live<T>>, id: u64) {
    match live
        .api
        .call_api(&GetStickerPackInfo { cid: id }, &live.codec)
        .await
    {
        Ok(info) if !info.name.is_empty() => {
            live.emit(ClientEvent::StickerPackLoaded(StickerPack {
                id,
                name: info.name.clone(),
                total: usize::try_from(info.total_image).unwrap_or(0),
                icon_url: [info.icon_url, info.thumb_url, info.icon_preview]
                    .into_iter()
                    .find(|u| !u.is_empty()),
            }));
        }
        Ok(_) => failed(&live, ComposerLoad::PackInfo(id), "no such sticker pack"),
        Err(e) => failed(&live, ComposerLoad::PackInfo(id), e),
    }
}

/// The words stickers are suggested for while typing (`suggest/keywords`).
pub(super) async fn load_suggest_keywords<T: Transport + 'static>(live: Arc<Live<T>>) {
    match live
        .api
        .call_api(&GetStickerSuggestKeywords, &live.codec)
        .await
    {
        Ok(k) => live.emit(ClientEvent::SuggestKeywordsLoaded {
            keywords: k.keywords,
            max_words: k.word_search,
        }),
        Err(e) => failed(&live, ComposerLoad::SuggestKeywords, e),
    }
}

/// The stickers suggested for a typed keyword (`suggest/stickers`, the first few).
pub(super) async fn suggest_stickers<T: Transport + 'static>(live: Arc<Live<T>>, keyword: String) {
    let call = SuggestStickers {
        keyword: keyword.clone(),
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(r) => {
            let mut wanted = hit_ids(&r.sugg_sticker);
            wanted.truncate(zalor_model::sticker::MAX_SUGGESTED);
            let stickers = resolve_stickers(&live, wanted).await;
            live.emit(ClientEvent::StickerSuggestionsLoaded { keyword, stickers });
        }
        Err(e) => failed(&live, ComposerLoad::Suggest(keyword), e),
    }
}

/// The sticker panel's loads, the favourites, the store and the pack list's changes.
pub(super) fn sticker_command<T: Transport + 'static>(live: Arc<Live<T>>, command: Command) {
    match command {
        Command::LoadStickerPacks => {
            tokio::spawn(load_packs(live));
        }
        Command::LoadStickers { pack } => {
            tokio::spawn(load_pack(live, pack));
        }
        Command::SearchStickers { keyword } => {
            tokio::spawn(search(live, keyword));
        }
        Command::SetFavoriteStickers(list) => save_favorites(&live, &list),
        Command::LoadStickerStore => {
            tokio::spawn(load_store(live));
        }
        Command::EditStickerPacks(change) => {
            tokio::spawn(edit_packs(live, change));
        }
        _ => {}
    }
}
