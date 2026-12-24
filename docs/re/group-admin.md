# Group administration

Roles, member management, group settings, the join link, join requests, leaving, disbanding and
the media/file/link storage view: what the official client sends, what it gets back and how zalor
uses it.

**Sources.**
- The Zalo PC bundle (`zalo-for-linux/app/pc-dist/`): the `ZaloApi` group section of
  `compact-app-pc.*.js` (and its twin in `lazy/default-login-main-startup-shared-worker.*.js`),
  the group-event handler (`act` names), the media loaders, and the labels in
  `lazy/lang-{en,vi}.*.js`. zalor reimplements what it read there; no code was copied.
- zca-js@7d514b9c1b761521d5763a391858efe64b291430, MIT, Copyright (c) 2024 - 2025 RFS-ADRENO,
  truong9c2208, `JustKemForFun`. Used for cross-checking: `src/apis/addGroupDeputy.ts`,
  `removeGroupDeputy.ts`, `changeGroupOwner.ts`, `removeUserFromGroup.ts`,
  `addGroupBlockedMember.ts`, `removeGroupBlockedMember.ts`, `getGroupBlockedMember.ts`,
  `updateGroupSettings.ts`, `getPendingGroupMembers.ts`, `reviewPendingMemberRequest.ts`,
  `enableGroupLink.ts`, `disableGroupLink.ts`, `getGroupLinkDetail.ts`, `getGroupLinkInfo.ts`,
  `joinGroupLink.ts`, `changeGroupName.ts`, `changeGroupAvatar.ts`, `leaveGroup.ts`,
  `disperseGroup.ts`, `models/GroupEvent.ts`.
- `endpoints_table.rs` (command ids and domains), `group-create.md` (`group/upavatar`) and
  `web-api-catalog.md` (the `getmg-v2` and `social/group/members` shapes).

**Marks.**
- **V** (verified): seen on the wire, in a capture or in a live read-only check.
- **B**: read in the PC bundle. The shape is what PC builds, but zalor has not seen it on the
  wire.
- **Z**: only in zca-js (it tracks the web client closely).
- **I** (inferred): a guess. It is used, but it should be checked.

No call in this document is **V** yet: nothing was run against a real account while writing it
(§7 lists the read-only checks to run, and the ones nobody should run on a real group).

## 1. Calls

All calls are session-encrypted (`params`) on the `group` domain unless a row says otherwise.
`imei` comes from `ClientInfo`. Keys are in wire order. Code:
`crates/zalo-client/src/api/group_admin.rs` (types in the "Type" column).

| Cmd | Method | Path | Params | Mark | Type |
|---|---|---|---|---|---|
| 12028 | POST | `/api/group/getmg-v2` | `gridVerMap` (existing) | **V** | `GetGroupInfo` |
| 12030 | POST | `/api/social/group/members` (`profile`) | `friend_pversion_map` (existing) | **V** | `GetGroupMembers` |
| 11821 | GET | `/api/group/link/detail` | `grid, imei` | B, Z | `GetGroupLink` |
| 11822 | GET | `/api/group/link/new` | `grid, imei` | B, Z | `NewGroupLink` |
| 11823 | GET | `/api/group/link/disable` | `grid` | Z | `DisableGroupLink` |
| 11824 | GET | `/api/group/link/ginfo` | `link, avatar_size, member_avatar_size, mpage` | Z | `GetLinkGroupInfo` |
| 11825 | GET | `/api/group/link/join` | `link, clientLang` | B, Z | `JoinGroupLink` |
| 10064 | GET | `/api/group/pending-mems/list` | `grid, imei` | B, Z | `ListPendingMembers` |
| 10065 | GET | `/api/group/pending-mems/review` | `grid, members[], isApprove(1/0)` | B, Z | `ReviewPendingMembers` |
| 11814 | GET | `/api/group/admins/add` | `grid, members[], imei` | B, Z | `AddDeputies` |
| 11815 | GET | `/api/group/admins/remove` | `grid, members[], imei` | B, Z | `RemoveDeputies` |
| 10063 | GET | `/api/group/change-owner` | `grid, newAdminId, imei, language` | B, Z | `ChangeGroupOwner` |
| 11187 | POST | `/api/group/kickout` | `grid, members[], imei` | B, Z | `KickMembers` |
| 11812 | GET | `/api/group/blockedmems/add` | `grid, members[]` | B, Z | `BlockMembers` |
| 11813 | GET | `/api/group/blockedmems/remove` | `grid, members[]` (**I**: keys as `add`) | B/I | `UnblockMembers` |
| 11811 | GET | `/api/group/blockedmems/list` | `grid, page, count(50), imei` | B, Z | `ListBlockedMembers` |
| 11816 | GET | `/api/group/setting/update` | the nine switches, `bannFeature, dirtyMedia, banDuration, blocked_members, grid, imei` | B, Z | `UpdateGroupSettings` |
| 11188 | POST | `/api/group/updateinfo` | `grid, gname, imei` (rename); `grid, gname, gdesc, imei` (description, **I**) | B, Z / I | `UpdateGroupInfo` |
| 11195 | POST | `/api/group/upavatar` (`file`) | multipart, see `group-create.md` | B, Z | `UploadGroupAvatar` (existing) |
| 11189 | POST | `/api/group/leave` | `grids[], imei, silent(1/0), language` | B, Z | `LeaveGroup` |
| 11832 | POST | `/api/group/disperse` | `imei, grid` | B, Z | `DisperseGroup` |

