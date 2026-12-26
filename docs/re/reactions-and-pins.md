# Message reactions and pinned messages

This page describes the protocol and the official UI for message reactions (§1) and pinned
messages (§2), and how zalor implements them (§3). It ends with a live test checklist (§4).

Sources: the official Zalo PC bundle in `~/Projects/zalo-for-linux/app/pc-dist/`. It was only
read; zalor reimplements, nothing is copied. The facts come from two files:

- **SW**: `lazy/default-login-main-startup-shared-worker.*.js`. The same code is also in
  `compact-app-pc.*.js`.
- **MS**: `lazy/main-startup.*.js`.

Marks used on this page:

- **[seen]**: read directly in the bundle code.
- **[inferred]**: deduced from the code around it.
- **[live]**: checked against the account's own HTTP answers.

None of the calls below has been captured on the wire yet. In code they are
`#[doc = "UNVERIFIED …"]` and sit behind zalo-client's `unverified-api` feature.

## 1. Reactions

### 1.1 Icons

Zalo identifies a reaction by its `rType` (a number) and its `rIcon` (a short text code).

**Default hover palette** (`reactionMsgInfo`), left to right [seen]:

| # | `rIcon` | `rType` | zalor emoji |
|---|---|---|---|
| 1 | `:>` | 0 | 😆 |
| 2 | `:-h` | 20 | 😡 |
| 3 | `:-((` | 2 | 😢 |
| 4 | `/-strong` | 3 | 👍 |
| 5 | `:o` | 32 | 😮 |
| 6 | `/-heart` | 5 | ❤ |

- The palette is rendered in array order, in a flex row with no reverse [seen].
- The server can replace the palette and the other defaults through
  `settings.features.reaction_setting.{reactionMsgInfo, default_reaction, send_reaction_config, …}` [seen].
- **Quick reaction** [seen]: `default_reaction = {rType: 3, rIcon: "/-strong"}` (like).
- **Full icon table** [seen]: PC seeds a local table (`LiveEmoji`) with about 85 `rIcon`/`rType`
  pairs. It also learns pairs it has not seen yet from incoming reactions.
  - The full list is in `crates/zalo-client/src/api/reaction_icons.rs`.
  - The emoji zalor shows for each icon are in `crates/zalor-model/src/media/emoji_set.rs` (`REACTION_EMOJI`).
    The UI draws each one from the emoticon's own cell of the sheet, as PC does.
  - An icon without an emoji is shown as its text.
- **Length limit** [seen]: an `rIcon` 30 or more characters long is rejected (`R_ICON_MAX_LENGTH`).

### 1.2 Sending

Both calls use the `reaction` service and send `params=encodeAES(json)` [seen].

| Chat | Call | Params, in order |
|---|---|---|
| 1-1 | `POST {reaction}/api/message/reaction` (12410) | `react_list, toid` |
| group | `POST {reaction}/api/group/reaction` (12411) | `react_list, grid, imei` |

Each `react_list` item is `{message, clientId}` [seen]:

- `clientId`: a fresh client id for this reaction.
- `message`: a JSON string of `{rMsg: [{gMsgID, cMsgID, msgType}], rIcon, rType, source: 6}`.
  - `gMsgID`: the target's `msgId`, as a string (`""` while the message is not acked yet).
  - `cMsgID`: `parseInt(cliMsgId)`.
  - `msgType`: the target's client message type: text 1, photo 2, sticker 4, file 19. See
    `docs/re/api-verification.md` and `ClientMsgType`.
  - A photo group has one `rMsg` entry per photo.

**Taking reactions back** [seen]: send `{rType: -1, rIcon: ""}`. This removes **all** of the
sender's reactions on the message (`s[-1] && delete n[uid]`).

**Multiple reactions per user** [seen]:

- Each send adds one to that user's count for that icon (`{uid: {rType: count}}`, merged with
  `addReaction`).
- So a user can tap the same icon many times, or several different icons.
- Counts are shown up to "9k+".
- There is no per-user cap.

**Batching** [seen] (`send_reaction_config`):

