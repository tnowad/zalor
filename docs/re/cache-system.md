# The official Zalo PC client's cache system, and what zalor does about it

Map of every cache layer of the Zalo PC app (Linux build, `zpw_ver` 698) and how zalor lines up.
Sources: the unpacked bundles under `~/Projects/zalo-for-linux/app/` (`pc-dist/compact-app-pc.*.js`
= **CA**, `main-dist/main.js` = **MAIN**; minified, so citations are class/method/constant names
plus the byte offset in the file, which survives only for this build) and the on-disk layout of
`~/.config/ZaloData/` on a machine where the app was used. Table schemas were read from the
unencrypted SQLite files (`.schema` only); **no row contents were read**, only row counts. No
network call and no websocket was used.

Tags: **[C]** read in the bundle; **[D]** seen on disk; **[I]** inferred.

---

## 1. Overview of the layers

```
renderer memory ──► DAL / SQLite (per account) ──► server
   MessageCache        Index.db  Core/Message/*.db        getlg/getmg/getfriends/...
   group/profile maps  Media.db  Res.db  Sync.db ...
   LRUs                localStorage (versions, cursors, timestamps)
                       Cache Storage / Chromium cache (images, avatars)
                       media/<uid>/ (files, stickers), resp_cache (404 bloom)
                       ftsm_<uid>.db (search index)
```

Two principles run through all of it:

1. **Render from the local store, refresh in the background.** The conversation list, group and
   friend data come from the store on start-up; the server is asked only when a *version* or a
   *timestamp* says the entry may be stale.
2. **Versions beat TTLs.** The server hands out version numbers (`getlg/v4` `gridVerMap`, `getprofiles/v2`
   `phonebook_version`, login `extra_ver.{friend,alias,block_friend,conv_label,ver_sticker_cate_list,...}`
   [CA@8384894]) and the client compares them with the stored ones; time-based refreshes are the
   fallback.

## 2. On-disk layout [D]

