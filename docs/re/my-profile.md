# The account's own profile (parity #7)

What the Zalo PC client does when you edit your own profile or switch busy mode, from
`~/Projects/zalo-for-linux/app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js` (byte offsets into
that file) and `lazy/lang-{en,vi}.*.js` (string keys). Nothing here was captured on the wire:
every endpoint is **unverified** and sits behind the `unverified-api` feature
(`crates/zalo-client/src/api/my_profile.rs`).

## 1. Edit Profile modal (`UPDATE_PROFILE`)

Modal @5711366, form component @6775637 to @6800000, title `STR_TITLE_PROFILE_UPDATE`
("Edit Profile" / "Cập nhật thông tin"). Fields:

| Field | Behaviour (offset) |
|---|---|
| Display name `STR_DISPLAY_NAME`, placeholder `STR_TYPE_DISPLAY_NAME`, hint `STR_PROFILE_DISPLAY_NAME_HINT` | `_handleNameChange` @6780963 runs `stripInvalidChar` (@21903848: drops `\x00-\x07`). No client length limit; the server refuses with `INVALID_ZALO_NAME` 18035. Empty after trim: `STR_IMPORT_NAME` ("Name is required"). |
| Gender `STR_PROFILE_UPDATE_LABEL_GENDER` | Two radios, `STR_GENDER_MALE` = 0, `STR_GENDER_FEMALE` = 1 (@6793636 `_selectGender`; newer controller @15785600: anything else is `STR_TOAST_ERROR_INVALID_GENDER_VALUE`). |
| Birthday `STR_PROFILE_UPDATE_LABEL_BIRTHDAY` | Date picker, `maxYear = currentYear - profile.min_age_limit` (14, config @8518000; @15790000 `ma - min_age_limit`). Sent as `YYYY-MM-DD` (`_handleSubmit` @6783000). |
| Cover | Only read (`cover`, default `https://cover.talk.zdn.vn/default`) for the preview; **PC has no cover upload**. |
| Bio / status | `updateStatus` (`profile/status`, @15525941) exists but nothing in the UI calls it; PC edits no status text. |

Footer: `STR_UPDATE` (disabled until something changed, `enableConfirm`) and `STR_CANCEL`. Closing
with changes asks `STR_WANNA_SAVE` ("Do you want to save?") with `STR_YES` / `STR_NO`
(`onCancel` @6794700).

Submit (`_handleSubmit` @6783000): `updateProfileMe({name, gender, dob})` then the avatar if it
changed. Success toast `STR_UPDATE_INFO_SUCCESS`.

### Endpoint

`updateProfileMe` @15614410: `POST {profile}/api/social/profile/update?<common>` (12075), body
`params=<AES({name, gender, dob, language})>` (`language` is the UI language, `vi`/`en`).

### Errors (`handleUpdateProfileError` @6774535, codes from module `kEG/` @17376014)

| Code | Shown |
|---|---|
| 18035 `INVALID_ZALO_NAME` | inline `STR_INVALID_NAME`, toast `STR_TOAST_INVALID_NAME` |
| 18075 `INVALID_DOB` | inline `STR_INVALID_BIRTHDAY`, toast `STR_TOAST_INVALID_BIRTH` |
| 18025 `INVALID_PARAM` | `STR_INVALID_DATA` |
| 207 / 208 avatar too small | `update_avatar.min_size_error` / `min_dimension_error` |
| no network / timeout | `STR_CONNECTION_ERROR` |
| other | toast `STR_TOAST_ERROR` |

## 2. Avatar (`CHANGE_AVT` modal @5409722)

Opened from the avatar in the profile. `useImagePicker` @16675042:

* native open dialog, filters jpg, jpeg, png (`STR_CHOOSE_PHOTO`);
* refuse files under `update_avatar.min_size_kb` (7 KB, `min_size_error`), files of
  `max_local_size` (30) MB or more (`STR_TOAST_UPLOAD_FAILED`), pictures under
  `min_width` x `min_height` = 240 x 240 (`min_dimension_error`) (config @8518450);
* edit page with crop and zoom, then `useSubmitImage` (@16681280): `preSubmitProcess` resizes to
  `resize_dimension` 1280 x 1280 and `limit_size` 1.4 MB (quality 0.95 down to
  `min_resize_quality` 0.8), then `updateMyAvatar(160, Date.now(), file, metaData)`.
  Success `STR_CHANGE_AVATAR_SUCCESSFULLY`; failure `STR_TOAST_UPLOAD_FAILED`.
  The profile is read again 3 s later (`setTimeout(checkAuth, 3e3)`, @6794500).
* Also on PC and **skipped**: the avatar history list, reusing an old avatar (`reuse-avatar`
  12453, `avatar-list` 12451, `del-avatars` 12452), default avatar templates and frames.

### Endpoint

`updateProfileAvatar` @15549235: `POST {file}/api/profile/upavatar?<common>&params=<AES({avatarSize:160,
clientId:Date.now(), language, metaData:JSON.stringify({origin:{width,height},
processed:{width,height,size}})})>`, multipart field `fileContent`, 60 s timeout (11819).

## 3. Online mode (`USER_MODE`)

`USER_MODE = {AVAILABLE:0, AWAY:1, BUSY:2, INVISIBLE:3}` @1723767. `verifyUserMode` @21927141
maps AWAY to AVAILABLE. The avatar menu (`_getBusyModeItems` @13202104) is shown only when the
server flag `enable_busy_mode` is 1 (default 0, @8505777; switched on by `getsettings`) and offers
`STR_AVAILABLE_MODE` ("Online") and `STR_BUSY_MODE` ("Busy"). `onChangeMode` @13200218 shows the
choice at once and calls `updateUserMode`; on failure it shows `STR_ERROR_UPDATE_USER_MODE` and
goes back.

Endpoint `updateUserMode` @15581047: `GET {profile}/api/social/profile/mode?<common>&params=
<AES({mode})>` (11865).

Effects of busy:

* no message notification: `t !== USER_MODE.BUSY` @5704817 and @7634635;
* no notification sound: `playNoti` @7055491;
* the sound switch in Settings ignores clicks and the page says `STR_YOU_ARE_IN_BUSY_MODE`
  (@8662233);
* friends see a busy icon on your avatar (@3148499, @13384903);
* todo auto-dismiss (@4544426), the "while you were busy" summary popup `BUSY_PREVIEW`
  (@12253500, `STR_IN_BUSY`) and the busy auto-replies `STR_NOTED_BUSY_MODE_*` (**not done**).

Calls are not silenced by busy in the bundle (only message notices check it).

## 4. In zalor

| PC | zalor |
|---|---|
| Edit Profile modal | Account dialog "Edit your profile" -> `my_profile_ui::EditDialog` |
| `CHANGE_AVT` | camera badge in the Account dialog -> `AvatarDialog` (pick, drag and zoom crop) |
| avatar menu Online / Busy | "Status" row in the Account dialog |
| `playNoti` / notice guard | `ShellStatus::busy` read by `notify::should_notify` |
| `STR_YOU_ARE_IN_BUSY_MODE` | Settings > Notifications |
| `checkAuth` reload | `real::my_profile::reload` (`me-v2`), `MyProfileEvent::Account` replaces the account |

Not done: birthday visibility (that is the privacy setting `STR_PRIVACY_SHOW_BIRTHDAY`, another
item), friends' busy badge (their `user_mode` is not kept in the model), the busy summary popup.
