# Contacts: friend requests, find by phone, block, groups, birthdays

How zalor reads and changes the contact graph. Sources: the PC bundle's request builders
(`compact-app-pc.*.js`, class with `sendFriendRequest`, `getRequestedFriends`, `setBlockFriend`, ...),
its English strings (`lazy/lang-en.*.js`), zca-js (MIT, `findUser`, `sendFriendRequest`,
`getSentFriendRequest`, `getFriendRecommendations`, `blockUser`; shapes re-derived, nothing copied)
and read-only live calls with the CLI (`zalor contacts`, counts and key names only).

Marks: **V** verified on the wire (live, 2026-12-06), **B** read from the PC bundle (path, method
and param names exact; response only as far as the PC reads it), **I** inferred (zca-js, memory,
or a guess; treat as unverified).

All calls are session calls (`docs/re/web-api-catalog.md` §3): `zpw_ver, zpw_type`, then `params`
(AES) in the query for GET or the form for POST. Domain `friend` unless noted. `imei` is filled by
the client. Code: `crates/zalo-client/src/api/contacts.rs`.

## 1. Calls

| Call | Id | Method, path | Params (wire order) | Mark |
|---|---|---|---|---|
| `FindUser` | 11420 | GET `/api/friend/profile/get` | `phone, avatar_size(240), language, imei` (+`reqSrc` when given) | path/params B, response keys V |
| `ListRecommendations` | 11437 | GET `/api/friend/recommendsv2/list` | `imei` | B, response V |
| `ListSentRequests` | 12203 | GET `/api/friend/requested/list` | `imei` | B, response V |
| `SendFriendRequest` | 11424 | POST `/api/friend/sendreq` | `toid, msg, reqsrc, imei, language` | B |
| `AcceptFriend` | 11427 | POST `/api/friend/accept` | `fid, language` | B |
| `RejectFriend` | 11428 | POST `/api/friend/reject` | `fid` | B |
| `UndoFriendRequest` | 11441 | POST `/api/friend/undo` | `fid` | B |
| `RemoveFriend` | 11423 | POST `/api/friend/remove` | `fid, imei` | B (unused by the UI) |
| `BlockUser` / `UnblockUser` | 11422 / 11433 | POST `/api/friend/block` / `unblock` | `fid, imei` | B |
| `BlockFeed` | 12204 | POST `/api/friend/feed/block` | `fid, isBlockFeed(0/1), imei` | B |
| `ListBlocked` | 11429 | GET `/api/friend/blocklistv2`, query `nretry=0` | `page(1), count(50), avatar(75)` | V (empty list) |
| `GetRequestStatus` | 11430 | GET `/api/friend/reqstatus` | `fid, imei` | params B, response V |
| `RelatedGroups` | 11439 | POST `/api/friend/group/related` | `friend_ids` (a JSON array **as a string**), `imei` | params B, response V |

State-changing calls (send, accept, reject, undo, remove, block, unblock, feed block) were **not**
run against the live service; only their request shapes are covered by the scripted-transport
tests.

### 1.1 Phone numbers

The PC turns `0xxxxxxxxx` into `84xxxxxxxxx` and sends that as `phone` (V, bundle: `e.startsWith("0")
&& (e = "84" + e.substring(1))`). zalor also strips spaces, dots, dashes, parentheses and `+`, and
drops a leading `00`; 8 to 15 digits must remain (`normalize_phone`). Error 216 is "invalid phone
number" in the PC (B). Error 224 on `sendreq` is logged by the PC as the target's friend list
being full (B).

### 1.2 Responses

- `profile/get` data keys (V, own number): `uid, zalo_name, display_name, avatar, cover, gender, dob,
  sdob, status, globalId, bizPkg, isEnterpriseAccount`. Note `uid`, not `userId`. There is **no**
  `phoneNumber` and no `isFr`, so the relation (friend, request open) comes from `reqstatus`. The
  card shows the number that was searched.
