# Group tools: polls, reminders and board notes

Polls (bình chọn), reminders (nhắc hẹn) and group board notes (ghi chú): what the official
client sends, what it gets back and how zalor uses it.

**Sources.**
- The Zalo PC bundle (`zalo-for-linux/app/pc-dist/`). Request builders are in
  `lazy/default-login-main-startup-shared-worker.*.js`, the dialogs in `compact-app-pc.*.js`,
  the poll v3 mapper in `lazy/main-startup.*.js`, constants in `sync-v2-sub-worker.*.js`, and
  labels in `lazy/lang-{en,vi}.*.js`. zalor reimplements what it read there; no code was copied.
- zca-js@7d514b9c1b761521d5763a391858efe64b291430, MIT, Copyright (c) 2024 - 2025 RFS-ADRENO,
  truong9c2208, `JustKemForFun`. Used for cross-checking: `src/apis/createPoll.ts`,
  `votePoll.ts`, `addPollOptions.ts`, `lockPoll.ts`, `getPollDetail.ts`, `createReminder.ts`,
  `editReminder.ts`, `removeReminder.ts`, `getListReminder.ts`, `getReminderResponses.ts`,
  `createNote.ts`, `editNote.ts`, `getListBoard.ts`, `models/Board.ts`, `models/Reminder.ts`,
  `models/GroupEvent.ts`.
- Capture `web-1` (`web-api-catalog.md` §4.3).

**Marks.**
- **V** (verified): seen on the wire, in capture `web-1` or in the live read-only check (§7).
- **B**: read in the PC bundle. The shape is what PC builds, but zalor has not seen it on the
  wire.
- **I** (inferred): a guess. It is used, but it should be checked.

## 1. Calls

All calls are session-encrypted (`params`). Domains: `group_poll` = `DomainType::GroupPoll`,
`group_board` = `DomainType::GroupBoard`. Keys are listed in wire order; `imei` comes from
`ClientInfo`. Code: `crates/zalo-client/src/api/group_tools.rs`.

| Cmd | Method | Path | Params (in order) | Mark | Type |
|---|---|---|---|---|---|
| 12080 | POST | `/api/poll/create` | `group_id, question, options[str], expired_time(ms, 0 = none), pinAct(bool), allow_multi_choices, allow_add_new_option, is_hide_vote_preview, is_anonymous, poll_type(0), src, imei` | B | `CreatePoll` |
| 12081 | POST | `/api/poll/detail` | `poll_id, imei` | B | `GetPollDetail` |
| 12083 | GET | `/api/poll/option/add` | `poll_id, new_options: json<[{voted, content}]>, voted_option_ids[int]` (no imei) | B | `AddPollOptions` |
| 12084 | GET | `/api/poll/vote` | `poll_id, option_ids[int], imei`; the whole new selection, `[]` = unvote | B | `VotePoll` |
| 12085 | POST | `/api/poll/share` | `poll_id, imei` | B | `SharePoll` |
| 12089 | POST | `/api/poll/end` | `poll_id, imei` (lock) | B | `LockPoll` |
| 12140 | GET | `/api/board/list` | `group_id, board_type(0 = all), page, count, last_id, last_type, imei` | **V** (live §7) | `ListBoard` |
| 12007 | POST | `/api/board/topic/createv2` | `grid, type, color, emoji, startTime, duration, params: json<{title}>, repeat, src, imei, [repeatRule, onlyMe], pinAct` | B | `CreateTopic` |
| 12008 | POST | `/api/board/topic/updatev2` | `grid, type, color, emoji, startTime, duration, params, topicId, repeat, imei, [repeatRule, onlyMe], pinAct` | B | `UpdateTopic` |
| 12143 | POST | `/api/board/topic/remove` | `grid, topicId, imei` | B | `RemoveTopic` |
| 12425 | GET | `/api/board/listReminder` | `objectData: json<{group_id, board_type:1, page:1, count:99, last_id:0, last_type:0}>, imei` | **V** | `ListGroupReminders` |
| 12432 | GET | `/api/board/oneone/list` | `objectData: json<{uid, board_type, page, count, last_id, last_type}>` (no imei) | **V** (live §7: accepted, empty) | `ListUserReminders` |
| 12429 | POST | `/api/board/oneone/create` | `objectData: json<{toUid, creatorUid, type, color, emoji, startTime, duration, params:{title}, needPin, repeat, [repeatRule, onlyMe], src}>, imei` | B | `CreateUserReminder` |
| 12430 | POST | `/api/board/oneone/update` | `objectData: json<{… same …, reminderId}>` (no imei) | B | `UpdateUserReminder` |
| 12431 | POST | `/api/board/oneone/remove` | `uid, reminderId` | B | `RemoveUserReminder` |
| 12087 | POST | `/api/board/topic/updateEventResponse` | `grid, type(1 accept, 2 reject), eventId, imei` | B | `RespondReminder` |
| 12086 | GET | `/api/board/topic/listResponseEvent` | `eventId` | B | `ListReminderResponses` |
| 12088 | GET | `/api/board/topic/getReminder` | `eventId, imei` | B | `GetReminder` |
| 12001 | GET | `/api/board/pin/list` | `groupId, boardVersion, imei` | **V** (capture + live §7) | `ListPinTopics` |
| 12004 | GET | `/api/board/pinv2` | `grid, topicId, type` (no imei) | B | `PinTopic` |
| 12005 | GET | `/api/board/unpinv2` | `grid, imei, topic, boardVersion`. That `topic` is `{topicId, topicType}` is **I** | B/I | `UnpinTopic` |