Notes on the calls:
- **Methods.** PC puts the params of most of these in the query (GET) and posts only `kickout`,
  `updateinfo`, `leave` and `disperse`, as the table says. The `getmg-v2`-style "answer is a
  JSON string" quirk does not apply: all of these answer an object or `""`.
- **`group/setting/update` sends everything.** PC passes its whole settings object plus `grid`
  and `imei`; zca-js sends the nine switches, then `bannFeature 0, dirtyMedia 0, banDuration 0,
  blocked_members []`. zalor sends zca-js' order. A change therefore carries the other switches
  as they are, so a stale copy would undo another admin's change (the model applies the
  realtime `update_setting` control to avoid that).
- **Switch names** (ints on the wire; `GroupSettings` in the model): `blockName` (only admins
  change name and avatar), `signAdminMsg` (admin messages are highlighted), `setTopicOnly`
  (only admins pin messages, **I** for the pin meaning), `enableMsgHistory` (new members read
  recent messages), `joinAppr` (membership approval), `lockCreatePost` (only admins create
  notes and reminders), `lockCreatePoll` (only admins create polls), `lockSendMsg` (only
  admins send), `lockViewMember` (members cannot see the full list). The labels are PC's:
  `STE_ADMIN_UPDATE_TOPIC` "Only owner/admins can pin messages", `STE_ADMIN_CREATE_TOPIC`
  ("notes, reminders"), `STE_ADMIN_CREATE_POLL`, `STR_LOCK_SEND_MESSAGE_MESSAGE_FULL`,
  `STR_ADMIN_CHANGE_NAME`, `STR_ADMIN_MEMBERSHIP_APPROVAL`, `STR_ALLOW_GET_HISTORY`,
  `STR_GROUP_PRIVACY_HIDE_MEMBER_NOTE`. `GroupInfo.setting` also has `addMemberOnly` (only
  admins add members); `setting/update` has no key for it in either source, so zalor reads it
  and never writes it.