- `batch_time` 300 ms: taps on the same conversation are merged into one request.
- `batch_size` 10: more than 10 in a batch are dropped.
- `max_react_list_length` 50.
- zalor sends one request per tap; batching is not implemented.

**Retries** [seen]:

- Error 112: retry after 1 s.
- Connection timeout: retry after 2 s.
- Error -69: give up.
- At most one retry.
- zalor does not retry: it rolls the reaction back and shows the error.

**Other reaction endpoints** [seen, not used by zalor]:

- `react_seen` (12448 / 12449)
- `react_delivered` (12423 / 12424)
- `GET /api/react/gLastSn` (12450)

### 1.3 Realtime and history

**Websocket cmds** [seen]:

| cmd | Name |
|---|---|
| 612 | `CTRL_PUSH_REACT` |
| 613 | `CTRL_PUSH_CLEAR_REACT` |
| 610 | `CTRL_PULL_REACT` (offline pull) |
| 611 | `CTRL_PULL_REACT_BIG_GR` (offline pull) |
| 614 | `CTRL_GET_LAST_SEEN_REACT` |

- All of them share the control container
  `{lastActionId, controls[], reacts[], reactGroups[], clearUnreads[], queueStatus}`.
- `reacts` holds 1-1 reactions and `reactGroups` holds group reactions. PC merges the two.

**Fields of one reaction item** [seen]:

| Field | Meaning |
|---|---|
| `msgId` | The reaction's own id. Used for unread/seen and de-duplication. |
| `cliMsgId` | |
| `uidFrom` | `"0"` for the account itself. |
| `idTo` | The group id. In a 1-1 chat, `"0"` means "from the peer", so the peer is `uidFrom`. |
| `ts` | |
| `msgType` | `"chat.reaction"` |
| `content` | A JSON string: `{rMsg: [{gMsgID, cMsgID, msgType}], rIcon, rType, source}`. |

- `dName` and `ttl` are not read.
- PC de-duplicates on `cliMsgId_idTo_uidFrom` for 5 minutes.
- When `gMsgID` is 0 or empty, PC finds the target through `cMsgID`.

**History** [seen]: history and getmsg messages carry **no** reaction field.

- PC keeps reactions in a local database (`Reaction.db`, keyed by `rMsgId`).
- The record shape is `{reactions: {uid: {rType: count}}, currentIcon, lastReactIcon, …}`.
- PC fills that database only from 612 pushes and the 610/611 pulls, then attaches it to
  messages as they load.

[live]: on the test account, `getrecentv2` (12 groups) and `get-last-msgs` returned no messages,
so there was nothing to check.

**Sync v2** [seen]: the phone's message proto (`zalo-sync` `history.rs`) has no reaction field.
Synced history therefore comes without reactions, and so does history from the server. Only
reactions that arrive in realtime (or through 610/611) are shown.

### 1.4 Official UI [seen]

- **React button.**
  - It shows the account's `currentIcon` (latest icon), or the like icon if the account has
    not reacted.
  - Click: sends that icon once more (`{rType: currentIcon}`) or the default like.
  - Hover: opens the palette.
  - Once the account has reacted, the palette ends with an × (`clear-react`) that sends
    `rType -1`.
- **Summary chip** (`_renderReactList`).
  - Sums the counts per icon over all users and shows the **three** most used icons plus the
    total.
  - Totals: up to 999 as a number, then `Nk` / `Nk+`, capped at `9k+`.
  - Hover: shows the names ("X and N others").
  - Click: opens the dialog.
- **"Who reacted" dialog** (`STR_MSG_REACTION`, 440 px wide).
  - Tabs: "All" first, then one tab per icon, most used first.
  - Rows: avatar, name, up to six of that user's icons, and their count.
  - Row order: most reactions first, then the account itself, then by first icon.
- **Messages that can be reacted to** (`canReactMsg`).
  - Allowed: text, doodle, gif, file, photo, video, photo group, link and contact.
  - Not allowed: failed, local-only or E2EE-pending messages.

### 1.5 Animation when a reaction is added [seen]

**Zalo PC** (26.x bundle: `compact-app-pc.6e40982504e66f1664fe.{js,css}`; JS offsets are bytes).