- `recommendsv2/list` (V): top keys `recommItems, expiredDuration, collapseMsgListConfig`. Each item is
  `{recommItemType, dataInfo}`; `dataInfo` keys: `userId, displayName, zaloName, avatar, bizPkg, dob,
  gender, isEnterpriseAccount, isSeenFriendReq, phoneNumber, recommInfo, recommSrc, recommTime,
  recommType, status, type`. **Requests received are the items with `dataInfo.recommType == 2`**
  (B, bundle filters on it); the greeting is `dataInfo.recommInfo.message`; `recommTime` orders them
  (units not confirmed; only used for ordering). Other types are friend suggestions (not shown).
  The live account had 0 requests received, so `recommInfo`'s inner keys for a type-2 item are B.
- `requested/list` (V): a map `userId -> {userId, displayName, zaloName, avatar, globalId, bizPkg,
  isEnterpriseAccount, fReqInfo}`; `fReqInfo` keys `message, src, time` (seconds; the PC treats `-1` as
  unknown).
- `blocklistv2` (V): `{profiles: [], version, hasMore}`. The live list was empty, so the entry shape is
  I (decoded leniently: `userId` or `uid`, `displayName`, `zaloName`, `avatar`).
- `reqstatus` (V): `{addFriendPrivacy, isSeenFriendReq, is_friend, is_requested, is_requesting}`.
  `is_requested` = we asked them; `is_requesting` = they asked us (B, PC naming).
- `group/related` (V): `{groupRelateds: {"<uid>": ["<gid>", ...]}}`. Used for "groups in common".
- Friends carry `sdob` (V: `dd/mm/yyyy`, e.g. 42 of 89 friends have one) and `dob` (B: seconds). A
  hidden year shows as `00` or absent (I).
- Block and request actions answer `{}`-like data; zalor ignores the body (I).

## 2. Realtime (controls, `act_type == "fr"`)

PC `friend-worker` constants (B): `add`, `remove`, `block`, `unblock`, `add_closefr`, `rm_closefr`,
`req` / `req_v2`, `reject`, `undo_req`, `refresh`. For `req_v2`, `reject` and `undo_req` the data is
`{fromUid, toUid, ...}` (B: the PC picks the end that is not the account). Handling
(`crates/zalor-backend/src/real/contacts/mod.rs`):

| act | what zalor does |
|---|---|
| `req_v2`, `req` | reload both request lists; when `fromUid` is someone else, the new request is announced (info line, badge) |
| `reject`, `undo_req` | reload both lists |
| `add` | the pair are friends: drop open requests, reload the friend list (and birthdays) |
| `remove` | the lookup card, if shown, goes back to "Add friend" |
| `block`, `unblock` | reload the block list |

The payload beyond `fromUid` / `toUid` (greeting, names) is not relied on: the lists are re-read, so a
wrong guess about the payload only costs a request. A new request is also a desktop notification:
`ModelCore::apply` turns `ContactsEvent::RequestReceived` into a `MessageNotice` with `request` set
(title "New friend request", body "name: greeting", or the name alone with previews off), through the
same notifier as messages, so the notifications switch, do-not-disturb hours, coalescing and the sound
apply; clicking it opens the chat with that person (`u:<uid>`).

A `contact_tab` control (§6) means another device looked at the tab: nothing is unseen here either.

## 3. What the official client does, and zalor's version

PC "Contacts" (`STR_CONTACT_TAB_*`): Friends list, "Joined groups and communities", "Friend requests"
(Requests received (N), Requests sent (N), suggestions), "Group invitations". Per person: "Block
messages and calls" (`friend/block`) and "Do not allow this user to view my feed" (`feed/block`); the
block list lives in settings (`blocklistv2`). The PC has **no** birthdays list; it shows the profile
"Birthday" row and an e-card line "Today is $0$'s birthday" (`STR_ECARD_BIRTHDAY_TODAY`) in a chat.

