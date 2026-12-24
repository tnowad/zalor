# Android requests behind the gap-list items (Zalo Android 26.12.01)

Traces for the items in `docs/android/open-items.md` marked "not traced" or "shape not read". Static reading of the decompiled app only: nothing was run, no request was sent, no code or asset was copied. [C] = read directly in the code, [I] = inferred. File and line numbers are jadx output and only hold for this build.

## Read this first

- zalor runs on a web/PC session. Android's HTTP calls are signed and encrypted by Android native code that zalor does not have. An Android HTTP path is a lead, not a working call: whether the host accepts the web session with PC parameter encryption is unverified for every path marked "Android HTTP" below.
- Android's binary-socket commands (cmd/sub) travel on Android's own TCP session. Nothing shows the web websocket accepts them. Do not send them on a web session without a capture.
- Anything built from this goes behind `unverified-api`. Response shapes are what the Android parser reads, not captured traffic.
- Left out: payments, government ID, ban-risk actions (including follow/add in bulk), server backup writes.

## What can be built, by priority

### 1. No new server call needed

| Item | What to do | Confidence |
|---|---|---|
| Unsafe-link warning | Local check: a non-ASCII character in the link's host means "suspicious" | [C] |
| `chat.msg.update` (type 44) | Handle `live.stream.end` and `live.location.end`, ignore the rest; never list it as a message | [C] |
| Share a sticker pack | `chat.recommended` message with action `recommened.stickerset` (the send call from a web session is untested) | [C] shape |

### 2. A PC/web call exists

| Item | Call | Open point |
|---|---|---|
| Voice typing | upload the recording, then PC `voice2text` (zalor already has it for received voice) | using it for dictation is [I] |
| Close friends | `getclosedfriends`, `closefr/update` | `action` values and list shape unknown |
| Numeric OA id links | `social/oa/convertid` | only resolves the id |
| My OA share QR | `friend/mget-qr` with the OA id | [I] |
| Link safety before download/open | `message/scanurl` | PC feature, not the Android warning |
| Mute exceptions | `setmute`/`getmute` have no exception fields; `advanced` may carry them | needs a capture |
| Block from my timeline | `friend/feed/block` | zalor already has it |

### 3. Android HTTP only (try behind `unverified-api`, may be refused)

| Item | Path |
|---|---|
| Hide a person's activity, hidden list | `api-talk.api.zaloapp.com/api/feed/hide/{add,delete,getList}` |
| Timeline block list | `api-talk.api.zaloapp.com/api/feed/blacklist/getList` |
| Followed OA list | `getpage.api.zaloapp.com/api/page/getListFollow` |
| Calendar across chats | `calendar.api.zaloapp.com/syncevents`, `/getcalendar` |
| Account settings read | `setting.api.zaloapp.com/api/setting/getAll` (PC `setting/me` covers part of it) |
| Voice and caption consent | `zcmp.chat.zalo.me/cmp/consent/v1/*` |

### 4. Socket only on Android (not buildable from a web session as things stand)

Read aloud (TTS; use the OS instead), collections, live emoji, username creation, profile cover change, bio, birthday memory, group join question, OA search and OA chat menu, deep-link resolution, QR change, block calls only, find-by-username switch, birthday switches, third-party app management, email link/unlink, story block list, hide one post, doodle upload.

### 5. Not resolved

"Say hi" sticker source, `chat.video.memo` content keys, stranger-scam warning's network source, account-information export target (server-supplied), where the communities "who may call" rule is applied, friend radar (no Android client; PC wrappers only), email and profile-detail visibility (hidden in this build).

## Chat

Source: Zalo Android 26.12.01 (jadx), static. Paths are under `jadx/sources/`; bare file names are in `defpackage/`. PC means the desktop bundle under `zalo-bundle/pc-dist` (`compact-app-pc.*.js`). [C] read directly, [I] inferred.

Common notation for the socket frames below [C]: little-endian; `str32` = i32 length + UTF-8; `HDR(meta)` = `u8 1, i32 clientVersion, str32 meta, u8 lang (vi 0, en 1, my 2), u8 0`.

### Voice typing (dictation)

- Transport: binary socket, chunked upload, cmd **761**; not HTTP. [C] `r0m.java:37`, `jx4.java:53`
- Capture: AAC in ADTS, streamed while recording; chunk size, stop delay, upload timeout and retries come from remote config (`chat_speech_to_text*`, server `VoiceDictationConfig`: bufferSize, longHoldStopDelay, uploadTimeout, uploadRetry, channels, samplingRate, bitRate, maxRecordTime). Recorder defaults 1 channel, 44100 Hz, 64000 bps. [C] `dhj.java`, `g2t.java`, `l7t.java`, `chj.java`
- Chunk payload: `i32 cliFileId, u16 totalChunks, u16 chunkNo (from 1), i32 totalSize, 4-char extension space padded, str32 JSON, bytes`. Non-final chunks carry totalChunks and size = -1; the final chunk carries both. [C] `jx4.java:53`, `nr4.java` (method `H`)
- JSON: `{rate (default 16000), channels (default 2), token (" <manufacturer> <model> ... android,261201901")}`. [C] `jx4.java:37`, `um7.java`
- Packet: msgType 2, destination = peer or group id, byte `k` = 3 user / 6 group, subCmd 12, or 32 when the conversation is encrypted. [C] for the values; [I] that the flag means E2EE.
- Response (upload-socket ack): `{error_code, data:{cliFileId, text, eos (1 = final), asr:{}}}`; `text` is put in the composer as it arrives. [C] `fe4.java:446`
- Gated by the voice dictation consent (below) and, for messages, sent as ordinary text. [I]
- PC: no dictation into the composer found. PC has `POST {ai_features}/api/aifeatures/voice2text` (cmd 13394), `params` = session AES of `{url}` of an already uploaded audio file; the submit returns `req_id`; the result arrives as a websocket control event `act_type "voice2text"`, `act "convert_finish"`, data `{req_id, err, url, text, has_more}`; client timeout 10 s by default. [C] PC `compact-app-pc` module `lczR`, `lazy/main-startup.*.js` (`requestConvert`, `onReceiveVoiceToTextResultPushEventControl`). A zalor dictation can upload the recording and call this. [I]
- Related, not dictation: Android converts a received voice message with socket cmd **760**, `HDR("")` + `str32 {url, fileId}`; response `data{cliFileId, text, asr}`. [C] `u7t.java:43`

