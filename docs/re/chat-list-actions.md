# Chat-list actions, labels and search

What the official Zalo PC client (`app/pc-dist/compact-app-pc.*.js`, read-only) does for the
chat list's context menu, "Phân loại" labels and search, and what zalor sends. Every fact is
marked:

- **V** verified: read in the bundle's code (request builder or handler) or seen in a live
  read-only call.
- **I** inferred: not seen in code or on the wire, or a guess about semantics.

No write below was sent live (the rules for this work: read-only HTTP only). All writes are
`V` as to *request shape and key order* (from the bundle's request builders) and `I` as to
*server behaviour* (error codes, side effects). Code: `crates/zalo-client/src/api/chat_actions.rs`
(behind `unverified-api`), `apps/zalor/src/real/chat_list.rs`, model in
`crates/zalor-model/src/{list_actions,search}.rs` and `state/list_actions.rs`.

Every write goes through `POST` with `params` AES-encrypted in the form, query `zpw_ver,
zpw_type` (the same as every session call). `imei` is the device id.

## 1. Row context menu (V: `conversation menu` class, `STR_*` keys)

Official order (items hidden by role/feature flag are omitted):

1. Open in a child window, View info (1-1 only)
2. Pin / Unpin conversation (pin only offered with a last message; always for "My Cloud")
3. separator
4. Label shortcut (a submenu of the labels, checkmark on the current one, "Manage labels")
5. Mark as read (when unread count or mark) / Mark as unread
6. Rename alias (friends)
7. separator
8. Add to group
9. Mute (submenu: 1 hour, 4 hours, until 8 AM, until turned back on) / Unmute
10. Hide conversation / Unhide
11. Delete conversation (danger)
12. separator
13. Unfriend (1-1), Leave group (groups), Report

zalor shows, in that order: Pin/Unpin | Label (submenu), Mark as read/unread | Mute (submenu:
1 hour, 4 hours, until 8 AM, until turned on) or Turn notifications on, Move to Other / Focused,
Hide | Delete. Mute is local (docs/settings.md, Muting); a muted row shows the grey unread badge,
or a bell-slash when it has nothing unread. The info panel's Mute button offers the same
choices. Add to group, alias, unfriend, leave and report are not in the list menu yet.

## 2. Pin: `POST {conversation}/api/pinconvers/updatev2` (12122)

V. Params `{actionType, conversations}` (key order). `actionType` 1 pins, 2 unpins
(`PinDataManager`: `pin` -> `u`=1, `unpin` -> `h`=2). The builder also has `tab`; the pin
manager leaves it `undefined`, so it is absent. `conversations` are `g<group id>` / `u<uid>`.
The older `pinconvers/update` (12121) sends `{version, conversations}` (the whole list);
unused. I: error 160 means the client's list is stale (PC re-reads `pinconvers/list`).

Realtime (V): control `act_type` `pinned_convers`, `act` `update`, `data {pinIds:
["g<id>"|"u<uid>"], action, ts}`; `action` 1 is a pin, otherwise unpin. zalor applies the pin
locally (new pins above the existing ones).

## 3. Mark as unread / read

V. `POST {conversation}/api/conv/addUnreadMark` (12013): `params = {"param": "<json>"}` where
the json is `{convsGroup:[M], convsUser:[M], imei}` and `M = {id, cliMsgId, fromUid, ts}` of
the conversation's last message (group ids without the `g`).

`POST {conversation}/api/conv/removeUnreadMark` (12014): `{"param": "<json>"}`, json
`{convsGroup:[id], convsUser:[id], convsGroupData:[{id,ts}], convsUserData:[{id,ts}]}`; no
`imei`.

`GET conv/getUnreadMark` (12011, already read at login) lists the marks.

I: a mark without a loaded last message sends `cliMsgId` "0" and the id as `fromUid`.
I: the `mark_unread` realtime control (V: dispatched to a handler) has an unknown payload;
zalor re-reads `getUnreadMark` when one arrives.

## 4. Move to "Other" (archive): `POST {label}/api/archivedchat/update` (12077)

V. Params `{ids:[{id, type}], version, actionType, imei}`; `type` 1 group (id without `g`),
0 user; `actionType` 0 adds to the archive ("Other" tab), 1 removes it. `version` is the
last `archivedchat/list` version (zalor reads it just before). Answer `{version,
needSync}` (V: `_handleSucess` reads both).

Realtime (V): control `archived_chat`, `act` `update`, `data {version, items}`; PC re-reads
the list when `version` is newer. zalor re-reads `archivedchat/list` and replaces the set.

## 5. Hide: `POST {conversation}/api/hiddenconvers/add-remove` (10049)

V. Params `{del_threads, add_threads, imei}` (this order); each is a JSON *string* of
`[{thread_id, is_group}]`. Hidden chats sit behind a PIN: `hiddenconvers/update-pin`
(`GET`, `{new_pin: md5(pin), imei}`) sets it, `hiddenconvers/reset` removes it,
`hiddenconvers/get-all` returns `{pin, threads}` (read at login). In the official client a
first hide opens the "create PIN" dialog.

zalor: Hide checks `get-all`; with no PIN set it refuses ("set a PIN in the official app")
and rolls back. Viewing the hidden section needs the PIN and is not built. At login zalor takes
`get-all` threads as the hidden set and keeps them out of the list and search.

Realtime (V): control `hidden_chat`, `act` `add_remove` (`data.add_items`/`del_items`; I: the
items are `{thread_id, is_group}` like `get-all`), `reset`, `change_pin`.

## 6. Delete conversation (for me)

V. 1-1: `POST {chat}/api/message/deleteconver` (11778) `{toid, cliMsgId, conver, onlyMe:1,
imei}`; group: `POST {group}/api/group/deleteconver` (11835) `{grid, cliMsgId, conver,
onlyMe:1, imei}`. `cliMsgId` is a fresh request id; `conver` = `{ownerId, cliMsgId,
globalMsgId}` of the newest message (`_initObjDel`; `ownerId` is the sender, own uid for
"0"). E2EE conversations use `message/deleteconver` under the E2EE host and
`group/deleteConv` (16010 / 16110); not implemented (E2EE is another area).

I: the server removes the history up to `conver` for this account only. zalor needs the
real `cliMsgId` of the newest message, which it has only for messages it handled; otherwise
it refuses ("open the chat once, then delete it") and rolls the row back.

## 7. Labels ("Phân loại")

Host: `label` (`label-wpa.chat.zalo.me`). V.

- `GET convlabel/get` (12161): `{imei}` -> `{labelData: json<[Label]>, version,
  lastUpdateTime}`. Item: `{id:int, text, textKey, conversations:[str], color, offset,
  emoji, createTime}`. `conversations` are uids and `g<group id>`. A built-in label has an
  empty `text` and a `textKey` such as `STR_LABEL_TODO` ("Reply later"; the official client
  translates it). `GetLabels` is a read, safe live.
- `POST convlabel/update` (12160): `{labelData: "<json of the whole list>", version, imei}`
  -> the same shape with the new `version`. In the "legacy" flow every change (create,
  rename, recolour, delete, assign) sends the **entire** list. A newer flow
  (`isNewUpdateLabelFlow`, `submitRequest({actionData, localLabelData, localVersion})`) sends
  action records and may answer `shouldResync`; its wire shape is not read; zalor uses the
  legacy flow. I: the server accepts it (a label `version` mismatch probably errors and zalor
  then reloads the list).
- A conversation holds one label (`getLabelObjByConversaionId` returns the first). zalor
  moves a conversation between labels, so it is on at most one.
- Realtime (V): control `label_convers`, `act` `update` -> PC re-reads the labels; zalor too.
- Colours: any CSS hex string (`Tag_24_Filled` icon tinted by `_verifyColor(color)`). Live
  (2026-12-06, `zalor labels`, read-only): a real account has 5 labels, version 109, with the
  colours `#D91B1B`, `#4BC377`, `#FAC000`, `#0068FF`, `#2AC5BB` (V; the editor offers these
  five and three of zalor's own), each on 3 to 17 conversations. Every `LabelItem` field
  parsed (`id`, `text`, `textKey`, `conversations`, `color`, `offset`, `emoji`, `createTime`).
- Row: a coloured tag glyph with the label name before the preview text, and the filter
  "Phân loại" dropdown above the list (a conversation list for one label, or all). The
  official row shows the tag icon in the label's colour.

## 8. Row status icons

- **@ marker (V for the data)**: group messages carry `mentions` (the `mentionInfo` array):
  `{uid, pos, len, type}`, `type` 1 / uid `-1` is `@All`. zalor already decodes it into
  `RichText.mentions`. The row shows an "@" badge when an unread live message of a group has a
  mention with `uid == me` or `@All`; it clears when the conversation is read (opened, read
  elsewhere, `UnreadCleared`). Not persisted across restarts. I: the official client also marks
  replies to your message the same way; zalor does not.
- **Sending / failed (I for the look)**: the model's pending / failed status of the account's
  newest message in a row gives a clock (sending) or a red exclamation (failed) before the
  preview, in place of nothing.

## 9. Search

V: the PC bundle has **no server-side message search call**. Its search is local (the
`search-worker` bundle indexes the local message database); the only server searches are
`friend/search/by-user-name` (find a user to add), `recentsearch/list` + `update`
(`{version, imei}` -> `{list_recent, list_keyword}`), and sticker searches. So zalor searches
locally too:

- Contacts: the known profiles and 1-1 conversation names.
- Groups: group conversation names.
- Messages: the loaded message windows (history, restored cache, realtime) and, on demand,
  the synced history on disk (`HistoryStore`); text, rich text, file names, link titles,
  contact names, locations and poll questions.
- Matching: case and Vietnamese-diacritic-insensitive (`text::fold_vietnamese`, the fold the
  in-chat search shares; `search::Query` here, `search::find_matches` there), every word of
  the query must occur. Score: whole text equals the query (100), starts with it (80), a word
  starts with it (65), occurs inside (50), words in other order (40 / 25). Messages: best
  score, then newest; at most 50 are kept. Hidden conversations are left out. A contact with
  no chat yet opens an empty local one (`State::open_direct`, as the contacts pages do).
- Not built: `recentsearch/update` (recent searches), searching inside a single chat's
  header, server pagination of old history that was never synced or opened.

Ctrl+F: the shortcut registry's `FocusSearch` calls `UiApp::focus_search`, which shows the chat
list (Messages section, sidebar unfolded) and puts the cursor in the search box.