- Lottie animation `heart-emoji-3` (module `7wbK`, offset 3381107): 100x100, 24 fps, 18 frames
  (0.75 s), 21 image layers of one 64x53 asset, which `_fireReactEffect` (near offset 23070500)
  replaces with the reacted icon. Each copy starts at (47.75, 56) with scale 0, grows to 7..32 %
  at frame 6, is gone by frame 15, fades from frame 11; linear time, curved paths.
- Placed by `.message-reaction-container>.react-effect`: 100x100, centred on the react button,
  its bottom 25 px above the container's.
- Plays for own and incoming reactions (`ADD_REACTION_MESSAGES` on the event bus, module `r7Y6`
  near offset 19192000), only while the row is observed (on screen), at most two layers per
  message. Loaded history (`LOAD_REACTIONS`) does not play. No setting or reduced-motion check.
- Palette: hovering an icon scales it 1 -> 1.3 over 0.1 s (`hover-reaction-icon`). No open
  animation in the legacy palette; `zoom-reaction-icon` belongs to `reaction_v2`, off by
  default.
- By inference from `updateReaction` (near offset 18595000): removing a reaction can replay the
  previous icon's burst.

**Android** (26.12.01, jadx names).

- Own react button (`ChatRow.java:2961`, `p6c.z1`): `AnimReactionCounterView` shows a 45 dp
  counter 75 dp above the button (in 100 ms, per tap 300 ms: size 1 -> 1.15 -> 1, firework 0 ->
  1.55 with alpha 0 -> 1 -> 0; out after 600 ms in 200 ms), the row's reaction bar shrinks
  meanwhile (`ff4.java`), and one copy of the icon floats up off the screen (`ChatView.cb`,
  `AnimChat.c`, particle type 0 of `t67.java`).
- Reaction picked from a menu (`nog.java:1076`) or somebody else's arriving (`n94.java:1839`,
  event `l8l`, consumed in `oa4.java`): `ChatView.Eb` -> `AnimChat.p` throws 30 copies from the
  bubble's middle (`u20.java`, particle type 7 of `t67.java`: 3 % of the screen width, speed
  x0.85 per 16 ms step, fading after 25..34 steps, over by 68). Only for a row on screen, about
  six at once. The account's own reactions from another device do not explode. For others, a
  live event always does; a batch of fetched ones only for a new icon of that user (`j9l.i`).
- No setting or reduced-motion check found (not searched exhaustively).

## 2. Pinned messages ("pin topics")

A pinned message is a board **topic** of type 2 (`MSG_TOPIC`) [seen]. The other topic types are
text/note 0, link 1, poll 3 and reminder 4. PC's pin board shows every type; zalor shows
messages, polls, notes and links, not reminders. A poll's `params` carry `pollId`. Error 265
("up to date") to `board/pin/list` with `boardVersion` 0 is an empty board.

### 2.1 Topic `params` (`getTopicDataFromMessage`) [seen]

`params` is a JSON string. Its keys, in order:

1. Always: `client_msg_id, global_msg_id, senderUid, senderName`. `senderUid` is the account's
   uid when the sender is `"0"`.
2. Then keys that depend on the message type, then `msg_type`:

| Message | Keys after the first four |
|---|---|
| text | `title` (the text), `msg_type` |
| photo | `thumb`, `title` (caption), `msg_type` |
| file | `title`, `extra` (the file params), `msg_type` |
| sticker | `extra` (the message), `msg_type` |
| video | `msg_type`, `thumb`, `title` |
| gif | `thumb`, `msg_type` |

`msg_type` uses the `CLI_MSG_TYPE` numbers [seen]:

| Type | Number |
|---|---|
| TEXT | 1 |
| VOICE | 31 |
| PHOTO | 32 |
| STICKER | 36 |
| DOODLE | 37 |
| CONTACT/link card | 38 |
| LINK | 40 |
| LOCATION | 43 |
| VIDEO | 44 |
| FILE | 46 |
| GIF | 49 |

These numbers are **not** the reaction `msgType` codes of §1.2.

Topic `emoji` by message type [seen]:

| Message | Emoji |
|---|---|
| text | 📌 |
| photo, gif, doodle | 🌄 |
| video | 🎥 |
| link | 🔗 |
| location | 📍 |
| other | 📎 |

### 2.2 Groups (service `group_board`)

| Action | Call | Params, in order | Answer |
|---|---|---|---|
| list | `GET /api/board/pin/list` (12001) [seen] | `groupId` (no `g`), `boardVersion` (local, else 0), `imei` | `{items: [topic], boardVersion, pinLimit}` [seen] |
| pin | `POST /api/board/topic/createv2` (12007) [seen] | `grid, type (2), color, emoji, startTime (-1), duration (-1), params (json), repeat (0), imei, pinAct (1)` | the topic, with `params` as a string [seen] |
| order | `POST /api/board/pin/update` (12002) [seen] | `groupId, topics: [{topicId, topicType}] (all pins, top first), boardVersion` | not tried live |
| unpin | `GET /api/board/unpinv2` (12005) [seen] | `grid, imei, topic: {topicId, topicType: 2}, boardVersion` | not read by PC [seen] |

Notes on these calls:

- **`color`** is `settings.group.topic_colors[0]`. Without that setting it is `-16777216`
  (0xFF000000) [seen]. No default list is in the bundle; it comes from the server. zalor sends
  the fallback.
- **`src`** is absent for a message pin: PC leaves it undefined, so it is dropped from the
  JSON [inferred].
- **Topic keys** PC reads [seen]: `id, type, params, emoji, color, startTime, duration,
  creatorId|creator, editorId|editor, createTime, editTime, action`.
- **Legacy and other endpoints** (not used by zalor):
  - `/api/board/topic/create` (12141, with `needPin: true`)
  - `/api/board/pin` (12144), `/api/board/unpin` (12145)
  - `/api/board/pinv2` (12004, pins an existing topic)
  - `/api/board/multi_unpin` (12010)
  - `/api/board/pin/update` (12002, reorder)
- **Limit** [seen]: `pinLimit` from the list answer, else `group_topics.pin_limit` (10). When the
  board is full, PC asks which pin to drop.
- **Who can pin** [seen]: admins, or anyone when the group setting `setTopicOnly` is off.
- **Errors** [seen]:

| Code | Name | What PC does |
|---|---|---|
| 265 | `TOPIC_NOT_EXISTS` | |
| 266 | `CANNOT_UPDATE_BOARD` | |
| 267 | `INVALID_BOARD_VERSION` | reloads the list and retries once |
| 268 | `PINBOARD_OVER_MAXIMUM` | |
| 287 | `FULL_THREAD_PIN_TOPIC` | |
| 316 | `TOPIC_NOT_IN_PIN_LIST` | |

### 2.3 1-1 chats (service `friend_board`, all GET) [seen]

`conversationId` is the peer's uid [inferred]. `lang` is `"vi"` or `"en"`.

| Action | Call | Params | Answer |
|---|---|---|---|
| list | `/api/friendboard/list` (12065) | `conversationId, version` (0 at first) | `{data: [topic], version}` |
| pin | `/api/friendboard/create` (12067) | `conversationId, topic, version, lang` | `{data: topic, version}` |
| unpin | `/api/friendboard/multi_unpin` (12069) | `conversationId, topics: [{topicId, topicType}], version, lang` | |

- The `topic` sent with create has these keys, in order: `{color, duration: -1, emoji,
  params (json), repeat: 0, startTime: -1, type: 2, src: -1, pinAct: 1}`.
- PC puts 1-1 pins behind a server flag, `pin_topic_one_on_one.enabled`, which defaults to 0.
  The server may refuse these calls for some accounts.
- The 1-1 limit is 3 (`PIN_LIMIT_MODAL … limitNumber: 3`).
- `/api/board/oneone/*` (12429–12432) is for 1-1 **reminders**, not pins. In
  `endpoints_table.rs` those entries sit under GroupBoard.

### 2.4 Realtime

**Groups** [seen]. The change arrives as cmd 601/603 `controls[i].content =
{act_type: "group", act, data}`.

- `data` is a JSON string. The group id is `data.groupId || data.group_id`.