### Read message aloud (TTS)

- Binary socket cmd **759**, subCmd 0: `HDR("") + str32 {"input": text, "encode_type": 0}`. [C] `tnq.java:160`
- Response: `data.url` (audio file). The client waits `len/2 + 100` ms (clamped 100..1000), downloads it into a temp voice cache keyed by MD5 of the text, and plays it. [C] `s8o.java` (case 7), `qnq.java`, `tnq.java`
- Quota: error code `-29`, message JSON `{"available_after": seconds (default 60)}`; the client stores the unblock time and does not send before it. Other codes: 413/429/500 server error, 1002 unreadable symbols, 50001 offline. [C] `tnq.java`, `qnq.java`
- PC: no TTS call and no `speechSynthesis` use found in the bundle. Whether the web socket accepts cmd 759 is unknown; OS TTS avoids it.

### AI / voice data consent

- Screen "Settings consent": two switches, Voice dictation and Video call caption; a switch is shown only when its status is above NO_CONSENT. [C] `com/zing/zalo/ui/settings/SettingConsentView.java:89`
- App ids: `DictationConsent`, `zCloudAIConsent`, `VideoCallCaption`, `ZaloPhotos`. Status: -1 no consent, 0 denied, 1 accepted, 2 pending, 3 revoked, 4 expired. [C] `ny5.java`, `qz5.java`
- HTTP, host `zcmp` (`https://zcmp.chat.zalo.me`); all calls add `client_type=1, client_version`:
  - `/cmp/consent/v1/info?app_id=` -> `data{status, last_update_time}` [C] `cy5.java:37`; GET [I]
  - `/cmp/consent/v1/grant?app_id=`, body `{"status":1}`, POST with encrypted-parameter mode [C] `bz5.java:110`
  - `/cmp/consent/v1/revoke?app_id=` [C] `bz5.java`; POST [I]
  - `/cmp/grant/v1/grant-request`, header `Consent-App-Id`, body RequestConsentParams `{app_id, sub_consent_id, term_id, term_version, extra_data, source?, expired_time?, zcid?}` [C] `ly5.java:452`
- Switching on sends term id/version from remote config `cmp.config_consent.1.*`; the reply `{accept_consent_link, decline_consent_link, link_expired_time, consent_data}` can also be pushed on socket cmd 2211. Switching off opens a server ZInstant template (`...template_revoke`). [C] `jnl.java`, `em5.java`
- PC: no `/cmp/` calls found.

### Unsafe-link warning

- The verdict is computed locally; no server lookup. Every link's host (regex `^(https?://)?([^/]+).*$`) is tested: all ASCII = NONE, any non-ASCII character = SUSPICIOUS (homograph check). [C] `qce.java:423` (`h`, `w`, `m`)
- Levels UNCHECK, NONE, SUSPICIOUS, DANGER, cached on the message as `msg_warning_type`. Used for the bubble banner, the share confirmation dialog, paste-and-send and media store rows. [C] `lng.java`, `h04.java` (`k0`), `zq00.java:209`
- No code that assigns DANGER was found (only read back from stored message properties).
- PC: separate mechanism, `POST {file}/api/message/scanurl` (cmd 12400), `params` = `{url}` -> `{isSafe}`, 5 s timeout, used before web downloads/opens. [C] PC `scanUrl`

### "Say hi" greeting sticker suggestions

- Strings `str_wave_to_hello` and `str_suggest_context_hint_text` have no code reference in this build; the empty-chat header (`NormalUserEmptyView`) has no stickers. `say_hi_box_*` belongs to the birthday greeting sheet (`ShareSayHiBoxView`), a different feature. [C]
- What exists: a server-sent `suggestStickerKeyword` (on the profile/friend card content, msgType 35, and the friend-accepted popup); the popup runs the ordinary sticker keyword suggestion for it. [C] `fh4.java:56`, `em5.java`, `com/zing/zalo/ui/MessageHintSuggestActivity.java` (`b0`, `c0`)
- PC equivalent for keyword -> stickers: `/api/message/sticker/suggest/stickers` (cmd 11741). [C]
- Trail stopped: no greeting sticker list found; server ZInstant empty views (`ChatZinstantEmptyView`) were not traced.

### Collections (the note about socket frames is correct)

- All binary socket, no HTTP. The zCloud / My Documents collections only: no group id in any frame and items are bound to the My Documents thread (`204278670`). [C] `zkh.java`, `kh0.java`, `kkh.java`
- Frames (msgType 1, subCmd 0); `ids` = `i32 n, n * (i64 cliMsgId, i64 globalMsgId)`; `info` = `str32 {name, thumb, description}`; `verTime` = i64 last collection-info version:

| cmd | action | payload after `HDR(meta)` | source |
|---|---|---|---|
| 2106 | create | ids, info, i64 verTime, u8 pin | `zkh.java:1255` |
| 2107 | rename / edit | i64 collectionId, info, i64 verTime | `com/zing/zalo/ui/mycloud/collection/CreateNewCollectionView.java` |
| 2108 | add / remove items | i64 collectionId, ids, u8 op (0 add, 1 remove [I]), i64 lastModifiedItemTime | `zkh.java:964` |
| 2109 | list collections | i64 lastCollectionId (cursor), i64 verTime | `zkh.java:1358` |
| 2110 | list items | i64 collectionId, i64 cliMsgId, i64 globalMsgId (cursor, -1 -1 first), i64 lastModifiedItemTime | `zkh.java:1412` |
| 2111 | delete collections | i32 n, n * i64 collectionId, i64 verTime; meta `{"src":"collection_detail"}` | `kh0.java:387` |

- Collection JSON: `collectionId, name, description, thumb, size, createdTime, lastModifiedTime, lastModifiedItemTime, isPin`. Item: `{cli, glb, addTime}`. [C] `hkh.java`, `kkh.java`
- Responses `{error_code, data}`: create `{collectionInfo, listMsgId, lastModifiedInfoTime, needResync}`; edit `{collectionInfo, ...}`; delete `{success[], ...}`; list `{listInfo[], hasMore, lastCollectionId, lastModifiedInfoTime}`; items `{listMsgId[], hasMore, lastMsgId{cli,glb}, lastModifiedItemTime}`. [C] `ykh.java`, `xkh.java`, `wkh.java`
- Sync events: `actionType` 1 create, 2 edit, 3 delete, 4/5 item changes, then item-delete info; each carries the old and new version time. Carrier cmd not traced. [C] `zkh.java:596`
- Group photo albums: no group album/collection API (HTTP or socket) found. The `str_album_*` strings are these collections; profile timeline albums are separate (social-feed cmds 2031/2032).
- PC: no collection or album endpoint and no mention of these cmds found.

### Live emoji

- A floating quick-react button in the chat (tap/hold), not a new asset protocol. [C] `com/zing/zalo/ui/widget/liveemoji/LiveEmojiButton.java`, `LiveEmojiPickerView.java`
- Send: socket cmd **1690** (1-1) / **1691** (group), msgType 2, byte `b`=1, `l` = client msg id: `i64 cliMsgId, i32 type (1 = emoji), u16 len + emoticon code (e.g. /-heart), i32 size (hold strength * 100)`. [C] `rd4.java:55363`, `ogy.java` (`w`)
- Receive (same cmds): `{msg:[{text:{type: "heart"|"emoji"|"buzz"|"killemoji"|"winballoongame", data:{to, fromU, fromD, fromA, cliMsgId, attach:{emoji, size, buzzTime}}}}]}`. [C] `y1j.java:370`
- Picker list: built-in default `[{rType, rIcon}]` of about 96 emoticon codes, replaced by server `liveEmojiInfo`; artwork is the app's emoticon set. [C] `xfe.java`, `j820.java`
- Settings: server `live_emoji_config{setting_feature, setting_conversation, enable_in_chat_head, default_emoji}` plus local per-conversation on/off. [C] `uuz.java`
- PC: keeps a `LiveEmoji` table of `{rType, rIcon}` (reaction icons); no 1690/1691 send or effect handler found.

### `chat.msg.update` (message type 44)

- Not a visible message: a control update applied to an earlier message; the client runs a handler and does not list it as a chat row. [C] `jog.java:8`, `n94.java`, `pf.java:245`
- Content is the usual `{title, href, thumb, description, action, params}`; only `action` and `params` (a JSON string) are used. [C] `rf4.java`
  - `live.stream.end`: `params{globalMsgId, cliMsgId}` -> marks that live stream message ended. [C] `zqo.java` (`c`)
  - `live.location.end`: `params{globalMsgId, cliMsgId, live_location_id, liveVer, lat, long}` -> ends that live location with its last position. [C] `zqo.java:44` (`b`)
- No other actions are handled; ignoring unknown ones matches Android.

### Share a sticker pack to a friend

- A chat message of msgType 12 (`chat.recommended`), `action = "recommened.stickerset"`. [C] `h8o.java:1466`
- Content: `title` = pack name, `thumb` = pack `iconPreview`, `href` = configured share URL (default the `ZALO_APP_S` host), `description` empty, `childnumber` 0, `params` = the pack's category JSON as a string (`id, name, desc, iconUrl, iconPreview, thumbUrl, source, sourceUrl, totalImage, group, status, version, expireTime, ...`). Message text = "Introducing sticker set <name>". [C] `h8o.java`, `nzo.java`
- Sent on the normal chat send path (socket on Android). [I]
- PC renders this action; no PC send call for it found.

### Round video memo (`chat.video.memo`, type 28)

- The type is only mapped by name (`jog.java:8`); no memo-specific content keys, parser branch or sender were found. Strings `str_video_memo_*` have no code reference. [C] for the absence in the decompiled Java
- Content appears to fall to the generic `{title, thumb, href, description, action, params}` parse (`h04.java`, rich-content switch). [I]; that method's branch conditions are mangled by jadx.
- PC: no `chat.video.memo` string in the bundle.
- Trail stopped: exact `params` keys (duration, size) need a captured message.

## Settings and privacy

Android 26.12.01, static reading only. [C] read in code, [I] inferred. Paths are under `jadx/sources/`; `defpackage/` omitted.