- **Join link.** `link/new` turns the link on or makes a new one ("renew": the old link stops
  working, **B** for the wording of PC's `renewGroupLink`). `link/detail` answers
  `{link?, expiration_date, enabled}` (1 = on; `link` is absent while off). `link/disable`
  answers `""`. The link has the form `https://zalo.me/g/<id>`.
- **Join by link.** `link/join` answers `""`. Errors: 240 = sent to the admins for approval,
  166 = "you were blocked by an admin" (`STR_GROUP_INVITATION_JOIN_ERR_166`), 175 =
  `STR_GROUP_INVITE_ERR_175`. `link/ginfo` answers a `getmg-v2` group entry (name, `desc`,
  `avt`, `totalMember`, `currentMems`).
- **Join requests.** `pending-mems/list` answers `{time, users: [{uid, dpn, avatar,
  user_submit}]}`. `pending-mems/review` answers `{<uid>: status}`; status 0 done, 170 not in
  the list any more, 178 already a member, 166 not allowed (Z).
- **Blocking.** `blockedmems/add` is "Chặn khỏi nhóm" (`STR_BAN_MEMBER`); whether the server also
  removes the person is not known (**I**). zalor sends `kickout` right after and ignores its
  answer. `blockedmems/list` answers `{blocked_members: [{id, dName, zaloName, avatar,
  avatar_25, accountStatus, type}], has_more}`.
- **Description.** PC has no description editor and zca-js no call for it. `updateinfo` with a
  `gdesc` next to `gname` is a guess (**I**): `group/create/v2` uses `gdesc`. It is the one
  call here that may simply not work; the UI reports whatever the server says.
- **Leaving.** `silent` 1 = "Leave group silently" (`STR_LEAVE_GROUP_SILENTLY_SWITCH`): only
  the owner and deputies are told. An owner who leaves hands the group to a random member
  (`STR_LEAVEGROUP_RANDOM_ADMIN`); PC also offers to pick the new owner first (§5).
- **Error 166** (`STR_APPROVE_MEMBER_ERR_166`) is "only the owner and deputies can do this"; the
  backend maps it to the model's `NOT_ALLOWED` reason.

## 2. Roles and who may do what (`zalor_model::group_admin`)

Roles: **owner** ("trưởng nhóm", the `creatorId` of `getmg-v2`), **deputy** ("phó nhóm",
`adminIds`), **member**. The roster is the composer's `GroupMembers` (`LoadGroupMembers`).

Settings-controlled actions (`Role::may`): a member may do the action unless its lock is on;
owner and deputies always may.

| Action | Locked by |
|---|---|
| change name, avatar, description | `blockName` |
| pin messages | `setTopicOnly` |
| create notes and reminders | `lockCreatePost` |
| create polls | `lockCreatePoll` |
| send messages | `lockSendMsg` |
| see the whole member list | `lockViewMember` |

Reserved: managing the settings, the join link, join requests and the blocked list is for the
owner and deputies; disbanding is the owner's.

Acting on a person (`Role::may_manage`), **I** apart from "nobody manages the owner":

| | owner | deputy | member |
|---|---|---|---|
| remove or block a member | yes | yes | no |
| remove or block a deputy | yes | no | no |
| make a member a deputy | yes | no | no |
| take a deputy's role away | yes | no | no |
| transfer ownership | yes | no | no |

Nothing can be done to the owner. `State::admin_command` checks all of this before a command
leaves; the server stays the authority (error 166).

Everybody may leave a group, look up a link and join by link.

## 3. Realtime (`act_type` `group`, cmd 601)

Shape (zca-js `TGroupEventBase`, **Z**): `{subType, groupId, creatorId, groupName, sourceId,
updateMembers[{id, dName, avatar}], groupSetting, info{group_link, link_expired_time},
avt, fullAvt, ...}`. `join_request` is `{uids[], totalPending, groupId, time}`.
`crates/zalor-backend/src/real/groups/group_admin/events.rs::events` maps them:

| `act` | Mark | Model event |
|---|---|---|
| `join` | B | `MembersJoined` (roster, count, profiles) |
| `leave` | B | `MembersRemoved`; `Left` when the account is the one leaving (another device) |
| `remove_member`, `block_member` | B, Z | `MembersRemoved { blocked }` |
| `unblock_member` | **I** | `Unblocked` |
| `add_admin`, `remove_admin` | B, Z | `RoleChanged` |
| `update` | B | `Renamed`, and `OwnerChanged` from `creatorId` (**I**; a no-op when it is the owner already) |
| `update_avatar` | B, Z | `AvatarChanged` (`avt`, else `fullAvt`) |
| `update_setting` | B, Z | `SettingsChanged` from `groupSetting` |
| `new_link` | B, Z | `LinkChanged` (`info.group_link`; none = off, **I**) |
| `join_request` | B, Z | `JoinRequested` (uids only; the names arrive with the next load) |
| `join_accept`, `join_reject` | B | `RequestsReviewed` |
| `change_owner` | **I** | `OwnerChanged` (first `updateMembers`, else `newAdminId`) |
| `disperse` | **I** | `Disbanded` |

`change_owner` and `disperse` are not in the bundle's `act` list (`join`, `leave`,
`remove_member`, `update_avatar`, `update`, `update_setting`, `join_request`, `join_accept`,
`join_reject`, `add_admin`, `remove_admin`, `block_member`, `group_type`, `new_group_invitation`,
...); PC shows `STR_DISBAND_GROUP_MSG` ("Group deleted by the owner") as a message line. The
names are guesses to be checked against a capture. `update` with a new `creatorId` is the more
likely owner-change signal.