zalor:

- Nav: Friends, Groups and communities, Friend requests (badge = requests not yet seen), Group
  invitations (badge = invitations), Birthdays, Blocked, Add friend (phone).
- Groups: built from the conversation list (all groups, `member_count` from `getlg`), search with
  accent folding, sort by activity / name / member count; click opens the group chat. No extra call.
- Requests: received (Decline / Accept) and sent (Cancel request); optimistic-free: a busy mark until
  the server answers, then the row goes.
- Find by phone: normalise, `profile/get`, then `reqstatus` for the relation. Card: Message, Add friend
  (greeting field prefilled with the PC's default "Xin chao, minh la <name>. Ket ban voi minh nhe!"),
  Cancel request, Accept.
- Block: profile dialog ("Block messages and calls" / Unblock, "Hide my diary from them"), the Blocked
  page (Unblock), and a strip above a blocked 1-1 chat. The chat header's avatar opens the profile.
- Birthdays: from friends' `sdob` (else `dob`), refreshed with every friend list; the page lists
  today and the next 30 days (days left, "turns N" when the year is known); a chat with a friend whose
  birthday is today shows "Today is <name>'s birthday".
- Opening a chat with anyone: `State::open_direct` makes an empty local `u:<uid>` conversation (hidden
  from the chat list until it has a message; no history is requested), so friends, search results and
  birthday rows can be written to. The first send goes through the normal 1-1 send path.
- Profile dialog: picture, name, status, phone (when the profile shows it), birthday, gender, groups in
  common, Message, friend-request actions, block and diary actions.

## 4. Live test (read-only)

```
zalor contacts          # counts and key names of recommendsv2/list, requested/list, blocklistv2, getfriends, group/related, reqstatus
zalor contacts --own    # also looks up your own number with friend/profile/get (the number is not printed)
```

Result on 2026-12-06: 11 recommendation items (0 requests received), 1 request sent, 0 blocked, 89
friends of which 42 have a birthday (`sdob` `dd/mm/yyyy`), the key sets quoted above.

## 5. Not covered

Close friends (`closefr/update`, `social/friend/getclosedfriends`: builders in the PC bundle with
no caller), LAN radar (`/api/lan/*`, shapes unknown), scanning a QR code, following an Official
Account (no request builder). The "clean up contacts" modal is a business-account limit popup with
a server QR code, not a tool. §7 lists what was added after §1.

## 6. The "seen" state of requests, and group invitations

Code: `crates/zalo-client/src/api/contact_tab.rs`, `crates/zalor-backend/src/real/contacts/mod.rs`, model
`Contacts::{unseen_count, invites}`. Marks as in §1. None of the writes was sent live.

| Call | Id | Method, path | Params | Mark |
|---|---|---|---|---|
| `ReadRequests` | 12232 | POST `/api/friend/recommendsv2/read-requests` | `uids_seen` (array of uids) | B (`sendClearUnreadFriendRequest`) |
| `ReadContactTab` | 12231 | POST `/api/friend/read-contact-tab` | `ts` | B (`readContactTab`) |
| `LastReadContactTab` | 12230 | GET `/api/friend/last-read-contact-tab` | none | B; answer `{ts}` live V (number) |
| `ListGroupInvites` | 12170 | GET `/api/group/inv-box/list` | `mpage 1, page, invPerPage, mcount, lastGroupId, avatar_size, member_avatar_size` | B; answer `{invitations, hasMore, total}` live V (empty) |
| `JoinFromInvites` | 12172 | GET `/api/group/inv-box/join` | `grid, lang` | B |
| `DeleteGroupInvites` | 12171 | GET `/api/group/inv-box/mdel-inv` | `invitations` (a JSON string of `[{grid}]`), `block` 0/1 | B |

- **Seen state**: each request received carries `dataInfo.isSeenFriendReq`. Live (2026-12-07) it is a
  **boolean** on the items (the sample had no request received; the first item's flag was a bool), so
  zalor reads it as bool, 0/1 or absent (`IntOrStr`), absent meaning not seen. The badge on "Friend
  requests" counts the received requests the server calls unseen (`ContactsEvent::UnseenRequests`, sent
  after every list load) plus new realtime ones. When the "Friend requests" page is shown, zalor clears
  the badge at once and sends `read-requests` with those uids, then `read-contact-tab` with the time in
  milliseconds (I: the PC passes its `getTimeNow()`; units not confirmed). The PC's `onOpenContactTab`
  sends the tab mark when the whole contact tab opens with unread requests; zalor sends both together
  from the requests page.
- **Other devices**: control `act_type` `contact_tab`, `act` `CLICKED` (the PC's constant; zalor accepts
  any `act`), `data {ts_clicked}` -> the PC records the access time and clears its unread; zalor clears
  the unseen set.
- **Group invitations** (`STR_CONTACT_TAB_GROUP_INVITATIONS`): the list is `{invitations: [{groupInfo
  {groupId, name, avt, creatorId, totalMember, currentMems, setting, adminIds, type}, inviterInfo {id,
  dName, zaloName, avatar, type}, grCreatorInfo, expiredTs}], hasMore, total}` (B; the PC drops an item
  with no inviter or creator info or whose `expiredTs` has passed; zalor drops the expired ones).
  Accept = `inv-box/join`; decline = `mdel-inv` (`block` 1 also blocks that group's invitations; the
  PC can block the inviter too; zalor offers neither block). A group that needs admin approval answers
  error 240 in the PC (`WAITING_APPROVE`); zalor shows the error line. The list is read after
  `Load` and the page offers Decline and Join; the nav badge is the count. Only the first page
  (10) is read.

Live (read-only, `zalor rowstate`, 2026-12-07): 0 invitations; `hasMore` bool, `total` number;
`last-read-contact-tab` `{ts}` number.

## 7. Added calls (none sent live)

Request shapes are from the PC bundle (**B**); responses are decoded leniently and unverified.

| Call | Id | Method, path | Params |
|---|---|---|---|
| `FindByUsername` | 10004 | GET `/api/friend/search/by-user-name` | `user_name, avatar_size` |
| `DismissRecommendation` | 11438 | POST `/api/friend/recommendsv2/remove` | `uid, src, type` |
| `ListOnlineFriends` | 11290 | GET `/api/social/friend/onlines` (profile) | `imei`; answer `{onlines:[{userId}]}` |
| `GetQrCodes` | 12128 | POST `/api/friend/mget-qr` | `fids`; answer `uid -> URL` |
| `BlockOa` / `UnblockOa` | 12681 / 12682 | POST `/api/social/oa/block` / `unblock` (profile) | `oaid` |

- **`reqsrc`** (`FRIEND_REQUEST_SRC_*`): phone search 85, username 86, group chat 31, name card 32,
  chat 30, suggestion 90, QR 47. zalor sends 85, 86, 90 or 30 (`RequestSource`). The same codes
  come back in `recommInfo.source` and `fReqInfo.src` and are shown on request rows.
- **Refused requests**: `sendreq` / `accept` error codes 210, 215, 216, 221-225, 231-235, 251 map to
  the PC's `STR_FRIEND_REQUEST_FAIL_*` cases; 222 and 225 mean the two are friends.
- **Suggestions**: `recommendsv2/list` items with `recommType` 1.
- **Stranger warning** (`STR_STRANGER_*`): above a 1-1 chat flagged `stranger`; add or accept or
  cancel the request, block, report, delete. The PC's black-list variant ("Scam alert") needs
  server data zalor does not read.
- **Official Accounts**: profile `type >= 1` with `oaInfo` entries `{label, value}`.