Notes on the calls:
- **Poll create.** PC v3 spreads `createPollRequestData` after `group_id`, so the keys above
  are in v3 order. `pinAct` is a boolean in v3; the legacy dialog and the `/poll` chat syntax
  send 1/0. When `pinAct` is set, PC pins the poll after the create with `pinv2` type 3. zalor
  does the same.
- **Adding options with hidden results.** PC sends `allow_add_new_option` =
  `allowAddNewOption && !isHideVotePreview`.
- **Topic constants.** `type`: `TEXT_TOPIC` 0, `LINK_TOPIC` 1, `MSG_TOPIC` 2, `POLL_TOPIC` 3,
  `REMINDER_TOPIC` 4. `repeat`: none/once 0, daily 1, weekly 2, monthly 3, custom 4 (PC's
  "yearly" and "weekly on chosen days" send 4 with
  `repeatRule = json(["RRULE:FREQ=…;INTERVAL=1;BYDAY=…;"])`). `EVENT_STATUS`: none 0, accept 1,
  reject 2. `src`: chat bar 1, group board 2, board "+" 3, mention 4, message footer 5. All **B**.
- **`pinAct`.** On create: 0 = do not pin, 1 = pin. On update: 2 = leave as is (the default),
  1 = pin, 0 = unpin. **B**.
- **`repeatRule` and `onlyMe`.** PC's `ReminderExtra` flag (module `RQ3F`) is on in the release
  build's default config, so zalor sends both with every reminder as PC does: `repeatRule` is
  `""` or `["RRULE:FREQ=...;INTERVAL=1;[BYDAY=MO,..;]"]` as a string, `onlyMe` 0/1 (also
  `params.onlyMe: 1` when set). Yearly is `repeat` 4, weekly on chosen days `repeat` 2 with
  `BYDAY`. Read back from `repeatRule` or `repeatData`. **B**, not tried on the wire.
- **Empty reminder list.** `listReminder` with no reminders answers `error_code -1`, `data "[]"`
  (**V**, capture). `api::group_tools::is_empty_list` maps that to an empty list.

## 2. Polls

### 2.1 Where polls exist

Groups only (**B**). PC's chat-bar "more" menu adds "Create poll" and "Create note" only when
the conversation id starts with `g`, and "Create reminder" for any chat that is not an OA chat.
zalor matches this: `GroupToolsUi::open` refuses a poll or note in a 1-1 chat, and the backend
answers "only available in groups".

### 2.2 Poll v3 create dialog (**B**)

The dialog starts with these settings:
`{expiredTime:0, pinAct:false, allowMultiChoices:true, allowAddNewOption:true, isHideVotePreview:false, isAnonymous:false}`.
It shows the options in this order:

1. **"Create poll" / "Tạo bình chọn"**. The question is **"Poll question" / "Chủ đề bình
   chọn"**, with the placeholder "Enter your question" / "Đặt câu hỏi bình chọn". It allows at
   most 200 characters (`max_question_length`) and shows a counter.
2. **"Options" / "Các lựa chọn"**. Each input has the placeholder "Option N" / "Lựa chọn N".
   "+ Add option" / "Thêm lựa chọn" adds one. Options: at least 2, at most 30, no duplicates.
   Option text is limited to 120 characters (`max_option_length`): this is in the config, but
   the dialog does not seem to enforce it (**I**).
3. **Settings.**
   - Deadline: "Set deadline" / "Thời hạn bình chọn". The default is "No due date" /
     "Không thời hạn". The value is in **ms**. The first pick is now + 15 min. Past times are
     rejected.
   - "Advanced settings" / "Thiết lập nâng cao":
     - "Pin to top" / "Ghim lên đầu trò chuyện" (admins, or everyone when topics are not
       admin-only)
     - "Multiple select" / "Chọn nhiều phương án"
     - "Members can add options" / "Có thể thêm phương án" (disabled while results are hidden)
   - "Anonymous voting" / "Bình chọn ẩn danh":
     - "Hide results when not voted" / "Ẩn kết quả khi chưa bình chọn" (`is_hide_vote_preview`)
     - "Hide voters" / "Ẩn người bình chọn" (`is_anonymous`)
4. Footer: Cancel / "Create poll".

zalor's dialog (`crates/zalor-ui/src/groups/group_tools/poll_form.rs`) has the same sections. It is
drawn from three screenshots of the official English client (1916x931, light theme):

- **Narrow, 482 px.** Title bar with ×; "Poll question" and a 106 px multi-line box with a `0/200`
  counter; "Options" with 38 px inputs ("Option 1", "Option 2", 8 px apart), "+ Add option" in
  blue; a footer with the settings gear at the left and Cancel (grey, 82 px) and Create Poll
  (113 px) at the right. Create Poll is light blue and does nothing until the question and two
  options are filled in.
- **Wide, 740 px.** The gear opens a 232 px column to the right of the 448 px question column
  (26 px gap): "Set deadline" (a field that reads "No due date" with a calendar icon),
  "Advanced Settings" (Pin conversation note, Multiple select, Approve add options) and
  "Anonymous voting" (Hide results when not voted, Hide voters). The toggles are 34 x 20 px;
  Multiple select and Approve add options start on, the rest off, as in §2.2's defaults. The
  gear has a light-blue tile while the column is open. zalor keeps whether it is open for the
  session (`GroupToolsUi::poll_settings_open`), so the next dialog opens the same way.
- Every toggle is a field of `PollDraft` (table at the top of `poll_form.rs`); none is local only.
  "Approve add options" is `allow_add_new_option` ("Cho phép thêm lựa chọn"), and is shown off
  and disabled while "Hide results when not voted" is on, as PC sends it.
- The deadline field opens a popup with the time chips (§3.3), a month calendar (past days are
  disabled) and a `HH:MM` field; "No due date" clears it. egui has no date picker of its own, so
  this one is `time::month_grid` plus the picker in `poll_form.rs`.

### 2.3 Poll shape

`PollDetail` (**B**: the PC DB schema and zca-js) has these fields: `poll_id, creator, question,
options[{option_id, content, votes, voted, voters[uid]}], joined, closed, allow_multi_choices,
allow_add_new_option, is_anonymous, is_hide_vote_preview, poll_type, created_time, updated_time,
expired_time, num_vote`. PC's DB also stores `group_id, updater, poll_version, msgId, cliMsgId`.
`poll/vote` and `option/add` answer `{options}` (**B**). Booleans and ids are parsed leniently
(bool or 0/1, number or string).

### 2.4 Results model (`zalor_model::group_tools::Poll::results`)

- **Voters.** The number of distinct people who voted. It comes from the voter lists, or, for
  anonymous polls, from `num_vote`. It is never less than the most-voted option's count.
- **Bars.** Each bar is `votes / voters`, capped at 1. In multiple-choice polls the bars can sum
  to more than 100%. (**I**: PC computes `max(votes)` and draws bars per option; the exact
  denominator was not traced.)