**System lines.** The existing `group_event_text` already writes lines for `join`, `leave`,
`remove_member`, `block_member`, `update`, `update_avatar`, `add_admin`, `remove_admin`,
`new_link` and `update_setting`. The module adds lines (localised with `t()`) for the acts that
had none: `change_owner`, `disperse`, `join_accept`, `join_reject`, `unblock_member`.

Own commands answer with the same events, so the model has one code path for "I did it" and "an
admin did it".

## 4. Model effects

- `MembersRemoved` takes the people out of the roster and the member count; with `blocked` they
  join the blocked list. The account being removed sets `removed` (the chat stays, read-only).
- `OwnerChanged` makes the new owner the owner and the old one a plain member.
- `Left` removes the conversation (and its messages) from the list. `Disbanded` keeps it, with
  a `disbanded` mark and the system line.
- `Renamed` and `AvatarChanged` update the chat list row.

## 5. UI (`zalor-ui/src/group_admin/`)

- **Info panel**: a "Quản lý nhóm / Group management" section (members, pending requests,
  settings, link, join by link, leave, disband for the owner), and a "View all" link under the
  photos, files and links sections.
- **Member list**: owner, deputies, members in that order; badges on the avatars (a key for
  the owner, a shield for deputies); a menu per row from `menu_actions`; tabs for join requests
  and blocked people (admins); a search box. Members see only the admins and themselves when
  `lockViewMember` is on.
- **Settings**: name, description, photo; the nine switches ("Members are allowed to..." are the
  inverted locks); the join-link switch; a link to the requests.
- **Link**: copy, new link (the old one stops), turn off; members can copy but not change.
- **Leave** (with "leave silently") and **disband** (owner only) confirmations, with PC's
  wording: `STR_CONFIRM_LEAVE_GROUP`, `STR_LEAVE_GROUP_SILENTLY_SWITCH`,
  `STR_CONFIRM_DELETE_GROUP`. The chat list's row menu has "Leave group" for groups.
- **Join by link**: a dialog that looks the link up and joins. A click on any `zalo.me/g/...`
  link (message, info panel, storage view) opens it instead of the browser.
- Vietnamese labels are PC's (`lang-vi`): "Thêm phó nhóm", "Chuyển quyền trưởng nhóm",
  "Chặn khỏi nhóm", "Chế độ phê duyệt thành viên mới", "Cho phép thành viên mới đọc tin nhắn
  gần nhất", "Rời nhóm trong im lặng", "Giải tán nhóm".

- **Gating** (`State::may`): the settings come with the roster (`getmg-v2`'s `setting`, read when
  a group opens) and from realtime `update_setting`. A member of a group that locks them gets
  the poll, reminder and note entries of the composer's "more" menu greyed out (with
  `gadmin.err_permission` on hover), no "+ create" links in the info panel's tool sections, and
  Pin/Unpin greyed out in the bubble menu and the pin banner; the model refuses those commands
  too (`State::set_pinned_id`, `group_tools::may_create`). With `lockSendMsg` the composer gives
  way to PC's `STR_LOCK_SEND_MESSAGE_MESSAGE_FULL` ("Only owner/admins can send messages to this
  group.").
