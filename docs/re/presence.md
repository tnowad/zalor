# Presence: typing, read receipts, last online

Sources: the official PC bundle (`app/pc-dist/compact-app-pc.*.js` and `lazy/lang-{vi,en}.*.js`,
studied read-only, reimplemented), `docs/re/api-verification.md`, and zca-js (MIT).

Labels used below:

- **[V-capture]** seen in the `web-1` capture.
- **[V-bundle]** read in the official bundle; not captured on the wire.
- **[I]** inferred.

No typing, seen or `online_status` frame exists in the capture (`capture-2026-12-06-web-1-ws.md`
§3 lists 602 and 501/502 as not seen). Everything below except the 522 group receipt shape is
therefore **[V-bundle]**, and nothing has been sent or received live.

## 1. Realtime events

### 1.1 Receipts (cmd 502 1-1, 522 group; same container) 

| Item | Shape | Status |
|---|---|---|
| `delivereds[]` | `{msgId, seen, deliveredUids[], seenUids[], realMsgId, groupId, mSTs}` | group [V-capture]; 1-1 [V-bundle] |
| 1-1 thread id | bundle: `groupId` (prefixed `g`), else `threadId`, else `deliveredUids[0]` | [V-bundle]; zalor reads `threadId` before `deliveredUids[0]` |
| `groupSeens[]` | `{groupId, msgId, seenUids[], ...}`, treated as `seen: 1` | [V-bundle] (empty in the capture) |
| `seens[]` | 1-1: `{idTo, msgId, ...}` | [I] (zca-js; empty in the capture) |

A receipt with `seen != 0` or non-empty `seenUids` means those users read the conversation up to
`msgId`. The bundle also calls `updateLastActionTime(uid, now, SEEN)` for each of them, so a read
receipt counts as a sign of life.

### 1.2 Typing and file sending (cmd 602, `actions[]`) [V-bundle]

`{act_type, act, data}` where `data` is a JSON object string **without its outer braces** (the bundle
wraps it in `{` `}` before `JSON.parse` for typing; zalor accepts a complete object too).

| `act_type` | `act` | `data` | Meaning |
|---|---|---|---|
| `typing` | `typing` (1-1), `gtyping` (group) | `{uid, gid?, ts, isPC}` (`ts` in ms; the bundle divides to seconds) | composing a message |
| `fsending` | `sending` (1-1), `gsending` (group) | `{uid, gid?, ts, isPC, fdata}` | `fdata` is a JSON string `{act, fType, clientId}` |

`fdata.act`: 1 send (show "sending file"), 2 cancel (hide, only for the same `clientId`),
3 group photo skeleton, 4 clear it (the last two draw a placeholder in the log, not an indicator;
zalor ignores them). `fdata.fType`: 1 file, 2 folder. Events whose `uid` is the own account are
dropped ("block send to me typing").

There is **no** "recording a voice message" or "sending a photo" activity in the bundle: the only
activities are typing and file/folder sending (plus the group-photo skeleton). Nothing else is
invented.

### 1.3 Online status [V-bundle]

`act_type: "profile"`, `act: "online_status"`, `data: {uid, lastOnline}` (`lastOnline` in ms),
as a 602 action (JSON string) or a control (object). Ignored when `lastOnline` is missing or 0.

## 2. Timing (official constants) [V-bundle]

| What | Value | Bundle name |
|---|---|---|
| Typing indicator lifetime | 10 s | `typing: 1e4` |
| File-sending indicator lifetime | 20 s | `fsending: 2e4` |
| Own typing call | at most once per 10 s per chat window, on text change | `functionTyping` |
| "Active" window | 180 s | `online_configs.user_active_time` |

The official client ignores a repeated typing event while one is showing (its timer is not
extended). zalor refreshes the expiry instead, so the indicator does not flicker off before a
steady typer's next event; this is the one deliberate difference.

## 3. Showing it

### 3.1 Read receipts and delivery status [V-bundle]

Offsets are characters in `compact-app-pc.6ed8ac72dac5ca3df561.js`.

- Which message: `shouldShowMessageStatus` (module `rJdt`, `J`, @19214814). Own message, not
  recalled. Failed: always. Otherwise, with an item after it in the list (any item: an incoming
  message, a system line): only a still-sending message, and only if the next item is not an own
  message in the same state. With nothing after it: yes. So "Sent", "Received" and the seen
  avatars show on the last item of the list only, and vanish when anything follows.
  zalor: `message_log::shows_status`.
- Text and icon (`U`, @19210675): sending = clock "Đang gửi" (`STR_SENDING`), sent = check "Đã
  gửi", delivered = double check "Đã nhận", failed = warning circle "Gửi lỗi" on a red pill
  (`STR_MESSAGE_ERROR`, `.--error`). Pill: 22 px high, radius 12, padding 0 8 0 6, 12 px text,
  16 px icon, right-aligned under the bubble (CSS @1204885).
