# Creating groups, and being added to one

Sources: the Zalo PC bundle (`app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js`; `B@N` is a
character offset in it) and `lazy/lang-{vi,en}.*.js`. All were read only, and no code was
copied. Nothing here was sent to Zalo: no group was created during this work.
**[V]** = read in the bundle, **[I]** = inferred.

## 1. `group/create/v2` (commandId 12443) [V] (B@15506086 `createGroupV2`)

- `GET {group}/api/group/create/v2?zpw_ver&zpw_type&params=<session AES>`. The params go in the
  query because it is a GET. zalor never retries it on another host after an error status
  (`retry_on_status(false)`).
- Params, in wire order:

| field | value |
|---|---|
| `clientId` | the client's id counter (a millisecond time) |
| `gname` | the name: typed, or made from the members (§3) |
| `gdesc` | `null` |
| `members` | member uids, **not** including the account |
| `memberTypes` | parallel to `members`: friend `-1`, phone search `85`, username search `86` |
| `nameChanged` | `1` if the user typed the name, else `0` |
| `createLink` | `1` |
| `clientLang` | `vi` / `en` |
| `imei` | the device id |
| `groupType` | NORMAL / COMMUNITY. The numbers were not found [I], and zalor leaves it out (an undefined value is dropped by `JSON.stringify`) |

- Response `data` (B@14955384):
  - `groupId`: raw, without the `g` the client adds locally;
  - `sucessMembers` (sic);
  - `existGroup`: true when the group exists already; the client opens that group;
  - `error_data`: error code → members that could not be added.
- Error codes:
  - 175: everyone blocked you;
  - 181: fewer than 3 members;
  - 177: you are at your group limit;
  - 173: members are at their limits;
  - 254: no permission;
  - 160 / 250: invalid name;
  - 270: daily limit.

## 2. Group photo: `group/upavatar` (11195) [V] (B@15549694 `updateAvatar`)

- `POST {file}/api/group/upavatar?…&params=<AES>`, with a 60 s timeout.
- Params: `{grid, avatarSize: 160, clientId: <uid><time>, originWidth, originHeight, imei}`.
- Body: multipart `fileContent`.
- The client sends it right after the create when a photo was picked.

## 3. The dialog [V] (B@10296350 create-group-compose-v3)

- **Opened from:** the chat-list header button `btn_NewGrp_` ("Tạo nhóm chat"), next to
  "Add friend". It can also be opened from a 1-1 chat ("Tạo nhóm với người này").
- **Contents:**
  - title "Create group";
  - avatar picker;
  - name: "Enter group name...", 50 characters at most;
  - search: name, phone or a list of phone numbers;
  - recent contacts;
  - chips for the picked people.
- **Create is enabled** when **more than one** other person is picked (3 people or more):
  "Tạo nhóm từ 3 người trở lên".
- **Name check:** a name containing any of `` ` ~ ! @ # % * ^ $ `` is refused with "Tên nhóm
  chứa ký tự không hợp lệ".
- **Empty name:** the group is named after the picked members' names, joined with ", ". The
  characters above are stripped. If nothing is left, the name is "Nhóm mới" / "New group".
  Past 50 characters the name is cut and "...." is appended.
- **After success:** the client builds the conversation locally from the response and opens it
  without waiting for the websocket.
  - Its line "Bạn vừa tạo nhóm" / "You've created this group" (`STR_CREATE_GROUP_MSG`) is added
    locally.

## 4. Realtime: being added (cmd 601 controls) [V]

- **There is no "create" act.** A new group arrives as `act_type: "group"`, `act: "join"`, with
  `data` (a JSON string):

  ```
  {groupId, creatorId, sourceId, groupName, groupType, groupSetting, totalMembers, time, version,
   updateMembers: [{id, dName, avatar, type}], hideGroupInfo?}
  ```

- When `creatorId` is the account, or the account is in `updateMembers`, the group worker:
  1. adds a temporary conversation from the event (`displayName: groupName`, `topMember:
     updateMembers`);
  2. force-fetches the group with `getmg-v2` (B@6082794 `_handleEventAGroup`, B@1908087
     `doJoinGroup`).
- **[I]** Because the create sends `createLink: 1`, a `new_link` act (`data.info.group_link`) is
  expected to follow.

## 5. System lines [V] (B@15028828 `addGroupEventMessages`)

The client makes these lines itself from the controls. They are not chat messages.

- **join, one member who is the source:**
  - "X đã tham gia nhóm" / "X joined the group";
  - "Bạn vừa tham gia nhóm" when that member is the account.
- **join, one member who is the creator:** no line in the official client. zalor shows
  "X created the group" for it [I: this is the creation event].
- **join, otherwise:** `{names} được {X} thêm vào nhóm` / "{names} were added to the group by
  {X}", or "… by you". The account is named "You" and listed first.
- **new_link:** "Link mời tham gia nhóm: <url>" / "Join group link: <url>".
- **leave**, **update** (rename) and **update_avatar** keep the existing lines.

## 6. zalor

- **API:** `crates/zalo-client/src/api/group_create.rs` (`CreateGroup`, `CreateGroupResp`,
  `UploadGroupAvatar`, `default_name`, `clean_name`), behind `unverified-api`.
- **Model:**
  - `zalor_model::NewGroup` with its checks;
  - `Command::CreateGroup`;
  - `ClientEvent::GroupCreated { conversation, open }`;
  - a group's first message now makes a group row (`g:` ids), not a 1-1 row.
- **Backend:** `crates/zalor-backend/src/real/groups/group_create.rs`.
  - **create:** list and open the group; add the line "You created the group"; upload the photo
    if one was picked; refresh with `getmg-v2`.
  - **join with the account:** list the group from the event, then refresh it.
- **Lines:** `content::group_event_text` follows §5.
- **UI:**
  - the chat-list header button and `crates/zalor-ui/src/groups/new_group.rs`;
  - the candidates are recent 1-1 chats (newest first), then known profiles.

## 7. Live test (by hand, with a throwaway account)

The automated work made no live calls. To check by hand:

1. Sign in, open "Create group" (the people icon next to search), pick 2 friends, leave the name
   empty, and click "Create group". The group should open, named after them, with the line
   "You created the group".
2. From the phone, create a group that includes this account. The group should appear in the
   chat list at once, with a line "You, … were added to the group by …", and then its photo and
   member count.