| `act` | `data` |
|---|---|
| `new_pin_topic` | `{topic, oldTopic?, oldBoardVersion, boardVersion}`. `oldTopic` is a topic pushed off a full board. |
| `unpin_topic` | `{topic: {id, type}, oldBoardVersion, boardVersion}` |
| `update_pin_topic`, `reorder_pin_topic`, `force_sync` | |
| legacy: `update_board`, `remove_board`, `update_topic`, `remove_topic` | `{groupTopic, groupId}`, where `groupTopic.params` is a string |

- `topic.params` is a JSON string [inferred: PC calls `_tryToParseTopicParams` on it].
- PC compares `oldBoardVersion` with its local version. If they differ, it reloads the list;
  otherwise it applies the change.

**1-1** [seen]. The change arrives with `act_type: "fr"`.

| `act` | `data` |
|---|---|
| `pin_create` | `{conversationId, oldVersion, version, topic \| oldTopic}` |
| `pin_unpin`, `pin_reorder` | `{conversationId, oldVersion, version, topics: [{topicId, topicType}]}` |
| `pin_force_sync` | `{conversationIds: []}`; an empty list means every board is stale |

### 2.5 Official UI [seen]

- **Banner** (`PIN_TOPIC_BANNER`). It sits under the chat header and shows the first (newest)
  topic.
  - A photo, doodle, video or link pin shows an 18 px picture from `params.thumb` before its
    text.
  - Message topics use a blue "message" icon.
  - The banner shows the sender's name (`senderUid` → name, else `senderName`) and the topic
    title.
  - It can be expanded into the full list.
- **Clicking a pin** jumps to the message, looked up by `global_msg_id` then `client_msg_id`.
  PC logs separately whether the message was loaded (`JT_PIN_MSG`) or not
  (`JT_PIN_MSG_NOT_AT_LOCAL`). A message that cannot be found is shown in a dialog built from
  `params`, with `thumb` as its picture (`getViewNoticeMsgDataFromPinMsg`). A photo pin's
  `params` carry no other URL.
- **Row menu**: put on top (reorder), copy, edit, unpin.
- **Message context menu**: "Pin message" / "Unpin".
- **Chat notice**: pinning and unpinning add an info line to the chat ("X pinned a message").

## 3. zalor

### 3.1 Reactions

**Model** (`zalor-model/src/message/reactions.rs`).

- Each message has `Reactions`: a map icon → user → count. It also keeps each user's latest
  icon, which is PC's `currentIcon`.
- `ClientEvent::ReactionChanged { emoji: Some(icon) }` adds one to that user's count for that
  icon. `None` removes all of the user's reactions.
- `State::react(conv, uid, Some(icon) | None)` is optimistic. It changes the message at once and
  remembers the change as pending.
- The server's echo of an own reaction (`uidFrom "0"`) settles the pending change, so it is not
  counted twice.
- `ClientEvent::ReactionFailed` rolls the change back (one count off, or the removed reactions
  restored) and sets the error text to the server's error.

**Backend** (`crates/zalor-backend/src/real/chat/social.rs`).

- `GroupReact` and `React` are sent with the target's `cliMsgId` and client `msgType`. Both come
  from `social.rs` (`KnownMessages`), a cache of the last 20,000 messages the backend handed to the model (history,
  realtime, synced).
- A message missing from that cache cannot be reacted to; the attempt fails with a reason.
- Incoming 612/610/611 items are de-duplicated by `uidFrom:msgId` and become `ReactionChanged`.
- An empty icon or `rType -1` means the reactions were removed. An icon sent as its number only
  is looked up in the table.

**UI**.

- `zalor-ui/src/reactions.rs`: the react button (click and hover palette, with ×), the chip
  (three icons and the total), and the "who reacted" dialog (tabs, rows, counts).
- **Default quick reaction: a heart, on purpose.** PC's built-in default is a like (§1.4).
  zalor follows the phone app: before the account reacts, the button shows an outline heart,
  and a click sends `/-heart` (rType 5). A default the user picked in the extended picker
  replaces it. The server override (`reaction_setting.default_reaction`) is not read.
