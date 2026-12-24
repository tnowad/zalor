# Zalo Web HTTP API catalogue (capture `web-1`, 2026-12-06)

Source: `~/.local/share/zalor-capture/web-1/` (redact mode, `source: "web"`, Zalo Web on
`https://chat.zalo.me/`, bundle build `1c780c7e…`, `zpw_ver=699`, `zpw_type=30`). Almost
everything is in `page-de5ccf7d.jsonl`. The sync worker `worker-59322af4.jsonl`
(`dal-worker`) holds the `transfersync` downloads and the libzproto calls.

This document holds structure only: paths, hosts that are public service hosts, key
names, types, key order, command ids and status/error codes. No captured value is
reproduced. The `salt` file was not opened.

Type notation: `str`, `int`, `bool`, `null`; `str<id>`, `str<secret>`, `str<name>`,
`str<text>`, `str<media>`, `str<blob>`, `str<phone>`, `str<time>` are redaction
placeholders (the value was a string of that category); `numstr` is a decimal digit string;
`json<…>` is a string that holds JSON (double-encoded); `map<id, T>` is an object keyed by
ids. Object keys are listed in the insertion order the client used (`JSON.stringify` order),
which is the order the session cipher saw.

---

## 0. What this capture covers, and what it does not

The brief says the user sent and received 1-1 messages, a group message, a reaction, a
recall, a sticker and an image. **The capture does not contain most of that.** The logged-in
session lasted about 65 s (getLoginInfo success to `/account/logout`). In that window:

| Asked for | In the capture |
|---|---|
| QR login, chat list | yes (full) |
| 1-1 send (`/api/message/sms`) | **no**. No 1-1 HTTP send, no `ws.recv` cmd 501 |
| 1-1 receive | **no** cmd 501 frame |
| group send | yes, 2 × `/api/group/sendmsg` (text) |
| group receive | only the two own echoes (cmd 521) and delivery receipts (cmd 522) |
| reaction | **no** request; `reacts`/`reactGroups` arrays in cmd 601/610/611 frames are all empty |
| recall / undo | **no** request |
| sticker send | **no** send call. Many sticker *catalogue* calls (panel and typing suggestions) |
| image upload / send | **no** upload or photo call; no request to `up_file`/`file`/`zcloud_up_file` hosts |
| mark as read | `/api/subtab/seen` once, `/api/group/deliveredv2` twice |
| typing | `/api/group/typing` twice |
| logout | yes (`id.zalo.me` flow, not `/api/login/logOut`) |

So the send, react, recall, sticker and upload rows of §5 come from `endpoints_table.rs`
and are **not verified on the web wire**. A second capture is needed (§10).

---

## 1. How records were linked

| Link | Rule | Quality |
|---|---|---|
| `http.request` → plaintext params | `http.request.plain_seq` = `seq` of the `session.encode_aes` (221 of 222 encodes; the missing one is `/api/subtab/seen`, whose encode event was written after the request) | exact |
| `http.request` → ParamCipher plaintext | `http.request.encrypt_param_seq` → `api.encrypt_param` (3 × getLoginInfo) | exact |
| `http.request` → `cmd_id` | `api.request` with the same URL path, closest `t` (within 1 ms; the hook event is written a few `seq` *after* the CDP request) | exact for all 235 |
| `http.response` → decrypted response | **No `response_id` was written by the web writer.** Matched each `session.decode_aes` to the earliest unmatched API response that finished at most 400 ms earlier. The JS `onload` can run up to about 300 ms after CDP's `loadingFinished` when the main thread is busy, so 2 decodes were assigned by content (`getlg/v4`, `subtab/seen`). Every matched shape was checked against the path's meaning | good, manual check |
| HTTP bodies | Response bodies of encrypted calls are `"body": "skipped"` (redact mode); the shapes below come from `decode_aes.plain` | |

Responses with no `decode_aes`: `getServerInfo` (plain JSON), `getLoginInfo` (ParamCipher,
see `api.decrypt_resp`), `/api/login/setting`, `/api/group/typing` (twice),
`/api/social/profile/deactive` and `/api/session/kickout-info` (both during logout).

Tool gap: `lib/writer.js` should write `session.decode_aes.response_id` on the web, as the
README says it does.

---

## 2. Hosts and domain types

Hosts seen on the wire, matched against `zpw_service_map_v3` in the decrypted
`getLoginInfo` (`api.decrypt_resp seq 311`) and against `DomainType::service_key()` in
`crates/zalo-client/src/hosts.rs`:

| Host | Service-map key | `DomainType` |
|---|---|---|
| `wpa.chat.zalo.me` | (auth) | `Auth`, `FALLBACK_AUTH_HOST`. **Web never used `wpa.zaloapp.com`** |
| `tt-convers-wpa.chat.zalo.me` | `conversation` | `Conversation` |
| `tt-profile-wpa.chat.zalo.me` | `profile` | `Profile` |
| `tt-friend-wpa.chat.zalo.me` | `friend` | `Friend` |
| `tt-group-wpa.chat.zalo.me` | `group` (and `group_poll`) | `Group` |
| `tt-group-cm.chat.zalo.me` | `group_cloud_message` | `GroupCloud` |
| `groupboard-wpa.chat.zalo.me` | `group_board` | `GroupBoard` |
| `friendboard-wpa.chat.zalo.me` | `friend_board` | `FriendBoard` |
| `label-wpa.chat.zalo.me` | `label` | `Label` |
| `tt-alias-wpa.chat.zalo.me` | `alias` | `Alias` (the map value was over-redacted as a name; matched by path) |
| `tt-sticker-wpa.chat.zalo.me` | `sticker` | `Sticker` |
| `quickmessage.chat.zalo.me` | `quick_message` | `QuickMessage` |
| `recentsearch.chat.zalo.me` | `recent_search` | `RecentSearch` |
| `emoji-status.chat.zalo.me` | `emoji_stt` | `EmojiStt` |
| `zcld.chat.zalo.me` | `zcloud` | `Zcloud` |
| `aextra-wpa.chat.zalo.me` | `aext` | `Aext` |
| `tt-chat3-wpa.chat.zalo.me` | `chat` (4 hosts: `tt-chat{2,3,4,1}-wpa`) | `Chat`. Only `subtab/seen` used it, on the **second** list entry |
| `transfersync.zaloapp.com` | none (absolute `msgUrl` from a cmd 601 push) | none; see §6 |
| `ws3-msg.chat.zalo.me` | one of 7 `zpw_ws` URLs | websocket |

Upload-related keys present in the map but never contacted: `file`
(`tt-files-wpa`), `up_file` (`tt-nfiles-wpa`), `zcloud_up_file` (`tt-zcfiles-wpa`),
`reaction` (`reaction.chat.zalo.me`), `chat_e2e`, `group_e2e`. Map keys unknown to
`DomainType` (kept by `HostMap`): `downloadStickerUrl`, `todoUrl`, `workspace`, `zavi`
(same as the desktop capture).

---

## 3. Catalogue