`~/.config/ZaloData/` (Electron `userData`; `Partitions/zalo` is the renderer's Chromium profile):

| Path | What | Size seen |
|---|---|---|
| `Database/_production/<uid>/Core/Index.db` | conversations, groups, friends, labels, stickers, quick messages, ... (section 3) | 1.9 MB |
| `Database/_production/<uid>/Core/Message/<n>.db` | messages, **sharded** (272 files for 262 conversations; the name is a conversation id) | 116 MB |
| `Database/_production/<uid>/Meta.db` | `partition_key(database, table, key, value)`: which shard holds which message key | 12 KB |
| `Database/_production/<uid>/{Media,Res,Sync,MsgInfo,Reaction,E2ee}.db` | media index, resource LRU, missing-range log, receipts/threads, reactions, E2EE | Media 49 MB |
| `Database/_production/{Storage,SecureLocalstorage,Qos,Trust}.db`, `Migrate/Subjects.db`, `Encrypt/DBState.db` | shared (all accounts): `info-cache`, `retry-cache`, `friend-blocked`, `db-stchecksum`, `cocos-res`; secrets; QoS logs; trust keys | |
| `database-config.json` | migration state, `sh_sqlite_m_d` per account | |
| `ftsm_<uid>.db` (+ `-wal`) | full-text search index, one per account | 18 MB |
| `media/<uid>/{sticker,ZaloDownloads}` | downloaded stickers and files | 45 MB |
| `resp_cache/404/0.zsys` | bloom filter of URLs that answered 404 | 1.4 MB |
| `Partitions/zalo/{Cache,IndexedDB,Local Storage,Session Storage}` | Chromium HTTP cache (images), IndexedDB (`zidb_bu`), localStorage (per-user version/cursor keys) | |
| `Cache/Cache_Data` | the default-session Chromium HTTP cache | 41 MB |

Per-account separation: databases live under `<uid>/` and localStorage keys are prefixed with the
uid (`<uid>_...`, shared keys `sh_...`). Shared tables are keyed by uid or ids that are global
anyway.

Row counts of one account [D]: `conversation` 262, `preview_message` 238, `friend` 89,
`friends_info` 150, `group` 47, `group_info` 47, `group_topics` 36, `label` 5, `sticker` 1140,
`cloud_segment` 12, `quick_message` 1.

## 3. The layers

Each entry: where, key, content, limits/eviction, TTL/version rules, read at start-up,
invalidation, per-account separation, citations.

### 3.1 Conversation list and previews

- **Where**: `Index.db` tables `conversation` (key `userId`; `lastSmsLocalId`, `firstSmsLocalId`,
  `lastActionId`, `numMsg`, `pinned`, `label`, `respondedByMe`, `outside`, `syncFromMobile`),
  `preview_message` (key `convId`: the last message of each conversation: `message`, `messageType`,
  `messageTime`, `fromUid`, `computedMessage`, `status`), `unread_conv` (`smsUnreadCount`,
  `mentionUnreadCount`, `lastProcessMsgId`, `unreadMark`), `unread_react`, `mention`, `ttlmsg`.
  Memory: the conversation list controller (`ConvListController`, event `LoadPreviewDone`).
- **Start-up**: the list is rendered from these tables (`conversation` + `preview_message`);
  `LoadPreviewDone` then preloads message caches (3.2).
- **Refresh**: `preloadconvers/get-last-msgs` (`GetLastMsgs`) carries `threadIdLocalMsgId`, a map
  `threadId -> last local msg id` the client already has (zalor sends `{}`); the reply's
  `lastActionId`/`lastActionIdOther` are stored (`conversation.lastActionId`, localStorage
  `acv2_<uid>`, `ac_<uid>`, `aco_<uid>`, `actrv2`, `actr`, `actro`). Pins, "Other" tab, hidden chats
  and labels are separate versioned lists (`ver_pin`, `<uid>_lbl_ver`, `ver_bl_friend`).
- **Invalidation**: realtime `clearUnreads`, the control queue (cmd 601 `reset_cloud_old`,
  `processCtrlEvents` [CA@19520765]) and message events update rows in place.
- **Limits**: none (rows live until the conversation is deleted or `roll_msg` prunes data older than
  `expired_time` 12096e5 = 14 days when `roll_msg.enable`, default off [CA@8512679]).

### 3.2 Messages: memory cache, local DB, cloud segments

- **Memory** (`MessageCache`, per conversation; CA@8186800-8204900): `_messages` array +
  `_mapMsgId`/`_mapKeyToMsgId`; an LRU of conversations (`new u.a(h.default.new_msgcache.max_conv)`).
  Config `new_msgcache` [CA@8521234]: `msgs_per_conv: 68` (an inactive conversation is rolled down
  to the newest 68, `_rollMessages`), `max_conv: 1000`, `preload: 15`, `verify_newer_cache: true`,
  `jump_enable_clear_cache: true`. Separate render-side cap `core_conf.ui_msg_cache_size: 100`
  [CA@8464268] and `msg_cache_limit: 500` [CA@8517833].
- **Start-up preload**: on `ConvEvents.LoadPreviewDone` the first `preload` (15) conversations get
  `loadCacheMessages()` = last 15 messages from the DB (`loadLastMessageFromSource`).
- **Opening a conversation** (`getLastMessagesAndLoadVerify`): returns the cached messages at once;
  unless `_verifyFromDb` is already set it reads the newest 68 from the **local DB** and merges them
  (`setNewMessages`, `LOAD_MSG_VERIFY`). `verify_newer_cache` keeps in-memory messages newer than the
  DB's newest (`getMessages`... `newer message in memory`). No network call is made for this.
- **Local DB** (`Core/Message/<conv>.db`, table `message`; key `msgId`, columns `cliMsgId`, `toUid`,
  `msgType`, `sendDttm`, `message`, `fromUid`, `status`, `quote`, `mentions`, `ttl`, `localPath`,
  `previewThumb`, `properties`, `ev`, ...). Sharding via `Meta.db partition_key`.
- **Cloud segments** (table `cloud_segment`, key `conversationId`; CA `addOrUpdateSegmentCache`,
  `mergeNewSegment`, `isVerifiedSegment` [CA@19513218], `checkVerifyId` [CA@19520765]):
  - `cloudSegmentCheck` = list of `[minMsgId, maxMsgId]` ranges known to be contiguous with the
    server; `cloudSegmentCheckAutoFetch` the same for background fetches; `cloudFirstSmsLocalId` =
    oldest message id known; `hasMore` (0 = nothing older on the server); `maxCloudMsgId`;
    `lastGetMaxRecentTs`; `lastCloudVerifiedDttm`; `lastDeletedMsgID`.
  - A page request first asks the segment manager whether the wanted range is inside a verified
    segment (`isVerifiedSegment`); if so it is served from the DB and **the cloud is not called**.
    Scrolling to the top with `hasMore == 0` and the wanted id `<= cloudFirstSmsLocalId` never
    calls the cloud. A scroll-top request is also skipped when the newest cloud id was learned
    less than `cloud.preventCloudLoadPolling` (default 3e5 = **5 min**) ago "from polling"
    (`getPreventCloudLoadPollingDuration` [CA@1614320]); identical requests within
    `preventCloudLoadSameParams` (1e4 = 10 s) are dropped.
  - Cursor/gap log: `Sync.db missing_message_range(id, convId, fromTs, toTs, reason, status)`.
  - Invalidation: ctrl event `reset_cloud_old` sets `hasMore = 1` for the listed ids
    (`processCtrlEvents`); a delete-everything action resets the segment
    (`updateLastDeleted`).
- **Persistence cadence**: writes are batched and debounced (`write_db_time: 3e4` [CA@8518157]).
- **Sync cursors for realtime**: websocket queue pull sends `{first, reqId, lastId, preIds}` with
  the last id kept per queue in localStorage (`sock_msg_<uid>`, `sock_ac_<uid>`, `sock_aco_<uid>`,
  key `last-msgid-sock`, `last-queue-poll`); `docs/re/web-api-catalog.md` section 8.

### 3.3 Groups and members

- **Where**: memory maps in the DB-facing class (`_cacheGroupInfo`, `getGroupVersion`
  [CA@3505154], `pushGroupInfoToCache`, `updateDataGroup`); tables `group` (list data: `displayName`,
  `avatar`, `version`, `totalMember`, `topMember` (first 4 only when `totalMember > 100`), `memberIds`,
  `lastUpdate`, `globalId`, `e2ee`, `status`, ...), `group_info` (`memberIds`, `adminIds`, `setting`,
  `maxMember`, `pendingApprove*`, `lastUpdate`), `group_topics` (`topics`, `boardVersion`,
  `lastFetch`). Saves are debounced 5 s, at most 100 groups per batch (`startTimerSaveDB`,
  `doSaveDBGroupList`).
- **Start-up** (`GroupWorker.init` [CA@6093000]): `_isNeedFetchGroupList`: with `enable_flow_v2`
  (default true) the group list is fetched only if the store has **no groups** or
  `key_last_fetch_group` (localStorage `<uid>_key_last_fetch_group`) is older than **7 days**
  (`Date.now() - t < 6048e5` means skip) [CA@6070586]. Otherwise everything comes from the store.
- **Version flow** (`doFetchGroupList` -> `getGroupVersion` API (= `getlg/v4`) ->
  `handleDataGroupsVersion` [CA@6092193]): for each `gridVerMap[id]` that differs from the stored
  version (or has none) the id goes to `getMultiGroupInfo` (= `getmg-v2`) with version 0; unchanged
  groups are not asked for. Then `saveLastTimeFetchGroupList()` and `startIntervalFetchGroupList()`
  schedules the next check after `group_config.interval_fetch_group_version` = **864e5 (1 day)**
  [CA@8475677]. `group_config.interval_fetch_group` = 72e5 (2 h) is the legacy flow.
- **Per-group reads** (`_doGetInfoGroupV2`): memory -> DB -> server; the server only for ids missing
  locally, for `FORCE_GET`, or when `isGetFull` and the stored `topMember.length !== totalMember`.
  `_checkSilentFetchInfo`: opening a chat (`CHAT_VIEW`) with stored full info whose `lastUpdate`
  is older than **864e5 (1 day)** triggers one silent `getmg-v2` (version 0)
  [CA@6071960]. Legacy-flow settings: `group_settings.group_info_valid_time` 2592e5 (3 days),
  `time_expired_data_group_list` 18e5 (30 min, `_isFetchGroupExpired`) [CA@8518157].
- **Invalidation**: realtime group events (`HANDLE_GROUP_EVENT` -> `_handleEventAGroup`) update the
  entry or do a fallback `getmg-v2`; error codes `GROUP_NO_EXIST`/`NO_MEMBER_IN_GROUP` add the id
  to `pushCacheNoExist` and delete the conversation (`_deleteGroupConversation`); the
  `removedsGroup` list of `getmg-v2` does the same. `timeout_force_sync_group_list` 6048e5 (7 days)
  forces a verify [CA@8494020]; `subscribe_event_group_info_change: true`.
- **Member profiles** are not in the group row: `social/group/members` is asked with
  `friend_pversion_map: ["<uid>_<ver>"]` (the group's `memVerList`) and answers
  `profiles` + `unchangeds_profile` - i.e. per-member versions, delta-only.

### 3.4 Contacts, friends and profiles

- **Where**: `Index.db` `friend` (key `userId`; `displayName`, `zaloName`, `avatar`, `isFr`,
  `isBlocked`, `lastActionTime`, `lastUpdateTime`, `lastOnlineTime`, `_lastRequestTime`, `userKey`, ...)
  and `friends_info` (profiles of non-friends seen in chats); `alias` (nicknames);
  `Storage.db info-cache(key "0_<uid>", val {"zName","avatar"})` = mini name/avatar cache;
  `friend-blocked`. Memory: the profile store (`_cacheProfileInfo`, `_cacheUidsFriends`,
  `_cacheFriendNoExist`, `_cacheLastActionTime`, module JWY6 [CA@7299227]).
- **Versions**: `z_phonebook_version` (localStorage `<uid>_z_phonebook_version`), `version_alias`,
  `ver_bl_friend`, `<uid>_ver_*`. `getprofiles/v2` takes `phonebook_version` and
  `friend_pversion_map` and answers `changed_profiles` + `unchanged_profiles` + the new
  `phonebook_version` (`getProfileFriends` [CA@11114622]); unchanged ones are merged from the cache.
- **Intervals** [CA@8516775]: `time_interval_fetch_fr_list` 1296e5 (**36 h**) and
  `time_interval_verify_fr_list` 864e5 (24 h) (both overridden by the login `settings.features.
  config_fetch_fr_list` [CA@8350680]); `random_time_call_verify_friend` 36e5.
  `last_time_fetch_fr_success`, `last_time_verify_fr_list`, `init_fetch_fr` are the stored stamps.
  `friend_request.force_fetch_success_cooldown_seconds` 900 and `refresh_status_interval_seconds`
  86400 [CA@8475949].
- **Per-view rules**: `TIMEOUT_NEED_REQUEST_PROFILE_FR = 18e4` (**3 min**): a search result whose
  stored `lastUpdateTime` is older is refetched (`fetchFriendsByIdsV2`) [CA@7623903];
  `fresh_profile_refresh_throttle_ms` 6e4 (60 s) throttles "fresh profile" refreshes
  [CA@18583509]. `FORCE_GET` bypasses the store. `fetchFriendsByIdsV2` merges `lastActionTime` and
  `lastOnlineTime` with `Math.max` [CA@14937844].
- **Invalidation**: realtime `fr` controls, alias/block versions, `logout` (3.12).

### 3.5 Settings and labels

- **Where**: `Index.db label` (`id`, `text`, `textKey`, `color`, `emoji`, `conversations`, `offset`,
  `createTime`), `quick_message` (`keyword`, `message`, `media`, `version`), `todo`, `topic_v2`,
  `notifications`; localStorage versions `<uid>_lbl_ver`, `<uid>__QM__lastUpdate`, `<uid>_conv_ux_ver`,
  `<uid>_ver_*`; server flags in the login response (`getLoginInfo` `extra_ver.conv_label`,
  `settings.features.*` -> the remote-config object `d.default.*` [CA@8384894]).
- **Rule**: lists carry a `version`; the client sends the stored one (`convlabel/get`,
  `quickmessage/list {version, lang}`, `archivedchat/list {version}`) and the server answers
  empty/unchanged. Login `extra_ver.conv_label` is compared with `<uid>_lbl_ver`.
- **Remote config**: the defaults of section 4 are baked into the bundle and overridden from
  `getLoginInfo`/`settings`; server configs are cached with a TTL where it exists
  (`backup_configs_cache_ttl_ms`, `getServerConfigsCacheTtlMs` [CA@4896455]).

### 3.6 Stickers and emoji

- **Where**: `Index.db sticker` (key `(cateId, id)`; `stickerUrl`, `stickerSpriteUrl`,
  `stickerWebpUrl`, `checksum`, `version`, `fetchTs`, `updateState`, `recentItemType`), `sticker-usage`
  (recent/frequent), `Storage.db db-stchecksum` (checksum -> url/size/ts), `Reaction.db effect_res`
  (reaction effect blobs, `genDate`), `live_emoji`; files in `media/<uid>/sticker/<cateId>/<id>/`;
  `Storage.db cocos-res` (animation resources). Emoji art is bundled (`pc-dist/emoji`).
- **Rules**: category list refetched when login `extra_ver.ver_sticker_cate_list` differs from
  `<uid>_ver_sticker_cate_list`; `sticker_cate_cache_expired_time` 864e5 (1 day) [CA@8510979];
  `ver_sticker_suggest`, `ver_giphy_suggest`, `ver_giphy_cate`, `st-ver`; GIF search cache
  `gif.expired_cache_time` 864e5 [CA@8507501].

### 3.7 Images and thumbnails

- **Where**: Chromium HTTP/Cache Storage for `<img>` loads; the app's own file cache under
  `media/<uid>/` (the previous agent's `apps/zalor/src/real/media_cache.rs` documents the file
  naming); `Media.db image/file/link(mediaId, convId, cliMsgId, localPath, previewThumb, ttl)`;
  `Res.db res(uid, size, type, atime, params)` = the **resource LRU** (access time per file),
  `Res.db ref(msgId, convId, uid)`, `meta(id, expiredFlag)`.
- **Limits**: `webDiskCacheConfig {maxTotalFileSize 25 MiB, maxFileSize 512 KiB, maxSize 50}` for the
  Cache Storage used by web builds (`getInfoCache`, `isOverQuota`, `decreaseSizeCache(.5)`
  [CA@2740996, @8465984]); `maxMemCacheSizeGenThumb: 300`; in-DOM image cache
  `enable_dom_cache`, `cache_max_size: 75`, `cache_max_area: 157286400` [CA@8473913];
  `maxSizeMemCacheMediaStatus: 500`. Downloaded media shelf life `min_shelf_life*: 7` days,
  `never_expire_send2me: 1`, `enable_expired: true` [CA@8472441, @8506345]
  (files expire 7 days after the server stops serving them). `offload_client_storage.settings.
  offload_media_ttl` (`getMediaTTL`) for the offload path.
- **Thumbnails**: `previewThumb` (a small data URL) is stored in the message row, so a conversation
  paints before any download; `uploaded_file_thumb(checksum, url, dimension)` avoids re-uploading.

### 3.8 Avatars

- **Where**: `Index.db avatar(userId, url, blob)` (0 rows seen; the blob path is rarely used),
  `ava_history` (own avatars), `info-cache` (3.4), Chromium cache for the pictures, the file cache.
- **Rules**: avatar URLs are **signed with an expiry**; `avatarLinkRenew` (remote config
  `settings.features.avatar_link_renew` [CA@8331087]; defaults [CA@4817485]: `renew_days_before_expire`
  3, `storage_days_before_expire` 7, `batch_size` 100, `max_retries` 5, `debounce_time_ms` 1000,
  `num_expire_soon_need_to_renew` 20) scans stored URLs (`parseAvatarUrl` reads the `time` query
  parameter; stores `zAva-renew-stg`, `zAva-nnr-stg`, `zAva-renew-track`) and renews the ones about
  to expire through the profile APIs (`handleAvatarExpired`, `handleRenewForUids` [CA@7642594]).
  Group avatars/composites: `time_clear_cache_skeleton_group_photo` 9e4.

### 3.9 File downloads

- **Where**: `media/<uid>/ZaloDownloads/` and the user's chosen folder; `Media.db file`
  (`localPath`, `folderPath`, `extType`, `ttl`), `SyncDownload` (per-action download queue with
  `status`), `download_retry(url)`; the MAIN download manager (`DownloadChannel.*`,
  `RespCacheConfig`, `new-download-req-clear-cache-paths` [MAIN@1053466, @1738650]) with a quota
  (`DownloadFileQuota`), concurrency config and priorities.
- **Rules**: a file with `localPath` that exists is opened, not downloaded again;
  `intervalRerunDownload` 864e5; `file_temp_cleanup_interval_ms` cleans the temp area
  (`getCleanupInterval` [CA@10067653]); auto-download settings `z_auto_dl_msg-setting`.

### 3.10 Link previews

- **Where**: `Media.db link(parsedInfo, ...)`, `Index.db link(previewThumb, ...)`, in-memory parse
  cache.
- **Rules**: `time_cache_parse_link: 36e5` (**1 h**) and `enable_cache_parse_link_fail: 0`
  [CA@8497057]; `list_domain_bypass_cache_parse` skips the cache for catalog hosts;
  `async_forward.checked_url_cache_expiration_time` 36e5 [CA@8520407].

### 3.11 Search index

- `ftsm_<uid>.db` next to `Database/` (FTS), built by `search-worker.*.js` (2.2 MB bundle) from
  messages (`fts_created_db_record`, `idx_queue` table in `sync-v2-sub-worker`), plus
  `recent_search` (server list, `recentsearch/list {version}`) and `z_trackfrecency_v2`,
  `z_his_decay` (frecency counters in localStorage). `time_cache_user_rank` 3e5 [CA@8491117].
  Cleared per account on logout? No (3.12).

### 3.12 Drafts, UI state, logout

- **Drafts**: kept in renderer memory per conversation (`_draftTimeMap`, `saveDraft`, poll/todo
  drafts via `getDraft`) [CA@5350356]; I did not find a table that persists the composer text.
  [I: lost on restart.]
- **Misc caches**: `checkDupLastMessage` + `lastMessagesMap` (LRU 2000, localStorage `cdk`/`cdkl`) for
  de-duplicating last messages; `max_cache_recent_msgids` 2000 [CA@8492489]; `retry-cache`.
- **Negative cache `resp_cache`**: MAIN keeps a **bloom filter** of download URLs that returned
  404 (`resp_cache:bloom_filter:add`, `has`, `isFull`, `fullTime`, JSON file
  `resp_cache/404/0.zsys` [MAIN@1906234]); a later request for such a URL fails at once with
  `DOWNLOAD_SERVICE_NET_404` unless the user starts it manually (`srcAction.Manual`).
- **Logout** (`x(userId, O.LOG_OUT)` [CA@12342249]): removes only a few localStorage keys
  (`<uid>_zres_mgt`, `_me_ts`, `_passCode`, `sh_z_c_d`, `sh_zv_cu`, and the "remember me" keys when
  not remembered) and flushes (`forceClearCacheAndSaveToDb`). **The databases, media and search index
  stay on disk**, keyed by uid, so signing in again shows the old data at once. `O.CURRENT_USER`
  ("clear data") removes the per-user keys listed in `N`/`w`; `O.ALL` clears all storage.
  `expired session` only closes the DBs (`closeAllDatabases`) [CA@12342249 `z`].
- **Account switch**: nothing to purge; each account has its own `<uid>/` directory, and the shared
  tables are uid-keyed.

## 4. Defaults worth keeping (all CA@8464268-8521439 unless noted)

| Setting | Value | Meaning |
|---|---|---|
| `new_msgcache` | `msgs_per_conv 68, max_conv 1000, preload 15` | message memory cache |
| `group_config.interval_fetch_group_version` | 864e5 | group version check |
| start-up group list | 6048e5 (code, `_isNeedFetchGroupList`) | 7 days |
| `group_settings.group_info_valid_time` | 2592e5 | 3 days (legacy flow) |
| `_checkSilentFetchInfo` | 864e5 | open-chat refresh of group info |
| `time_interval_fetch_fr_list` / `verify_fr_list` | 1296e5 / 864e5 | friend list |
| `TIMEOUT_NEED_REQUEST_PROFILE_FR` | 18e4 | profile on search open |
| `fresh_profile_refresh_throttle_ms` | 6e4 | |
| `cloud.preventCloudLoadPolling` / `SameParams` | 3e5 / 1e4 | |
| `sticker_cate_cache_expired_time` | 864e5 | |
| `time_cache_parse_link` | 36e5 | |
| `media_info_cache_time` | 9e5 | |
| `write_db_time` | 3e4 | DB write debounce |
| `enable_expired`, `min_shelf_life` | true, 7 days | downloaded media |
| `roll_msg.expired_time` | 12096e5 (off by default) | |

## 5. zalor today versus the original

Status: **matches** = same rule; **partial** = something exists, the rule differs or covers less;
**missing**. "(this change)" = added by the work that goes with this document.

| Layer | zalor | Status |
|---|---|---|
| Conversation list + previews on disk | `chat-cache.json` (`apps/zalor/src/cache.rs`, `Snapshot` in `crates/zalor-model/src/state/snapshot.rs`): chat list, names, avatar urls, mention markers, profiles; restored before the window opens, saved at most every 2 s, removed on sign-out. The refresh at login still makes the 8 list calls (pins, hidden, Other, unread marks, last msgs). | **partial** (instant start: yes; refresh cost: unchanged for the five small calls) |
| Messages: memory + store | the model's `MessageWindow` (capped); the snapshot keeps the newest 50 of every conversation that has a window. One JSON file for all accounts, replaced when the account differs. No per-conversation DB. | **partial** |
| Opening a conversation | before: always `getrecentv2` for a restored group window. (this change) skipped when the server's chat list ends at the cached newest message (`State::verify_restored_windows`, `MessageWindow::restored_tip`); paging back still works. Not done for a gap proof like `cloudSegmentCheck`. | **partial** |
| Cloud segments / `hasMore` / `lastGetMaxRecentTs` / 5-min polling rule | none | **missing** |
| `get-last-msgs` cursor (`threadIdLocalMsgId`) | sends `{}` (the unverified server behaviour is not safe to guess) | **missing** |
| Realtime queue cursors | `FileQueueStore` (`zalo_client::realtime`), cleared on sign-out | **matches** (kept per account? one file; see work items) |
| Groups: list + versions | before: `getlg/v4` + `getmg-v2` (all, version 0) on every load. (this change) `zalo_client::list_cache::ListCache`: group list at most every 7 days, `getmg-v2` only for new/changed versions, a group in `get-last-msgs` unknown to the cache forces a list read, realtime `group` controls invalidate (`apps/zalor/src/real/list_store.rs` persists it per account). | **matches** for the start-up flow; **missing**: 1-day background version check, silent refresh of a group opened with `lastUpdate` older than 1 day |
| Group members / `social/group/members` per-member versions | fetched on demand, not cached | **missing** |
| Friends | before: `getfriends` every load. (this change) cached 36 h, invalidated by realtime `fr` controls; a list older than 24 h is verified with `friend/verify` (`VerifyFriends`, 11138: stored `phonebook_version` + one `<uid>_<lastUpdateTime>` per friend; merge `friends`, drop `nonefriends`; failure keeps the stored list). The contact-details read is the `getprofiles/v2` delta (`<uid>_<lastUpdateTime>` of the stored friend, `unchanged_profiles` reuses the stored profile) and is throttled 60 s (`fresh_profile_refresh_throttle_ms`). Hooks, not wired: the 3-min `TIMEOUT_NEED_REQUEST_PROFILE_FR` (`VersionCache::profile_due`, no search-result profile read exists in zalor), and a timer for the 24 h verify. | **partial** |
| Non-friend mini profiles | before: `getminiprofiles` every start. (this change) persisted, reused for 1 day (deviation: the original has no single constant). | **partial** |
| Names learned from messages | in memory (`Names`), plus the snapshot's `profiles` | **partial** |
| Settings and labels (`convlabel`, mutes, nicknames, quick messages, pins, Other tab, unread marks) | (this change) `VersionCache` (`settings-cache/<uid>.json`, `zalo_client::versions`) stores labels (+ `version`, `lastUpdateTime`), quick messages, mutes, nicknames; `ListCache` stores the last pins / Other tab / unread-mark answers (hidden chats are not kept: PIN hash). `convlabel/get` is skipped when login `extra_ver.conv_label` is not ahead of the stored label version (`needs_fetch`, the label manager's `getAll`); every stored copy is shown when its call fails. `extra_ver` is read from the QR login and believed for 10 min only. No version is sent to `quickmessage/list`, `archivedchat/list`, `alias/list/v2`, `getmute`, `pinconvers/list` (answer shape for "unchanged" unverified). | **partial** |
| Stickers / sticker packs | `Command::LoadStickerPacks` once per session, nothing on disk; emoji sheet is cached on disk (`zalo_client::emoji_sheet::Cache`) | **missing** (stickers), **partial** (emoji) |
| Images, thumbnails, avatars (bytes) | `media_cache.rs`: MD5-of-URL files, LRU-trimmed to 1 GiB | **matches** |
| Avatar URL expiry renewal | none: an expired signed URL fails and is not renewed | **missing** |
| File downloads | `Command::OpenFile/SaveFile` download each time into `open_dir`/Downloads | **partial** (no `localPath` index, no re-download skip) |
| Link previews | `LinkPreview` is parsed from the message; no fetch, no cache | **n/a** |
| Search index | in-memory (`zalor_model::search`) over the loaded windows | **missing** (persistent FTS) |
| Drafts | in memory in the composer (`composer/mod.rs`), like the original | **matches** |
| Negative cache (`resp_cache`) | none; a 404 media URL is asked again | **missing** |
| Logout | removes session, chat cache, queue cursors, synced history, (this change) the list cache. The original keeps its databases. | **deliberate deviation** (privacy) |
| Per-account separation | `list-cache/<uid>.json`, `history/<uid>/`; `chat-cache.json` is one file (a snapshot of another account is ignored) | **partial** |

## 6. Rules zalor now follows, and deliberate deviations

Implemented (this change; tests in `apps/zalor/src/real/tests/list_cache.rs`,
`crates/zalo-client/src/list_cache.rs`, `crates/zalor-model/src/tests.rs`):

1. Group list from the cache for 7 days; `getmg-v2` only for groups whose `gridVerMap` version
   differs from the one stored with their info (`ListCache::groups_to_fetch`).
2. Friend list from the cache for 36 h; mini profiles for 1 day.
3. Realtime invalidation: `group` controls drop the group's entry and force the next list read;
   `fr` controls force the next friend list read.
4. A restored conversation whose cached newest message is the chat list's last message is not
   fetched on open.
5. Friend list verified with `friend/verify` after 24 h (`time_interval_verify_fr_list`), details of a
   contact read as a `getprofiles/v2` delta and throttled to one request per 60 s.
6. Labels not fetched while the server's `extra_ver.conv_label` is not ahead of the stored version;
   every versioned list falls back to its stored copy when the call fails.
   Tests: `crates/zalo-client/src/versions.rs`, `apps/zalor/src/real/tests/versions.rs`,
   `apps/zalor/src/real/versions_live.rs`.

Deviations:

- JSON files instead of SQLite; one small file per account instead of many tables.
- The original refetches an invalidated group at once; zalor does at the next list load (login or
  unknown conversation) - the group controls still show the system line immediately.
- The 1-day background group version check is not scheduled (zalor reads the list at start-up
  only; a long-running session relies on realtime events).
- The mini profile TTL (1 day) is borrowed from `time_interval_verify_fr_list`.
- A cached page is only proven current against the chat list, not against a segment log.
- Logout deletes the cache (the original keeps its DB).

## 7. Work items left (self-contained)

1. **`get-last-msgs` incremental cursor**: send `threadIdLocalMsgId` built from the cached newest
   local id per conversation and merge the delta (needs a live-verified answer shape; do not guess).
2. **Cloud segment log per conversation** (`cloud_segment`): persist `[min,max]` ranges, `hasMore`,
   `maxCloudMsgId`, `lastGetMaxRecentTs`; implement `isVerifiedSegment` and the 5-minute
   polling rule; reset on the `reset_cloud_old` control. Replaces the `restored_tip` heuristic and
   also covers scrolling up.
3. **Group member cache and silent refresh**: persist `social/group/members` results per member
   version (`friend_pversion_map`), the 1-day `_checkSilentFetchInfo`, and a timer for the 1-day group
   version check.
4. **Friend delta (rest)**: done: `friend/verify` after 24 h, the `getprofiles/v2` delta for details,
   stored `phonebook_version`. Left: (a) schedule the 24 h verify as a timer in a long session
   (`time_interval_verify_fr_list` + `random_time_call_verify_friend`; zalor verifies at load only);
   (b) `friend/verify` answer shape is from the bundle (`_handleSucess`), not live-verified: confirm
   `friends`/`nonefriends`/`phonebook_version` and whether `friends` holds only changed ones;
   (c) use `getprofiles/v2` for the search-result profile reads with `TIMEOUT_NEED_REQUEST_PROFILE_FR`
   (`VersionCache::profile_due` is ready); (d) `extra_ver.friend` has no reader in the bundle, so it is
   not used; `extra_ver.phonebook` gates the phone-book contacts flow, which zalor does not have.
5. **Versions of the small lists (rest)**: done: stored copies and the `conv_label` gate (see 3.5/6).
   Left, all needing live verification of the request/answer: (a) refresh the login `extra_ver` for a
   restored session (a non-QR `getLoginInfo`; without it the gate only works right after a QR login);
   (b) send the stored `version` to `quickmessage/list` (`{version, lang}`), `archivedchat/list`, and
   `convlabel/get`, and learn what "unchanged" looks like; (c) alias: the original gates only the legacy
   `alias` flow on `extra_ver.alias`, `alias/list/v2` syncs by `updateTime` (needs the delta form);
   (d) `ver_bl_friend` / `extra_ver.block_friend`: zalor does not read the blocked list.
6. **Sticker store**: persist sticker packs and recent/frequent usage; refresh on
   `ver_sticker_cate_list` change or after 1 day.
7. **Avatar URL renewal**: parse the `time` expiry of avatar URLs, renew those within 3 days of
   expiry in batches of 100 (`avatarLinkRenew` defaults).
8. **`resp_cache` negative cache**: remember media URLs that answered 404 (bloom filter or a set
   with a cap) and skip them unless the user asks.
9. **Download index**: remember downloaded files (`localPath`) per message and reopen without
   downloading again; honour the 7-day shelf life.
10. **Persistent search index**: an on-disk FTS of message text per account.
11. **Per-account `chat-cache.json`** and message store: key by uid, keep both accounts' caches,
    raise the per-conversation snapshot depth to the original's 68.
12. **Queue cursor per account** (`FileQueueStore`): confirm it is keyed by uid.

6. **Sticker store**: persist sticker packs and recent/frequent usage; refresh on
   `ver_sticker_cate_list` change or after 1 day.
7. **Avatar URL renewal**: parse the `time` expiry of avatar URLs, renew those within 3 days of
   expiry in batches of 100 (`avatarLinkRenew` defaults).
8. **`resp_cache` negative cache**: remember media URLs that answered 404 (bloom filter or a set
   with a cap) and skip them unless the user asks.
9. **Download index**: remember downloaded files (`localPath`) per message and reopen without
   downloading again; honour the 7-day shelf life.
10. **Persistent search index**: an on-disk FTS of message text per account.
11. **Per-account `chat-cache.json`** and message store: key by uid, keep both accounts' caches,
    raise the per-conversation snapshot depth to the original's 68.
12. **Queue cursor per account** (`FileQueueStore`): confirm it is keyed by uid.
