# The personal To-do board and assigning tasks (parity #14)

Source: the PC bundle `compact-app-pc.6ed8ac72dac5ca3df561.js` ("PC@offset"), the language files
`lazy/lang-en.*.js` and `lang-vi.*.js` (`STR_TODO_*` is 167 keys; the texts are carried over into
`crates/zalor-ui/assets/lang/{en,vi}.txt` as `todo.*`).

**The PC client has the feature, and it is live code** (not mobile-only): a "To-do" tab in the left
sidebar, a task editor modal (`TODO_EDITOR` PC@330632), task banners above a chat, a widget under
the original message, and `chat.todo` system lines. Nothing here was captured on the wire: every
call below is **unverified**, built from the bundle.

## Endpoints (all on the `boards` host, `DomainType::Board`)

Registered PC@3066505, wrappers PC@15596551 (`static createTodo` ... `verifyTodo`); the params are
encrypted like every session call (`encodeAES(JSON.stringify(params))`).

| Action | Call | Params | Code |
|---|---|---|---|
| Create | `POST /api/board/personal/todo/create` | `{assignees, dueDate, content, description, extra, dateDefaultType, status, watchers, schedule, src, imei}` | 12413 |
| Update | `POST /api/board/personal/todo/update` | `{id, assignees, content, creator, dateDefaultType, description, dueDate, extra, watchers, status, updateTime, schedule}` | 12414 |
| Delete | `GET /api/board/personal/delete` | `{id}` | 12415 |
| List (counts only) | `GET /api/board/personal/list` | `{scrollId, offset, limit, queries, type}` | 12416 |
| One task | `GET /api/board/personal/get` | `{id, imei}` | 12417 |
| Own status | `GET /api/board/personal/todo/status` | `{id, status, imei}` | 12418 |
| Remind ("ding") | `GET .../todo/ding` / `dingack` | `{taskIds}` | 12426 / 12427 |
| Sync | `GET .../todo/verify` | `{scrollId, lastUpdatedTime, imei}` | 12603 |

- `assignees`, `watchers` and `extra` are JSON **texts** inside the params
  (`createTodoFromRawObject` PC@4516701).
- `extra` of a new task: `{msgId, toUid, isGroup, cliMsgId, msgType: 1, mention, ownerMsgUId,
  message}` (`processSendMessageAndCreateTask` PC@5326773).
- `dueDate` is `-1` for none; `dateDefaultType` is `TODO_DATE_TYPE` `{NO_DATE 0, TODAY 1,
  TOMORROW 2, DAY_AFTER_TOMORROW 3, NEXT_WEEK 4, CUSTOMIZE 5}` (PC@4506357); `status` is
  `TODO_STATUS` `{WAITING_FOR_RESPONSE -1, IN_PROCESS 0, DONE 1}` (PC@4506246); `src` is
  `CREATE_TODO_SRC` (`MSG_MENU` 2, `EMPTY_SCR` 3, ... PC@4506499).
- The board is read by **`todo/verify`**, not `list`: start with `("", 0)`, call again with each
  answer's `scrollId` until `updated` and `deleted` are both empty (`__verifyTodoInternal`
  PC@4537320, `getAllTodos` PC@4538257). `list` is only used for the per-chat counts
  (`fetchTotalUndoneTodo`). The PC client keeps the cursor and a local database and syncs again
  on a timer (`verify_time`, `reset_time` from the task setting); zalor reads everything once per
  sign-in (and on Retry).
- Errors: 166 = not allowed (create: "cannot assign to some members"), 212 = not found, 112 =
  create failed (`createTodoFromRawObject`, `updateTodoStatus`).

## The model

- A task: `id, creator, assignees [{userId, status}], watchers, content, description, dueDate,
  dateDefaultType, status, updateTime, extra {toUid, isGroup, msgId, ...}, schedule`. Numbers
  and lists arrive in several shapes; `api::todo::TodoItem::from_value` reads them leniently.