`Codec`: `S` = session cipher (`SessionCodec`, `params` = AES-CBC under `zpw_enk`), GET in
the query, POST as form field `params`; `P` = ParamCipher (`ParamCodec`); `SP` = signed
plain (`SignedPlainCodec`); `—` = no params. Every session call has `zpw_ver=699&zpw_type=30`
first in the query. "Table" = present in `endpoints_table.rs` with the same domain.
Phase: `boot` = first 11 s after login, `idle` = 11 to 23 s, `open` = group chat opened,
`send`, `logout`.

### 3.1 Auth and session

| cmd | Method | Path | Domain | Codec | Query names (wire order) | Count | Phase | Table |
|---|---|---|---|---|---|---|---|---|
| 11323 | GET | `/api/login/getServerInfo` | auth | SP | `imei, type, client_version, computer_name, sp_mtn, bkt, [floatMenuPos \| viewerKey], signkey` | 4 | pre-login ×2, boot, after logout | yes |
| 11134 | GET | `/api/login/getLoginInfo` | auth | P | `zcid, zcid_ext, enc_ver, params, type, client_version, signkey, nretry` | 3 | pre-login (fails), boot (ok), after logout (fails) | yes |
| 11329 | GET | `/api/login/setting` | auth | — (plain response) | `zpw_ver, zpw_type` | 1 | boot | yes |
| 15300 | POST | `/api/session/kickout-info` | aext | form `token` (not `params`) | `zpw_ver, zpw_type` | 1 | after logout | **no** (named in pc-network.md as `getKickoutInfo`) |
| 11143 | GET | `/api/social/profile/deactive` | profile | S | `zpw_ver, zpw_type, params` | 1 | logout | yes |

### 3.2 Chat list, conversations, profiles, groups