Notation: `cmd N/s` = chat-socket `RequestPacket` cmd N, subCmd s, `uid` = own id, little-endian. `u8/u16/i32/i64` integers, `ver` = i32 clientVersion, `str16/str32` = u16/i32 length + UTF-8. Signing of HTTP calls is Android's own (http-and-login.md), unusable to zalor. "PC" = zalor `docs/re/web-api-catalog.md`, `pc-network.md`, `crates/zalo-client/src/api/`.

### Settings synced with the account

Read (user settings) [C]
- GET-style signed request `https://setting.api.zaloapp.com/api/setting/getAll` (host key `system_setting_s`), params `client_setting` (JSON `{font_size, android_font_scale, font_size_current}`, optional), `inc_mute=0`. `gfv.s0` 7756; `j820.f` 395.
- Response: `settings{...}`, `privacy{...}` (entries `{id, value}`), `reminders`, `clearReminders`, `expiredDuration`. `j820.m/n`.
- PC equivalent: `GET {auth}/api/setting/me` (flat `{key: number}`), write `/api/setting/update` (one key).

Not user settings [C]
- `https://register.zaloapp.com/api/settings/getLatestZaloSettings` (param `timestamp`; `c0` 592) and `getAllZaloSettingsPaging` (params `page`, `keyLv0`; `ysh` 739) return remote config (feature flags): `data{timestamp, settings, hasMore, keyLv0}` (`ztf` 250-285). Auth mode probably ENCRYPT_PARAMETER [I] (`oyh`).
- `/api/privacy/updatePrivacy` and `getAllPrivacy` exist in the URL table (`y1i` 1214) with no caller found. [I] dead.

Writes (two id namespaces) [C]
- `cmd 273/1`: `u16 id, u16 value, str32 extra` (privacy ids). `gfv.q3` 7550.
- `cmd 271/0`: `u16 id, u16 value` (general ids). `gfv.s3` 7858.
- `cmd 272/1`: `u8 1, ver, u16 n, n x (u16 id, u16 value, str32)`. `gfv.p3` 7358.
- `cmd 273/2`: feed visible period, see below.

Privacy keys in `privacy{}` (`j820.m` 2281-2360) [C], with the `cmd 273` id (`j820.q`; name-to-id pairing [I], taken from pref names and UI) and PC key where one exists:

| Android key | id | PC `setting/me` key |
|---|---|---|
| receive_message (1 all, 2 friends) | 1 | receive_message |
| view_photo (1/2) | 2 | - |
| allow_comment (1/2) | 4 | - |
| view_birthday (0..2) | 7 | view_birthday |
| notify_detail_message | 9 | - |
| reply_sms_use_zalo | 10 | - |
| display_seen_status | 11 | display_seen_status |
| receive_birthday_notify | 14 | - |
| online_friends | 15 | - |
| receive_friend_phone / _uname / _qr / _ecard | 17 / 18 / 19 / 20 | add_friend_via_phone / - / _qr / _contact |
| view_latest_feed (0/1) | 21 | - |
| receive_friend_group | 22 | add_friend_via_group |
| allow_auto_friend | 23 | - |
| display_recommend_friend | 24 | display_on_recommend_friend |
| accept_stranger_call | 25 | accept_stranger_call |
| allow_auto_friend_view_feed | 26 | - |
| online_status | 27 | show_online_status |
| notify_my_birthday | 31 | - |

Also present, no id traced: view_username, enable_room_wifi, recently_online_status, limit_visible_feed `{value, ts}`.

General ids (`cmd 271`, `j820.s`) [C]: 1 auto-play voice, 3 enter sends, 4 popup message, 5 unlock screen for popup, 6 sound, 7 vibrate, 13 group notifications, 17 video auto-play, 19 sticker suggestions, 20 people-you-may-know, 31 theme, 32 cross-device backup, 38 chat labels, 40 jump to first unread, 43 2FA, 45 chat filter, 46 filter tags on message tab, 48 bank card suggestions, 49 video channel, 50 call waiting background, 54 font size sync, 56 group post suggestions, 57 invoice card parsing, 58 label migration flag, 59 unbox stranger threads. Ids 8, 12, 14-16, 39, 41, 44, 47, 51, 52 are handled but not named here.

`settings{}` section names seen: auto_play_video, notify_call, setting_call_ringtone, setting_call_background, enable_show_tab_other_timeline, enable_auto_parse_bankcard, enable_auto_parse_paymentcard, sync_msg_backup_restore, enable_zvideo_section_timeline, enable_auto_send_bank_transfer_image, setting_profile_ui, sync_font_size_os, migrate_setting_38_complete, show_stranger_msg_directly (`j820.m`).

### Block calls only

- Block: `cmd 382/0`: `u8 1, ver, u16 count, i32 uid x count, u16 source`. `gfv.f` 5481. [C]
- Unblock: `cmd 383/0`: `u8 1, ver, i32 uid, u16 source`. `gfv.g2` 5729, `o72.f`. [C]
- List: `cmd 384/0`: `u8 1, ver, i32 160, i32 0, i32 0`. Response `data{expireTime (s, default 86400), data[]{userId, username, displayName, avatar, gender, dob, phoneNumber, isFr}}`. `o72.c`, `m72`, `w62`. [C]
- Per-user state for the block sheet: `cmd 385/0`: `u8 1, ver, i32 uid, u16 source`; response `data` = int array of block types (values not decoded). `BlockViewBottomSheet` 600-625, `w92`. [C] shape
- PC: no equivalent found (`/api/friend/block` blocks messages and calls together).

