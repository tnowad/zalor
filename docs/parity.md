# Parity with Zalo PC: feature checklist

The one checklist of what zalor still lacks against the desktop client; [ROADMAP.md](ROADMAP.md)
gives only the direction. Gaps against the Android app are in
[android/open-items.md](android/open-items.md).

Written 2026-12-17 against zalor `main` at `393478b`. Research only: nothing here is implemented
by this document. It lists every user-facing feature found in the official Zalo PC client
(`~/Projects/zalo-for-linux/app/pc-dist`, version 26.11.20) and says where zalor stands.

## How to read this

Status:

- ✅ done, matches the official client closely enough that a daily user would not notice.
- 🟡 partial, or it differs (the notes say how).
- ❌ missing.
- ⛔ not feasible or not wanted (the notes say why).
- 🔄 in progress: other workers are rebuilding it right now (emoji rendering, the sticker picker).

Size (for everything that is not ✅): S = under a day, M = a few days, L = a week or more, or it
needs new reverse engineering or a new protocol surface.

Line format: `- [ ] feature — status — notes — size — ref`. `[x]` marks ✅ only.

References point into the original:

- `PC@N`: byte offset N in `compact-app-pc.6ed8ac72dac5ca3df561.js` (the 22 MB renderer bundle).
- `STR_X`: a key of `lazy/lang-en.b096d2408710f2895e43.js` (6475 keys; `lang-vi` has the same keys).
  Most keys also appear in PC at the place that uses them; the offset is given when it helps.
- `Modal X`: `ModalIdentitiesDefine.X`, the modal registry (`ModalManagerV2.openModal`).
- `/api/...` plus a command id: `docs/re/pc-network.md` Appendix A (`crates/zalo-client/src/endpoints_table.rs`
  already lists every endpoint, so most "missing" calls only need wiring, not new reverse engineering).
- `msgType` strings come from `docs/re/message-types.md`.

✅ means implemented and behaving like the original. Items whose wire shape is still unconfirmed live (calls, E2EE,
1-1 sends, uploads, group administration) stay ✅ with the note "unverified"; the list is in `docs/re/api-verification.md`.

Evidence for zalor's side: `crates/zalor-ui`, `crates/zalor-model`, `apps/zalor`, `crates/zalo-client`,
and the docs under `docs/` and `docs/re/`. Where a status says "unverified on the wire", the code exists
but has not been confirmed against a live capture (see `docs/re/api-verification.md`).

Not counted as parity gaps: Zalo Shop, Zing MP3 and Kiki tabs (embedded web apps), the debug and
test modals in the bundle (`*_DEBUG_TOOL`, `SEND_STRESSED_TEST`, `TAKE_HEAP_SNAPSHOT`,
`PARSE_LINK_TEST`, `FORWARD_MEDIA_TEST`, `MEDIA_STATUS_DEBUGGER`, `E2EE_GROUP_DEBUGGER`,
`ADMIN_MSG_DEBUG_TOOL`) and the Zalo PC auto-updater.

## Summary

| Area | ✅ done | 🟡 partial | ❌ missing | ⛔ not feasible | 🧪 unverified / other | Total |
|---|---:|---:|---:|---:|---:|---:|
| 1. Login, accounts and devices | 4 | 0 | 1 | 5 | 4 | 14 |
| 2. Conversation list | 19 | 1 | 1 | 3 | 0 | 24 |
| 3. Message types (how they are shown) | 32 | 3 | 2 | 3 | 0 | 40 |
| 4. Composer and sending | 27 | 4 | 0 | 3 | 0 | 34 |
| 5. Message actions | 17 | 1 | 1 | 2 | 0 | 21 |
| 6. Groups and communities | 29 | 3 | 4 | 0 | 0 | 36 |
| 7. Contacts and friends | 20 | 1 | 0 | 4 | 0 | 25 |
| 8. Search | 6 | 0 | 0 | 1 | 0 | 7 |
| 9. Calls | 9 | 0 | 3 | 2 | 0 | 14 |
| 10. My Cloud, files and storage | 3 | 4 | 0 | 2 | 0 | 9 |
| 11. To-do, reminders and notes | 5 | 2 | 0 | 3 | 0 | 10 |
| 12. Notifications and desktop integration | 6 | 5 | 0 | 0 | 0 | 11 |
| 13. Settings, privacy and security | 19 | 1 | 2 | 2 | 0 | 24 |
| 14. E2EE, sync and backup | 2 | 4 | 1 | 2 | 2 | 11 |
| 15. Profile, status, stories and everything else | 4 | 2 | 1 | 3 | 0 | 10 |
| **Total** | **202** | **31** | **16** | **35** | **6** | **290** |
## 1. Login, accounts and devices