| cmd | Method | Path | Domain | Codec | Extra query | Count | Phase | Table |
|---|---|---|---|---|---|---|---|---|
| 11139 | GET | `/api/social/profile/me-v2` | profile | S | `os, browser` (web only) | 2 | boot | yes |
| 11137 | GET | `/api/social/friend/getfriends` | profile | S | `init, nretry` | 1 | boot | yes |
| 11140 | POST | `/api/social/friend/getprofiles/v2` | profile | S | — | 3 | boot, idle | yes |
| 12134 | POST | `/api/social/friend/getminiprofiles` | profile | S | — | 1 | boot | yes |
| 12030 | POST | `/api/social/group/members` | profile | S | — | 1 | boot | yes |
| 11864 | GET | `/api/social/profile/extra` | profile | S | — | 1 | idle | yes |
| 11280 | GET | `/api/social/profile/getmute` | profile | S | — | 1 | boot | yes |
| 12054 | GET | `/api/gid/decrypt` | profile | S | — | 39 | boot (during sync2) | yes |
| 12027 | GET | `/api/group/getlg/v4` | group | — request, S response | — | 1 | boot | yes |
| 12028 | POST | `/api/group/getmg-v2` | group | S | — | 1 | boot | yes |
| 10053 | GET | `/api/preloadconvers/get-last-msgs` | conversation | S | — | 1 | boot | yes |
| 12120 | GET | `/api/pinconvers/list` | conversation | S | — | 1 | boot | yes |
| 10048 | GET | `/api/hiddenconvers/get-all` | conversation | S | — | 2 | boot, idle | yes |
| 12011 | GET | `/api/conv/getUnreadMark` | conversation | S (`{}`) | — | 1 | boot | yes |
| 12022 | GET | `/api/conv/autodelete/getConvers` | conversation | S (`{}`) | — | 1 | boot (first call after login) | yes |
| 12178 | GET | `/api/conv/blocksharing/getConvers` | conversation | S (`{}`) | — | 1 | boot | **no** |
| 12076 | GET | `/api/archivedchat/list` | label host (`label-wpa`) | S | — | 1 | boot | yes; the commandId table lists it under `Conversation`, but the PC call builds the URL from `getLabelDomain()` and the web sent it to the `label` host (zalor's table now routes it to `label`) |
| 12161 | GET | `/api/convlabel/get` | label | S | — | 1 | boot | yes |
| 12205 | GET | `/api/alias/list/v2` | alias | S | — | 1 | idle | yes |
| 11429 | GET | `/api/friend/blocklistv2` | friend | S | `nretry` | 1 | boot | yes |
| 12125 | GET | `/api/recentsearch/list` | recent_search | S | — | 1 | boot | yes |
| 12065 | GET | `/api/friendboard/list` | friend_board | S | — | 1 | idle | yes |
| 12025 | GET | `/api/quickmessage/list` | quick_message | S | — | 1 | idle | yes |
| 16300 | GET | `/api/v1/emoji-status/resource-config` | emoji_stt | S | — | 1 | boot | **no** |
| 16301 | GET | `/api/v1/emoji-status/friends` | emoji_stt | S | — | 1 | boot | **no** |
| 12756 | GET (+OPTIONS) | `/cloudmedia/info/pc/v1/cloud-settings` | zcloud | not session (no `plain_seq`) | | 1 | boot | **no** |
| 12748 | GET (+OPTIONS) | `/cloudmedia/info/pc/v1/usage-mycloud` | zcloud | idem | | 1 | boot | **no** |
| 12740 | GET (+OPTIONS) | `/cloudmedia/queue/pc/verify` | zcloud | idem | | 1 | boot | **no** |

### 3.3 Open chat, history, send, receipts

| cmd | Method | Path | Domain | Codec | Extra query | Count | Phase | Table |
|---|---|---|---|---|---|---|---|---|
| 12506 | GET | `/api/cm/getrecentv2` | group_cloud_message | S | `nretry` | 1 | open (group) | yes |
| 12001 | GET | `/api/board/pin/list` | group_board | S | — | 1 | open | yes |
| 12425 | GET | `/api/board/listReminder` | group_board | S | — | 1 | open | yes |
| 11196 | POST | `/api/group/typing` | group | S (no decodable response) | — | 2 | open, send | yes |
| 11163 | POST | `/api/group/sendmsg` | group | S | `nretry` | 2 | send | yes. `api.request` used the `{domain_type:"group", path}` form, not a URL |
| 12119 | POST | `/api/group/deliveredv2` | group | S | — | 2 | right after each own cmd 521 echo | yes |
| 16214 | POST | `/api/subtab/seen` | chat | S | `nretry` | 1 | after the 2nd send | **no** |

### 3.4 Stickers and GIFs (catalogue only; no sticker was sent)

All on `tt-sticker-wpa`, GET, session cipher, in the table.

| cmd | Path | Count | When |
|---|---|---|---|
| 12020 | `/api/message/sticker/category/list/v2` | 2 | boot, idle. Plaintext is the **empty string** (not `{}`) |
| 11156 | `/api/message/sticker/category/detail` | 16 | panel |
| 11284 | `/api/message/sticker/category/sticker_detail` | 53 | panel |
| 11279 | `/api/message/sticker/sticker_detail` | 64 | panel, typing suggestions |
| 11745 | `/api/message/sticker/personalized/list` | 1 | boot |
| 11751 | `/api/message/sticker/suggestion` | 1 | boot |
| 11740 | `/api/message/sticker/suggest/keywords` | 1 | idle |
| 11741 | `/api/message/sticker/suggest/stickers` | 4 | while typing in the group |
| 11747 | `/api/message/sticker/search` | 1 | idle |
| 12015 | `/api/message/sticker/tenor/mapping` | 1 | idle |
| 11296 | `/api/message/giphy/trending` | 1 | boot |

Sticker images come from `zalo-api.zadn.vn` (`/api/emoticon/sticker/webpc`,
`/api/emoticon/sprite`, `/api/emoticon/pcweb/getAllCate`, plain GETs) and the map key
`downloadStickerUrl`.

### 3.5 Identity, tracking and static (not API)

`jr.chat.zalo.me/jr/userinfo` (×3), `jr.zalo.me/jr/trackingSdkFunction` (`funcName`),
`za.zalo.me/v3/w/t` (form analytics), Google Analytics, avatar CDNs (`*-ava-talk.zadn.vn`,
`ava-grp-talk.zadn.vn`), `res-zalo.zadn.vn`, wasm (`libzproto_wasm_bg.*.wasm`,
`trusted_device_protocol_bg.*.wasm`, `trusted_auth_bridge_bg.*.wasm`).

---

## 4. Plaintext params and response shapes

Every session response decrypts to `{error_code:int, error_message:str, data:…}`; only
`data` is shown. Plaintexts are the exact key order seen.

### 4.1 Profiles

`me-v2` params `{avatar_size:int, imei:str<secret>}` → `data.profile` = **Profile**:

```
{userId, username, displayName, zaloName, avatar, bgavatar, cover, gender:int,
 dob, sdob:str, status:str, phoneNumber, isFr:int, isBlocked:int, lastActionTime,
 lastUpdateTime, isActive:int, key, type:int, isActivePC:int, isActiveWeb:int,
 isValid:int, userKey, accountStatus:int, oaInfo:null|OaInfo, user_mode:int, globalId,
 bizPkg:{label:null|{bg_color,VI,title_color,EN}, pkgId:int}, createdTs,
 isEnterpriseAccount:int, oa_status:null|{blocked,enable_dnr,dnr_type,dnr_string}}
```

`dob`, `lastActionTime`, `lastUpdateTime`, `createdTs` are **strings** in `me-v2` and
`getprofiles/v2` but **ints** in `getfriends`. `OaInfo` =
`{description, appUrl, hotline, category, website, address, openTime, group_msg:int}`,
each of the five middle fields `{label, value, icon}`.

| Call | Params | `data` |
|---|---|---|
| `getfriends` | `{incInvalid:int, page:int, count:int, avatar_size:int, actiontime:int, imei}` (page 1, count 20000) | `[Profile]` |
| `getprofiles/v2` | `{phonebook_version:int, friend_pversion_map:[str "<uid>_<ver>"], avatar_size:int, language:str, show_online_status:int, imei}` | `{unchanged_profiles:{}, phonebook_version:int, changed_profiles:map<uid, Profile>}` |
| `getminiprofiles` | `{friend_ids:[numstr], avatar_size:int, incInvalid:int, srcReq:int}` | `map<uid, {userId, avatar, globalId, type, bizPkg, oaInfo, zaloName}>` |
| `social/group/members` | `{friend_pversion_map:[str "<uid>_<ver>"]}` | `{profiles:map<uid,{displayName, zaloName, avatar, accountStatus, type, lastUpdateTime, globalId, id}>, unchangeds_profile:[]}` |
| `profile/extra` | `{profile_id:str<id>, imei}` | `{totalPhotos, photos:[], groupIds:[], photoMetas:[], bkPhotos:[]}` |
| `getmute` | `{imei}` | `{chatEntries:[Mute], groupChatEntries:[Mute]}`, Mute = `{id, duration, startTime, systemTime, currentTime, muteMode, advanced:null}` |
| `gid/decrypt` | `{globalUids: json<[str]>}` | `{data: map<globalId, uid>}` (globalId to numeric uid) |
| `alias/list/v2` | `{page:int, count:int, src:int, imei}` | `{items:[{userId, alias}], updateTime:numstr, hasMore:int}` |
| `blocklistv2` | `{page:int, count:int, avatar:int}` (no `imei`) | `{profiles:[], version:int, hasMore:int}` |
| `recentsearch/list` | `{version:int, imei}` | `{version, list_recent:[{displayName, avatar, type, userId, last_update_time}], list_keyword:[]}` |
| `emoji-status/friends` | `{version:int, fromUid:str<id>, maxEmojiStatusId:int, page:int}` | `{expireTime, emojiStatuses:[], version, type, maxEmojiStatusId, loadMore:bool, lastUid, page}` |
| `emoji-status/resource-config` | `{version:{version:int}}` | `{expireTime, config:{emojis:[{id, caption:{vi,en}, thumb, full, lottie}], groups:[]}}` |
| `deactive` | `{status:int, imei}` (status 0, at logout) | not decoded |

### 4.2 Groups

| Call | Params | `data` |
|---|---|---|
| `getlg/v4` | none (no `params` in the query) | `{version:numstr, gridVerMap:map<groupId, numstr>}` |
| `getmg-v2` | `{gridVerMap: json<map<groupId, int>>}` (all versions 0 = fetch all) | `{removedsGroup:[], unchangedsGroup:[], gridInfoMap:map<groupId, GroupInfo>}` |

GroupInfo:
```
{groupId, name, desc, type:int, creatorId, version:numstr, avt, fullAvt, memberIds:[],
 adminIds:[], currentMems:[], updateMems:[], memVerList:[str "<uid>_<ver>"], admins:[],
 hasMoreMember:int, subType:int, totalMember:int, maxMember:int,
 setting:{blockName, signAdminMsg, addMemberOnly, setTopicOnly, enableMsgHistory,
          lockCreatePost, lockCreatePoll, joinAppr, bannFeature, dirtyMedia, banDuration,
          lockSendMsg, lockViewMember},
 createdTime:int, visibility:int, globalId, e2ee:int, status:int,
 pendingApprove:{time:int, uids:null}, extraInfo:{enable_media_store:int}}
```
Members are not inline (`memberIds` empty); they come from `memVerList` →
`social/group/members`.

### 4.3 Conversation state

| Call | Params | `data` |
|---|---|---|
| `preloadconvers/get-last-msgs` | `{threadIdLocalMsgId: json<map<threadId, localMsgId>>, imei}` (sent `"{}"`) | `{lastActionId, lastActionIdOther, more:int, msgs:[], groupMsgs:[], pageMsgs:[], clearUnreads:[CU], clearUnreadsReact:[CU]}`, CU = `{actionId, idTo, lastMsgId:numstr, isGroup:int, type:int}` |
| `pinconvers/list` | `{imei}` | `{otherTabConvs:[str], conversations:[str], version:int}`. Ids are `g<group id>` / `u<uid>` strings, highest pin first; the PC client skips `"m1"` and feeds `conversations` then `otherTabConvs` to its pin store (main-startup `@594900`). Live (2026-12-06, zalor, throwaway account): same keys, both lists empty |
| `hiddenconvers/get-all` | `{imei}` | `{pin:null\|str, threads:[{thread_id, is_group:int}]}`; a thread is `g<thread_id>` when `is_group` is set (`HiddenChatManager.replaceFromServer`, `PC@5169160`). Live: same keys, `threads` empty, `pin` null |
| `conv/getUnreadMark` | `{}` (in the query `params`) | `{data: json<{convsGroup:[M], convsUser:[M]}>, status:int}`, M = `{id, cliMsgId, fromUid, ts}` (`_transformAddParams`, `PC@9007007`); group ids without the `g`. These are hand-set "mark as unread" flags, not counts. Live: same keys, both lists empty |
| `conv/autodelete/getConvers` | `{}` | `{convers:[]}` |
| `conv/blocksharing/getConvers` | `{}` | `{convers:[]}` |
| `archivedchat/list` (**label** host) | `{version:int, imei}` (the PC client sends its cached version, 1 without one; zalor sends 0) | `{items:[{id:numstr, type:int}], version:int}`: the "Other" tab. `type` 1 is a group whose `id` has no `g` prefix, anything else a user (`ArchivedChatManager`, `PC@5606396`: `1==n.type?GROUPID_PREFIX+n.id:n.id`). Live: same keys, 1 item of type 0 |
| `convlabel/get` | `{imei}` | `{labelData: json<[{id, text, textKey, conversations:[str], color, offset, emoji, createTime}]>, version, lastUpdateTime}` |
| `friendboard/list` | `{conversationId:str<id>, version:int, imei}` | `{data:[], version}` |
| `quickmessage/list` | `{version:int, lang:int, imei}` | `{cursor, version, items:[{id, keyword, type, createdTime, lastModified, message:{title, params}, media}]}` |
| `board/pin/list` | `{groupId, boardVersion:int, imei}` | `{pinLimit, groupId, boardVersion, items:[]}` |
| `board/listReminder` | `{objectData: json<{group_id, board_type:int, page:int, count:int, last_id:int, last_type:int}>, imei}` | `error_code -1`, `data: "[]"` |

There is **no HTTP "conversation list" call** on the web. The list is assembled from
the local store, groups (`getlg`/`getmg`), friends, pins, the websocket queue pulls and
the sync2 transfer from the phone (§6).

How the PC client builds it (`ConvList.onLoadPreview` / `groupConversation`, main-startup
`@331700`; `sortConvItem`, compact-app-pc `@9644000`-`@9649400`), as `zalo_client::compose`
reimplements it:

- Rows are the conversations with a preview (a last message from the local store, Sync V2,
  `get-last-msgs` or realtime) plus the send-to-me id (`send2me_id` of `getLoginInfo`, "My
  Documents"), always. Groups and friends never add rows; they only name them.
- Hidden threads (`hiddenconvers/get-all`) are left out; groups not in `getlg` are "outdate"
  and left out.
- A 1-1 chat with someone who is not a friend, not an official account (mini profile
  `type >= 1`) and not the send-to-me id is a stranger; strangers the account never answered
  (`respondedByMe` false) are shown behind one "strangers" row.
- Order: pin time descending (pins first), then `max(preview.messageTime, draft.draftTime)`
  descending.
- With archived chat on (`archived_chat_status`), `archivedchat/list` splits the list into the
  Focused and Other tabs.

### 4.4 History (group)

`/api/cm/getrecentv2` (opened a group chat):

params `{groupId:str<id>, globalMsgId:numstr, count:int, msgIds:[], imei, src:int}` with
`count` 50, `src` 1, and on the first page `globalMsgId` = the decimal string of 2^63
(a "from newest" sentinel).

`data` is a **JSON string** (double-encoded):
```
{error:int, lastMsgId:numstr, minMsgId:numstr, maxMsgId:numstr, msgJumpId:numstr,
 hasMore:int, isOld:int, isFiltered:int, rootMsgId:null, isRootDel:int, groupMsgs:[],
 tsJoinGroup:null, isFilteredByPhase:int, isFilteredByTimeJoin:int}
```
`groupMsgs` came back **empty** although the group had history, so the item shape is not
in this capture (use the cmd 521 `groupMsgs[]` item of §5.2, which the bundle treats the
same way). Scroll-back (a second page with a real `globalMsgId`) was not captured.

1-1 history: no HTTP call at all. See §6.

### 4.5 Send, typing, receipts

| Call | Params | `data` |
|---|---|---|
| `group/sendmsg` | `{message:str<text>, clientId:int (ms timestamp), imei, ttl:int, visibility:int, grid:str<id>}` (`ttl` 0, `visibility` 0) | `{msgId:numstr}` |
| `group/typing` | `{grid, imei}` | no decoded response |
| `group/deliveredv2` | `{msgInfos: json<{seen:int, data:[{cmi:numstr, gmi:numstr, si:numstr, di:str<id>, mt:str, st:int, at:int, cmd:int, ts:numstr}], grid}>, imei}` | `""` |
| `subtab/seen` | `{msgInfos: json<{seens:[{sct:int, id:int, msgId:numstr}]}>, imei}` | `{status:int}` |

`deliveredv2` was sent about 250 ms after the own message came back as cmd 521, with
`cmi` = the `clientId`, `gmi` = the returned `msgId`, `cmd` 521, `mt` `"webchat"`, `st` 3,
`at` 5, `seen` 0. Send order for one message:

```
POST group/sendmsg -> {msgId}
ws.recv cmd 521 (own message echo, groupMsgs[0] with cliMsgId = clientId)
POST group/deliveredv2 (receipt for that message)
ws.recv cmd 522 × n (delivereds[] from other members)
```

`subtab/seen` carried `sct` 1 and `id` -1; whether it is the generic "mark read" for the
current tab or only for the "other" sub-tab is not clear from one call. No
`/api/message/seenv2` or `/api/group/seenv2` was called.

### 4.6 Stickers (shapes only)

- `sticker_detail` `{sid:int}` → Sticker =
  `{id, cateId, type, text, uri, fkey, status, stickerUrl, stickerSpriteUrl, stickerWebpUrl,
  totalFrames, duration, effectId, checksum, ext, source, fss, fssInfo:null|json<{params}>,
  version, extInfo:null|{customUrl}}`.
- `category/sticker_detail` `{cid:numstr}` → `[Sticker]`.
- `category/detail` `{cid:int|numstr}` (both seen) → `{id, name, desc, totalImage, thumbUrl,
  iconUrl, iconPreview, price, group, status, version, thumbImg, source, type, sourceUrl,
  permission, expireTime, is_hidden, order}`.
- `category/list/v2` `""` → `{dataUrl, cs, exCateIds:[int], data:[]}`.
- `suggest/stickers` `{keyword:str, gif:int, guggy:int, imei}` →
  `{expired_time, sugg_sticker:[{type, cate_id, sticker_id}], sugg_guggy:null, sugg_gif:null}`.
- `search` `{keyword, limit, srcType, imei}` → `[{sticker_id, cate_id, type}]`.
- `suggest/keywords` `{imei}` → `{keywords:[str], expired_time, word_search}`.
- `personalized/list` `{imei}` → `{sticker_cates:[int], expired_time, version, removeSticker:[{sticker_id, cate_id}]}`.
- `tenor/mapping` `{imei}` → `{tenor_sticker_map:{}, expired_time}`.
- `suggestion` `{imei}` → `json<{_domain, morning|afternoon|evening:{maleYoung,femaleYoung,maleOld,femaleOld:[str]}}>`.
- `giphy/trending` `{offset:int, limit:int, imei}` → `{data_list:[{id, original|normal|hd|preview:{width,height,url}}], has_more}`.

A sticker send would reference `{id, cateId, type}` of a Sticker (the desktop table has
`/api/message/sticker` 11154 and `/api/group/sticker` 11165); not captured.

### 4.7 Auth responses

- `getServerInfo`: plain `{error_code, error_message, data:{server_time, setttings{authen{…
  trusted_device{qr_format_trust_device, self_g, logo_qr}}, features{…}}, …}}`, as on desktop.
- `getLoginInfo`: outer `{error_code, error_message, data:<ParamCipher blob>}` plus the
  client-side `__zdelayData`; inner `{error_code, error_message, data}`. Without a session
  the inner `error_code` is **102** ("session key improperly submitted or timed out") and
  `data:null`; the page then navigates to `id.zalo.me/account?continue=…`. On success
  `data` has the same 45-ish keys as the desktop capture (`zpw_enk`, `zpw_service_map_v3`,
  `zpw_service_map_new`, `zpw_ws`, `zpw_chts(_new)`, `zpw_ctrs(_new)`, `uid`,
  `phone_number`, `viewerkey`, `dkey`, `zpw_wpsk`, `settings`, …) **minus
  `session_to_web`**.
- ParamCipher plaintext for getLoginInfo: `{imei, computer_name, language, ts}` (same as
  desktop).

---

## 5. Websocket (what the web does instead of HTTP)

`wss://ws3-msg.chat.zalo.me/?zpw_ver=699&zpw_type=30&t=<ms>` (host from `zpw_ws`). The
handshake headers recorded are `Origin`, `User-Agent`, the standard upgrade headers and no
`Cookie` (CDP may hide it; check in a raw capture). All received frames decoded with
`encrypt` 2 (AES-GCM, gzip) except 504/522 (`encrypt` 1) and 537 (`inline`).

### 5.1 Commands seen

| cmd/sub | Dir | Payload keys | Meaning |
|---|---|---|---|
| 1/1 | in | `{qCmds:[{cmd,subCmd,queueName}], ctrl_qCmds:[…], bk_cmds:{…}}` | AUTHEN with `key`; lists the queues to pull |
| 2/1 | out+in | `{eventId}` | ping/ack |
| 4/1 | out+in | `{at:int, reqId:"cmd_4"}` / `{}` | sent right before each `sendmsg` (at 1) and at idle (at 2); looks like an activity/presence signal |
| 510/1, 511/1, 515/0, 517/0, 518/0 | out | `{first:bool, reqId, lastId, preIds:[]}` | pull message queues on connect (`lastId` is a string except for 518, where it is an int) |
| same | in | `{lastActionId, more, msgs:[], groupMsgs:[], pageMsgs:[], clearUnreads:[], delivereds:[], seens:[], groupSeens:[], queueStatus:{<q>:{ids,lastId,evict}}, reqId, eesession:[]}` | queue contents |
| 603/1, 610/1, 611/1 | out / in | same request; response `{lastActionId, more, controls:[], reacts:[], reactGroups:[], clearUnreads:[], queueStatus, reqId}` | control and reaction queues |
| 521/0 | in | `groupMsgs:[GroupMsg]` + `queueStatus` | new group message (incl. own echo) |
| 522/0 | in | `delivereds:[{msgId, seen, deliveredUids:[], seenUids:[], realMsgId, groupId, mSTs}]` | group delivery receipts |
| 504/0 | in | `clearUnreads:[{idTo, lastMsgId, lastCliMsgId, isGroup, type, sct, ts}]` + empty arrays | read-state sync from another device |
| 537/0 | out `{lastId:int, maxItem:int, reqId}`; in `json<{data:{hasMore, actions:[{id, threadId, destType, clientmsgId, platform, deviceId, fromUid, createdActionTime}], reqId}}>` | | per-device action log (likely deletes/recalls) |
| 540, 541, 543, 563, 545 | out/in, `reqId:"signal_req_N"` | prekey upload (`delSS, key{deviceId, preKey{iKey, signature, spKey}, opKeys}`), fetch keys for `uids[{uid, deviceId}]`, send a session message `{type, uidTo, data:[{deviceId, data}]}`, list E2EE threads, ack `eesession` items | libsignal E2EE setup |
| 544/1 | in | `eesession:[{cmd, subCmd, msgId, sessionData{uidFrom, uidTo, reqServerTs, forwardTs, data, deviceId, msgId, type}}]` | incoming E2EE session data |
| 590/0, 591/0 | out | 590 `{data:{syncId, syncType, ek, ik, toDevice, tempKey, deviceName, req:{type:"conversation"\|"message", priority, queries:[{partition, from, to, limit}], batchSize}, ver, ussidx}, reqId}`; 591 `{data:{syncId, toDevice, reason}, reqId}` | sync2 request / close (§6) |
| 601/0 | in | `controls:[{actionId, controlId, content:{act_type, act, data:json<…>}}]` | sync2 status and batch notifications (§6); 38 frames |
| 621/0 | in | `json<{mycloudMedia:{pageSize, lastNoiseId, forceVerify, onboardingCompleted, auditLocalCloudQueue, correctCloudKey}}>` | zcloud settings |

### 5.2 GroupMsg (cmd 521)

```
{actionId:numstr, msgId:numstr, cliMsgId:numstr, msgType:str, uidFrom, idTo, dName,
 ts:numstr, status:int, content:str|object, notify:numstr, ttl:int, userId, uin:numstr,
 topOut, topOutTimeOut, topOutImprTimeOut,
 propertyExt:{color, size, type, subType, ext:json<{shouldParseLinkOrContact}>},
 paramsExt:{countUnread, containType, platformType}, cmd:int, st:int, at:int,
 realMsgId:numstr}
```

---

## 6. History on the web comes from the phone (sync2)

Right after the queue pulls the page asks the phone for its data:

1. `ws.send 590` with `req.type:"conversation"` (one query, `partition:""`), then two more
   with `req.type:"message"` (one partition each), each with a fresh `syncId`, ephemeral
   `ek`, identity `ik` and `tempKey`; `deviceName` is a generic browser/OS label.
2. The phone answers through `ws.recv 601` controls. `content.data` is either
   `{syncId, fromDevice, status}` or a batch notice
   `{err, reqId, ts, fromDevice, msgUrl, syncId, ik, batchType, idx, isLast, scopes:[{partition, from, to}]}`.
3. The `dal-worker` (`worker-59322af4.jsonl`) downloads each `msgUrl`:
   `GET https://transfersync.zaloapp.com/api/<token>/download?key=&exp=&sig=` (44 GETs) and
   decrypts with libzproto wasm: `zprotoEd25519GenerateKeyPair` (×4),
   `zprotoSync2DecryptMetadata` (×3, returns `plaintext, senderIdentity, sessionId,
   sessionRecord`) and `zprotoSync2DecryptMessage` (×41, returns `plaintext, sessionId`).
4. `ws.send 591` (`reason` 1) closes each sync.
5. The page then calls `/api/gid/decrypt` 39 times to map `globalId`s found in the synced
   data to uids.

This is what fills the 1-1 conversation list and history on the web. The desktop
equivalents in the table are `/api/transfer-sync-v2/request-sync` (12888, `file`) and
`/api/message/pull_mobile_msg` (12000); neither was called here. For zalor this means a
plain HTTP "history" for 1-1 chats was not observed; see `docs/re/libzproto_wasm.md` for
the Sync2 primitives.

---

## 7. Web login flow

Times are seconds from the first record.

| t | Request | Body / query names | Answer (structure) | Cookies set (name @ domain) |
|---|---|---|---|---|
| 0 | `GET chat.zalo.me/` | | HTML | |
| 0.3 | `GET jr.chat.zalo.me/jr/userinfo` | | `{data:{logged:bool, require_confirm_pwd:bool}}` | `_zlang`@zalo.me |
| 3.7 | `GET wpa.chat.zalo.me/api/login/getServerInfo` (11323) | signed plain | plain config | |
| 3.9 | `GET …/api/login/getLoginInfo` (11134) | ParamCipher | inner `error_code 102` | |
| 3.9 | navigate `GET id.zalo.me/account?continue=` | | HTML | 35-char-named cookie (name over-redacted), `zpdid`, `zlogin_session` @ .id.zalo.me (all httpOnly) |
| 4.6 | `POST id.zalo.me/account/logininfo` | form `continue, v` | `{data:{logged, isTrust, app_name, require_confirm_pwd, status}}` | |
| 4.6 | `GET chat.zalo.me/trusted-device-bridge.html` (iframe) + `trusted_auth_bridge_bg.*.wasm` | | | |
| 4.9 | `POST id.zalo.me/account/authen/qr/generate` | form `continue, cliGenQR, v` | `{data:{code, token, image:"data:image/png;base64,…", options:{enabledCheckOCR, enabledMultiLayer}, new_qr_supported:bool}}` | |
| 4.9 | `POST id.zalo.me/account/authen/qr/waiting-scan` | form `continue, code, v` | after the scan (one poll lasted about 12 s, no 408 seen): `{error_code 0, data:{avatar, display_name, chatUid}}` | |
| 16.9 | `POST id.zalo.me/account/authen/qr/waiting-confirm` | form `continue, code, v` | `{error_code 0, data:{chatUid}}` | **`zpw_sek`**@zalo.me, @.chat.zalo.me, @chat.zalo.me; **`zpsid`**@zalo.me; `zsid`@zalo.me; `__zi`@zalo.me; `zlogtype`@id.zalo.me |
| 25 | `GET id.zalo.me/account/checksession?continue=` | | 302 | `zlogtype` |
| 25 | `GET jr.zaloapp.com/jr/syncsession?token=&continue=` | | 302 | `zpsid`, `__zi` @zaloapp.com |
| 25 | `GET jr.chat.zalo.me/jr/pushsession?token=&continue=` | | 302 | |
| 25 | `GET chat.zalo.me/` | | 302 then HTML | `zpw_sek`@chat.zalo.me |
| 25 | `GET jr.chat.zalo.me/jr/userinfo` | | `{data:{logged, session_chat_valid, info:{name, avatar}}}` | |
| 27 | `getServerInfo` (11323) | adds no key yet | | |
| 27 | `getLoginInfo` (11134) | ParamCipher `{imei, computer_name, language, ts}` | inner `error_code 0`, `data.zpw_enk` | `app.event.zalo.me`@.zalo.me |
| 27 | `wss://ws3-msg.chat.zalo.me/…` | | AUTHEN cmd 1 | |

Cookies sent to API hosts after login: `zpsid` (.zalo.me, httpOnly, SameSite=None),
`zpw_sek` (.chat.zalo.me, httpOnly, SameSite=Lax), `__zi`, `__zi-legacy`, `_zlang`, the
Google Analytics cookies and `app.event.zalo.me`.

**Where `zpw_enk` comes from:** the decrypted `getLoginInfo` `data.zpw_enk`, exactly as on
desktop. The id.zalo.me flow only establishes `zpw_sek`/`zpsid` as cookies; getLoginInfo
needs them to succeed.

Logout (no `/api/login/logOut`, 11135, on the web):

```
POST id.zalo.me/jr/logout-token        form continue -> {data:{token}}
GET  tt-profile…/api/social/profile/deactive  {status:0, imei}
POST id.zalo.me/account/logout         form token  (page navigation)
GET  jr.zaloapp.com/jr/setsid?token=   -> sets zpsid@zaloapp.com
GET  jr.chat.zalo.me/jr/setsid?token=  -> sets zpsid@zalo.me, zpw_sek@chat.zalo.me (cleared)
GET  chat.zalo.me/ -> userinfo {logged:false} -> getServerInfo (+viewerKey) -> getLoginInfo (102)
POST aextra-wpa…/api/session/kickout-info  form token (15300)
-> id.zalo.me/account -> logininfo -> qr/generate -> waiting-scan (left open at exit)
```

### 7.1 Compared with the desktop QR flow (`login/qr.rs`, `capture-2026-12-06-qr-login.md`)

| | Desktop (PC 26.11.20) | Web |
|---|---|---|
| QR creation | `GET {auth}/api/login/reqqr` (ParamCipher, 11133) → `{qr_timeout, token_id, qr_retry, chk_wait_cfirm, base64_qr, chk_wait_scan}` | `POST id.zalo.me/account/authen/qr/generate` (plain form, cookies `zlogin_session`/`zpdid`) → `{code, token, image, options, new_qr_supported}` |
| Poll host | absolute URLs on `qr-id.zaloapp.com` (`/polling/qr/waiting`, `/polling/qr/pc-status`), GET | `id.zalo.me/account/authen/qr/waiting-scan` and `…/waiting-confirm`, POST form `continue, code, v` |
| "still waiting" | scan: HTTP 408 empty; confirm: 200 `{error:-10}` | not observed (the user scanned within one poll); needs a slower capture |
| Scan answer | `{data:{avatar, display_name}}` | `{data:{avatar, display_name, chatUid}}` |
| Confirm answer | body has `zpw_sek, dkey, zpw_kt, uid, profile{…}, …` | body only `{chatUid}`; `zpw_sek` arrives as **Set-Cookie** (three domains), plus `zpsid`, `zsid` |
| Handoff | none (same app) | `checksession` → `jr.zaloapp.com/jr/syncsession` → `jr.chat.zalo.me/jr/pushsession` → `chat.zalo.me/` (302 chain with `token`) |
| Shared | `getServerInfo` (signed plain, same query names) and `getLoginInfo` (ParamCipher, same plaintext keys, `nretry`); `zpw_enk` from getLoginInfo; session cipher; host map from `zpw_service_map_v3` | same |
| Trusted device | `trust-worker` wasm loaded, only `initWasm` | `trusted-device-bridge.html` iframe + `trusted_auth_bridge` wasm loaded; only `initWasm` (and `wmd5`, `parseBank` later); classic QR used |

What `media/qr.rs` would need for a web flavour: a cookie-driven form client for `id.zalo.me`
(no ParamCipher before getLoginInfo), following the 302 chain to collect `zpsid` and
`zpw_sek`, then the existing `getServerInfo`/`getLoginInfo` steps with `type=30`.

---

## 8. Web vs desktop for the same APIs

| Aspect | Desktop | Web |
|---|---|---|
| `zpw_type` / `type` | 25 (Linux) | **30** |
| `zpw_ver` / `client_version` | 698 | **699** (newer bundle) |
| Common query | `zpw_ver, zpw_type` then `params` | same order; `nretry=0` on some calls (`getfriends`, `blocklistv2`, `getrecentv2`, `sendmsg`, `subtab/seen`, `getLoginInfo`); `init` on `getfriends`; `os` and `browser` on `me-v2` |
| `getServerInfo` | `imei, type, client_version, computer_name, sp_mtn, bkt, signkey` | same, plus `floatMenuPos` (post-login call) or `viewerKey` (after logout), inserted before `signkey` |
| Auth host | `wpa.zaloapp.com`, then `wpa.chat.zalo.me` | only `wpa.chat.zalo.me` |
| User agent | `ZaloPC-linux-25v698` (renderer) | a stock desktop Chrome UA (`Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/<major>.0.0.0 Safari/537.36`) |
| Headers on API XHRs | not captured | `accept: application/json, text/plain, */*`, `content-type: application/x-www-form-urlencoded` (also on GET), `origin`, `referer`, `cookie`, `sec-ch-ua*`, `sec-fetch-*`, `priority`, `accept-language`. `origin`/`referer` values are redacted; they should be the chat origin |
| Session cookies | `zpw_sek` from the confirm body, set by main via `setAppCookie` | `zpw_sek` (.chat.zalo.me) and `zpsid` (.zalo.me) as Set-Cookie |
| Response envelope / cipher | same | same (`text/javascript;charset=utf-8`, `data` = session ciphertext) |
| `api.request` cmd ids | same table | same ids where both exist; extra web ids: 12178, 15300, 16214, 16300, 16301, 12740, 12748, 12756 |
| Websocket | not reached in the desktop capture | URL `?zpw_ver=699&zpw_type=30&t=<ms>`; heavy E2EE and sync2 use |
| Logout | `/api/login/logOut` (11135) | id.zalo.me logout-token/logout + `jr/setsid` |

---

## 9. Rust plan: `zalo-client::api`

One module per area, one request struct per call with fields in wire order (serialize with
`Params`, which keeps order), one response struct for `data`. Every request type
implements a small trait:

```rust
pub trait ApiCall {
    const COMMAND_ID: u32;
    const DOMAIN: DomainType;
    const PATH: &'static str;
    const METHOD: Method;            // GET -> params in query, POST -> form `params`
    const EXTRA_QUERY: &'static [&'static str] = &[];   // e.g. "nretry"
    type Response: DeserializeOwned;
    fn params(&self) -> Params;      // SessionCodec plaintext
}
```

Helpers: `JsonString<T>` (serde adapter for the double-encoded fields: `gridVerMap`,
`msgInfos`, `threadIdLocalMsgId`, `globalUids`, `objectData`, `getrecentv2.data`,
`labelData`), `NumStr` (ids and msg ids as decimal strings, parse to `u64`/`i64`),
`IntOrStr` (fields that are int in one call and string in another: `dob`,
`lastActionTime`, `lastUpdateTime`, `createdTs`, `cid`). `imei` is filled from
`ClientInfo`, not by callers. Codec is `SessionCodec` for all of them unless noted.

### Priority 1: `zalor chats`

| Type | Call | Fields (wire order) | Response |
|---|---|---|---|
| `GetMe` | profile GET `/api/social/profile/me-v2` 11139 | `avatar_size, imei` | `MeResp { profile: Profile }` |
| `GetFriends` | profile GET `/api/social/friend/getfriends` 11137, query `init, nretry` | `inc_invalid, page, count, avatar_size, actiontime, imei` | `Vec<Profile>` |
| `GetGroupList` | group GET `/api/group/getlg/v4` 12027, **no params** (needs `ApiRequest` without `params` but with session decode) | — | `GroupList { version: NumStr, grid_ver_map: BTreeMap<String, NumStr> }` |
| `GetGroupInfo` | group POST `/api/group/getmg-v2` 12028 | `grid_ver_map: JsonString<BTreeMap<String, u32>>` | `GroupInfoResp { removeds_group, unchangeds_group, grid_info_map: BTreeMap<String, GroupInfo> }` |
| `GetGroupMembers` | profile POST `/api/social/group/members` 12030 | `friend_pversion_map: Vec<String>` | `{ profiles: BTreeMap<String, MemberProfile>, unchangeds_profile }` |
| `GetProfilesV2` | profile POST `/api/social/friend/getprofiles/v2` 11140 | `phonebook_version, friend_pversion_map, avatar_size, language, show_online_status, imei` | `{ unchanged_profiles, phonebook_version, changed_profiles: BTreeMap<String, Profile> }` |
| `GetMiniProfiles` | profile POST `/api/social/friend/getminiprofiles` 12134 | `friend_ids, avatar_size, inc_invalid, src_req` | `BTreeMap<String, MiniProfile>` |
| `GetLastMsgs` | conversation GET `/api/preloadconvers/get-last-msgs` 10053 | `thread_id_local_msg_id: JsonString<BTreeMap<String, NumStr>>, imei` | `LastMsgs { last_action_id, last_action_id_other, more, msgs: Vec<UserMsg>, group_msgs: Vec<GroupMsg>, page_msgs, clear_unreads: Vec<ClearUnread>, clear_unreads_react }` |
| `ListPinned` | conversation GET `/api/pinconvers/list` 12120 | `imei` | `PinnedConvs { other_tab_convs: Vec<String>, conversations: Vec<String>, version }`, `ids()` → `(is_group, id)` |
| `ListHidden` | conversation GET `/api/hiddenconvers/get-all` 10048 | `imei` | `HiddenConvs { pin, threads: Vec<HiddenThread { thread_id, is_group }> }` |
| `ListArchived` | label GET `/api/archivedchat/list` 12076 | `version, imei` | `ArchivedChats { items: Vec<ArchivedItem { id, type }>, version }` |
| `GetUnreadMarks` | conversation GET `/api/conv/getUnreadMark` 12011 | `{}` | `UnreadMarksResp { data: JsonString<UnreadMarks { convs_group, convs_user }>, status }` |
| `GetMute` | profile GET `/api/social/profile/getmute` 11280 | `imei` | `{ chat_entries: Vec<Mute>, group_chat_entries: Vec<Mute> }` |
| `ListAliases` | alias GET `/api/alias/list/v2` 12205 | `page, count, src, imei` | `{ items: Vec<Alias>, update_time, has_more }` |
| `DecryptGlobalIds` | profile GET `/api/gid/decrypt` 12054 | `global_uids: JsonString<Vec<String>>` | `{ data: BTreeMap<String, String> }` |

Later (same pattern, low value for a CLI): `convlabel/get`, `blocklistv2`, `autodelete` and
`blocksharing` `getConvers`.

For a useful chat list without the phone sync, also implement the websocket queue pulls
(cmd 510/511/515/517/518 with `{first, reqId, lastId, preIds}`) in `zalo-realtime`; on the
web they, not HTTP, deliver missed messages.

### Priority 2: `zalor history`

| Type | Call | Fields | Response |
|---|---|---|---|
| `GetGroupRecent` | group_cloud_message GET `/api/cm/getrecentv2` 12506, query `nretry` | `group_id, global_msg_id: NumStr (2^63 sentinel for newest), count, msg_ids: Vec<NumStr>, imei, src` | `JsonString<GroupRecent { error, last_msg_id, min_msg_id, max_msg_id, msg_jump_id, has_more, is_old, is_filtered, root_msg_id, is_root_del, group_msgs: Vec<GroupMsg>, ts_join_group, is_filtered_by_phase, is_filtered_by_time_join }>` |
| 1-1 history | **unknown on the web** | | sync2 (§6), or the desktop `transfer-sync-v2/request-sync` / `pull_mobile_msg`; needs a capture |

Scroll-back is presumably the same call with `global_msg_id = min_msg_id` (unverified).

### Priority 3: `zalor send`

| Type | Call | Fields | Response | Status |
|---|---|---|---|---|
| `SendGroupText` | group POST `/api/group/sendmsg` 11163, query `nretry` | `message, client_id: i64 (ms), imei, ttl, visibility, grid` | `{ msg_id: NumStr }` | **verified** |
| `GroupTyping` | group POST `/api/group/typing` 11196 | `grid, imei` | none | verified |
| `GroupDelivered` | group POST `/api/group/deliveredv2` 12119 | `msg_infos: JsonString<{ seen, data: Vec<{cmi, gmi, si, di, mt, st, at, cmd, ts}>, grid }>, imei` | `""` | verified |
| `SubtabSeen` | chat POST `/api/subtab/seen` 16214, query `nretry` | `msg_infos: JsonString<{ seens: Vec<{sct, id, msg_id}> }>, imei` | `{ status }` | verified, meaning unclear |
| `SendText` (1-1) | chat POST `/api/message/sms` 11151 | expected `message, client_id, imei, ttl, toid` | `{ msg_id }` | **not captured** |
| `Typing` (1-1) | chat `/api/message/typing` 11144 | `toid, …` | | not captured |
| `SendSticker` / `SendGroupSticker` | chat `/api/message/sticker` 11154, group `/api/group/sticker` 11165 | sticker `id, cateId, type` + target | | not captured |
| Photo upload | `up_file` `/api/{message,group}/upload/photo` 12651/12652, or `file` `/api/{message,group}/photo_original/upload` 11772/11820 then `…/photo_original/send` 11773/11826 | multipart, chunk fields unknown | | **not captured** |

### Priority 4: reactions and recall

| Type | Call | Status |
|---|---|---|
| `React` / `GroupReact` | `reaction` host, `/api/message/reaction` 12410, `/api/group/reaction` 12411 | not captured; incoming reactions arrive in `reacts`/`reactGroups` of cmd 601/610/611 |
| `Undo` / `GroupUndo` | chat `/api/message/undo` 11281, group `/api/group/undomsg` 11192 | not captured |

### Shared response types

`Profile`, `MiniProfile`, `MemberProfile`, `OaInfo`, `BizPkg`, `GroupInfo`,
`GroupSetting`, `Mute`, `Alias`, `ClearUnread`, `GroupMsg` (§5.2), `UserMsg` (cmd 501
shape, to be captured), `Sticker`, `StickerCategory`. Use `#[serde(default)]` widely: many
arrays came back empty here, so their item shapes are unknown.

---

## 10. Next capture (to close the gaps)

Run a new session and spend at least 30 s on each step, writing times into `notes.txt`:

1. Open a **1-1** chat, scroll up twice (history and scroll-back).
2. Send a 1-1 text; have the other account reply (cmd 501).
3. React to a message in 1-1 and in a group; have the other account react.
4. Recall one 1-1 and one group message.
5. Send a sticker (1-1 and group).
6. Send an image, and a large image (> 1 MB) to see chunking.
7. Leave the QR unscanned for 60 s first, to see the web "still waiting" answers.

Tool fixes that would help: write `session.decode_aes.response_id` in the web writer;
keep a non-secret `len=` on response bodies.

---

## 11. Redaction notes for the leak audit (locations only)

All in `page-de5ccf7d.jsonl` unless stated:

| Kind | Location |
|---|---|
| account uid (numeric, unredacted) | `http.response.body_text` of `/account/authen/qr/waiting-scan` and `/account/authen/qr/waiting-confirm`: `data.chatUid` |
| group ids (unredacted) | `session.encode_aes.plain` of `/api/group/getmg-v2`: keys inside the `gridVerMap` JSON string |
| uids (mostly unredacted) | `session.encode_aes.plain` of `/api/social/group/members` and `/api/social/friend/getprofiles/v2`: `friend_pversion_map[]` entries (`"<uid>_<ver>"`); `/api/social/friend/getminiprofiles`: `friend_ids[]` |
| ids as object keys (unredacted) | `session.decode_aes.plain` of `getminiprofiles` (uid keys); `getlg/v4` `data.gridVerMap` and `getmg-v2` `data.gridInfoMap` (all group-id keys) |
| global ids | `session.encode_aes.plain` of `/api/gid/decrypt` (`globalUids`, partly); its `decode_aes.plain` `data.data` keys |
| numeric group id | `ws.send` cmd 545 `payload_text`: `data.info[].gid` |
| message / client ids, timestamps | `group/sendmsg`, `deliveredv2`, `subtab/seen` plaintexts and responses (low risk) |
| public ids (probably benign) | decrypted getLoginInfo `support_pages` |
| over-redaction | a 35-character cookie name on `.id.zalo.me` (as `blob`); the `alias` host URL in `zpw_service_map_v3` (as `name`) |