- `message_log/` uses them, and its context menu has the palette and Pin/Unpin.

**Animation** (§1.5). The model records each reaction added while the app runs
(`ReactionBurst`); `zalor-ui/src/reaction_burst.rs` plays it for messages on screen, with PC's
burst under a mouse and Android's explosion or counter under a finger. Timing and paths are in
`zalor_model::reaction_burst`. `zalor icons extract` converts PC's animation from the user's own
client into `reaction-burst.json`; without it, and on Android, zalor draws its own burst. The
counter and its dots are zalor's own drawing. Differences from the official apps:

- Nothing on removal, and nothing under "reduce motion" or light mode.
- Nothing for a reaction first drawn over a second after it arrived (hidden window, Android in
  the background). A visible window without focus animates. In a browser a hidden tab applies
  its events only on return, so those may still animate.
- Android's own-reaction-from-another-device rule is followed only under a finger.
- One counting bubble at a time; its flash is 12 dots, not Zalo's picture.
- Distances of Android's particles are taken from its screen-relative formulas, in points; its
  random numbers are not reproduced.

### 3.2 Pins

**API** (`zalo-client/src/api/pins.rs`, inferred shapes).

- Calls: `GetGroupPins`, `PinGroupMessage`, `UnpinGroupTopic`, `GetFriendPins`,
  `PinFriendMessage`, `UnpinFriendTopics`.
- `TopicParams::for_message` builds `params` from a `GroupMsg`.
- `pin_event` parses group and 1-1 controls.

**Model** (`zalor-model/src/message/pins.rs`).

- `PinBoard` holds each conversation's pinned messages, newest pin first.
- `open_conversation` asks for the board once (`Command::LoadPins`).
- `set_pinned` / `set_pinned_id` send `Pin` / `Unpin`. The board changes when the backend
  answers `PinAdded` / `PinRemoved`; a failure answers `PinFailed` with the reason.

**Backend**.

- It keeps each board's version and a map msgId → topicId.
- On error 267 it reloads the board and retries the unpin once.
- Realtime `new_pin_topic` / `unpin_topic` / `pin_create` / `pin_unpin` become `PinAdded` /
  `PinRemoved`.
- A reorder, a force sync, or a topic it does not know triggers a reload of the board.

**UI** (`zalor-ui/src/pin_banner.rs`).

- The banner under the header shows a pin tile, "Message", "sender: text", a "+N" expander and
  a ⋯ menu with Unpin.
- The expanded list scrolls after five rows.
- Clicking a pin jumps to the message (`MessageLog::jump_to` scrolls to it and highlights it for
  2 s).
- If the message is not loaded, a dialog shows the pin's own copy instead.
- A pinned photo, GIF or video shows `thumb` in the banner row and in that dialog; a tap there
  opens a photo in the picture viewer, at a larger URL when the pin names one, else at `thumb`.

## 4. Live test checklist

1. **React in a group, then in a 1-1 chat.**
   - Hover the round button next to a bubble: the palette appears.
   - Pick ❤: it shows at once.
   - The other device should show the heart. Here it should stay at one, not become two (the
     echo settles it).
2. **Tap the button again.** The count goes to 2, as in the official app.
3. **Take it back.** Hover, then press ×: all your reactions go away. Check the phone.
4. **React from the phone.** The chip updates. Click the chip: the dialog lists the names under
   "All" and under each icon tab.
5. **Pin a message in a group.** Right-click → Pin message.
   - The banner appears.
   - The phone shows the pin.
   - Pin a second message: the banner shows "+1" and expands to show both.
6. **Click the banner.** The log scrolls to the message and highlights it. For a message older
   than the loaded history, a dialog shows the pin instead.
7. **Unpin.** Use the banner's ⋯ → Unpin or the context menu, then check the phone. Pin and
   unpin from the phone: the banner follows.
8. **1-1 pins** may fail if the server has `pin_topic_one_on_one` off for the account. Note the
   error text.

If a call fails, the error banner shows the server's code. Report codes 267, 268 and 287, and
the realtime payloads (`RUST_LOG=zalor=debug`), so that this page can be updated from
[inferred] to [live].