- [x] QR login (request code, scan, confirm on phone, expiry countdown, new code) — ✅ — `account/login.rs`, `media/qr.rs` — — STR_LOGIN_QR_PAGE; `/api/login/reqqr` 11133
- [x] Session kept in the OS keyring, re-login at start without scanning — ✅ — keyring with private-file fallback, verified migration — — `docs/settings.md` Login storage
- [x] Session expired prompt and "log in again" — ✅ — `ClientEvent::SessionExpired`, `Command::LogInAgain` — — STR_LOGOUT_*
- [x] Log out — ✅ — rail avatar, Account dialog, deletes the keyring item — — STR_LOGOUT_CONFIRM
- [x] Phone number + password login (captcha, security question, the server's errors) — 🧪 — "Sign in with phone number" on the login screen: `getCaptcha` (the picture is only shown, the user types it), `loginByPasswv2` with the PC password cipher, the security question (18036), then the same session steps as QR. Built from the bundle, never tried live; SMS/voice activation belongs to password reset and sign-up — — STR_SIGNIN_ERROR_*, STR_LOGIN_PASSWORD_PAGE_*; `login/password.rs`, `zalo-proto/password.rs`, `zalor-ui/password_ui.rs`
- [x] Forgot password / reset by SMS — 🧪 — "Forgot password?" on the password form: `verifyPhone` with the captcha, `validateActiveCode`, then the new password (with the security question when asked) through `loginByResetPwd`, which signs in. PC's server-side password rules, voice or Zalo delivery of the code and resending are not done. Built from the bundle, never tried live — S — STR_PASSWORD_RECOVERY; `login/reset.rs`, `zalor-ui/password_ui.rs`
- [x] Trusted-device login (second-layer QR when the account asks for it) — 🧪 — follows Zalo PC 26.12.10: flags from `getServerInfo`, linking QR (`Z1@`), second QR on -20 shown in place of the first, proof on the confirm URL, signed device list verified and kept in `trust.json` for re-link; behind `unverified-api`, built from the bundle only (the servers had the flags off in every capture) — M — `docs/re/trusted_device_protocol.md` "Login flow in the QR login"; `login/trust.rs`, `login/qr.rs`; STR_LOGIN_QR_PAGE_*
- [x] Remember several accounts and switch between them — 🧪 — account dialog (the rail or bottom-bar avatar): add, switch, log out this account, remove from this device; the sign-in screen and the expired-session prompt list them too; `zalor accounts`, `--account`, `login --add`. One account is connected at a time, so only it receives messages and notifications (the dialog says so). Not tried against Zalo — L — `docs/accounts.md`; `zalo-client/roster.rs`, `zalor-backend/real/session/switch.rs`, `zalor-ui/account/switcher.rs`
- [ ] Linked devices list and "log out other devices" — ⛔ — Zalo PC 26.12.10 has neither: `/api/devices/linked` only feeds the signed trusted-device list, `STR_DEVICE_SETTING` is defined but unused, and there is no log-out-others call — — `docs/re/trusted_device_protocol.md`
- [ ] Enterprise (zEnterprise) email login — ❌ — niche — L — STR_LOGIN_COMPANY_ACC_TITLE, STR_LOGIN_ZENTERPRISE_*; `/api/enterprise/login/emailPassword` 11177
- [ ] Facebook login and unlink — ⛔ — needs the official client's Facebook app credentials and an embedded web login, and the path is legacy — — STR_LOGOUT_FB_CONFIRM; `/api/login/loginByFacebook`
- [ ] Create a new account (phone verify, sign up) — ⛔ — SMS and anti-abuse flow, bound to the phone; not wanted in an unofficial client — — `/api/register/*`
- [ ] Send feedback / rate the app / contact support — ⛔ — talks to Zalo support channels; zalor has its own issue tracker — — Modal APP_FEEDBACK, RATING; STR_SUPPORT_TITLE
- [ ] In-app update check and changelog — ⛔ — zalor ships through packages and releases — — Modal APP_UPDATE_INFO; `/api/login/chkUpdate`

## 2. Conversation list

- [x] Chat list: avatar, name, last message, time, unread badge — ✅ — row layout follows the official one — — `chats/chat_list.rs`
- [x] Focused and Other tabs (archive), move to Other / Focused — ✅ — unread dot on the inactive tab — — STR_TAB_CONV_FOCUS @13484617; `/api/archivedchat/update` 12077
- [x] Labels: filter dropdown, assign from the row menu, manage (create, rename, delete) — ✅ — `list.labels_title`; colours and emoji come from the server and are shown — — STR_LABEL_MANA_TITLE; `/api/convlabel/update`
- [x] Label colour and emoji editing — ✅ — the manage dialog renames and cycles the colour presets; the emoji from the server is kept, not edited — — Modal MANAGE_LABEL @790951
- [ ] Pin a label as a quick tab above the list — ⛔ — 26.12.10 has only the strings (lang files); no code uses them, so there is no behaviour or storage to follow — — STR_PIN_LABEL, STR_UNPIN_LABEL_CONFIRM
- [x] Pin / unpin conversations (server synced) — ✅ — docs/re/chat-list-actions.md §2 — — STR_PIN_CONVERSATION; `/api/pinconvers/updatev2` 12122
- [x] Pin limit popup ("you can pin at most N") — ✅ — per tab, from the login settings (5 by default); lists the pinned chats with Unpin. A session stored before the limit was kept leaves it to the server until the next login — — Modal POP_PINNED_CONVERSATION (PIN_LIMIT_POPUP is the group pin board's)
- [x] Mute 1 h / 4 h / until 8:00 / until turned on, mirrored on the server, muted badge — ✅ — also in the info panel and tray — — STR_MUTE_*; `/api/social/profile/setmute`
- [x] Mark as read, mark as unread, mark all as read — ✅ — `/api/conv/addUnreadMark` — — STR_MARK_AS_READ, STR_MARK_UNREAD_INTRO
- [x] Hide conversation behind a 4-digit PIN, hidden chats viewer, change PIN — ✅ — — — Modal HIDDEN_CHAT, INPUT_PIN_HIDDEN_CONVS_RES_MNT
- [x] Delete conversation (for me) — ✅ — E2EE conversations are not covered — — STR_CONV_DEL_CONFIRM_L_2; `/api/message/deleteconver` 11778
- [x] Row menu: nickname, add to group, unfriend, leave group, report — ✅ — docs/re/chat-list-actions.md §12-13 — — STR_RENAME_ALIAS__PROFILE; `/api/alias/update`
- [x] Strangers row and stranger banner (block / add friend / delete) — ✅ — banner: add, accept or cancel the request, block, report, delete — — STR_STRANGER_*, STR_BLOCK_STRANGER_BANNER
- [x] "@" mention badge and typing line in the list — ✅ — — — STR_MENTIONED_YOU_IN_GROUP
- [x] My Cloud pinned conversation — ✅ — opens as a chat — — STR_SEND2ME_*
- [x] Outbox for messages written offline — ✅ — kept per account, sent in order, never repeated after a lost answer without asking; the official client keeps failed bubbles only. The match of a lost answer relies on the echo's `cliMsgId` and, for group text, the recent history; unverified live — — `zalor-backend/src/real/outbox`
- [x] Draft preview ("Draft: ...") in the row — ✅ — the draft text replaces the preview, "Draft" replaces the time — — STR_DRAFT_*
- [x] Persist drafts across restarts — ✅ — saved on disk, local only as in the official client (`conversation/composer/persist.rs`, `draft_store.rs`); it syncs none to the server — — STR_DRAFT_*
- [x] Unread-only filter / "unread messages" quick view — ✅ — "Unread" in the Labels dropdown, combines with a label; the open chat stays listed — — STR_UNREAD_LABEL (FilterSrcType.UNREAD)
- [x] Open a conversation in its own window (child window) — 🟡 — desktop: row menu, palette, Ctrl/Cmd+Shift+O; no info panel in it, and dialogs of the app's own (translate, poll, task, pictures) open in the main window, which comes forward for them; its place is not remembered — M — STR_ACTIVE_IN_NEW_WINDOW @16405292
- [ ] Suggested / recent conversations (suggestconvers, recent search list) — 🟡 — recent searches done (section 8); `suggestconvers/list` (the PC's "night chat" suggestions, `getNightChat`) not built: no capture of its answer — S — `/api/suggestconvers/list`; STR_RECENT_SEARCH @13650869
- [ ] Broadcast a message to many people or a label — ⛔ — a zBusiness package feature: off unless the server turns on `broadcast_msg` and `broadcast.isEnable` (off by default), with its recipient and frequency limits; not offered to a plain account — — STR_BROADCAST_*, Modal BROADCAST_COMPSE, `canBroadcast`
- [x] Notification center tab (mentions, reactions) — ✅ — the "Mention" and "Emotion" chips under the focused search box open it (`chats/noti_center.rs`); important / urgent messages are not listed — — STR_EMOTE_NOTIFICATION_TAB @13452179
- [ ] Hide the "muted conversations" banner and other banner toggles — ⛔ — 26.12.10 has only the string (lang files); no code uses it, and zalor shows no such banner — — STR_HIDE_MUTE_BANNER
- [x] Connection banners (offline, reconnecting, cancel sync, client stopped) — ✅ — — — STR_ERR_* banners

Also beyond the PC client, worked out on the device by plain rules (`zalor-model/src/state/catchup/`,
`zalor-ui/src/chats/catch_up/`): the "Catch up" page, open questions in both directions, the
"since you were away" bar, a daily summary notification and chats suggested by own use.

Beyond the PC client, and kept on this device only (nothing is sent to Zalo): filters (unread,
mentions, groups, people, "their message is last", waiting to be sent) combined with labels, own
folders, an archive apart from the "Other" tab, snooze for chats and messages, and "Undo" for
actions on several chats (`chats/chat_list/`, `zalor-model/src/organizer/arrange.rs`). A snooze
is given while zalor runs, else at its next start; on Android not while it is in the background.

## 3. Message types (how they are shown)

- [x] Text with links, emoji, line breaks — ✅ — text selection, link opening, copy — — msgType `webchat`
- [x] Emoji rendering inside messages (Zalo sprite emoji and unicode) — ✅ — `emoji_art`, big emoji for emoji-only messages — — `docs/re/emoji.md`; Modal EMOJI_SETTING @5709820
- [x] Text styles (bold, italic, underline, strike, colour, size, list, indent) — ✅ — `textProperties`; `docs/re/rich-text.md` — — STR_FORMAT_*
- [x] Mentions (@user, @All) — ✅ — highlighted, click opens profile — — STR_MENTION_*
- [x] Quote / reply card — ✅ — click jumps to the original — — msgType `webchat` + `quote`
- [x] "Pick up where you left off" on reopening a chat left far up — ✅ — more than two screens above the newest message: the chat reopens at the bottom with the button for 15 s, the place kept 15 min; off by default in the PC bundle (`conv_nav.enable_jump_last_pos` 0, a server switch) — — STR_LAST_POS_JUMP
- [x] Photos, albums (grouped photos with caption) — ✅ — viewer with zoom and prev/next — — `chat.photo`; STR_ALBUM_MSG_NO_BRACKET
- [x] Doodle — ✅ — shown as a photo — — `chat.doodle`
- [x] GIF messages — ✅ — plays in the bubble at once and forever, over the still frame (`gif_anim`) — — `chat.gif`; docs/re/gif.md
- [x] Video messages, in-app playback (H.264 + AAC, controls bar, full screen, seek, volume) — ✅ — `zalor-video` — — `chat.video.msg`; STR_VIDEO_INLINE_FULLSCREEN @2075410
- [x] Inline video autoplay (muted) in the chat and its sound toggle — 🟡 — Settings, General, off by default: visible videos only, already downloaded, or fetched when at most 5 MiB and the download settings allow videos (off by default), at most two decoders, none on a metered network or battery saver on Linux and Android (not detected elsewhere), none under a dialog or during a call; no sound in the log, a click opens the player — — STR_SETTING_MSG_AUTOPLAY @8642465, STR_SETTING_SOUND_ON
- [x] Voice messages (AAC, M4A, Ogg Opus playback, waveform-less bar) — ✅ — `zalor-audio` — — `chat.voice`
- [ ] AMR voice messages — ⛔ — no permissive pure-Rust AMR decoder; falls back to "open in system player" — — docs/re/message-actions.md §7
- [x] Voice-to-text on a voice message — ✅ — "Aa" button on the voice card, the text under it; `POST /api/aifeatures/voice2text` and the `voice2text`/`convert_finish` control, unverified live; an end-to-end encrypted recording cannot be converted, and there is no onboarding tip or re-upload of an expired recording — — STR_VOICE_TO_TEXT_* @19776153
- [x] Files (icon, name, size, download, open, save as, show in folder, open with) — ✅ — `files/` — — `share.file`
- [x] Folder messages (folder icon, "Folder" label) — ✅ — folder tile, name without `.zip`, "Folder · size"; the download saves the zip, it is not unpacked — — STR_FOLDER_MSG; `fType` 2
- [ ] File status: expired ("no longer available"), "available on device", auto-downloaded, zCloud storage states — 🟡 — "File is expired" / "Voice message expired" without a download button once a download answers 404; "Available on device" on a file saved, opened or fetched ahead, kept across runs; no "Automatically downloading" label; zCloud states are paid-only — S — STR_FILE_STATUS_EXPIRED_*, STR_FILE_DOWNLOAD_SUCCESS_STATUS, STR_TIP_RULE_*
- [x] Expired photo / video placeholder ("content unavailable on this device") — ✅ — once a fetch answers 404/410: "Photo unavailable" / "Video unavailable on device" with the explanation on hover; known only after the first try (`zalor-model/src/state/media/files.rs`) — — STR_IMG_EXPIRED_*, STR_VIDEO_EXPIRED, STR_PHOTO_UNAVAILABLE
- [x] Stickers (static and animated) — ✅ — sprite animation five rounds and again on hover; a click opens the pack; paused with "reduce motion" or the pause button — — `chat.sticker`; docs/re/sticker.md
- [x] "View sticker set" / download a pack from a received sticker (`recommened.stickerset`) — ✅ — a click on a received sticker or a sticker-set card opens the pack dialog — — PC@12416151 (ViewStickerSet), Modal STICKER_SET_PREVIEW
- [x] Link preview card (title, description, thumb, site) — ✅ — `recommened.link` — — `chat.recommended`
- [ ] YouTube / Zing MP3 / SoundCloud inline preview player — ❌ — shown as a plain card that opens the browser; these sites only play in their own web player (an iframe in the PC), and zalor embeds no browser engine — M — STR_SETTING_MSG_YOUTUBE @8642340
- [x] Contact (name card) message — ✅ — add friend / chat buttons — — `recommened.user`; STR_CONTACT_CARD_*
- [x] Location message (map link, static thumb) — ✅ — a card (name, address, coordinates) and a dialog that copies them or, on press, opens a map (geo: on Android, OpenStreetMap or Google Maps elsewhere); no third-party map picture, no distance (zalor never reads the position); live locations as a card, ended in place; a chat's places are listed and searched — — `chat.location.new`, `chat.livelocation`, `chat.msg.update`
- [ ] Bank card message (from the web card) — 🟡 — shown as a card when it arrives as a web card, otherwise as a link — S — STR_BANK_ACCOUNT_*, `chat.webcontent`
- [x] Call lines (missed, declined, outgoing, incoming, group call) — ✅ — merged with the client's own line — — `recommened.calltime/misscall/calling/receivecall/groupcall`
- [x] Poll card, vote and change-vote lines, close line — ✅ — — — `group.poll`
- [x] Group notices (member added, left, renamed, pins, notes, admins, join approval) — ✅ — folded after two in a row — — `msginfo.actionlist`; STR_MSGINFO_*
- [ ] Notices not covered: join-request lines, "block sharing on", community upgrade, translation on/off, E2EE on/off — 🟡 — done: "needs approval" lines after Add members, block-sharing on/off (`update_block_sharing`, unverified live), community upgrade; translation is a paid feature zalor has no switch for, the E2EE upgrade lines are made by the PC from its key exchange; the PC adds no chat line for `join_request` (only its pending list); left: the "Membership approval setting was changed" line, which needs the setting from before the event — S — STR_MSGINFO_GROUP_UPGRADE_COMMUNITY, STR_BSHA_MSGINFO_*, STR_AI_TRANS_MSGINFO_*
- [x] Recalled message line — ✅ — "Message recalled" — — `chat.undo`
- [x] To-do message line — ✅ — a card with the task, its status, due time and assignees; a live line updates the board — — `chat.todo` (actions `todo.create/update/delete/remind/ding`); docs/re/todo.md
- [x] E-card, Official Account templates (list, header, button), zinstant widget cards — ✅ — `template_card`, `widget_card` — — `chat.ecard`, `chat.list.action`, `chat.webcontent(.v2)`
- [x] Birthday e-card with greeting action — ✅ — "Today is X's birthday" card with "Send a birthday sticker", which opens the sticker panel; the PC's suggested birthday stickers and card designs (its EVENT_ECARD modal) come from an unmapped service and are not offered — — STR_ECARD_BIRTHDAY_TODAY; Modal EVENT_ECARD @12652996
- [x] Unsupported message fallback line — ✅ — — — `Unsupported{msg_type}`
- [ ] Forwarded label on forwarded messages — ⛔ — the bundle carries no forwarded flag on received messages — — docs/re/message-types.md
- [ ] Edited label — ⛔ — Zalo PC has no message edit and no flag — — docs/re/message-actions.md §3
- [x] Reactions on messages (palette, counts, who reacted, remove mine) — ✅ — — — STR_REACTION_BT; `/api/message/reaction`
- [x] Seen / received / sending / failed status as in Zalo PC (readers' avatars, +N, 1-1 seen dialog) — ✅ — status on the last item only — — STR_SEEN_NOTE; Modal MSG_INFO @155806
- [x] Disappearing message line (`update_ttl` event line, on/off separator) and the countdown on messages — ✅ — done, see docs/re/vanish.md; the `chat.vanish` tombstone reads "[Message was deleted]" — M — STR_VANISH_MSG, msgType `chat.vanish`
- [x] Urgent and important message markers (`[Important]`, red edge) — ✅ — a red "Urgent" / "Important" label over text and captioned photos, the tag in the chat-list preview and notifications (`specialMsgType`, unverified live); the pinned urgent list (`fetchImportant`) is not built — — STR_MARK_URGENT_MESSAGE @6646427, STR_IMPORTANT_PREFIX; `/api/message/fetchImportant` 12114

## 4. Composer and sending

- [ ] Send text with Enter, Shift+Enter for a newline, IME-safe — 🟡 — Enter is ignored while a preedit is active; the Vietnamese IME matrix (Wayland, X11, Windows, macOS) has not been run — S — STR_COMPOSE_*; docs/architecture.md
- [x] Rich-text formatting bar (bold, italic, underline, strike, size, colour, bullets, numbers, indent, undo/redo, clear) — ✅ — — — STR_FORMAT_*, STR_RTF_*
- [x] Mentions with suggestions (@ and @All) — ✅ — — — STR_SETTING_SUGGEST_MENTION @8673013
- [x] Quick messages (type `/keyword`) — ✅ — create, edit, delete — unverified on the wire — — Modal QM_MANAGER @1284006, QM_MODIFIER, QM_DELETION; `/api/quickmessage/create`
- [x] "@" command shortcuts (`@gif`, `@sticker`) — ✅ — pick from the `@` list at the start of a message; `@guggy` needs the Guggy provider, which zalor lacks; the per-command settings toggle is not there — — STR_CMD_LIST_ZALO_*, STR_SETTING_COMMAND_SUGGESTION @8672495
- [x] Send photos (multi-pick, albums, caption, retake, HD) — ✅ — unverified on the wire — — Modal PHOTO_CONFIGURATION
- [x] Send files (multi, size limit, progress, cancel) — ✅ — unverified on the wire — — Modal EXCEED_SIZE_LIMIT_MODAL_V2
- [x] Send a video as a video message (thumbnail, duration, inline player) — ✅ — a file when it cannot be read; unverified on the wire — — `/api/message/video/file/upload`; `chat.video.msg`
- [x] Send a folder — ✅ — drop it or More > Send folder; zipped, up to 800 MB; end-to-end encrypted chats get the zip encrypted; unverified on the wire — — STR_FSENDING_FOLDER_CHAT_ONE_ONE, STR_FOLDER_MSG
- [x] Paste images and file URIs; drag and drop with a drop zone — ✅ — — — STR_DRAG_FILE_TEXT, STR_DROP_FILE_HERE
- [ ] Drop text or links to send — 🟡 — files only: winit (the zalor fork too) delivers dropped local files only, no dragged text or web URL, so this needs a change in the windowing library first — S — STR_DRAG_TEXT, STR_DRAG_LINK_TEXT
- [x] Paste a copied Excel range as a table image or text (Copy Excel setting) — ✅ — ask / photo / text when the clipboard holds both; the picture is added as a chip and goes with the next send — S — Modal COPY_EXCEL @1473899, STR_SETTING_COPY_EXCEL
- [x] Screenshot (with and without the zalor window), Ctrl+Alt+S — ✅ — Wayland portal supported — — STR_SCREENSHOT_WITH_ZALO @6632202, Modal SCREENCAP @5357389
- [x] Screenshot options (delay, region, annotation, OCR) — ✅ — delay (3 / 5 s), region, pen / box / arrow with undo, "Copy text" (docs/ocr.md) — M — STR_SS_OPTS, STR_SHORTCUT_SCREENSHOT
- [x] Send a name card (contact) — ✅ — unverified on the wire — — STR_FORWARD_NAME_CARD
- [x] Send a bank account — ✅ — bank list, STK add/save — unverified on the wire — — Modal BANK_ACCOUNT_MANAGEMENT @6660643; `/api/transfer/*`
- [x] Bank account management (edit, delete, default account) — ✅ — on the locally saved accounts (zalor writes none to the server); the default one is preselected and cannot be deleted while there are others — — STR_BANK_ACCOUNT_DELETE_CONFIRM
- [x] Stickers and sticker suggestions while typing — ✅ — `conversation/composer/sticker_suggest.rs` — — — STR_SETTINGS_STICKER_SUGGEST @8664169; `/api/message/sticker/suggest/*`
- [x] Emoji picker and emoticon shortcuts (`:)`, `/-heart`) — ✅ — `composer/emoji_picker.rs` — — — STR_EMOTICON_TT; Modal EMOJI_SETTING
- [x] GIF picker (Giphy trending and search) — ✅ — unverified on the wire (docs/re/gif.md); the PC tab uses neither Guggy nor Tenor; favourites and recents kept on this device — — `/api/message/giphy/*`; STR_GIF_RECENT
- [x] Own stickers from a picture — ✅ — zalor's own: made, kept and backed up on this device, sent as a picture (no documented sticker form) — — docs/re/sticker.md
- [ ] AI stickers and personalized sticker pack — 🟡 — the personalized pack list is read and saved by "My stickers"; the AI sticker panel is not built — — `/api/message/sticker/ai/list`; STR_AI_STICKER_PANEL_HEADER
- [ ] Send a location — ⛔ — Zalo PC cannot share a location either: it only receives and forwards `chat.location.new` — — STR_LOCATION_OF; msgType `chat.location.new`
- [x] Send a voice message (record) — ✅ — PC has no recorder, the flow is zalor's own; unverified on the wire — — STR_VOICE_MESSAGE; `/api/message/voice/upload`
- [x] Link preview when sending a URL (`parselink`, preview card with thumbnail) — ✅ — unverified on the wire; end-to-end encrypted chats get the card encrypted (docs/re/e2ee.md §5.6) — — `/api/message/parselink`, `/api/message/link`, `/api/group/sendlink`; STR_LINK_PREVIEW_CONFIG
- [x] Mark as important or urgent when sending (urgent notifies 5 times in 10 minutes) — ✅ — text only (a marked link goes without a card), offered when the server enables `important_msg_config` (from the next sign-in), not in E2EE chats; the mark is not drawn on messages; unverified on the wire — — STR_MARK_IMPORTANT_MESSAGE @6645988, STR_MARK_URGENT_MESSAGE; `metaData.urgency`
- [ ] Send timer / scheduled message — ⛔ — Zalo PC has no scheduled send (no endpoint or string); zalor has its own "Send later" that works only while it runs (`zalor-model/src/chat/writing.rs`) — — (searched: `schedule` in lang and the endpoint table)
- [x] Disappearing messages setting for the conversation (TTL picker) — ✅ — done, endpoints unverified live (docs/re/vanish.md) — M — Modal TTL_PICKER @4961368; `/api/conv/autodelete/updateConvers`
- [ ] Translate while typing (suggestion bar) — ⛔ — needs a paid zCloud plan — — STR_AI_TRANS_SETTINGS_SUGGEST, STR_AI_TRANS_SEND_USE
- [x] Reply bar with cancel — ✅ — — — STR_QUOTE_*
- [x] Reply to a selected part of a message ("quote selected content") — ✅ — select text, right-click, Quote; text messages in unencrypted chats; no floating button or highlight on jump; unverified on the wire — — PC@12409180 (QuoteSelectedContent)
- [x] Double-click a message to reply (setting) — ✅ — on by default as the PC; switch in Settings > General — — STR_DOUBLE_CLICK_REPLY @8641961
- [x] Like button (send a thumbs-up) — ✅ — — — STR_COMPOSE_*
- [x] Typing indicator sent and shown — ✅ — — — `/api/message/typing`
- [x] Failed-send pill with retry — ✅ — — — PC@12409965 (ResendMessage)

## 5. Message actions

- [x] Reply — ✅ — hover button and menu — — PC@12409738
- [x] Forward (multi-target, optional note, E2EE aware) — ✅ — — — PC@12404345; Modal SHARE_MSG_COMPOSE
- [x] Forward multiple selected messages at once — ✅ — Share in selection mode, one `mforward` per message; unverified on the wire — — STR_FORWARD_MSG; `/api/message/mforward`
- [x] Recall (delete for everyone) of own messages — ✅ — menu and selection mode, 24 h window; E2EE chats not handled; unverified on the wire — — PC@12408851 (RECALL_MSG); `/api/message/undo`, `multi_undo`
- [x] Delete for me — ✅ — — — PC@12404163
- [x] Delete several selected messages — ✅ — delete for me, at most 50 — — STR_DELETE_MSG, STR_RECALL_SELECTED_MSG
- [x] Pin / unpin message (group and 1-1), pin banner with list — ✅ — — — PC@12408261; `/api/board/topic/createv2`, `/api/friendboard/create`
- [x] Copy text, copy selected text, copy link, open link — ✅ — — — messages/msg_select.rs
- [x] Copy image to clipboard — ✅ — Copy image in the file menu — — PC@12401661 (CopyMedia)
- [ ] Copy message info / copy zCloud info — ⛔ — debug-style helper — — PC@12400856
- [x] Select several messages: copy text, range select with Shift — ✅ — Share, Copy text, Recall, Delete, Cancel as in the PC bar (which has no star) — — PC@12412404 (SelectMessage)
- [x] Save media / Save as / Show in folder / Open with — ✅ — — — PC@708891 (SaveMedia), PC@12413129
- [x] Star a message and the Starred messages tab — ✅ — local only, as on the PC — — PC@12413278 (StarMessage), STR_STARRED_MESSAGES_TT @13476769
- [x] Report a message — ✅ — menu item on the other person's message in a 1-1 chat, sent through the v2 report form with that message; no photos or several messages attached; unverified on the wire — — `/api/report/abuse-v2`; STR_REPORT_*
- [ ] Translate a message (Zalo AI, with copy / hide translation) — 🟡 — free "Translate" in the message menu with consent per chat, target language and copy; shown in a dialog, not under the bubble; source language guessed from the script; not for encrypted chats; unverified on the wire — M — PC@12414194 (TranslateMessage), STR_AI_TRANS_*
- [x] Create a reminder from a message — ✅ — menu item on text messages; the time is not read out of the text — — PC@12402838 (CreateReminder)
- [x] Create a task (to-do) from a message / assign — ✅ — menu item: the message (or selected text) with the mentioned members as assignees; unverified on the wire — — PC@12400001 (AssignTask)
- [x] View message details (sender, times, delivered / seen list) — ✅ — "View details" in the menu; "received" means members who have not read it — — PC@12415809, Modal MSG_DETAIL @8816518
- [x] Select and copy text from a photo (OCR) — 🟡 — in the viewer, on the device (Tesseract, Apple Vision, Windows OCR); none on Android and the web; search by photo text, off by default (docs/ocr.md) — L — STR_OCR_COPY_SELECTED_CONTENT @5560777
- [x] Reaction menu with all icons and "remove my reactions" — ✅ — — — STR_REACTION_BT
- [ ] Auto-translate whole conversation (language pair, "translate received messages") — ⛔ — needs a paid zCloud plan (the PC refuses without one, error 835) — — STR_AI_TRANS_SETTINGS_TITLE, STR_AI_TRANS_PROMOTE_AUTO_DESC

## 6. Groups and communities

- [x] Create a group (name, photo, pick friends) — ✅ — unverified on the wire — — Modal CREATE_GROUP_COMPOSE; `/api/group/create/v2`
- [x] Create a group by phone numbers or from a list of numbers — ✅ — numbers typed or pasted in the search field; unverified on the wire — — STR_CREATE_GROUP_PLACEHOLDER
- [x] Member list with owner, deputies, search, role badges — ✅ — — — Modal GROUP_PROFILE
- [x] Add members (friends and recent chats) — ✅ — — — Modal ADD_MEMBER_COMPOSE
- [x] Invite a stranger by phone or by sending the group link — ✅ — phone lookup in "Add members"; the invite report offers the link; unverified on the wire — — STR_INVITE_STRANGER
- [x] Invite multiple, invite results summary (already members, limits, blocked) — ✅ — "Add to group" on a profile picks several groups; a report lists each refusal and why; unverified on the wire — — STR_ADD_MEMBER_*; Modal INVITE_MULTI; `/api/group/invite/multi`
- [x] Remove member, block from group, unblock — ✅ — — — STR_BLOCK_GROUP_MEMBER; `/api/group/kickout`
- [x] Add / remove deputy, transfer ownership — ✅ — — — Modal ADD_ADMIN_COMPOSE, CHANGE_OWNER
- [x] Group settings (name, photo, description, the nine "members may" switches, approval, join by link) — ✅ — — — Modal GROUP_PROFILE
- [x] Group invite link: copy, regenerate, turn off, join by link — ✅ — — — `/api/group/link/*`
- [x] Join requests list and approve / reject — ✅ — — — STR_MENU_MEMBERSHIP_APPROVAL; `/api/group/pending-mems/review`
- [x] Leave group (silently), disband — ✅ — — — STR_LEAVE_GROUP_SILENTLY_SWITCH
- [x] Group invitations inbox (accept / decline) — ✅ — — — Modal GROUP_INVITATION_DETAIL; `/api/group/inv-box/*`
- [x] Group preview before joining (`zalo.me/g/...`) — ✅ — — — Modal GROUP_PREVIEW
- [x] Group board: pinned messages, notes, polls, reminders — ✅ — — — `/api/board/*`
- [x] Polls: create (deadline, options, multiple, anonymous, hide results, pin), vote, add option, lock — ✅ — — — Modal GROUP_POLL_CREATE, GROUP_POLL_VOTE
- [x] Reminders: create, edit, delete, repeat, join / decline, responses — ✅ — — — Modal REMINDER_COMPOSE(_V2), REMINDER_DETAIL
- [x] Notes: create, edit, pin as notice — ✅ — — — Modal NOTICE_COMPOSE, VIEW_NOTICE
- [x] Photos/videos, files, links galleries with "View all" and date ranges — ✅ — from loaded messages — — `/api/mediastore/list`
- [x] Share the group invite link into chats — ✅ — from the link dialog, with an optional note — — STR_SHARE_GROUP_LINK
- [x] Copy group (new group with the same members) — ✅ — in the group info panel — — STR_COPY_GROUP
- [x] Galleries: full history, filters by sender and date, delete — ✅ — sender and date filters; grouped by month, jump to a day, Auto/3/4 columns, select several to save, forward or delete for me, and the chat's largest files; "Load older messages" pages the history; "Delete for me" from the item menu. PC builds these lists from its local database, not from `/api/mediastore/list` (not used) — — `/api/mediastore/list`, `remove`; STR_FILTER_MEDIA_TIP
- [x] Gallery of all chats — ✅ — plus for zalor: one section over the history on this device with filters, date scrubber, multi-select, "On this day" and look-alike review — — `zalor-model/src/gallery`, `zalor-ui/src/gallery`
- [x] Media Box folder of official accounts, pin to top, turn off — 🟡 — Official Account chats fold into one "Media Box" line with mark all read, delete all and pin; Settings > General turns it off; the settings are kept on this device only (the official app's server setting is not read) — S — STR_PIN_MEDIA_BOX
- [x] Group calls (voice and video, screen share) — ✅ — unverified live — — Modal GROUP_CALL
- [ ] Group call: add members during the call, member list actions — 🟡 — "Add members" rings more of the group into a running call (12435, unverified); no other member actions (the PC picker is the only one found) — S — STR_TITLE_GROUP_CALL_ADD_MEMBERS
- [x] Highlight messages from owner/admins, admin-only sending, admin-only pins — ✅ — — — STR_MARK_ADMIN_MESSAGE, STR_LOCK_SEND_MESSAGE_MESSAGE_FULL
- [x] Mute participants on entry; "new members can read recent messages" — ✅ — the read-recent switch is in settings; STR_MUTE_PARTICIPANT is a string no PC 26.12.10 code uses, so there is nothing to mirror — — STR_MUTE_PARTICIPANT
- [x] Mutual groups with a person — ✅ — in the profile dialog — — STR_MUTUAL_GROUP
- [ ] Upgrade a group to a community (limits, quotas, KYC verification) — ❌ — — L — Modal COMMUNITY_UPGRADE @722462, COMMUNITY_ACCOUNT_VERIFY; `/api/group/upgrade/community`
- [x] Community: large-member behaviour (member list limits, "can only call owner/admins", mention limits) — ✅ — communities are recognised: no @All for members; with the member list hidden only owner/deputies can be mentioned, listed as senders, and receipts are hidden. group calls ring the whole group: PC 26.12.10 ships "You can only call owner/admins" but no code reads it, so there is nothing to mirror — S — STR_COMMUNITY_GROUP_PRIVACY_* A restricted member can ring the owner and deputies.
- [x] Community analyzer (statistics) — ✅ — owner and deputies, five weekly figures and two charts; unverified on the wire — — STR_COMMUNITY_ANALYZE; `/api/group/analyse`
- [ ] Group chat "waiting room" / lobby for communities — ❌ — — M — STR_COMMUNITY_GROUP_LOBBY_INFO
- [x] Disappearing messages in groups (owner only) — ✅ — done (creator only, as `canSetTTL`) — M — STR_VANISH_ONLY_FOR_OWNER
- [ ] Block sharing (no screenshot, no save, no forward) — 🟡 — honoured, not switched on from zalor: the list is read at sign-in and followed from `update_block_sharing`; Forward, every copy path, saving / opening elsewhere for photos and videos, and Ctrl+C / Ctrl+S in the viewer are closed (files stay downloadable, as the PC says), with a row in the info panel. Screenshots are not blocked; turning it on needs a zBusiness package. Unverified on the wire — M — STR_BLOCK_SHARING_* @263988; `zalor-model/src/chat/vanish.rs`
- [ ] E2EE for groups (upgrade, sender keys) — 🟡 — implemented, unverified; upgrade UI limited — L — Modal E2EE_GROUP_*; docs/re/e2ee.md
- [x] Group size limit and role-gated UI — ✅ — — — `State::may`

## 7. Contacts and friends

- [x] Friends list grouped by letter with search — ✅ — — — STR_CONTACT_TAB_FRIEND_LIST
- [x] Friends list filters and sort (labels, recently updated, A-Z / Z-A, business accounts, groups I own) — ✅ — friends: A-Z / Z-A, label, business; groups: activity, A-Z / Z-A, members, owned — — STR_CONTACT_TAB_FILTER_*
- [x] Friend requests received and sent, accept, decline, undo — ✅ — — — STR_CONTACT_TAB_TITLE_RECEIVED_FRIEND; `/api/friend/*`
- [x] Request badge and "seen" state — ✅ — — — `/api/friend/recommendsv2/read-requests`
- [x] Friend suggestions ("people you may know") and dismiss — ✅ — on the Friend requests page; unverified on the wire — — Modal FRIEND_SUGGESTION @12652763; `/api/friend/recommendsv2/list`, `recommendsv2/remove`
- [x] Find by phone number and send a request with a greeting — ✅ — — — Modal FIND_FRIEND, ADD_FRIEND
- [x] Find by username — ✅ — the find field takes a phone number or a username; unverified on the wire — — `/api/friend/search/by-user-name`; STR_FRIEND_REQ_SRC_USERNAME
- [x] Find by my QR / scan a friend's QR — ✅ — "My QR code" on the find page (PC has no scanner; scanning is the phone's job); unverified on the wire — — STR_PRIVACY_MY_QR @8725792; `/api/friend/mget-qr`; STR_FRIEND_REQ_MSG_SRC_QR_CODE @17608538
- [ ] Find friends nearby / on the same network (LAN radar) — ⛔ — sends the network's hardware addresses; request and answer shapes unknown without a capture — — `/api/lan/*`; STR_FRIEND_REQ_SRC_FRIEND_RADAR
- [ ] Import phonebook contacts — ⛔ — needs the phone's address book — — `/api/social/friend/phonebook`
- [x] Request source line ("from mutual group", "from name card", "from suggestion") — ✅ — shown on received and sent requests; unverified on the wire — — STR_PROFILE_SRC_REQ_*
- [x] Block messages and calls / unblock, block list page — ✅ — — — STR_BLOCK_MSG_CALL; `/api/friend/block`
- [x] "Do not allow this user to view my feed" (diary hide) — ✅ — — — `/api/friend/feed/block`
- [x] Nicknames (alias) — ✅ — — — `/api/alias/*`; STR_ALIAS_HIHT
- [x] Unfriend — ✅ — — — `/api/friend/remove`
- [x] Profile dialog (avatar, name, status, phone, birthday, gender, mutual groups) — ✅ — — — Modal FRIEND_PROFILE
- [x] Birthdays page and "today is X's birthday" — ✅ — PC itself has no list; this is a plus — — STR_ECARD_BIRTHDAY_TODAY
- [ ] Close friends — ⛔ — Zalo PC has the request builders but no screen calls them — — `/api/friend/closefr/update`, `/api/social/friend/getclosedfriends`
- [x] Friend labels — ✅ — the conversation labels, set from the friend row menu (also before there is a chat) and filtered by — — Modal LABEL_INTRO; STR_LABEL_*
- [x] Clean up contacts (remove inactive, duplicate) — ✅ — PC only has a business-account limit popup; zalor's Contacts > Clean up is a local tool: friends sharing a phone number (Zalo cannot merge accounts, so each can be unfriended), friends whose newest message on this device is over 180 days old, vCard export (file or clipboard) and import (notes only, never adds anybody); notes about a person are kept on this device and removed at sign-out; birthday reminders 1, 3 or 7 days ahead and a whole-year view — — Modal CLEANUP_CONTACT @2310437; `zalor-model/src/contacts/{tidy,vcard}.rs`
- [x] Groups and communities list with sort — ✅ — — — STR_MY_GROUP
- [ ] Official Accounts: follow / unfollow, block, OA profile, bot info — 🟡 — block / unblock and the OA profile (description, website, hotline, address, hours), unverified on the wire; PC has no follow request and bot info is not shown — M — STR_BLOCK_OA_TOAST_SUCCESS, STR_PROFILE_OA_*; `/api/social/oa/block`
- [x] Recent updates / online friends strip ("Recent Updates", friends online) — ✅ — above the friends list; unverified on the wire — — STR_CONTACT_SECTION_ONLINE; `/api/social/friend/onlines`
- [x] Last active / online status in the chat header — ✅ — — — STR_LAST_SEEN @11709521
- [x] Friend request limits and error mapping (210, 221, 224, 232) — ✅ — — — STR_FRIEND_REQUEST_FAIL_*

## 8. Search

- [x] Global search (contacts, groups, messages) with highlights and "show all" — ✅ — local, like the PC (its search is a local worker; no server message search) — — Ctrl+F; search-worker
- [x] Search inside a conversation with next/previous and match count — ✅ — covers everything kept on this computer (docs/history.md) — — STR_SEARCH_IN_CONV_PLACEHOLDER @11718163
- [x] Search filters: by sender, date range (in chat and global) and file type (global Files tab) — ✅ — `search/search_filter_ui.rs`, `zalor-model/src/chat/search_filter.rs`; local, like the PC; also kind, unread, and typed `from:` / `in:` / `before:` words; status and label filters are not in the search bar — — STR_SEARCH_IN_CONV_FILTER, STR_FILTER_SEND_DATE; compact-app-pc @9146500, @13728000
- [x] Search files by name across conversations (global search "Files" tab) — ✅ — the per-chat media / files / links view with sender and date filters already exists (storage view) — — STR_SEARCH_RESULTS_TAB_FILE
- [x] Recent searches list — ✅ — conversations opened from the results, listed under the empty search box, removable; kept on this computer (the PC can also sync them with `/api/recentsearch/*`, response shape not captured) — — PC@13650869
- [x] Desktop search integration (KRunner, GNOME) — ✅ — plus for zalor — — `launcher_search.rs`
- [ ] Server-side message search — ⛔ — Zalo PC has none either: it searches its local database; zalor searches its cache and the synced history — — STR_PREVIEW_SYNC_*

## 9. Calls

- [x] 1-1 voice call (relay), mute, hang up, ringing and incoming dialog — ✅ — unverified live — — `/api/voicecall/*`
- [x] 1-1 video call, camera on/off, voice-only answer — ✅ — — — STR_VIDEO_CALL_*
- [x] Screen sharing (1-1 and group) — ✅ — — — `/api/voicecall/requestsharescreen`
- [x] Group voice and video calls, join late, member tiles — ✅ — unverified live — — `/api/voicecall/group/*` Says why a member did not join (codes from Android).
- [x] Call lines in the chat (missed, declined, duration) and call-back — ✅ — — — STR_VIDEO_CALL_CALL_BACK
- [x] Echo cancellation, noise suppression, gain control — ✅ — — — STR_CALL_*
- [x] Call notifications, ring in DND, pause media during calls, MPRIS, sleep inhibit — ✅ — plus for zalor — — docs/settings.md
- [x] Audio and video device pickers (microphone, speaker, camera) — ✅ — Settings > Calls, with the PC's "do not receive calls without a microphone / speaker" boxes; zalor's page also checks microphone, speaker and camera before a call, which the PC page does not sound — — STR_VIDEO_CALL_MICROPHONE, STR_VIDEO_CALL_SPEAKER_HEADER, STR_VIDEO_CALL_CAMERA
- [ ] Hold / resume — 🟡 — Hold button in 1-1 calls (not on a narrow video window); the incoming control's name is assumed and it has never been exercised live — S — `/api/voicecall/holdreq`, `unholdreq`; docs/re/calls.md §10.9
- [ ] Voice call to video upgrade — ❌ — needs a capture of a phone upgrading: the keys of `requestaudio2video` are not in the PC client, which never sends it — S — `/api/voicecall/requestaudio2video`; docs/re/calls.md §9.7
- [x] zalor's own in-call tools — plus — volume per person, mute everyone for me, push to talk, "you are muted" warning, connection advice, notes kept here and shown in the call history, screen share paused over private content, device change without a gap, lighter video on a slow computer; unverified live; no blurred background (needs an on-device segmentation model) — — docs/guide/en/calls.md
- [x] Calls on a weak network and with changing devices — plus — video pauses for the sound, silent group calls end, lost speaker or camera is said, nothing decoded unseen, figures on request; group calls take only the pictures on screen and seat a big group stably with pinning; no raise hand (no Zalo message known); tested on a made-up link only — — docs/live-checks.md, docs/re/calls.md
- Call history page — ⛔ (PC) — Zalo PC 26.12.10 has none (no page, modal or text; `VIDEO_CALL_SUGGEST` is the web app's "download the PC app" prompt): calls appear in their chat. zalor adds its own list (all / missed / one chat, call back) from the loaded chats' call lines — — docs/re/calls.md §11
- [ ] Peer-to-peer media — ⛔ — relay and SFU only; needs ICE-like negotiation not captured — — docs/re/calls.md
- [x] Call error dialogs (no microphone, no speaker, no camera, device in use) — ✅ — a call without a microphone or speaker is not placed; a device that does not open shows a dialog — — STR_CALL_NO_MIC, STR_CALL_NO_SPEAKER, STR_CALL_NO_CAMERA, STR_CALL_CRASH
- [ ] Meetings (Zalo Meeting / Zavi: meeting id, password, list, invitations) — ⛔ — a separate product with its own service — — STR_MEETING_*, STR_ZAVI_*
- [ ] Add members to an ongoing 1-1 call (turns into group) — ❌ — the PC helper asks the window for friends to add, but how the running 1-1 call becomes a group call on the wire (no group id) needs a capture — M — `/api/voicecall/group/adduser`; docs/re/calls.md §11

## 10. My Cloud, files and storage

- [x] My Cloud conversation (send and receive text, files, links) — ✅ — pinned, with its description — — STR_SEND2ME_*
- [x] Cloud storage screen (My Documents view: filter, sort, view as list, delete) — 🟡 — the rail tile opens it: usage tiles per kind, sort, list/grid, select, download, jump, delete; lists only the loaded history (no local zCloud store); Media message tab is paid-only and absent — M — STR_MY_CLOUD_FILTER @16438594, STR_MY_CLOUD_SORT_*, STR_ZCLOUD_TOOL_VIEW_AS_LIST
- [ ] Manage files (all files across chats, recent, folders, search) — ⛔ — dead in the PC bundle: STR_MENU_MANAGE_FILE, STR_FILTER_FILE_TIP, STR_FILE_RECENT exist only in the lang files, no code uses them; the per-chat storage view is the PC's file view — — STR_MENU_MANAGE_FILE
- [ ] zCloud (paid cloud) storage, plan info, offload, grace period — ⛔ — a paid VNG service with its own API — — Modal ZCLOUD_PACKAGE_INFO, ZCLOUD_MEMBERS; STR_ZCLOUD_*
- [x] Data & storage management (usage by conversation, clear chat data, cache, other accounts, move storage location) — 🟡 — Settings > Data & storage: usage in five parts, Refresh, the cache is deleted under Privacy (linked from here, asks first), Review and clean up (filter All / People / Group / Official Account, name search, tick, delete media with messages kept), Remove other accounts' data; a Linux data folder is not moved to another drive (the PC's `STR_MOVE_DRIVE_*` is a Windows drive picker), only the save folder changes; no per-type tabs, hidden (PIN) chats are left out of the list, no disk-full warning — M — `docs/re/storage-management.md`; STR_RESMGMT_* @8711738, Modal RES_MNT_CLEAR_CACHE_MODAL
- [x] Auto-download rules (file types, size under 30 MB, thumbnails) and "save file in folder" — 🟡 — Settings > Data & storage: on by default; a file or voice message that arrives live and is at most 30 MB is fetched ahead (`.zip` never), "Save file in folder" with Change, the "open this file?" question for extensions outside the PC's safe list with "Always open files that have extension" and the list of trusted ones; the thumbnail switch is absent (file cards draw no preview), videos are not prefetched, there is no ask-where-each-time mode (the PC has none) — S — `docs/re/storage-management.md`; STR_FILES_CONF_SEC_AUTO_DOWNLOAD @8642048, STR_SETTINGS_FILE_SAVE @8640507, Modal WHITE_LIST_MODAL @3280711
- [x] Download progress and cancel (media in chat) — ✅ — files, photos, voice and video show real bytes and a percent (a ring over the tile, "Downloading 45% · 1.20 MB / 2.66 MB" on a file card); a downloading file's button cancels it, as does closing or cancelling the video player; "Cancelled" shows until it is started again. No pause: the PC has none for chat files (pause and resume exist only for the zCloud group download) — — STR_DOWNLOADING, STR_MEDIA_DOWNLOADING, STR_CANCELLED, STR_FILE_CANCEL; docs/re/media-viewer-downloads.md
- [x] Image viewer extras: rotate, forward from the viewer, strip of all photos, OCR text — ✅ — rotate left/right, forward, download, the thumbnail strip with hide/show, original size, sender and time, copy photo, view in folder, jump to message, "Copy text" (docs/ocr.md) — S — STR_HIDE_PV_SLIDER, STR_ROTATE_*, STR_OCR; docs/re/media-viewer-downloads.md
- [x] Photo cache, avatar cache, history cache — ✅ — 64 MiB bounded — — docs/re/cache-system.md
- [x] Message history kept on this computer, with size and age limits — ✅ — docs/history.md — — Zalo PC keeps its message database without a limit

## 11. To-do, reminders and notes

- [x] Group reminders and 1-1 reminders, due notification — ✅ — — — Modal REMINDER_COMPOSE
- [x] Agenda of everything with a date, own reminders, lunar calendar, .ics files — ✅ — To-do > Agenda; all worked out and kept on this device (a plus over the PC client). Chat reminders and polls are those zalor has seen; a change made elsewhere while it was closed is learnt at the next look. Without zalor running: Android has inexact system alarms with no text, desktop and web do not remind; no .ics on the web — — docs/guide
- [x] Notes (board notes) — ✅ — — — Modal NOTICE_COMPOSE
- [x] Personal Todo board (create, edit, status, ding, filters, statistics) — 🟡 — rail "To-do" section: tabs, Doing / Completed, filters (also by due date), a month calendar, search, a local reminder for a task due within the hour or overdue by up to a day (from the board as last read on this computer, so opening the board refreshes it; off with "Remind me when due"), accept / complete / reopen / remind / delete / jump, the creator's edit, unverified calls; no advanced search, comment / progress report or detail view (statistics popups are ⛔ below) — M — Modal TODO_EDITOR @330632, TODO_PREVIEW, TODO_MULTI_VIEW @1469730; `/api/board/personal/*`; STR_TODO_* (168 keys)
- [x] Assign a task to a friend or group member (assignee, followers, due date, repeat, reminders) — 🟡 — "Assign task" dialog: chat, text, description, assignees, followers, due date, reminder with no / daily / weekly / monthly repeat (offered when `task_setting.enable_repeat` is 1), unverified calls; also from a text message's menu; no weekday picker (a rule set elsewhere is kept on edit: the PC writes day names in the UI language into the rule, which needs a capture) — S — STR_TODO_*, PC@12400001
- [ ] Task banners in a conversation ("N tasks assigned to you") — ⛔ — PC 26.12.10 has only the STR_TODO_BANNER_* texts, no code draws them — — STR_TODO_BANNER_*
- [x] Todo notifications (due soon, overdue, accepted, reopened) — ✅ — a `chat.todo` line notifies with who did what (assigned, asked for an update, due, repeat reminder, accepted, completed, reopened, deleted, updated). As on the PC the due reminders are the server's lines (STR_TODO_DUE_TASK and STR_TODO_OVERDUE are unused there); no accept / complete buttons on the notification — — `todo/line.rs`
- [ ] Todo onboarding and statistics popups — ⛔ — marketing UI — — STR_TODO_ONBOARDING_*
- [x] Auto-reply messages (busy-time auto replies with schedule) — ✅ — Settings > Notifications > "Auto reply: manage": list, switch, create, edit, delete; message, daily time window, everyone / strangers / friends except / only these (picked from the 1-1 chats); unverified calls, no preset windows or custom-date schedule (the server enforces the rule limits) — — `/api/autoreply/*`; STR_AR_*
- [x] Busy / away / online status and the busy-mode summary — ✅ — online / busy picker in the account dialog (the PC offers only these two); leaving busy shows what arrived per chat (messages, photos, files, mentions) with "Mark as read"; counted since the app started, no "don't show again" — — STR_BUSY_MODE, Modal BUSY_PREVIEW; `/api/social/profile/mode`
- [ ] Reminder from the Tools menu / global reminder list — ⛔ — no list across chats in 26.12.10: the Reminder board is per chat (`board/listReminder` takes a group, `board/oneone/list` a user), which zalor has — — STR_RMD_*, STR_REMINDER_BOARD

## 12. Notifications and desktop integration

- [ ] Global shortcuts (show, mute in a call) — 🟡 — portal on Linux, hot keys on Windows / macOS; off by default; not tried on a real desktop — — global_keys/
- [x] Check for updates — ✅ — zalor's own: GitHub releases, on the button or daily if switched on; installs nothing — — update/
- [x] Desktop notifications (title, avatar, preview, mark as read, inline reply) — ✅ — Linux freedesktop actions; withdrawn when read elsewhere or when the app lock engages — — STR_SETTINGS_NOTICATIONS_SHOW
- [x] Notification sound toggle, DND hours, follow system DND — ✅ — a sound per kind (chime, knock, off) — STR_SETTINGS_NOTICATIONS_SOUND
- [x] Mentions notify in muted groups — ✅ — — — isGroupMentionMeMuted
- [x] Tray icon with unread count, top conversations, DND submenu — ✅ — the count is drawn on the icon (1 to 9, 9+), also on the macOS Dock and in the window title — — tray/
- [x] Close to tray, start minimised, start at login — ✅ — — — STR_SETTINGS_REMINDER
- [ ] Launcher badge, taskbar status — 🟡 — unread badge yes; online/busy dot on the tray icon (off by default), not on the taskbar window icon — S — STR_SETTING_STATUS_TASKBAR_TITLE
- [x] Single instance, `zalo:` and `zalo.me` links, Wayland focus — ✅ — Linux, and the Windows installer for `zalo:` (untried there); not macOS. A phone link is looked up only on the button — startup/launch.rs
- [x] Notification center (all, mentions @You / @All, reactions, important) — 🟡 — Mention and Emotion tabs with read state, jump and delete; no important / urgent messages (field not captured); the PC draws no @You / @All filter either — S — `chats/noti_center.rs`; STR_MENTION_ME_FILTER
- [ ] Notification guide and per-conversation notification previews on Windows / macOS — 🟡 — notification actions work only where the server supports them; the NOTI_GUIDE modal is the browser permission guide of Zalo Web, not needed here — S — Modal NOTI_GUIDE
- [ ] Windows and macOS tray parity (DND, mute-all, top conversations) — 🟡 — added; not compiled or run on either yet (CI builds them) — S — tray/
- [ ] Server maintenance banner and popup — 🟡 — banner before, popup in the last minute, notice while it runs (the PC restarts itself, zalor does not); unverified on the wire — S — STR_BANNER_WARNING_MAINTENANCE_MODE, Modal WARNING_MAINTENANCE_MODE


## 13. Settings, privacy and security

Settings pages in the original: General, Notifications, Privacy, Account and security, Message, Hotkeys,
Export and sync, Data management, Themes. zalor has General, Notifications, Shortcuts, Sync and backup, About.

- [x] Interface language (English, Vietnamese), applies live — ✅ — — — STR_SETTINGS_MENU_LANGUAGE
- [x] Light, dark, system theme — ✅ — follows portal accent — — STR_SETTINGS_THEME
- [x] Pictures from other sites wait for a press — 🟡 — a picture, card or redirect that leads off Zalo shows the host and loads when pressed; "Load pictures from other sites" (Settings, General, off) loads pictures at once; zalor's own rule, the PC has no such setting that we know of
- [ ] Chat background and personalised themes ("Set up theme", avatar as background) — 🟡 — "Use avatar as background" is in Settings > General (light theme, off by default, as the PC); zalor's own colours, gradients, patterns or a picture for all chats or one, and six accent colours (this device only); Zalo's downloadable themes are not done — M — STR_SETTINGS_BACKGROUND @8659385, STR_USER_AVATAR_AS_BACKGROUND, STR_THEME_TRY_NOW
- [x] Zoom — ✅ — — — STR_ZOOM_IN
- [x] Start at login, start minimised, close to tray — ✅ — — — STR_SETTINGS_REMINDER
- [x] Keyboard shortcuts: view list — ✅ — Ctrl+/ — — STR_MENU_HOTKEYS
- [x] Customise shortcuts (screenshot shortcut, conflicts) — ✅ — Settings > Shortcuts: the two screenshot chords, and zalor's own window shortcuts — — Modal SHORTCUT @5711190, STR_SHORTCUT_OTHER_KEY
- [x] Privacy: show "seen" status (`display_seen_status`) — ✅ — Settings > Privacy — — STR_PRIVACY_SHOW_SEEN @8722038; `/api/setting/update` 12033 (unverified)
- [x] Privacy: show online status ("last active") — ✅ — Settings > Privacy — — STR_PRIVACY_SHOW_STATUS @8720267
- [x] Privacy: show birthday (all / day and month / none) — ✅ — Settings > Privacy — — STR_PRIVACY_SHOW_BIRTHDAY @8719757
- [x] Privacy: who can message me (everyone / friends and contacted strangers) and who can call me — ✅ — Settings > Privacy — — STR_PRIVACY_ALLOW_MESSAGE_FROM @8722126, STR_PRIVACY_ALLOW_CALL_FROM
- [x] Privacy: how others find me (phone, QR, group, name card) and friend-request sources — ✅ — Settings > Privacy — — STR_PRIVACY_SEARCH_SOURCE_TITLE @8723611, STR_PRIVACY_ALLOW_FR_REQ_TITLE
- [x] Privacy: "people you may know" suggestions on/off — ✅ — Settings > Privacy — — STR_PRIVACY_RECCOMEND
- [x] Privacy: blocked-messages list and add to block list — ✅ — Settings > Privacy > Block messages; add by a friend's name or by phone number — — STR_PRIVACY_BLOCK_MSG_LIST, Modal ADD_BLOCK_LIST
- [x] Typing indicator toggle, double-click reply switch, mention suggestions, sticker suggestions — ✅ — Settings > General; link previews have no switch (dismissed per message) — — STR_SETTING_TITLE_SHOW_TYPING_TAB_MESSAGE, STR_DOUBLE_CLICK_REPLY, STR_SETTING_SUGGEST_MENTION_TITLE
- [x] "Separate Focused and Other tabs" setting — ✅ — Settings > General, stored on the account (`archived_chat_status`, unverified) — — STR_SETTING_TITLE_ARCHIVED_CHAT @8639700
- [x] Privacy overview, what leaves this device, data on this device by kind — ✅ — Settings > Privacy (zalor's own, not in the PC client); the list of destinations is checked against the code (`settings/outside.rs`) — — —
- [x] App lock / passcode (Zalo Lock, lock screen shortcut) — ✅ — docs/re/app-lock.md — — Modal SET_APP_LOCK @5710762; STR_PASS_CODE_*, STR_SET_SETTINGS_LOCK_*
- [ ] Two-factor authentication on / off (OTP) — ❌ — not done: Zalo PC hides it unless the server config turns it on (`tfa.enable` 0 by default) and the OTP flow needs a live capture — S — STR_2FA @8654554, Modal TWO_FACTOR_AUTHENTICATION_OTP @8647604; `/api/update/setting/2FA`
- [ ] Change or create login password — ❌ — not done: sends the password itself in a signed `/api/update/password` query never seen on the wire; needs a capture before it can be trusted — S — Modal CHANGE_PW @74163; `/api/update/password`
- [x] Edit profile (name, avatar, birthday, gender, bio) — ✅ — name, gender, birthday, avatar with crop; unverified on the wire. PC has no bio or cover edit — — Modal UPDATE_PROFILE @5711366, CHANGE_AVT @5409722; `/api/update/profile`, `/api/profile/upavatar`
- [ ] Status text ("What is on your mind") — ⛔ — Zalo PC has the request builder and the string but no screen for it — — STR_USER_STATUS_HOLDER; `/api/social/profile/status`
- [ ] Health center (CPU/memory, title-bar info) — ⛔ — Zalo PC's own diagnostics — — STR_HEALTH_CENTER_*
- [x] Safe mode / crash guard — ✅ — plus for zalor — — startup/mod.rs
- [x] Keyring status and storage options — ✅ — plus for zalor — — docs/settings.md

## 14. E2EE, sync and backup

- [ ] End-to-end encrypted 1-1 and group chats (text, photos, files, stickers, replies, mentions) — 🟡 — complete in code, shapes from the bundle only; a device is set up from Settings > Privacy or a chat's notice after a confirmation, never tried live — M — STR_E2EE_*; docs/re/e2ee.md
- [ ] E2EE: voice, video, GIFs, cards, links, location, forward — 🟡 — sent and received encrypted, forwarding included; unverified on the wire, new videos, voice messages and cards composed as PC forwards them; bank cards are refused (PC has no encrypted form) — M — docs/re/e2ee.md §5.6
- [x] E2EE "End to end encryption" intro and turning encryption off — 🧪 — the header lock opens the intro; a 550 (the contact's device cannot take encrypted messages) asks once, and accepting sends 580; shapes from the bundle only. The upgrade onboarding (E2EE_ONBOARDING/SETUP) belongs to the non-default rollout and is not built; `STR_TURN_OFF_E2EE_SESSION` is unused in PC — — Modal E2EE_BY_DEFAULT_INTRO, E2EE_DOWNGRADE; `real/e2ee/off.rs`, `zalor-ui/e2ee.rs`
- [x] E2EE file size limit warnings, group-add warnings — 🧪 — adding people to an encrypted group of 10 or more is refused with "Create new group". The size warnings are Zalo Web's (no wasm); PC's limit for encrypted chats is the normal 1 GB, so there is nothing to add — — Modal E2EE_GROUP_ADD_MEM_WARN
- [x] Sync messages from the phone (Sync V2) with progress and cancel — ✅ — — — STR_SETTING_MSG_SYNC; `/api/transfer-sync-v2/request-sync`
- [ ] Sync suggestion banner and "sync automatically" option — 🟡 — the banner ("Sync now", close) shows until this computer has synced for the account, with a "Sync suggestion" switch in Settings > Export & sync. PC's "Auto sync chat history" is not built: it relies on the phone confirming by itself a differently flagged request whose shape needs a capture — S — STR_SETTING_MSG_SYNC_PC_ASK, STR_SETTING_MSG_SYNC_PC_SHOW_BANNER; `zalor-ui/sync_suggest.rs`
- [ ] Import a Zalo PC backup (`ZDB4.0`) — 🟡 — text only; tested on a synthetic file — M — Modal IMPORT @5710288; STR_PROFILE_BACKUP_MESSAGES
- [x] Export and restore zalor's own data — ✅ — `.zalorbak` — — Modal EXPORT; STR_MENU_EXPORT_IMPORT_DATA
- [ ] Back up messages to a password-protected Zalo backup file (PW_BACKUP) — ❌ — — L — Modal PW_BACKUP, BACKUP_MSG_POPUP; STR_BACKUP_*
- [ ] Migrate from version 2.x and move the storage drive — ⛔ — Windows legacy — — STR_MENU_START_MIGRATE, Modal MIGRATE_DRIVE
- [ ] Send log files via chat — ⛔ — — — STR_MENU_SENDLOG

## 15. Profile, status, stories and everything else

- [x] Account dialog (avatar, name, phone, id) — ✅ — edits through "Edit your profile" and the avatar badge — — Modal FRIEND_PROFILE (own)
- [ ] Zalo diary / stories viewing and posting — ⛔ — the PC client has no feed screen either (only block-from-feed); stories live in the phone app — — Modal BLOCK_STORIES, STR_BLOCK_STORIES_POPUP_DES
- [ ] Zalo AI assistant (Kiki, AI summary) — ⛔ — external service and plan-gated — — STR_TAB_KIKI_ASSISTANT, STR_KIKI_*
- [ ] zBusiness tools: product catalog, business profile, quick pay — 🟡 — niche, business accounts only; own catalogs and products can be created, edited, moved, copied and deleted (unverified, docs/re/product-catalog.md); no business profile or quick pay — L — STR_BUSINESS_TOOL @13287390, Modal CREATE_CATALOG_POPUP, CATALOG_LIST; `/api/prodcatalog/*`
- [ ] Zalo Shop, Zing MP3 tabs — ⛔ — embedded web apps — — STR_TAB_ZALOSHOP, STR_TAB_ZMP3
- [x] Tools menu (Quick messages, auto reply, catalog, labels) — 🟡 — quick messages, labels and auto reply (unverified on the wire); catalogs are under the own profile — S — STR_MENU_TOOLS; rail.tools
- [x] Help / About Zalo / hotkey list — ✅ — About zalor (version), the Shortcuts page and Ctrl+/; PC's feedback and send-log entries go to Zalo's own support, not for a third-party client — S — STR_MENU_ABOUT_ZALO, STR_MENU_HELP
- [ ] Welcome and feature onboarding (B2S tour, send-a-photo guide) — 🟡 — welcome screen only — S — STR_ONBOARD_B2S_*, STR_ONBOARDING_*
- [x] Web build with the fake backend — ✅ — plus for zalor — — docs/web.md
- [x] CLI (`zalor`): login, chats, history, sync, send, tail, backup decrypt — ✅ — plus for zalor — — `apps/zalor-cli`

## Open work that is not a feature

- Live checks with a throwaway account: [live-checks.md](live-checks.md), the command line tool
  included, a 1-1 call and a group call among them. No group call has been placed live; joining
  one later (`12043 group/join`) and screen sharing on the wire are inferred (docs/re/calls.md).
- Trusted-device login needs an account whose server turns `qr_format_trust_device` on; then
  the Sync V2 live matrix S1-S5 (docs/re/sync-v2-flow.md).
- Captures of 1-1 send, receipts, reactions, recall, image and file upload and calls, to move
  them out of "unverified" (docs/re/api-verification.md).
- The Vietnamese input matrix (docs/architecture.md, "Vietnamese input").
- Packaging: a Windows MSI in the releases, and a signed apt/rpm repository (docs/packaging.md).
- Dependency advisories ignored in `deny.toml` that need real fixes: `chrono` (move to jiff or
  time) and `curve25519-dalek` 4 (move `zalo-sync` to curve25519-dalek 5 and x25519-dalek 3).