- Read (`L`/`w`, @19208680): no pill and no text. The readers' avatars (`xxs`, 16 px) replace
  the pill, right-aligned, first reader rightmost, each overlapping the previous by 2 px. At
  most 3 items: with 4 or more readers, 2 avatars and a "+N" chip with N = readers - 2 (the
  chip is 16 px high, min 20 px wide, radius 8, 2 px left of the avatars). It applies to 1-1
  chats too (the peer's avatar). The text "Đã xem" with an eye icon exists only for a group whose
  member list is hidden (`group_privacy.hide_member`); zalor has no such group state.
- Who: each member whose seen mark (a message-id watermark from `getStatusMsg` /
  `getStatusMsgGroup` and the receipts of section 1.1; `getMetaInfo`, @9623266) is at or after
  the last own message. All readers sit on the last message; nobody sits on "their" last read
  message. A member who read an older message only appears nowhere.
- Hover (groups): title "Đã xem:" (`STR_SEEN_BY`; "Read By:") plus "Tất cả" (`STR_ALL`) when
  every other member read it, then the names. Click: the message-info dialog with "Đã xem" and
  "Đã nhận" lists (`MSG_INFO`), for 1-1 chats too.
- Limits (`canShowSeenForGroup`, @21895479): a group shows seen status only with at most
  `max_member_group_show_seen` members (feature flag, default 20) and no Community. Larger groups
  still show Sent/Received but nothing once read (`STR_SEEN_NOTE`).
- Setting: "Hiện trạng thái đã xem" (`STR_PRIVACY_SHOW_SEEN`) is the server-side privacy setting
  `display_seen_status` (`/api/setting/update`, 12033). The client has no gate of its own for
  sending or showing receipts: the server stops sending your read mark and theirs. zalor has no
  toggle for it (see Not done).
- Sending a read mark: `readMessageOfCurrentConv` when the chat view is active (window
  focused) and the messages changed, and on switching conversation (@16595400). zalor:
  `State::open_conversation`, `set_attended` and the arrival of a message in the open chat.
- Failed messages keep their pill; a click sends them again (the official client has a round
  retry button beside the bubble; zalor uses the pill).

### 3.2 Typing

Chat-list row and the chat: `STR_TYPING` " is typing", with `STR_FSENDING` ("is sending File…")
and `STR_FSENDING_FOLDER`. zalor shows, in English:

- the chat-list preview is replaced by the typers ("Lan is typing…", group: "Lan and 2 others
  are typing…") in the accent colour;
- the chat header subtitle ("Typing…" in a 1-1 chat, the names in a group);
- a line above the composer.

All three vanish at expiry or when the person's message arrives.

### 3.3 Last active

Strings (vi): `STR_JUST_NOW` "Vừa truy cập", then "Truy cập {n} phút trước" / "giờ trước"
(`STR_MIN_AGO(S)`, `STR_HOUR_AGO(S)`), `STR_YESTERDAY` "Truy cập hôm qua", else a `d/m/yyyy` date.
Rules (`getLastActiveText` / `getLastActiveTimeText`): within 180 s of the last sign of life is
"just now" (and online); under 1 h minutes; under 24 h hours; a UTC-day difference of at most one is
"yesterday"; otherwise the date. Nothing for a time more than 180 s in the future. zalor shows the
English equivalents ("Active now", "Active 5 minutes ago", ...) in the 1-1 header and a green dot
on the avatar (header and chat list) while active. Groups show no presence
(`online_configs.enable_group: false`).

Sources of the time, newest wins (`max`):

1. the friend list's `lastActionTime` (ms) for every friend (what the official header uses while
   `online_configs.is_enable_new` is 0);
2. `GET {profile}/api/social/profile/lastOnline` (cmd 12090), asked when a 1-1 chat is open and
   the peer is not already active; params `{uid, conv_type, imei}` with `conv_type` 1 user, 2 OA,
   0 group; response `{lastOnline, settings}`. The bundle asks at most once per second per chat;
   zalor at most once a minute per user. `settings.show_online_status == false` hides the user
   [V-bundle] (zalor treats a missing/0 time as unknown);
3. `online_status` pushes (1.3);
4. signs of life: an incoming message, a typing event and a read receipt (`updateLastActionTime`).

## 4. Sending

| What | Call | Rules |
|---|---|---|
| Typing | `POST {chat}/api/message/typing` `{toid, destType 3, imei}` (11144); `POST {group}/api/group/typing` `{grid, imei}` (11196, [V-capture]) | on a composer edit, at most every 10 s per chat |
| Read, 1-1 | `POST {chat}/api/message/seenv2` `msgInfos {data[{cmi,gmi,si,di,mt,st,at,cmd,ts}], senderId}` + `imei` (12118) | for the peer's messages up to the newest one, at most 50 per request, only once per message |
| Read, group | `group/deliveredv2` with `seen 1` + `subtab/seen` | existing |
| Delivered, 1-1 | `POST {chat}/api/message/deliveredv2` `msgInfos {seen 0, data[...]}` (12117) | 250 ms after arrival, batched, own messages excluded |
| Delivered, group | `group/deliveredv2` | existing |

Read receipts go out only while the conversation is open and the window is shown and focused
(`State::set_attended`): opening a chat, a message arriving into it, or the window regaining focus
produce `MarkRead`. 1-1 receipts need the message item, so only messages received in this session
(or in the offline queue) are acknowledged; synced history is not [I].

## 5. Verification status

| Piece | Status |
|---|---|
| 522 group `delivereds[]` shape | [V-capture] |
| `group/typing` request | [V-capture] |
| act names, shapes, 10 s / 20 s / 180 s, own-typing throttle | [V-bundle] |
| `lastOnline` request/response | [V-bundle]; no live run |
| 1-1 `seenv2` / `deliveredv2` / `typing` | [V-bundle]; calls sit behind `unverified-api` |
| 1-1 `seens[]` shape, ordering fallback by numeric id | [I] |

## 6. Live test steps

Never open the websocket from a test script (no tail, sync or the desktop app).

1. Read-only HTTP: sign in with the saved session and call `GetLastOnline::user(<friend uid>)`
   through a temporary CLI path; log only whether `lastOnline` is a positive number and the keys
   of the response (`lastOnline`, `settings`), never ids or names.
2. With the desktop app (the user runs it, since it opens the websocket): ask a friend to type
   and check the chat-list row, header and composer line; ask them to read a message of yours and
   check "Seen" (1-1) / the avatars (group). Send a file from the phone and check "is sending a
   file…".
3. Only then try our own typing and read receipts against a test account, watching the other
   side.