- **Visibility.** The counts are hidden while `is_hide_vote_preview` is set and the user has
  neither voted nor seen the poll closed (**B**: the PC CSS class
  `is--hide--preview--and--not--yet--joined`).
- **Voting.** Clicking an option toggles it in a multiple-choice poll. In a single-choice poll
  it moves the vote, and clicking the voted option removes the vote. The client sends the whole
  selection; `[]` means unvote (**B**). Votes are applied optimistically. The server's `options`
  answer replaces them, and on an error the poll is fetched again.
- **Closed polls.** A poll is closed when it is `closed` or its deadline has passed (**B**:
  `poll/end`, `expired_time`).

### 2.5 Realtime (**B**)

There is no `update_poll` control. Changes arrive as `msgType "group.poll"` messages:
- `content.action` is `create`, `share`, `vote`, `update` or `close`.
- `content.params` is the JSON `{pollId, question, uid, dName, pollVer}`.
- PC groups these messages by `pollId`, then calls `poll/detail`.
- Polls can also come through controls with `act_type "poll"`.

zalor fetches `poll/detail` for every `group.poll` message and `poll` control. The message
itself is rendered by the message-types work.

## 3. Reminders

### 3.1 Payloads (**B**)

- **Group** (`createv2`): `type 0, color -16245706, emoji "⏰", startTime ms, duration -1,
  params {title}, repeat, pinAct 0`. An edit sends `pinAct 2`.
- **1-1**: the same values inside `objectData`, with `params` as a nested object. `creatorUid`
  is second; `needPin` is `false`. A create ends with `src`, an edit with `reminderId`.

### 3.2 Shapes (**B**)

- **Group item:** `id, groupId, type, color, emoji, startTime, duration, repeat, params (JSON
  string: {title, setTitle?, onlyMe?}), creatorId, editorId, createTime, editTime, eventType,
  responseMem {acceptMember:n, rejectMember:n, myResp}, repeatInfo {list_ts}, repeatData,
  repeatRule`.
- **1-1 item:** `reminderId, creatorUid, toUid, editorUid, emoji, color, startTime, endTime,
  createTime, editTime, repeat, params {title, setTitle}, type`.
- **`listResponseEvent`:** `{acceptMember:[uid], rejectMember:[uid]}`.
- **`listReminder` data:** a JSON string. PC accepts either an array or `{items:[{boardType,
  data}]}` and keeps items with `startTime > 0`. zalor parses the array form (**V** for the
  empty case only).

### 3.3 Dialog (**B**)

The title is "Create reminder" / "Tạo nhắc hẹn", or "Edit reminder" / "Chỉnh sửa nhắc hẹn".
The fields are:
- **Content:** "Content" / "Nội dung", up to 3000 characters.
- **Reminder type:** "Everyone" or "Only me" (`only_me.enabled`, on by default). zalor offers
  it in groups.
- **Time chips:** "In 15 minutes", "In 30 minutes" (the default), "9:00 tomorrow" and "Other".
  "Other" opens a date-time picker.
- **Repeat:** none, daily, weekly, weekly on chosen days, monthly or yearly.

PC has **no emoji or colour picker**: every reminder gets "⏰" and colour -16245706. Android has
an icon picker; zalor offers a few icons and keeps the emoji of a reminder it edits. "Other" is typed as `dd/mm/yyyy` and `HH:MM` in local time.

### 3.4 Repeat computation (`zalor_model::group_tools::next_occurrence`)

This function returns the first occurrence at or after a given time (**I**: the server keeps
`repeatInfo.list_ts`, but that list was not observed):
- **Daily / weekly:** add 24 h / 7 × 24 h. A DST change moves the time by an hour; Vietnam has
  no DST.
- **Monthly:** the same day of month and the same local wall time. When a month is shorter, the
  occurrence falls on its last day.
- **Weekly on chosen days:** the first chosen weekday at the start's time, not before the start.
- **Yearly:** like monthly, twelve months at a time (29 February falls on the 28th).
- **None:** the start, if it has not passed yet.
- **Custom** (a rule zalor does not understand): not computed, and an edit must pick another.

### 3.5 Answers (**B**)