### "Find me by username" friend-request source

- `cmd 273/1`, id 18, value 0/1, extra = tracking-source JSON. Read back as `privacy.receive_friend_uname`. `zviews/SettingFriendRequestView` 150-320. [C]
- Siblings: 17 phone, 19 QR, 20 name card, 22 group.
- PC: no key in the list zalor reads.

### Tell friends about my birthday

- `cmd 273/1`, id 31, value 0/1 (`privacy.notify_my_birthday`). Unset local state is tri-state (2) and shows as on whenever birthday visibility is not "hidden". `settings/SettingManageBirthday`, `sn1.H`, `rlr.k0`. [C]
- Choosing birthday visibility may batch ids 7 and 31 in one `cmd 272/1`, both with the visibility value (`settings/SettingBirthday`, gated by `oa30.H()`). [C]
- PC: none.

### Remind me of friends' birthdays

- `cmd 273/1`, id 14, value 0/1 (`privacy.receive_birthday_notify`). `SettingManageBirthday.a7`. [C]
- Server-stored, not local. PC: none in `setting/me`.

### Email and profile-detail visibility

- Rows "Hiển thị email" and "Hiển thị thông tin chi tiết" are set GONE in `settings/SettingPrivateView` 563-566 and no code found shows them again. [I] dead UI in this build.
- Code behind them: `cmd 271/0`, id 21 (email) / 22 (details), value 0 only me, 1 public, 2 friends (`array_privacy_show_mode`). `xc2` 225-238, `j820.r`. [C] These ids are in the 271 namespace, not the 273 table above.
- PC: none.

### Third-party apps

Messaging block list and authorised apps are socket only; no PC/web equivalent found.
- Authorised apps list: `cmd 910/0`: `i32 page (from 1), i32 25`. `data[]{app_id, name, desc, icon, company, userPermission{access_profile, send_msg, access_friends_list, push_feed}, userPermissionReq{same}, user_consent, force_set_pwd, form_type}`. `zviews/AuthorisedAppsView`, `thirdparty/model/AuthorisedApp`. [C]
- Remove an app: `cmd 912/0`: `i64 app_id` (`kh0` ~97). [I] purpose.
- Change an app's permissions: `cmd 911`: `i64 app_id` + one i32 0/1 per permission (`gfv.g3` 5763). [I] layout partly read.
- Apps blocked from messaging: `cmd 1207/0`: `i32 page, i32 25`; `data{total, listApps[]{zappId, appName, desc, logoLink, company, isBlocked, ...}}`. `zviews/GameManageBlockAppsView`, `hcb`, `ccb`. [C]
- Block/unblock: `cmd 1205/0`: `i64 zappId, u8 flag` (`gfv.l3` 6669; flag is the inverse of the method argument, block/unblock polarity not confirmed).

### Stranger-scam warnings in chats

- Data is per contact, from the server: `{type, banner_warning, msg_info_warning}`; `banner_warning` is JSON text `{desc_vi, desc_en, desc_friend_vi, desc_friend_en}`; `msg_info_warning` is `{desc_vi, desc_en, action}`. `j72`, `ls4.X` 906-1000. [C]
- Display (`m14` ~305-345): type 2 = strong scam-warning banner; type 1 = "not friends yet" banner, shown depending on friend state and whether the user dismissed/opened it (`lv4`); type 0 = client default, non-friend strip. [I]
- Trail stops: the only parser call found is `ContactProfile.o3`, fed from the local column `blacklist_info` (`v2b`, `n27`). The network response that writes it was not found. `str_stranger_warning_prompt` has no code or layout reference.
- PC: not found in zalor docs.

### Mute a conversation, with exceptions

Server side. [C]
- Set: `cmd 623/2`: `u8 threadType (1 user, 2 group), i32 id, i32 startSec, i32 durationSec (-1 until turned on), u8 1, ver, str16 trackingSource, u8 lang (0 vi, 1 en, 2 my), u8 n, n x (u8 key, u8 value)`. `km` 440-475, `bx7` case 15.
  - keys: 1 MENTION (groups only), 2 REMINDER.
  - MENTION values: 1 off, 2 @me, 3 @me and @all, 4 @all. REMINDER values: 1 off, 2 on.
  - A "mute" exception means "still notify".