- `classifyTodoItem(task, me)` PC@4524491: creator, assignee (and then the user's own status),
  watcher, completed / not received / received from that status, expired when `now > dueDate`
  (`dueDate > 0`).
- Sections (`onUpdateList` PC@13520000+): Doing = unfinished (accepted or open), overdue ones
  included; Completed; filters Overdue, Open (not received) and Accepted. Sorted by `updateTime`
  descending (a "dinged" task first on the Received tab: not done in zalor). The Doing sub-tab
  counts `sectionDoingCount + sectionExpiredCount`.
- Tabs (`TODO_TAB_INDEX`): `I_ASSIGNED` creator, `ASSIGNED_TO_ME` assignee, `WATCHERS` follower
  (and `DONE`, unused by the screen).

## The screen (PC@13577779, `getEmptyUI` PC@13564699)

Tabs `STR_I_ASSIGNED` ("Assigned" / "Tôi giao"), `STR_TO_DO` ("Received" / "Cần làm"),
`STR_GROUP_TASK` ("Follow" / "Theo dõi"); sub-tabs `STR_NOT_COMPLETED` ("Doing" / "Chưa xong"),
`STR_COMPLETED_2`; a menu with `STR_OVERDUE_N`, `STR_NOT_RECEIVE_N`, `STR_RECEIVED_N`. Empty:
`STR_TODO_EMPTY_SCREEN_{I_ASSIGNED,ASSIGN_TO_ME,CC}_{1,2,3}` and `STR_TODO_LIST_EMPTY`, with a
"Assign task" button (`STR_CREATE_TODO`) on the first tab.

A row's menu (`render` of the action component, PC@13520000): Details, Accept
(`STR_TODO_RECEIVE_TASK`, when the task is open and not the user's own), Update
(`STR_REPORT`), Remind (`STR_REMIND_1`, the creator's, task unfinished), Comment, Complete
(`STR_COMPLETE_TASK`, status < done) or Reopen (`STR_REOPEN_TASK_ASSIGNEE`, done), Jump to
message (`STR_JUMP_TO_MESSAGE`), Delete (`STR_REMOVE_TODO`, the creator's, confirmation
`STR_CONFIRM_DELETE_TODO`). The status moves through `changeTaskStatus` (PC@1545598): open to
accepted ("You accepted this task"), accepted to done (`STR_TODO_TOAST_DONE_TASK`), done to
accepted ("You reopend a task").

## Creating a task

The editor (PC@8256900-8276500, `onConfirm`): content (required, `STR_TODO_ERROR_NO_CONTENT`),
description (`MAX_TODO_DESCRIPTION` = 100), assignees (required, `STR_TODO_ERROR_NO_ASSIGNEE`),
followers (`STR_CC`), a due date that must not be in the past (`STR_ERR_TIME_IN_PAST`), reminder
and repeat (`schedule {startTime, repeat (cron text), endTime}`), a group to put a task for
several people in (`STR_TODO_ERROR_NO_GROUP`). A new task **sends its text as a message first**
(`SEND_MSG_AND_CREATE_TASK`) and then calls `create` with that message in `extra`; a failed send
says `STR_TODO_TOAST_CREATE_TASK_FAILED_MSG`. The task is accepted (status 0) when the creator
is an assignee, otherwise open (-1). The title is cut at `MAX_TODO_CONTENT` (2000, "...").

## In the chat

Others' changes arrive as `chat.todo` system lines (`action` `todo.create|update|delete|remind|
ding|ding_ack|repeat|daily_remind`, `params.item` the task; `processPersonalBoardEvents`
PC@5724396 keeps the board in step). The PC client also draws a task widget under the original
message (`getStatusView` PC@1539492, `STR_TODO_MSG_NAME*`) and a banner "N tasks assigned to
you" above the chat (`STR_TODO_BANNER_*`).

## What zalor does

- `crates/zalo-client/src/api/todo.rs`: the calls above and the lenient task reader.
- `crates/zalor-model/src/todo.rs`, `state/todo.rs`: tasks, classification, tabs and sections,
  optimistic status changes, `create_task`, live `chat.todo` lines.
- `crates/zalor-backend/src/real/todo/mod.rs`: the wiring (sync loop, send-then-create, status then `get`).
- `crates/zalor-ui/src/groups/todo_ui.rs`: the rail section "To-do", the board, the editor; the card of a
  `chat.todo` line is in `messages/message_parts.rs` (`MessageBody::Task`).

The creator edits a task with `todo/update`. The editor's reminder is `schedule {startTime,
repeat, endTime}`, `repeat` being the cron text `0 M H * * ? *` with ` | d 1`, ` | w 1` or
` | M 1` (`todo/schedule.rs`), offered when `task_setting.enable_repeat` is 1. A live `chat.todo`
line's notification says who did what (`todo/line.rs`). `STR_TODO_BANNER_*`, `STR_TODO_DUE_TASK*`
and `STR_TODO_OVERDUE` are only language-file entries in 26.12.10: no code uses them.

Not done (see the parity list): creating from a message's menu, the weekday picker of a weekly
reminder, the widget under the original message, "Update" / "Comment", the Follow tab's unfollow,
advanced search, the per-task detail view.

Reminders for due tasks are local. At sign-in zalor reads the stored board (`todo/<uid>.json`) and
asks Zalo nothing: the board is read only when it is opened. Creating, editing, finishing and
deleting a task here updates that file. A change made elsewhere is learnt at the next read (or from
a live `chat.todo` line while zalor runs), so a reminder can be out of date until then.