`updateEventResponse` uses type 1 to join and 2 to decline. Changes are optimistic. The
controls `accept_remind` and `reject_remind` (`{groupId, topicId, updateMembers}`) trigger a
`listResponseEvent` fetch. 1-1 reminders have no answers.

### 3.6 Due notification

PC has no client-side timer (**B/I**: none was found). It relies on server pushes:
- the group control `remind_topic` (`{group_id, topicId, msg, …}`)
- the 1-1 control `remind_reminder11` (`remindType`: 0 = 30 min before, 1 = on time, 2 = 1 day
  before)
- e-card messages with `mode 3`

PC shows "Reminder: $0$" / "Nhắc hẹn: $0$".

zalor does both. While the app runs, a timer in `crates/zalor-backend/src/real/groups/group_tools/mod.rs` checks
every 15 s and fires `ToolEvent::ReminderDue` for each occurrence of a loaded reminder. The
server pushes fire it too. Each `(reminder, occurrence)` fires once (10-minute window). The
event becomes:
- a desktop notification through the existing `notify` path (`ModelCore::apply`), shown when
  the window is not attended
- an in-app card at the bottom right until it is dismissed

## 4. Board notes

- **Create** (**B**): `createv2` with `type 0` (PC uses 1 when the text is a link), `color`
  default, `emoji ""`, `startTime -1`, `duration -1`, `params {title}`, `repeat 0`, and
  `pinAct` 1 or 0.
- **Edit** (**B**): `updatev2` with `topicId` and `pinAct` 2 (unchanged), 1 (pin) or 0
  (unpin).
- **Dialog** (**B**): "Create note" / "Tạo ghi chú", or "Edit note" / "Sửa ghi chú".
  - Content: up to 3000 characters, placeholder "Enter content or paste link".
  - Checkbox "Pin to top" / "Ghim lên đầu trò chuyện".
  - Footer: "Create note" or "Save".
- **List:** `board/list` items with `boardType 1` (**B**, zca-js `BoardType`). Note `data` is a
  topic whose `params` is a JSON string. zalor marks a note pinned when its id appears in
  `board/pin/list` items. The item shape of `pin/list` was empty in the capture, so `id`,
  `topicId`, `topic.id` and `data.id` are all accepted (**I**).
- **Realtime** (**B**): `update_board`, `update_topic`, `remove_board` and `remove_topic`
  (`{groupId, groupTopic{…, params: JSON string}}`). Pin changes come as `new_pin_topic`,
  `update_pin_topic`, `unpin_topic` and `reorder_pin_topic` (`{oldBoardVersion, boardVersion,
  topic|topics}`).

## 5. Overlap with pinned messages

The pinned-messages board (`board/pin/*`, `MSG_TOPIC` 2, `boardType 2` in `board/list`, the
`*_pin_topic` controls) belongs to the pinned-messages work. zalor keeps the two apart:

- The note and poll calls live in `zalo_client::api::group_tools` and are **not** re-exported
  at the `api` root, so same-named types elsewhere do not clash. `PinTopic`, `UnpinTopic` and
  `ListPinTopics` are there only so that a note or poll can be pinned and its pin flag shown.
  If the pinned-messages work adds its own pin calls, `group_tools` can switch to them.
- `BoardList::contents()` returns `pinned_messages` separately and never touches them.
- Group tools do not handle the `*_pin_topic` controls; they are left to pinned messages. A
  pinned note's flag is refreshed when the board reloads (on `update_board` / `update_topic`
  for notes).
- Opening a group loads both the pinned messages (`LoadPins`) and the group tools
  (`ToolCommand::Load`). The desktop backend makes one `board/pin/list` call for both
  (`real/chat/social.rs` `group_pinned_topics`, reused for 10 s); the pin banner shows message topics
  only, the notes get their pin flags from the same answer.
- A `group.poll` message carries `params.pollId`; when the open group's board has that poll, the
  log draws the live `poll_widget` in the bubble (votes go through the group tools), otherwise
  the static poll card.