- List: `cmd 620/0`: `u8 1, ver, u16 lang` (`aoe` 799). Response has `group[]{id, start_time, duration, mention, reminder}`, `chat[]{id, start_time, duration, reminder}` (seconds), with `mention`/`reminder` using the values above. `ugh`.
- Push: `{conversationType, userId, action (0 = unmute), startTimeServer, duration, mention, reminder}` (`y1j.E`; dispatch cmd not located).
- PC: `POST {profile}/api/social/profile/setmute` `{toid, duration, action, startTime, muteType, imei}` has no exception fields; `getmute` returns `advanced` (null in zalor's sample). [I] `advanced` may carry these exceptions; needs a capture on an account that set them on the phone.
- Android additionally has a local "ignore mute for mentions" preference (`bhh.d`, `l9o.IGNORE_MUTE_MENTION`).

### Link, change, unlink email

All socket, `target id = own id` (`yg8`, `eh8`; `r2`, `mc8`, `j03`). OTP flow, shapes only. [C]
- Link/change: `cmd 2160/0`: `u16 0, u8 1, ver, u16 0, u16 srcType, str32 srcParams, u8 mode (1 set up, 2 change), str16 email`. Response `cool_down`, `otp_length` (default 5), `email`.
- Verify OTP: `cmd 2163/1`: `u8 1, ver, u8 mode, str32 {"otpCode"}`.
- Resend: `cmd 2162/1`: `u8 1, ver, u8 mode, str32 ""`; response `cool_down`, `otp_length`.
- Unlink: `cmd 2161/0`: `u16 0, u8 1, ver, u16 0, u16 srcType, str32 srcParams`. [I] identification: called from the confirm-remove action and clears the cached email.
- Current email cached locally as `ACCOUNT_EMAIL_INFO_<uid>` `{email}`; feature gate `features@setting@account@email_setup@enable`.
- PC: no equivalent found.

### Request a copy of account information

- No API in the app code. The row opens a server-supplied Zinstant/action from remote config `features@setting@account@export_data@actionData` (`rgy.A`, `settings/SettingAccountAndSecurityV2View`). [C] Target not determinable statically.

### Communities: who may call

- No separate call setting found. The only string is `str_hide_members_group_call_for_other` ("you can only call the owner/deputies"), with no direct code reference found. [I] It follows the group setting `lockViewMember` (hide member list), which PC has (`/api/group/setting/update`, group-admin.md).
- Trail stops: the code path that shows the string was not located.

### Timeline and story privacy

Stranger comment / photo access [C] (`settings/SettingPrivateView` 835-860, `SettingFeedPrivacyView`)
- `cmd 273/1`: id 4 (comment) and id 2 (view photos), value 1 allowed / 2 friends; id 21 (view latest timeline) 0/1; id 26 (what auto-added friends may see).

Visible period [C]
- `cmd 273/2`: `u16 28, u16 value, i64 ts, str32 {"srcType":n}` (`gfv.r3` ~7700). Read back as `privacy.limit_visible_feed{value, ts}`; value 0 = no limit, 1 = rolling window with `ts` = length in ms (7/30/180 days), else a fixed start date [I].

Block someone from my timeline [C]
- `https://api-talk.api.zaloapp.com/api/feed/blacklist/add` params `userIds, sourceType, sourceParams, lang`; `blacklist/delete` params `userId, sourceType, sourceParams`; `blacklist/getList` exists. `gfv` 5305, 5600; `y1i` 1264-1272.
- PC: `POST {friend}/api/friend/feed/block` `{fid, isBlockFeed, imei}` is the equivalent; zalor already has it.

Hide a friend's posts: see next section.

Block from my stories [C]
- Add: `cmd 1349`: `u8 1, ver, u16 n, i32 uid x n, u16 source`. Remove: `cmd 1350`, same layout.
- List: `cmd 1351`: `u8 1, ver, i32 1, i32 <constant>`; response `data[]{userId, displayName, avatar}`. `nr4` 719-900, `mkp`, `zviews/StoryBlockedListView`. (subCmd not read.)
- PC: none found.

These three list screens are behind the local flag `ENABLE_BLOCK_HIDE_PRIVACY_SETTING`.

### Hide a post, hide a person's activity, hidden list

- Hide a person: `.../api/feed/hide/add` params `userIds, sourceType, sourceParams, lang`; `hide/delete` params `userId, sourceType, sourceParams`; hidden list `hide/getList`. Same host as blacklist. `gfv` 5814, 6450; `y1i` 1274-1278. [C] URLs; getList response not read.
- Hide one post: `cmd 1914/0`: `u16 0, u8 1, ver, u16 0, i32 n, i64 feedId x n, i32 0`. `gfv.K1`, `si9.O`, `ni9`. [C] layout, [I] purpose (success removes the post and shows "hidden" toast).
- PC: none found. `/api/setting/hidden/getAll` on `setting.api.zaloapp.com` is the hidden-chats list, not this.

## Profile, social, groups, OA

Static reading of Android 26.12.01. [C] read directly, [I] inferred. Paths are under `jadx/sources`; `dp/` = `defpackage/`. "Socket c/s" = RequestPacket cmd/sub, version byte 1 unless noted. "ver" = int `CoreUtility.l`; `str` = int32 byte length + UTF-8; integers little-endian. Signed Android HTTP (`t0m.h`) is not reusable from a web/PC session.

### Profile cover change
- PC equivalent: none found (PC has no cover upload, see docs/re my-profile).
- Upload socket, cmd 164 sub 6, chunked (dp/o130.java ~229, dp/ds4.java ~392) [C].
- Fields (dp/ux4.java) [C]: first-params = int16 length + extension padded to 4 chars ("jpg "), int16 160; int width, int height; int16 0, u8 1, int ver, int16 0; cover only: u8 pushFeed, int16 trackingSourceId, str, str description (camera log/caption), u8 lang (1 en, 2 my, 0 other). Assembly order of the four blocks in the upload packet not traced.
- Response `{data:{url}, picId}` (dp/x3s.java ~95) [C]. url "null", "" or "-2" = failure (dp/wx0.java ~155) [C].
- Client-side minimums from server config `safety@social@upload@min_w_cover|min_h_cover|min_size_cover` (social/presentation/profile/cover_preview/PreviewUpdateCoverView.java:113) [C].

### Create username
- Irreversible: the app warns it cannot be changed or deleted.
- PC equivalent: none (PC only looks users up by username).
- Check availability: socket 1567/0, `str username` (dp/gfv.java:7409) [C]. Create: 1569/0, same params (gfv.java:2023) [C].
- Rule: starts with a letter, 6-20 chars of a-z 0-9 _ - (str_create_username_hint) [C].
- Check success = valid (1000). Errors: 1003 must start with a letter, 1004 format, 1005 taken (ui/zviews/UpdateUsernameView.java, CreateUserNameView.java) [C/I].
- Checking "" returns an error whose payload is `{"suggest":[...]}` (dp/s2s.java) [C]. Create success `{error_code, data:{url}}` [C].

### Birthday wishes memory (list, delete)
- PC equivalent: none found.
- List: socket 2201/0: u8 1, int ver, int64 from, int64 to, u8 0; one request per year (dp/v12.java:144, dp/ti9.java:1486) [C].
- Response `data.list_item[]` of JSON strings: interaction_type, sender_id, receiver_id, interaction_id, ts_send, metadata (type 1 greeting card: local_path_image, width, height) (dp/d2t.java ~1383, birthdayhub/model/a.java) [C]. Stored locally.
- Delete: local DB only, no request (dp/gg7.java, dp/v12.java) [C].
- Related: send a wish interaction is 2200/0 with version byte 2 [C]; layout not fully read.

### Close friends (list, add, remove)
- PC equivalent (use this): `GET {profile}/api/social/friend/getclosedfriends` (PC cmd 11141) and `POST {friend}/api/friend/closefr/update` (11421) with `params=encodeAES({"fids":[uid],"action":N})` [C]. No PC UI calls them: `action` values and the list response shape are unknown.
- Android list: socket 390/0 or 390/1 (dp/goc.java:517) [C]. Sub 0: no params, data = array (or string) of uid strings. Sub 1: u8 1, int ver; data `{items:[{uid,...}], expiredTime}` (default 604800).
- Android add/remove: socket 389 same sub (dp/on.java:56) [C]: (sub 1 only: u8 1, int ver), u8 op (0 add, 1 remove), int uid, one uid per request. Data = string holding a JSON int array.
- Sub 1 is the "speed dial" variant flag (dp/iro.java) [I]. Limit config max_close_friend, default 6.

### Bio / About me edit
- PC equivalent: none found.
- Read: socket 1813/0: int16 0, u8 1, int ver, int16 0, int uid, str, int16 0; `data` parsed as profile details: bio, majors, position, homeTown, company, relationship, musicFavSong (dp/gfv.java:1758, dp/o36.java:95) [C].
- Write: socket 1811/0: int16 0, u8 1, int ver, int16 0, int ownUid, str JSON (gfv.java:6280) [C].
- JSON is an array of `{type, updateData}`; bio = `{type:7, updateData:text, isPushFeed:0|1}` (o36.java ~310) [C]. The editor also sends the other non-empty fields of the profile object, so read first and preserve them. Max 100 chars (ext_profile_limit_lenght_text_large) [C].
- ext-profile (`/api/v1/ext-profile`) is asked only for `badge`, not bio (dp/dg00.java ~1500) [C].

### Group membership question
- PC equivalent: none found.
- Read: `joinQuestion` in group info (dp/bn2.java:296) [C].
- Admin set (owner only in UI): socket 1754/0: u8 1, int ver, str "", int gid, str question (dp/cg.java case 21, ~367-420) [C]. Max 250 chars (dp/wbc.java:36). Empty string presumably clears [I].
- Joiner answer = the join request: socket 244/4: u8 1, int ver, str "", int16 lang, int gid, str answer ("" if no question), int joinSource, u8 poolType, str linkUrl (dp/gfv.java:7315; zviews/GroupLobbyView.java:408, JoinGroupView via dp/mdc.java:785) [C]. The question is shown when group flag `a1c.A` is set and joinQuestion is non-empty.
- Join errors handled include 17002, 17014-17016, 17032, 18004, 19530 (dp/nac.java) [C]; meanings not mapped.
- Pending list: socket 231/1 (u8 1, int ver, int gid, int, int); data `{loadMore, lstRequestUser:[{uid,dpn,avt,msg,inviteUid,inviteDpn,reqSrc,discoverItemType,time}]}` (dp/hqd.java) [C]; `msg` is presumably the answer [I].

### OA followed list, "My OA"
- PC equivalent: none found.
- `GET/POST {get_follow_s = getpage.api.zaloapp.com}/api/page/getListFollow`, signed Android: device_type, avatar_size, subcmd=1 (dp/gfv.java:4323) [C].
- Response `data[]`: uid and profile fields plus is_fan, ttf, chatable, desc, alias (dp/e2b.java ~125-180) [C].
- "My OA" (str_tabme_my_oa, "OAs I follow") is server-configured: me-tab config gives `urlOA` (default `https://h5.zdn.vn/zapps/220259427665569271/`, an H5 mini app), flag `enable_items.my_oa`, optional `myOAInfo{actionType,actionData}` (dp/iv5.java ~285-312) [C]. Which of these the tap uses was not traced.
- `/api/page/getListNoneFriend` is for phonebook contacts, not OA following (dp/s86.java:474) [I].
- ManageOACategoryView is a mis-named calendar category screen, not OA management [I].

### OA search (global search OA tab)
- PC equivalent: no `oaSearchRS` or OA search call in the PC bundle; PC can only do exact username lookup (`/api/friend/search/by-user-name`).
- Global search is socket 515, sub 4 or 5: u8 1, int ver, str keyword, int 160, int 1, int 50, u8 type, int16 source, u8, str rankingRules (dp/gfv.java:8754) [C]. Callers: source 87 (dp/u1n.java:1316), 88 (dp/k46.java:191), 90 (dp/p1n.java:256), sub 5 (dp/tw1.java:1537). Which caller backs the OA tab was not pinned down.
- Response `data`: oaSearchRS, contactSearchRS, phoneSearchRS, uNameSearchRS, miniAppRS. oaSearchRS items: uid, type, is_fan, avt, ttf, dpn, chatable, desc (dp/v9n.java ~360-600) [C].
- The tab also offers "find OA by @username" with a full username (str global_search_tab_oa*) [C].

### OA chat bottom menu
- PC equivalent: none found (no menu request in the PC bundle).
- Socket 1911/2: int pageId, int cachedMenuVersion, int deviceType, int16 trackingSource, str-like (int len + bytes) tracking (dp/gfv.java:8157, called from dp/cmb.java) [C].
- Menu JSON: `{ver, menu:[{menu_id, menu_type, name, data, data_popup, is_tracking, id_tracking, submenus:[...]}], zinstant_menu}` (dp/qxi.java, dp/dyi.java) [C]. Cached in table page_submenu. Exact response wrapper around this JSON not traced; `menu_type` action meanings not mapped.
- `zinstant_menu` is a native-layout template variant; `menu` is the plain fallback [I].

### Numeric OA id, catalog.zalo.me, zaloapp.com/qr links
- Android resolves every link (zalo.me, catalog.zalo.me, zaloapp.com/qr/, zalo://) server-side: socket 901/3: u8 1, int ver, str url, int source, int, u8 ctxType (0 none, 1 group, 2 page), int ctxId (-1) (dp/rdw.java:40) [C].
- Response `data:{type, item, profile:{uid,disp,avt,status}}` (dp/qdw.java) [C]. type: 1 user/OA (item.userId), 2 chat with profile, 3 feed (item.feedId), 4 web link (item.link), 5 (item.cateId), 7 group (gid, ginfo), 8 group lobby (gid, joinSrc), 9/11 call, 12 action (item.action, item.data).
- `zaloapp.com/qr/l?tk=` is account login and handled separately (dp/ook.java:40): never follow or approve it.
- PC equivalent for numeric OA id: `GET {profile}/api/social/oa/convertid?params=encodeAES({"oa_ids":[id]})` (11863); data[oaId] = uid [C].
- PC has phone-style zalo.me/zaloapp.com and `zalo://username/` handling; no zaloapp.com/qr resolver; catalog.zalo.me appears only in bypass/H5 domain lists [C].

### Draw-a-doodle
- PC equivalent: PC receives and shows `chat.doodle` as a photo type; no doodle send endpoint found in the PC bundle. Sending the drawing as a photo is the available route [I].
- Android: ui/chat/picker/doodle/DrawDoodleView.java; upload type DOODLE_PHOTO over the upload socket, cmd 754 (same group as chat photo), sub likely 3 [I] (dp/o130.java, dp/ds4.java).
- Response as photo upload: `data:{org,thumb,hd,fileSize,hdSize,thumbSize}`, photo_info (dp/x3s.java ~205) [C]. Message type chat.doodle. Full upload packet layout not verified.

### Zalo Calendar cross-chat list
- PC equivalent: none (no syncevents/getcalendar in the PC bundle; PC only has per-group `/api/board/listReminder`).
- `{calendar_api_s = calendar.api.zaloapp.com}/syncevents` (dp/gfv.java:4114) and `/getcalendar` (gfv.java:8514), signed and encrypted Android HTTP [C].
- syncevents: eventsRange = JSON array of `{rangeId,timeMin,timeMax,lastEventId,lastTimestamp,eventHash}`. getcalendar: eventsRange, srcReq (int), isFirstReq ("1"/"0") [C].
- Response: `data` keyed by range index string; each `{lastTimestamp, lastEventId, isLoadMore:"1"|"0", eventHashStatus, events:[]}`; also expiredDuration (default 604800) (dp/ut2.java ~85-370) [C].
- Event: eventId, startTime, endTime, orgStartTime, orgEndTime, allDay, createTime, modifiedTime, remind[], repeat[], repeatInfo, calendarType, title, desc, creatorProfile{id,dpn,avt}, creatorType, ownerType, ownerId, eventType, extraInfo, eventData, eventStyle, attendees[{id,dName,avatar}], location (dp/iu2.java) [C].

### Friend radar
- Android 26.12.01: only leftover str_radar_* strings; no radar screen or `/api/lan` request found [C for the search, I that it is removed].
- PC bundle has endpoint wrappers only (no UI callers), domain friendLan [C]:
  - `GET /api/lan/friends` {avatar_size:160}
  - `GET /api/lan/status` {imei}
  - `GET /api/lan/leave`
  - `POST /api/lan/submit` params=encodeAES(JSON(obj)), object shape unknown
  - `POST /api/lan/samemacs` {avatar_size, lan: JSON string, nearby: JSON string}
- Response shapes unknown.

### My QR: show, change, disable
- Android socket 900 (dp/gfv.java) [C]: sub 0 get my QR (no params); sub 1 change code (irreversible: the old code stops working); sub 3 `int uid` QR of a user/OA; sub 4 int count + uids.
- Response `data:{qrImgLink, avt, qrBackgroundLink}` (dp/kg.java ~1110) [C].
- PC equivalent for show: `POST {friend}/api/friend/mget-qr` params={"fids":[...]} [C]. No change or disable call in PC.
- Disable/enable: menu items in MyQRView call an observable (dp/u1h.java case 4, dp/vth.java); likely the "add friend via QR" privacy setting [I]. Request not traced.

### My OA share QR
- Same screen as My QR in OA mode, socket 900/3 with the OA's uid (dp/ix2.java ~425-455) [C].
- PC: `/api/friend/mget-qr` with the OA id may work; not verified [I].