- **Highlight admin messages** (`signAdminMsg`): as PC's `.card.admin`, the bubbles of the owner
  and deputies get a 1 px `--border-highlight` outline (`#66a6ff` light, `#426d9e` dark) and
  their avatar the role badge (PC's `groupKey creator` / `groupKey admin` key icons at the
  avatar's corner; PC puts no badge by the sender name).
- **E2EE**: a removal, a block, leaving and disbanding (here or from a realtime control) go
  through `real::e2ee::group::on_admin_event`, which replaces our sender key of an E2EE group
  (or forgets the group when the account is the one gone).

## 6. Storage view (photos/videos, files, links)

Official: PC fills the info panel's "Ảnh/Video", "File" and "Link" lists from its **local
message database** (index `userId_sendDttm_msgId`, `getImagesFromConversation`,
`getFilesFromConversation`, `getLinksFromConversation`, B), with a date filter and a sender
filter ("sender" list from the group's members). There is also a server store, `mediastore`
(`/api/mediastore/list`, 11841, `{media_type, group_id, imei, limit, last_id}`;
`/api/mediastore/preview`, 11843; `/api/mediastore/remove`, 11842; 1-1 chats:
`/api/media/oneone/*`, 12220-12222), PC's "Media Box"; its answer shape was not read, so zalor
does not call it (**I**).

zalor does what PC does: it builds the view from the messages it has loaded or synced
(`group_admin::storage::collect`): pictures and videos, files and voice messages, links (each
once, at its newest message), newest first, grouped by local day (`by_day`), filtered by
sender and by range (any time, 7, 30, 90 days). Photos open in the browser (the same as the
info panel's tiles) or save with the context menu; files open and save with `OpenFile` and
`SaveFile`; links open or copy. "Load older messages" pages further back through the history,
and an item's menu has "Delete for me" (the message behind it).

## 7. Live checks

Read-only, counts and keys only (no names, no ids, no links in logs or notes):
1. `getmg-v2` for one group: `setting` keys present (the nine switches and `addMemberOnly`),
   `adminIds`, `creatorId` non-empty, `desc`.
2. `link/detail` for a group the account administers: keys `{link, expiration_date, enabled}`.
3. `pending-mems/list` and `blockedmems/list`: the keys, and the count; as a plain member the
   answer should be error 166.

Never run on a real group: every call that changes state (§1 rows other than those three),
including `link/new` (it would revoke the group's link).

To check later in a throwaway group the user owns: the `setting/update` key order, whether
`blockedmems/add` also removes, `blockedmems/remove` keys, the description call, and the
`change_owner` and `disperse` realtime acts.

## 8. Inviting (`zalor_model::group_invite`, `zalor-ui/src/group_invite.rs`)

All **B** (read in the 26.12.10 bundle), none seen on the wire.

- **Refusals.** `invite/v2` and `create/v2` answer `error_data: {code: [uid]}`. The codes are
  the bundle's `GROUP_MEMBER_ERROR`: 178 already a member, 166 not allowed, 175/306 blocked by
  an admin, 247/248 ignores the group, 173/177 too many groups, 172/183 group full, 240 sent
  for approval, 252 already waiting, 245 link sent, 262/263 invited before, 264 invitation
  only, 257/259 restricted, 120/122 refuses strangers, 244 not in the phone book, 190/246/317
  link off. A report dialog lists each person with the reason; for the reasons a join link gets
  around it offers to send the link.
- **Several groups.** `GET /api/group/invite/multi` (12605): `{grids[], member, memberType -1,
  srcInteraction 0 (profile), clientLang}`. The answer is `{grid_message_map: {grid:
  {error_code}}}`; the bundle also logs it as `grid_error_map`, so both are read. A group with
  no entry, or code 0, took the person.
- **By phone.** The member pickers ("Create group", "Add members") take a number or a list of
  numbers (comma, semicolon or line separated), look each up with `friend/profile/get`, and pick
  who is found. The invitation then sends `memberTypes` 85 for them.
- **Share the link.** As PC's `SHARE_MSG_COMPOSE`: the link as a text message to each picked
  chat, then the optional note.
- **Copy group.** PC's `STR_COPY_GROUP`: "Create group" with this group's members picked.

## 9. Communities

A community is `getmg-v2` `type` 2 (`GroupType {NORMAL: 1, COMMUNITY: 2}`, **B**).

- **Mentions.** PC's `isAllowMentionAll` is false in a community; zalor keeps `@All` for the
  owner and deputies only.
- **Hidden member list** (`lockViewMember`, PC's `GroupPrivacy` notes): only the owner and
  deputies are offered as mentions and senders, and "Seen by" says it is private.
- **Analyzer.** `GET /api/group/analyse` (12407) `{grid}` answers a JSON string `{data: [{time,
  txtmsg, totalmsg, photomsg, stickermsg, filemsg, useractive, usernew, userleft}]}` (**B**).
  The figures are per day for the current week (from Monday); the percentage compares the
  week's sum so far with the whole week before, as PC does.