- **Log.** The official log draws polls in three ways (screenshot of the English client), and
  zalor matches them in `message_log/`:
  - A created poll is a white card, 373 px wide, centred in the log and without the creator's
    avatar or name or a time. Inside, 12 px of padding: the question (semibold 16, at most two
    lines), "Finish at HH:MM dd/mm/yyyy", a blue "N members voted" link with a small triangle,
    one 37 px bar per option (grey `--blue-quote` tint up to votes over voters, the count in a
    30 px column to the right, a blue check on the options the account voted for) and a full-width
    white button with a blue outline, "View votes". Both the link and the button open the
    details dialog.
  - A vote, change or close notice (`MessageBody::Poll` with an `event`) is a white pill with a
    green outlined bar-chart icon, "<Name> voted in the poll: <question>" (name and question
    semibold; zalor cuts the question at 24 characters, ending in "...") and a blue "View" link
    that opens the poll.
  - Notices of one poll that follow each other fold into the last one, which gets a white
    "View more" pill above it that shows the others again (`fold_poll_events`). A separator the
    first of them had moves to the last. Notices without a `pollId` are never folded.

## 6. zalor wiring

- **Model** (`crates/zalor-model/src/group/tools.rs`): `GroupTools` keeps a `Board` per
  conversation (polls, reminders, notes, reminder answers) and the due cards. Commands travel as
  `Command::GroupTools(ToolCommand)` and events as `ClientEvent::GroupTools(ToolEvent)`.
- **Backend** (`crates/zalor-backend/src/real/groups/group_tools/mod.rs`): the command-to-call table is in the module
  docs.
- **UI** (`crates/zalor-ui/src/group_tools/`):
  - Dialogs (`forms.rs`).
  - The poll widget, reminder card and note row (`cards.rs`).
  - Info-panel sections: Reminders for every chat; Polls and Notes for groups only.
  - Due cards.
  - The board of the open conversation loads when the conversation opens.
  - The composer's "more" menu calls `GroupToolsUi::open(core, ToolKind::…, conv)`
    (`conversation/composer/action.rs`); a poll or note outside a group shows a notice instead.

## 7. Live check (read-only)

On 2026-12-06 a throwaway probe (not committed) called `board/list`, `board/listReminder` and
`board/pin/list` on 8 of the account's 51 groups, and `board/oneone/list` on one friend. It used
only HTTP; no websocket was opened. It recorded counts, key names and value types only, never
ids or text. Everything below is **V**:

- **`board/list`** returns `{count, items}`. Each item is `{boardType, data}`.
  - `boardType 2` (pinned messages, 133 items) has topic keys `color, createTime, creatorId,
    duration, editTime, editorId, emoji, id, params, repeat, startTime, type`. Its `params` is a
    JSON string with keys `client_msg_id, global_msg_id, msg_type, senderName, senderUid, thumb,
    title, extra, convertible`, and for links also `href, linkCaption, …`.
  - `boardType 3` (poll, 1 item) has exactly the §2.3 keys: `allow_add_new_option,
    allow_multi_choices, closed, created_time, creator, expired_time, is_anonymous,
    is_hide_vote_preview, joined, num_vote, options[{content, option_id, voted, voters, votes}],
    poll_id, poll_type, question, updated_time`.
  - No `boardType 1` notes were present, so the note shape stays **B**.
- **`board/listReminder`**:
  - For 6 of the groups it answered `error_code -1` (empty).
  - For 2 it answered a JSON-string array with one reminder each. The reminder keys and types
    were: `color:num, createTime:num, creatorId:str, duration:num, editTime:num, editorId:str,
    emoji:str, eventType:num, groupId:str, id:str, onlyMe:num, params:obj {title, setTitle},
    repeat:num, repeatData:arr, repeatInfo:obj {list_ts}, repeatRule:arr, responseMem:obj
    {acceptMember, myResp, rejectMember}, startTime:num, type:num`.
  - **`params` is an object here, not a JSON string.** `Topic.params` accepts both.
- **`board/pin/list`** returns `{boardVersion, groupId, items, pinLimit}`. Its items are bare
  topics (same keys as above, no `boardType`), with `type` 2 for messages and 3 for polls.
  - **A pinned poll's topic `id` is not the `poll_id`.** The poll is in `params.pollId`.
  - One group answered `error_code 265`; that group also has an empty board.
- **`board/oneone/list`**: `error_code -1` (empty) for the one friend tried.

None of create, vote, answer or edit was called. The user tests them (see the report).
