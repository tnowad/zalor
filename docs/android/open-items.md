# Zalo Android gap list: open items

Android 26.12.01 compared with zalor, static reading only. This is the open part of the former
`docs/android/{chat,cloud,extras,groups,social}.md`; finished items were removed (they are in git
history). Call gaps are in [calls.md](calls.md), request shapes in
[../re/android-endpoints.md](../re/android-endpoints.md).

## Left over from finished items

- Share a sticker pack to a friend (message shape now in android-endpoints.md).
- OA buttons: `action.query.hide`, popups and zinstant actions do nothing.
- QR scanning: chat pictures, picture files and the screen; no webcam or Android camera.
- Quick-reply chips: the `quickReply` field's shape on the web session is not verified live.
- "Read aloud": no voice on web or Android.
- "To calendar": no Android calendar intent.

## Chat: messaging, composer, stickers, media viewer

Baseline: zalor `/home/coder/zalor-wt/winfix` (origin/main), static reading only. "key:X" = string `str_X` or `X` in
`jadx/resources/res/values-en/strings.xml`; "layout:X" = `res/layout/X.xml`. Most Android send paths and endpoints are
obfuscated or socket-based and were NOT traced: an item with only key/layout evidence needs wire RE before building,
and may be server-gated or legacy (noted where suspected).
Android build note: zalor's file dialogs (rfd), screen capture (xcap/portal), camera (nokhwa) and audio layers need
Android equivalents before the items below can be built there.

### 1. Composer and sending
- [ ] Beautify and photo effects/filters on faces — ❌ — Android camera/editor effects; desktop only for still-photo filters — L — adapted — key:editor_overflow_beautify, editor_overflow_filter, effect_turn_on_guide_msg. Note: still-photo colour filters are in the photo editor; face beautify left out (needs a face model)
- [ ] Take a photo or video from the composer and send it — ❌ — zalor uses the camera only in calls; reuse the capture layer on desktop; Android CAMERA, RECORD_AUDIO — M — adapted — layout:camera_main_view, video_mode_picker_item; permission CAMERA. Note: left: needs a camera capture UI
- [ ] Video editing before sending (trim/cut, mute, compress when too big) — 🟡 — "Edit and send" opens an H.264 MP4/MOV with a range bar (trim without re-encoding, the start on a key frame) and a cover picture; no mute or compression, over 300 MB it goes as a plain file; Android MediaCodec — L — yes — layout:camera_video_crop_layout; key:editor_video_mute, video_big_size_confirm_dialog_msg; lib `libzvideotranscode`. Note: left: mute and compression need a transcoder
- [ ] Round/instant video message (hold to record, hands-free) — ❌ — no send and no display (falls to Unsupported) — L — adapted (webcam) — msgType `chat.video.memo` (type 28, `jog`/`sc`); key:video_memo_release_to_send, hold_to_record_video. Note: receiving done (played as a video when it names a file, else a named line; content keys not traced); sending not built (the desktop client never sends it)
- [ ] Capture effects: speed, loop, reverse, text/colour status-style cards — ❌ — camera-mode fun effects — L — android-only — key:camera_mode_speed, camera_mode_looping, camera_mode_reverse; layout:camera_video_speed_layout
- [ ] Voice typing (dictation: speak, send as text) — ❌ — server speech-to-text; endpoint not traced (possibly the voice2text family) — M — yes — key:record_dictation, max_recording_voice_to_text_description_dialog, setting_consent_voice; RECORD_AUDIO. Note: left: endpoint not traced
- [ ] Send current location / pick a place — ❌ — zalor only receives: cards, a place dialog (copy, open a map on press), a list of a chat's places. Design for sending the current position: docs/android/send-location.md; desktop would be a map picker (mock-location/ban risk, see flags); Android ACCESS_FINE_LOCATION — M — adapted — key:location_current_location, location_dialog_title, share_location_nearby_places; msgType `chat.location.new`. Note: left: needs user decision (location spoofing risk)
- [ ] Live location (share for N minutes, map of who is sharing, stop, invite others) — ❌ — not sent; a received one is a card (who shares, the reported position, "open it on your phone"), ended in place by `live.location.end`; later positions and the end time are not documented (docs/android/send-location.md), sharing needs GPS; Android ACCESS_FINE/BACKGROUND_LOCATION, foreground service type location — L — android-only (viewing: yes) — msgType `chat.livelocation` (type 32); key:live_location_*; `location.LiveLocationServiceKt`. Note: receiving done as far as the notes go (unverified live); sharing is android-only
- [ ] Suggest newly taken photos to send — ❌ — bar offering recent gallery photos; Android READ_MEDIA_IMAGES — S — android-only — key:setting_suggest_new_photo_title; layout:multi_photo_suggest_layout. Note: left: android-only
- [ ] Receive shares from other apps (Share sheet into a chat) — ❌ — zalor has Linux "Open with/Send to" only; Android ACTION_SEND/SEND_MULTIPLE intent filters — S — android-only (desktop done) — manifest `ui.TempShareViaActivity`. Note: left: desktop already done, the rest is android-only
- [ ] "Say hi" / wave sticker suggestions in an empty or new chat — ❌ — tap-to-send greeting stickers — S — yes — key:wave_to_hello, suggest_context_hint_text; layout:say_hi_box_sticker_item. Note: left: the greeting stickers' source was not traced

### 2. Message actions and conversation view
- [ ] Per-conversation chat theme / background, shared with the other side — 🟡 — zalor has a local background per chat or for all (colours, gradients, patterns, own picture); an incoming change reads as a system line; nothing is shared with the other side — M — yes — msgType `chat.sync.theme` (type 29, `ih4`: id, backgroundUrl, actionBarColor); key:chat_theme_changed_by_friend, optionM_bg; layout:sticky_chat_themes_content. Note: sharing left, needs user decision (desktop never sends this type and no call is documented)
- [ ] Quick personal "remind me about this message" (1 h, later today, tomorrow) — 🟡 — zalor makes a shared reminder through the full dialog only — S — yes — key:remind_chat_msg_item_*; layout:remind_chat_message_view. Note: left: Android's personal reminder was not traced, and zalor's reminder is shared with the chat, so a one-click preset would notify the other side
- [ ] Unsafe-link warning on messages and before opening/sharing — ❌ — links open directly; data source of the verdict not traced — M — yes — key:unsafe_link_warning, unsafe_link_warning_bubble, unsafe_link_share_subtitle_dialog. Note: left: verdict source not traced
- [ ] Inline video autoplay (muted) with Always/Wi-Fi/Off — 🟡 — on/off setting, off by default; metered networks and battery saver are detected on Linux and Android — M — yes — key:setting_video_auto_play, setting_video_mode_auto_play_*; layout:chat_row_video_inline. Note: left: a Wi-Fi-only choice, detection on the other desktops
- [ ] View-once / self-destructing "secret" photo or message (open once, replay once, screenshot notice) — ❌ — zalor has conversation TTL only; strings look LEGACY, confirm live before building — L — adapted (screenshot detection android-only) — key:snap_*, secrete_dialog_title, secrete_3_secs. Note: left: needs confirmation on a live account first
- [x] Chat bubbles — ✅ Android 11 Bubbles API from a chat's notification (not with app lock); no SYSTEM_ALERT_WINDOW head, no desktop pop-out — `ZaloBubbleActivity`

### 3. Message types not shown
- [ ] Payment / bank-bill card parsed from messages (with Pay button) — ❌ — MONEY — M — adapted — key:bill_card_preview_text, bill_pay, setting_privacy_parse_invoice_card. Note: left: needs user decision (money)
- [ ] Save a received bank account for quick sending; show QR card when sending one — ❌ — zalor saves only accounts typed by the user — S — yes — MONEY; key:bankcard_save_suggest_*, setting_opt_in_out_bank_card_csc. Note: left: needs user decision (money)
- [ ] Message-update packet (`chat.msg.update`) — ❌ — ignored/Unsupported; meaning NOT traced (could change shown content) — S (after RE) — yes — msgType type 44, `jog`. Note: left: meaning not traced, guessing could change shown content
- [ ] Game invitation / mini-game cards (incl. "Draw something") — ⛔ — embedded Cocos2d/mini-app runtime; a fallback card would be S — L — no — key:msg_recommend_game_set, chat_minigame_title; `recommened.game`, `Cocos2dxAnimationActivity`. Note: left: not feasible

### 4. Stickers, emoji, GIF
- [ ] Voice stickers (sticker with sound) — ❌ — — M — yes — key:tab_sticker_voice; layout:stickervoice_preview_dialog; `/api/emoticon/voice`. Note: left: the `/api/emoticon/voice` wire shape was not traced
- [ ] AI sticker generation / personalised pack — ❌ — server AI, may be gated or paid — L — yes — key:create_ai_sticker_button_txt; layout:layout_create_ai_sticker_row_item. Note: left: server AI, may be paid
- [ ] Live/animated emoji picker and "live emoji" setting — ❌ — full-screen or animated emoji effects; assets/protocol not traced — M — yes — key:live_emoji_title, live_emoji_setting; layout:live_emoji_picker_view; pref in `uuz`. Note: left: assets and protocol not traced

### 5. Media viewer and shared media
- [ ] Text recognition in photos (select, copy, call numbers, open links) — ❌ — Android uses on-device ML Kit; desktop needs an OCR engine — L — yes — key:ocr_button_tooltip_desc; play-services-mlkit-text-recognition. Note: left: needs an OCR engine. The desktop has one now (docs/ocr.md says why ML Kit was not taken and what would be needed).
- [x] Minimisable / picture-in-picture video player — ✅ — the player goes to a draggable corner of the window (button or P) with play, restore and close; inside the window only; playback speed 0.5x to 2x (the pitch follows) — M — adapted — layout:draggable_video_view, minimizable_video_player_view
- [x] Shared media: jump to a specific date, layouts (3/4 columns, by month, highlighted) — ✅ — by month, jump to a day, Auto/3/4 columns, multi-select and largest files, over the loaded history; no highlight layout — M — yes — key:media_store_media_setting_title_jump_to_day, media_store_media_setting_title_photo_layout
- [ ] Collections / albums (group or My Documents: create, add messages/media/links, rename, delete) — ❌ — server feature, endpoints not traced; some limits may need zCloud — L — yes — key:album_create_new_new, btn_add_item_to_collection, my_docs_empty_collection_desc. Note: left: endpoints not traced
- [ ] AI photo categorisation and search by content/text — ❌ — on-device/zCloud AI (cloud part ⛔ paid; may overlap search audit) — L — adapted — key:ai_finding_and_category_with_ai; `/zcloud-ai*`, `/albums/v1/*`. Note: left: paid cloud or an on-device model
- [ ] Group "memories" (weekly old photos, share back to group) — ❌ — low value — M — yes — key:media_store_memory_*. Note: left: low value; the server source of the memories was not traced
- [ ] Recently viewed photos / "by sender" collection pages — 🟡 — sender filter exists, no recently-viewed list — S — yes — key:media_store_collection_recently_viewed_title. Note: left: low value on desktop; needs a new stored list and page
- [x] Document scanner (capture, align corners, send) — 🟡 — see "Document scanner" under section 2 of the second list — M — adapted — key:video_mode_picker_document, scan_document_guideline

### 6. Excluded as ⛔
- [ ] Send original-quality photos — ⛔ — paid zCloud upgrade (backend pass-through exists in `real/attach/photo.rs`); receiving works — S — yes — key:toast_msg_click_original_option. Note: left: paid upgrade
- [ ] Money transfer, ZaloPay, red envelopes, split bill — ⛔ — third-party payment service; MONEY — L — no — key:transfer_money, send_money, split_money, zalopay, cta_popup_split_bill_deny_transfer. Note: left: needs user decision (money)
- [ ] Auto-translate conversation / translate while typing — ⛔ — paid zCloud (same as PC) — L — yes — key:auto_translate_*. Note: left: paid

### Flags
- Money: bill card, save bank account/QR card, bank QR detection, transfers/red envelope/split bill.
- Government ID: none in this area as such; the document scanner and OCR could process ID cards if users point them at one (keep processing local).
- Account-ban risk: sending a map-picked or faked location from desktop (Android has a mock-location warning, key:warning_mock_location_detected); sending types the official desktop client never sends (location, live location, video memo, theme) from a "PC" session; sticker-store bulk downloads.

## Cloud: My Documents, files, backup, sync, E2EE, accounts

Static analysis only. zalor = /home/coder/zalor-wt/winfix. Android strings: jadx/resources/res/values-en/strings.xml;
classes under jadx/sources. "free"/"server side" marked [I] where inferred. Nothing tried live.

### Multi-account and logged-in devices

- [x] Remember several accounts and switch quickly — 🧪 — zalor: add, switch, remove; one account connected at a time (docs/accounts.md). Android's limit on their number, password to add and "back up before switching" prompt are not done — L — yes — str_header_switch_account, str_add_account, str_max_switch_account, str_btn_dialog_set_pass_switch_account. FLAG: ban risk (several accounts from one client); not tried against Zalo
- [ ] Logged-in devices list, log out one device, log out all others — ❌ — Android Settings > Account security; zalor has none (parity.md ⛔ only because PC lacks it) — M — adapted (Android uses its binary socket; whether the web/PC session may call these is untested) — str_history_login, str_logout_all_success, ui/zviews/LoginDevicesView; socket cmd 1980 list, 1981 action (defpackage/gfv Z0/m0) — NOT BUILT: Android uses binary socket commands; no web/PC endpoint is known
- [ ] Report a logged-in device while logging it out — ❌ — the device then gets a security question at next login — S — adapted — str_checkbox_report_device, str_content_popup_report_device; cmd 1981 mode arg 1/2. FLAG: security action on the account — NOT BUILT: same socket commands
- [ ] Manage trusted companions as the primary device (authorize, sign device list, remove) — ❌ — zalor implements only the companion side — L — android-only (primary phone role; overlaps login area) — NativeE2ee.NativeAddNewTrustDevice/RemoveTrustDevice, libzproto_trust_ffi, defpackage/fkr. FLAG: getting it wrong can unlink the user's devices — **Left:** android-only (primary phone role).

### My Documents (free part)

- [x] Collections: create, rename, delete, add/remove messages, search inside, listing with size and date — 🟡 — str_my_cloud_onboarding_step2_*, str_my_docs_empty_collection_*, str_chat_context_menu_add_item_to_collection, str_context_menu_item_edit_collection — **Done, local only:** "Add to collection" on a message or a starred one, the Starred tab's folder button, search by text or sender; kept per account on this device, removed at sign-out. **Left:** Android syncs collections as binary frames on its own socket (defpackage/zkh, kh0, ykh) and the PC bundle has no collection endpoint, so they do not match the phone; no sizes.
- [ ] Full server-side My Documents contents (not just loaded history) — 🟡 — zalor builds the list from loaded messages; endpoints are in its table, unwired — M — yes — /api/media/oneone/{list,preview,remove} (12220-12222, endpoints_table.rs); Android local db <uid>/zalo_cloud.db — **Left:** request and answer shapes of /api/media/oneone/* not read this round.
- [ ] Storage quota: usage chart by type, 70%/almost-full/full/over-limit banners, "clean up" view — ❌ — zalor shows per-kind sizes of loaded items only — M — yes (quota API not identified) — str_my_cloud_quota_* — **Left:** no quota call identified.

### Files

- [ ] Separate auto-download rules for Wi-Fi and mobile data — ❌ — Android keeps one rule set per network type; zalor has one global switch — S — android-only (ACCESS_NETWORK_STATE; desktop metered flag optional) — str_setting_auto_download_wifi, _mobile_data — **Left:** android-only.
- [x] Receive files shared from other apps and pick a chat — ✅ Android share sheet and direct share targets — TempShareViaActivity

### Shared media (files of a conversation; may overlap the chat-info auditor)

- [ ] Server-side Shared Media list (all items, not only loaded history) with jump to a date — 🟡 — zalor galleries come from loaded messages — M — yes — str_media_store_media_setting_title_jump_to_day, str_media_store_btn_load_more_from_cloud; /api/mediastore/{list,preview,remove} — **Left:** /api/mediastore/list shape not read; loaded items group by month, jump to a day and filter by sender and date.
- [ ] Group collections: by sender, videos, recently viewed, past group avatars, user albums — ❌ — Android groups shared media into ready-made and user albums; zalor has flat galleries — M — yes — str_media_store_collection_*, str_album_* — **Left:** sender and date filters exist in the chat's media/file/link galleries; user albums and past avatars need server calls not read.
- [ ] Weekly "old photo" memories from chosen groups — ❌ — weekly reminder of random past photos from groups you add; zalor has nothing — M — adapted — str_media_store_memory_* — **Left:** not built this round; would only see loaded history.

### Backup and restore

- [ ] Free cloud text-message backup to Zalo's server and restore on a new device (zCloud basic) — ❌ — would give zalor history without the phone online; zalor has only the unused zcld/bkpc2mb hosts — L — yes [I: that the basic tier is free and usable by a non-phone client is unverified] — str_zcloud_basic_*, str_syncmes_text_message_backup_title; /api/msgbackup, /queue/mb/{verify,submitMediaExtInfo,v1/reset}. FLAG: writes to the account's backup; a bad upload or reset could destroy the phone's backup — **Left:** needs user decision (writes to the server backup).
- [ ] Data access code (6 digits) for that backup: create, change, delete, enter on restore — ❌ — unrecoverable if forgotten — M — yes — str_zcloud_create_six_pin, str_zcloud_setting_access_code_*. FLAG: key material — **Left:** needs user decision (writes to the server backup).
- [x] Automatic backup with schedule and network condition, "last backup" and failure notice — ✅ zalor's own encrypted export on a schedule (docs/settings.md, "Automatic backup"); not Zalo's cloud backup — str_ask_if_wanna_autobackup
- [ ] "Include end-to-end encrypted messages in backup" switch — ❌ — choose whether encrypted messages go into the backup; zalor has no server backup — S — yes — str_setting_backup_e2ee_v2, str_off_setting_backup_e2ee_* — **Left:** there is no server backup; the local archive keeps no per-message encryption flag.
- [ ] Restore a Zalo PC backup onto the phone (PC to phone) — ❌ — Android side lists and restores it; zalor cannot produce one either (parity.md PW_BACKUP) — L — android-only to restore; producing it is desktop — str_backup_pc_*, /api/backuppc2mb; zalor has 12096 /api/message/get_backupmsginfo unused — **Left:** android-only to restore.
- [ ] Photo/video backup to Google Drive — ⛔ — third-party service (Google account) — L — no — str_syncmes_sync_media_title, str_backup_media_* — **Left:** third-party service.
- [ ] zCloud paid plan: cloud media storage, per-conversation/community rules, migration, auto free-up of device storage, AI photo search, family — ⛔ — paid service. FLAG: moves money — L — no — str_zcloud_*, str_cloud_media_*, com/zing/zalo/zalocloud/ — **Left:** needs user decision (paid).

### Phone to PC sync

- [ ] Act as the sync source: get a PC's request, ask the user, encrypt and upload history, report status/errors — ❌ — zalor only requests and downloads — L — android-only (needs zalor-Android to hold the history) — str_sync_mes_pc_request_*, defpackage/z7q, qpn, n8q; POST transfersync.zaloapp.com/api/transfer-sync-v2/{upload,status,error}. FLAG: sends message history off the device — **Left:** android-only.

### E2EE

- [x] Group E2EE beyond plain text: photos, files, stickers, replies, mentions — 🧪 — sent and received encrypted with the sender key, also videos, voice, GIFs, links and contact cards; unverified on the wire (docs/re/e2ee.md §5.6) — L — yes — group_cipher_encrypt in libznetwork.so. FLAG: privacy
- [ ] Turn E2EE on: upgrade a 1-1 or group (owner), with status screen (waiting, upgrading, failed, retry) — 🟡 — zalor follows 581 but never starts an upgrade; only intro and turn-off — L — yes — str_upgrade_e2ee, str_e2ee_state_*, str_contact_admin_to_enable_e2ee; 580/581/582 — **Left:** needs user decision (changes a chat's encryption on the server, not reversible from here); request shapes not fully read.
- [ ] Encrypted group at member limit: join waitlist, approve/decline, "remove encryption to add members" — 🟡 — zalor refuses and offers a new group — M — yes — str_request_pending_e2ee_*; 582 — **Left:** 582 waitlist shapes not read.
- [ ] Ask the sender to resend a message that cannot be decrypted — ❌ — zalor shows a placeholder — M — yes — str_e2ee_decrypted_failed_incognito, str_waiting_e2ee_decrypted_failed; zalo_restorable.db e2ee_sent_messages(retry_key) — **Left:** the retry request shape is not read.
- [ ] Forward attachments between encrypted and normal chats (download, re-upload) — 🟡 — into encrypted chats they are downloaded and encrypted again (unverified); from an encrypted chat to a plain one is refused — M — yes — str_download_file_to_forward_between_e2ee_and_normal_thread_desc — **Left:** needs a user decision (sends what was encrypted in the clear).
- [ ] Voice, GIF, contact card, bank card, video message sent encrypted — 🟡 — all but the bank card are sent encrypted, shapes from the PC bundle, unverified; the bank card is refused — M — yes (needs a capture to confirm). FLAG: bank card carries payment details — **Left:** no encrypted bank-card form is known.
- [ ] Voice-to-text on an encrypted recording after a consent prompt — ❌ — zalor refuses (voice_text.rs) — S — yes — str_voice_e2ee_consent_title/_des. FLAG: privacy, plaintext audio goes to Zalo — **Left:** the upload of the decrypted audio is not read.
- [ ] Message info says whether the message was end-to-end encrypted — ❌ — zalor's details dialog has time and receipts only (messages/msg_dialogs.rs) — S — yes — msg_details_e2ee, msg_details_non_e2ee — **Left:** messages keep no encrypted-or-not flag; the chat's current state would mislabel older ones.

### What Android answers for zalor's docs (from ~/zalo-android/docs/re/e2ee-sync-backup.md)

sync-v2-flow.md
- New: the phone uploads to transfersync.zaloapp.com/api/transfer-sync-v2/{upload,status,error}; multipart device_type="1", syncId, ik, encryptParams (empty), toDevice, idx, isLast, size, batchType, custom_json_znetwork {scopes}; file part about 512 KiB chunks; batchType = idx==0 ? 2 : 1 (§3.2).
- Confirms the 590 request fields; phone links only encrypt functions; Sync2 protobuf names are snake_case, numbers unaffected (§3.1-3.3).
- §7 open questions: none settled. Q2 (cookies/lifetime of msgUrl) only confirms the host; Q1, Q4, Q5, Q7 not traced. Q3: the phone logs priority/batchSize (z7q) but values and config keys were not extracted.

e2ee.md
- Android uses a libsignal-protocol-c fork; attachment cipher confirms GCM "linear" and CTR "&version=2" exactly; local id = Signal registration id (§2).
- Android's wire commands (10100-10218, binary) differ from PC's JSON 540-592; not usable by zalor as they are.
- Still open: HKDF info strings, whether identity trust is always true, mobile device id value.

trusted_device_protocol.md
- Phone is the primary and signs the device list (native zproto_trust_*). LinkingBridge 201-206 and phone-server transport still open (§2.3).

libzproto_backup_wasm.md
- The open third input of the key derivation is a constant embedded in the client (value and derivation in §4.2). Which of nonce/salt/constant is HKDF salt vs input is still not derived.

### Not covered / limits
- No collection or quota endpoints were located, so those sizes are estimates.
- DriveKeyPayload, DataProtectionCode and the /queue/mb request shapes were not examined.
- Nothing found in this area handles government ID. Money: only the zCloud subscription.

### Build status (android/cloud branch)

Open lines without a note were not attempted in this round. Nothing writes to the server backup.

## Extras: OA, links and QR, payments, business, AI, utilities

Zalor = /home/coder/zalor-wt/winfix. Static reading only; nothing run. Wire shapes marked "capture" are not known.
Flags: [MONEY] moves or can move money; [GOV-ID] handles government ID; [BAN] account-risk if automated or imitated.
"String key" = res/values(-en)/strings.xml. defpackage/ = jadx/sources/defpackage/. Android endpoint paths are mostly
assembled at runtime, so most evidence is string keys and action names; OA/catalog paths come from zalor's PC endpoint table.

### 1. Official Accounts (OA)

- [ ] OA chat bottom menu — ❌ — persistent menu in an OA conversation (services, keywords, open mini app); Android draws it with zinstant and/or native items, so it needs a capture and may be only partly doable without the zinstant runtime — L — adapted — `oa_chat_menu_open_mini_app`, `btn_chat_input_zinstant_oa_menu`, `OAMenuItemHelper` in defpackage/rd4.java, `action.oamenu.show` (cz3.java); zalor has no OA menu — **Left:** needs a capture (zinstant).
- [ ] Follow / unfollow an OA — ❌ — from profile, mini profile and card buttons, with confirm; zalor has block/unblock and the OA info only — M — yes — [BAN] do not bulk-follow; `oa_relation_menu_unfollow_*`, `str_mini_profile_oa_unfollow*`; zalor `contacts/profile.rs` (no follow) **Left:** Android follows over its own binary socket (commands 504/505, `defpackage/gfv.java`); the PC bundle has no HTTP call, so the web session cannot.
- [ ] Find OA (global search "OA" tab, by exact @username, recent OA searches) — ❌ — zalor finds people by phone/username only and searches local chats — M — yes — `global_search_tab_oa*`, `global_search_tab_explore_oa_username_*`; zalor `search/search_panel.rs` **Left:** exact @username already works on Contacts > Find (a leading `@` is now accepted); the OA tab (search by name) and its history have no HTTP call.
- [x] Media Box: OA conversations folded into one chat-list folder (mark all read, delete all) — ✅ — `oa_msg_thread_title`, `str_mark_as_read_oa_folder_confirm`, `str_delete_oa_folder_confirm` — **Done:** folder line, mark all read, delete all, pin, off switch in Settings > General; kept on this device only.
- [ ] Rich server-rendered (zinstant) cards — ⛔ embedded runtime — Android renders layout + JavaScript (`libzinstant`); zalor shows fallback text and web-link buttons — L — no — `ci4`, `chat.webcontent`; zalor `docs/re/oa-templates.md` — **Left:** embedded runtime.
- [ ] My OA's share QR ("search this OA" code, save/share) — ❌ — S — yes — `str_qr_oa_qr_hint`, `str_qr_oa_qr_download_subtitle` — **Left:** needs an OA-owner account and its code call, not read.

### 2. Links, deep links, QR scanner

- [ ] Username, OA and catalog links (`zalo.me/<username|oaid>`, `catalog.zalo.me`, `zaloapp.com/qr/...`) — ❌ — Android routes all of them in-app; zalor's parser takes only `g/`, phone and `creategroup` — M — yes — AndroidManifest `IntentHandlerActivity` hosts; `launch.rs` `parse_link` **Left:** username links are done; numeric OA ids, `catalog.zalo.me` and `zaloapp.com/qr` still go to the browser (no HTTP call known that resolves them).
- [ ] Recent scans history — ❌ — S — yes — `str_scan_qr_code_history`, `com/zing/zalo/qrcode/ui/recent` — **Left:** not built: scanned codes can hold secrets (logins, Wi-Fi), so keeping them needs a decision.
- [ ] My QR: save, share into a chat, change (invalidates old), turn off — 🟡 — zalor only shows it on the find page — S/M — yes — `qrcode_change_code_warning`, `str_title_dialog_disable_qrcode`, `str_qr_my_qr_download/share`; zalor `contacts/pages.rs` `my_qr` — **Left:** save and copy work (click the code; paste it into a chat to share); change/turn off have no call read.
- [ ] Approve a Zalo Web/PC login by scanning its QR — ❌ — Android confirms "Log in on device X?"; needs `CAMERA` and the phone-side login calls (capture) — L — android-only — [BAN] account takeover surface; show the device and never auto-approve — `str_loginpc_confirm`, `str_web_login_*` — **Left:** android-only; account takeover surface.
- [x] Share to Zalo from other apps (text, images, video, files) — ✅ on Android with share targets; desktop takes files and links
- [ ] "Login with Zalo" provider for third-party apps (grant / revoke permissions) — ❌ — `zalo://login` and SDK activities — L — android-only — [BAN] issues tokens to other apps; not recommended — `thirdparty.ui.AuthorizationAppActivityAlias`, `com.zing.zalo.intent.action.THIRD_PARTY_APP_AUTHORIZATION` — **Left:** needs user decision (third-party login).
- [ ] Report a fake/bad QR code — ❌ — S — yes (after scanning exists) — `str_title_bottom_sheet_report_qr`, `com/zing/zalo/reportbadqr` — **Left:** report call not read.

### 3. Payments, wallet, identity

- [ ] QR Wallet (keep bank, business and other QR codes; send one to a chat; save from scanner) — ❌ — a local-only version is easy; server sync needs capture — M — yes (local) — [MONEY] payee QR codes; [GOV-ID] can hold the Citizen ID card — `str_tabme_qr_wallet*`, `str_qr_wallet_*`, `com/zing/zalo/qrwallet`, `action.open.qrwallet.attachment` — **Left:** needs user decision (money).
- [ ] Payment card on bill / bank messages (copy account, show QR), with the "show payment card" setting — 🟡 — Android turns bill messages into a card; zalor sends bank cards and shows a received one only as web card or link; no detection, no local VietQR — M — yes — [MONEY] a wrong parse shows a wrong payee — `str_bill_card_preview_text`, `setting_privacy_parse_invoice_card`; zalor parity "Bank card message" — **Left:** needs user decision (money).
- [ ] "Show QR card when sending bank account" option — ❌ — S — yes — [MONEY] — `str_setting_opt_in_out_bank_card_csc`; zalor `real/attach/mod.rs` `SendBankCard` has no switch — **Left:** needs user decision (money).
- [ ] ZaloPay (My ZaloPay, transfer money in chat, bill pay, group collect) — ⛔ third-party wallet with its own SDK/runtime — L — no — [MONEY] [GOV-ID] (KYC) [BAN] — `str_my_zalo_pay`, `str_zalopay`, `transfer_money`, `action.payment.group_members` — **Left:** needs user decision (money).
- [ ] In-app purchases (sticker sets, zStyle, zCloud, business plans) — ⛔ paid, Google Play Billing / VNG — L — no — [MONEY] — `ziap.db`, `action.iap.requestpayment`, BILLING permission — **Left:** needs user decision (money).
- [ ] Citizen ID card NFC read (chip) — ❌ — needs `NFC` — L — android-only — [GOV-ID] [BAN]; recommend not building — `com/zing/zalo/nfc` (BAC/PACE), `nfc_bts_status_message_*`, `action.scan.nfc` — **Left:** needs user decision (government ID).
- [ ] Account verification (eKYC) prompts and flow — ❌ — some actions (communities, video posting) require it; the flow itself is a web/zinstant service; showing "verify on the official app" is the safe part — L (prompt only: S) — android-only — [GOV-ID] [BAN] — `popup_request_kyc_social_*`, `str_title_dialog_ekyc_*`, `/api/social/profile/verification/status` — **Left:** needs user decision (government ID).

### 4. Business tools (zBusiness)

- [x] Product catalogs: create, edit, rename, delete catalogs and products (photos, price, description), move, duplicate, multi-select — 🟡 — `product_catalog_*`, `/api/prodcatalog/*` **Done:** all of it (own profile > Product catalogs), unverified on the wire (docs/re/product-catalog.md); one photo per product as on the PC; move and duplicate are done with create and delete calls. **Left:** switching the catalog feature on (`catalog/register`).
- [ ] Send a catalog or products into a chat; share/copy product links — ❌ — M — yes — `product_catalog_send_*`, `str_gridmenu_product_catalog` — **Left:** the send message shape is not read.
- [ ] View another account's catalog from its profile or a received product card — ❌ — M — yes — `catalog.zalo.me`, `product_catalog_bottom_sheet_*` **Left:** `catalog/list` and `product/list` take no owner id in the PC bundle; `catalog.zalo.me` links open in the browser.
- [ ] Business profile: create/edit category, address, website, description; view others' — ❌ — M — yes — `str_title_info_business_account`, `str_btn_create_business_account`, `com/zing/zalo/business_account` — **Left:** calls and shapes not read.
- [ ] zBusiness hub page (tools with used/allowed counts, personal share link) — 🟡 — zalor has quick messages, auto reply and labels in separate places; no hub or personal link — S — yes — `business_tools_*`, `str_tabme_business_tools` — **Left:** the counts and personal link calls are not read.
- [ ] Attach a picture to a quick message — 🟡 — zalor keeps existing media but cannot add it — S/M — yes — `str_qm_gallery_subtitle`; `crates/zalor-model/src/message/compose.rs` `QuickMessage.media` — **Left:** media upload call for quick messages not read.
- [ ] Business account badge and plan info (plan, start/expiry) — ❌ — display only; buying is paid — S — yes — `business_account_label_*`, `business_account_info_view_*` — **Left:** plan fields not read.

### 5. AI features

- [ ] Voice typing (dictation) in the composer, with "composing via dictation" for the other side — ❌ — record, transcribe, edit, send as text; Zalo AI server (capture) or a local model; needs a microphone only — M — yes — `str_record_dictation*`, `typing_dictation`; zalor has voice-message-to-text only (`api/voice_text.rs`) **Left:** needs user decision / no endpoint: Android dictation has no path on the web session (PC has only `voice2text` for a received message's URL).
- [ ] AI photo categorisation and search by content — ❌ — on-device models over saved photos — L — adapted — `str_ai_*photo*`, `ai_search_media.db`, `com/zing/zalo/aisearch` — **Left:** on-device models, too large.
- [ ] AI birthday card / wishes — ⛔ Zalo AI service, rendered with the runtime — M — no — `str_birthday_hub_friend_birthday_send_card_button` — **Left:** Zalo AI service.
- [ ] AI consent settings ("Improve Zalo AI", dictation) — ❌ — only needed if the features above are built — S — yes — `str_title_setting_consent`, `str_setting_consent_voice` — **Left:** no AI feature that needs it was built.

### 6. Discover tab, mini apps, games

- [ ] Discover tab (hub for video, mini apps, games, shops, stickers) — ⛔ embedded runtime for most entries — a tab of plain browser links is the only cheap version — S (links) — adapted — `label_tab_discovery`, `str_connect`, `ui/maintab/more` — **Left:** embedded runtime.
- [ ] Mini Apps: open, search, recent, favorites, permissions, share, QR, shortcut — ⛔ embedded web/mini-app runtime; opening `zalo.me/s/...` in the browser is what zalor already does for a link — L — no — phone number / location grants are [BAN]/privacy — `str_mini_app_*`, `global_search_tab_mini_app*`, `ui.WebViewMPActivity` — **Left:** embedded runtime.
- [ ] Zalo Video / channels (feed, live, upload, comments, follow) — ⛔ separate service with its own runtime (social auditor may also list it) — L — no — `zch_*`, `ui.ZVideoActivity` — **Left:** see Social, Video channel, below.
- [ ] Game center and "Draw something" chat game — ⛔ third-party games / Cocos2d runtime — L — no — `game_center_*`, `str_gridmenu_game`, `libcocos2dcpp` — **Left:** third-party games runtime.
- [ ] People nearby, friend radar, nearby groups, swipe discovery / secret like — ❌ — needs location/Wi-Fi/Bluetooth (`ACCESS_FINE_LOCATION`); several strings may be retired features (verify live; social auditor may own this) — L — android-only — [BAN] location spoofing / automation — `str_radar_*`, `str_people_discovery_*`, `str_zinder_*`, `str_group_nearby_*` — **Left:** android-only; location.

### 7. Calendar and birthdays

- [ ] Zalo Calendar: all reminders and events across chats in one month/day view, create reminder or anniversary — ❌ — zalor has per-chat reminder boards only — M/L (cross-chat list needs capture) — yes — `str_calendar_titlebar`, `str_calendar_create_new_*`, `zalo_calendar` DB — **Left:** no cross-chat reminder call read; one request per chat would be bulk traffic.
- [ ] Lunar dates and yearly lunar anniversaries — ❌ — computable locally — S/M — yes — `str_lunar_day`, `str_format_date_string_lunar_*` — **Left:** there is no calendar to show them in, and yearly lunar repeats are a server rule not read.
- [ ] OA and community event lists (follow holidays/leagues into personal or group calendar) — ❌ — L — adapted — `str_oa_event_*`, `str_add_oa_event`, `str_community_calendar` — **Left:** calls not read.
- [ ] Calendar reminder row pinned in the chat list, hide/mute it — ❌ — S after the calendar — yes — `str_instruction_calendar_hide_thread_*` — **Left:** depends on the calendar.

### 8. Music

- [ ] Zing MP3 ringtones and ringback tones (search, set) — ⛔ third-party paid service (calls auditor may also list it) — M — no — `str_call_ringtone_*`, `str_call_rbt_*` — **Left:** third-party paid service.
- [ ] Music on profile, posts and stories; play on Zing MP3; autoplay setting — ⛔ third-party service (social auditor may own the feed side) — M — no — `str_music_*`, `str_profile_music_*` — **Left:** third-party service.

### 9. Other utilities

- [x] Document scanner (crop to four corners, send as a flat page) — 🟡 — from a file, a chat picture or (desktop builds with the camera) a webcam: corners found automatically and draggable, colour/grey/black and white, several pages, pictures or one PDF; no camera capture on Android yet — M — adapted — `str_scan_document_guideline`, `str_document_scanner_invalid_bound`

### 10. Android integration (for the planned Android build; other auditors may overlap)

- [ ] Push delivery while the app is closed — ❌ — FCM is third party and tied to the official app's sender id, so zalor would need a foreground service or its own relay; `POST_NOTIFICATIONS`, `FOREGROUND_SERVICE_DATA_SYNC` — L — android-only — [BAN] registering as the official push client — `service.ZaloFirebaseMessagingService`, `ZaloKeepAliveService` — **Left:** needs user decision (push registration).
- [ ] Home-screen shortcuts to a call, QR scanner, calendar — 🟡 chat, new message and new group shortcuts are there on Android
- [x] Chat bubbles — ✅ Android 11 Bubbles API from a chat's notification (not with app lock); no SYSTEM_ALERT_WINDOW head, no desktop pop-out — `ZaloBubbleActivity`
- [ ] App links for zalo.me / zaloapp.com and `tel:` call handling — ❌ — intent filters; unofficial apps cannot verify the domains, so the user must enable them — S — android-only — AndroidManifest `IntentHandlerActivity`, `CallIntentHandlerActivityAlias` — **Left:** android-only; for the Android build.
- [ ] Android account and contact sync ("Call via Zalo" in the system Contacts app) — ❌ — `READ/WRITE_CONTACTS`, `MANAGE_ACCOUNTS`, sync adapter — M — android-only — `service.AuthenticationService`, `service.SyncService` — **Left:** android-only; for the Android build.

## Groups: chat list, search, groups, communities, tools

Compared with `/home/coder/zalor-wt/winfix`. Strings are keys of `res/values-en/strings.xml`. Static analysis only: REST paths are mostly
obfuscated on Android, so evidence is a string key. Any item that needs a new request also needs its wire shape captured first
(endpoint names marked "zalor table" are in `crates/zalo-client/src/endpoints_table.rs`). Sizes assume the shape can be recovered.
Flags: [MONEY], [ID] government ID, [BAN] account risk.

### 1. Chat list

- [ ] Hidden chats: forgot PIN / delete PIN (removes all hidden chats) — ❌ — `chats/hidden_chats.rs` offers open, unhide, change PIN only — S — yes — `str_forgot_pin_hidden`, `str_title_delete_pin_hidden_chat` — left: needs user decision: it deletes every hidden conversation's history on the account (`hiddenconvers/reset`, response shape not read)
- [ ] "Recording" and "on computer" indicators — 🟡 — zalor shows typing only (`conversation/presence.rs` has no recording state) — S — yes — `str_typing_voice_1_friend`, `str_typing_text_1_friend_on_PC` — left: "on computer" is done (✅, the typing line says it); Zalo PC's realtime protocol has no "recording" activity, so none to show or send
- [ ] Upcoming reminder strip on top of the Messages list — ❌ — today's events and reminders from all chats, hideable — M — yes — `str_action_mute_calendar_thread`, `str_instruction_calendar_hide_thread_title` — left: not reached; needs a reminder list per conversation at sign-in (`board/listReminder` is per group), many requests
- [x] Media Box folder for Official Account chats (mark read, delete all) — ✅ — `str_delete_oa_folder_confirm`, layout `item_channel_media_box` — **Done:** see "Official Accounts" above.
- [ ] Business Box folder — ❌ — separate folder for business chats — S — yes — `biz_box_thread_title`, `str_delete_biz_box_folder_confirm` — left: zalor does not know which chats are business accounts
- [ ] Separate text size for the chat list and for messages — 🟡 — zalor has whole-app zoom only — S — yes — `str_setting_font_section_title_message` — left: not reached; rows and message layout use fixed sizes
- [x] Conversation shortcut on the home screen / launcher — ✅ Android dynamic shortcuts (pinnable); desktop has tray top chats
- [x] Chat bubbles — ✅ Android 11 Bubbles API from a chat's notification (not with app lock); no SYSTEM_ALERT_WINDOW head, no desktop pop-out — `ZaloBubbleActivity`

### 2. Search

- [ ] Quick access items and "most accessed" before typing — ❌ — user-pinned friends, groups, OAs, utilities — M — yes — `str_search_global_pre_state_quick_access`, `str_search_global_section_top_most_results` — left: pinned friends and groups are the quick contacts strip (✅); OAs, utilities and "most accessed" not reached
- [ ] Find Official Accounts by name / @username — ❌ — discover OAs not yet chatted with — M — yes — `global_search_tab_explore_oa_username_section_title`, `str_search_global_section_discover_oa` — left: needs a server search whose wire shape is not read
- [ ] Phonebook names in search results — ❌ — `READ_CONTACTS` — M — android-only — `str_search_result_from_phonebook`
- [ ] Explore tab / Mini Apps search — ⛔ — embedded web/mini-app runtime — L — no — `global_search_tab_mini_app`

### 3. Groups: joining, members, administration

- [ ] Membership question: admin sets it, joiners answer it — ❌ — the answer shows in the approval list; zalor approves/rejects without it — M — yes — `str_join_pending_question_title`, `str_msg_mem_join_group`; `joinQuestion` in `bn2.java`, `j6c.java`; layout `group_members_approval_join_question` — left: the PC bundle has no join question and the Android request that sets or answers it is not readable (only the `joinQuestion` field of group info is); needs a wire capture
- [ ] Cancel my pending join request — ❌ — S — yes — `str_cancel_request_group_title` — left: no such request in the PC bundle; the Android one is not readable (needs a capture)
- [ ] "Block from being added to this group again" when leaving — ❌ — zalor's leave has the silent switch only — S — yes — `str_leave_group_prevent_add_setting_title`, `str_checkbox_dont_add_group_again_v2` — left: PC's `group/leave` sends only `grids, imei, silent, language`; the Android request is not readable (needs a capture)
- [ ] Undo "add members" within a time window — ❌ — S — yes — `str_undo_add_member`, `str_undo_add_member_permission_message` — left: no undo request found; a plain remove would post a "removed" notice the official undo may not (needs a capture)
- [ ] Member list details: "Added by X", "Joined via link", Owner/admins and Invited tabs — 🟡 — Members / Owner and admins / Requests / Blocked tabs with role badges. Left: "Added by X", "Joined via link" and the Invited tab (no such field in the group info zalor reads) — S — yes — `str_subtitle_item_group_mem_tab_all`, `str_subtitle_item_group_mem_tab_all_join_by_link`
- [ ] Invited-not-yet-accepted list with "remove invitation" — ❌ — S/M — yes — `str_group_tab_invited_empty_desc`, `str_title_dialog_remove_community_invitation` — left: no list or cancel request found in the PC bundle (needs a capture)
- [ ] Nicknames inside a group — ❌ — visible to every member; admins can lock changing others' — M — yes — `str_nickname_in_group`, `str_nickname_no_permission_set` — left: not in the PC bundle, Android request not readable (needs a capture)
- [ ] Suggested new members — ❌ — server suggestions with one-tap add [BAN: mass adds] — M — yes — `str_suggest_invite_to_group`, `str_msg_toast_add_suggest_invite_member_success` — needs user decision (mass adds)
- [ ] Custom group link — ❌ — choose the link text; eligibility unconfirmed (may be paid/business) — S — yes — `str_custom_group_link_title` — left: no request found; eligibility unknown, may be paid (needs user decision)
- [ ] Open (public) groups: create with category and tags, search, request to join — ❌ — may be retired server-side, check live first [BAN: content warnings] — L — yes — `str_group_discover_title`, `str_msg_hint_search_open_group`, `str_warning_msg_create_discover_group` — needs user decision (ban risk); may be retired server-side
- [ ] Nearby group by a shared code — ❌ — needs location permission — M — android-only — `str_group_rada_description`, `str_group_nearby_title` — left: android-only

### 4. Communities

- [ ] Create a community — ❌ — name, description, owner quota; requires account verification [ID] — L — yes — `str_create_community_title`, `str_title_dialog_ekyc_before_create_community` — needs user decision (identity verification)
- [ ] Upgrade a group to a community — ❌ — 100-member limit popup leads here; verification [ID]; zalor table `/api/group/upgrade/community`, `quota/community` — L — yes — `str_popup_title_limit_group_members`, `str_right_menu_upgrade_to_community` — needs user decision (identity verification)
- [ ] Waiting room before joining a community — ❌ — read, then join to chat — M — yes — `str_community_lobby_hint` — left: the lobby request is not readable (needs a capture)
- [ ] Leave community: choose new owner, block re-invites, silent — 🟡 — new owner and silent leave are in the leave dialog; "block re-invites" is left (PC's `group/leave` has no such parameter, Android's request is not readable) — S — yes — `str_leave_community_select_owner_title`, `str_leave_community_prevent_add_setting_title`

### 5. Group board, pins, polls, reminders, notes, calendar

- [ ] One pin list holding notes, polls and reminders as well as messages — 🟡 — zalor's banner (`PinBoard` of `PinnedMessage`) holds messages only; notes show "pinned" in their own section — M — yes — `str_pin_this_poll`, `str_pin_this_time_reminder`, `str_pinned_message_and_poll` — left: the banner model carries messages only; pinned notes and messages are together on the board's Pinned tab; pinning a poll or reminder is not offered
- [ ] Lunar-calendar reminders — ❌ — repeats by lunisolar date — M — yes — `str_title_lunisolar`, `str_lunisolar_calendar_postfix` — left: the wire form of a lunisolar repeat is not known (needs a capture)
- [ ] "Remind to vote" / "Remind to respond" — ❌ — nudges members who have not answered — S — yes — `str_remind_vote_poll_btn`, `str_remind_response_event_btn` — left: no such request found in the PC bundle (needs a capture)
- [ ] Send an existing poll or reminder into the chat again — 🟡 — polls: "Send to group again" in the poll's details (`poll/share`, not tried live). Reminders are left: no share request for a reminder was found in the PC bundle — S — yes — `str_poll_send_to_group_v2`, `str_msg_info_share_poll`, `str_msg_sb_share_time_reminder`
- [ ] Poll that forbids changing the vote — ❌ — not in `PollDraft`; show it and confirm before voting — S — yes — `str_msg_poll_lock_change_vote`, `str_poll_confirm_cannot_change_votes` — left: PC's poll create has no such field, the Android one is not readable (needs a capture)
- [ ] Calendar: month view of reminders across chats and per group — 🟡 — per chat: the board's Calendar tab (month grid, repeats included, a day's reminders). Left: one calendar across chats, which needs every chat's reminder list loaded (many requests) — L — yes — `str_calendar_titlebar`, `str_group_board_tab_calendar`; layout `group_calendar_overview_layout` — left: not reached (large)
- [ ] Group and personal anniversaries — 🟡 — a yearly reminder now does this and shows on the board's calendar; no separate "anniversary" kind — S (after calendar) — yes — `str_create_anni_event`, `str_calendar_create_new_anniversary`
- [ ] Follow Official Account event feeds in personal or group calendar — ❌ — niche — M — yes — `str_oa_event_following_title_group` — left: niche, request not readable
- [ ] Group memories (weekly old photos from chosen groups) — ❌ — low value, may belong to the media audit — M — yes — `str_media_store_mange_group_memory_title` — left: low value; belongs to the media audit

### 6. Birthdays

- [ ] Birthday hub extras: upcoming and recent, send sticker or message from the list, month view — 🟡 — zalor has a Birthdays page and the chat card — S/M — yes — `str_birthday_hub_friend_birthday_send_sticker_button`, `str_birthday_hub_friend_birthday_incoming_label` — left: not in this pass (birthdays)
- [ ] Settings: remind me of friends' birthdays; show mine to friends — 🟡 — zalor has the birthday visibility privacy setting; reminder switches not found — S — yes — `str_setting_notify_me_about_friend_birthday`, `str_setting_notify_friend_about_my_birthday` — left: not in this pass (birthdays)
- [ ] Archive of birthday wishes received — ❌ — S/M — yes — `str_birthday_memory_title` — left: not in this pass (birthdays)
- [ ] AI birthday cards and gifts — ⛔ — AI/shop services; gifts [MONEY] — L — no — `str_birthday_hub_friend_birthday_send_card_button`, `str_birthday_hub_friend_birthday_send_gift_button` — left: AI/shop services

### 7. Money (flag)

- [ ] [MONEY] Bill-split / payment card: show it properly — ❌ — display only ("you're not in this split"); zalor has bank card and account sending, no bill card — S — yes — `str_bill_card_preview_text`, `description_popup_split_bill_deny_transfer`
- [ ] [MONEY] Create a bill split, pay, red envelope — ⛔ — third-party payment service (ZaloPay) — L — no — `str_bill_pay`, `str_split_money`

### Account-ban risk (flag)

Bulk or automated use of: suggested-member adds, invites to strangers or many groups, phone-number lookups, open-group posting.
The Android strings name server limits for these (`str_error_group_add_too_much_strangers`, `str_search_contact_error_reach_limit`,
`str_creator_banned_feature_discover_group`).

### Not listed

Label creation is PC-only on Android (zalor has it). Excluded as present in zalor: pin/mute/unread/hide/labels/Focused-Other/drafts,
group create/clone/link/approval/blocklist/deputies/settings, invitations inbox, poll options zalor already has, notes, join/decline reminders.
Obsolete: 11-digit phone number conversion. Group calls and chat themes are left to the calls and chat audits.

## Social: timeline, stories, video, profile, contacts

Sources: Zalo Android 26.12.01 (static only), zalor = /home/coder/zalor-wt/winfix. Status: ❌ missing, 🟡 partial, ⛔ paid / third party / embedded runtime.
Fit: yes / adapted / android-only / no. Sizes assume the transport in "Blocker" already exists.

### Blocker to settle first (affects timeline, stories, comments, reactions, albums)
Android sends these as **binary commands on its mobile chat socket** (raw TCP, app-layer crypto, login as a mobile client), not as REST
(`defpackage/h2a.java`, `de9`, `tpj`, `ji5`, `m330`; `docs/re/socket-transport.md`). zalor speaks the PC/web websocket. Whether that
websocket answers these cmd ids is **untested [I]**. If it does not, the choices are a mobile-type session (risk: it can displace the phone
and get the account flagged) or not doing the feed. Spike this before planning any item marked (S) below, "(S)" = needs the socket.
The same applies to a future zalor Android build. The video channel (REST) and contact/privacy calls do not depend on it.

### Contacts and friend discovery
- [ ] My QR: save, share, change/revoke the code — 🟡 — zalor shows it (`friend/mget-qr`), no save/share/change — S — yes — qrcode_save_to_gallery, qrcode_share, qrcode_change_code_warning; MyQRView — **Save and copy done (click the code, the picture viewer opens). Change/revoke left: no call read for it.**
- [ ] Reject all requests / delete several or all suggestions — ❌ — zalor dismisses one at a time — S — yes — suggestfriend_ask_to_delete_all; `/api/friend/rejectall`, `/api/friend/removeallsuggest` — **Left: `rejectall`/`removeallsuggest` are signed with mobile-login keys; looping single rejects would be automation.**
- [ ] Least-interacted friends review (no contact 90 days; bulk unfriend or block from activities) — ❌ — ACCOUNT RISK if bulk unfriend is unthrottled — M — yes — relation_review_*; RelationReviewView — **Left: needs full message history to be truthful, and bulk unfriend needs a user decision.**
- [ ] Phonebook sync: upload contacts, find friends from them, "From phone contacts" list, filter strangers — ❌ — zalor has no address book. READ_CONTACTS; sends third parties' numbers to the server — L — android-only (desktop could import vCard: adapted) — PhoneBookView; `/api/contact/{submitContact,getCurrentPhonebook,discoverContact}` on tapi.api.zaloapp.com — **Left:** android-only; sends other people's numbers.
- [ ] Zalo entries in the phone's contacts app, write alias back to phonebook, auto-add phonebook friends, "you deleted N numbers, unfriend?" — ❌ — WRITE_CONTACTS, GET_ACCOUNTS, sync adapter — M — android-only — `service.SyncService`, alias_sgg_save_to_phonebook, suggest_delete_friend_*, setting_privacy_auto_add_friend_from_native_phone_book — **Left:** android-only; sends other people's numbers.
- [ ] Invite non-users by SMS / from phonebook — ❌ — uses the server's SMS quota; spam ban risk — S — android-only — invite_sms_title; `/api/sms/{getListInvitationMsg,getQuota,sendInvite}` — **Left:** needs user decision (bulk SMS).
- [ ] People nearby (list, gender/age filter, visibility), nearby groups and OAs — ❌ — location permission; publishes own position — L — android-only (desktop coarse location: adapted) — nearby_*; UserNearbyListView, OANearbyZView; socket cmd 504 (S) — **Left:** android-only; publishes own position.
- [ ] Friend radar (scan people around) — ❌ — parity notes `/api/lan/*` shapes unknown; sends hardware addresses — M — android-only — friend_radar, friend_radar_desc — **Left:** android-only; needs user decision (sends hardware addresses).
- [ ] Official Accounts: follow from profile, followed list, bot info — 🟡 — zalor has block/unblock and profile; follow is over socket (S) — M — yes — suggest_func_follow_page; `km` FollowOAProfile cmd 623 — **Left: follow goes over the mobile socket.**
- [ ] Close friends badge/list — ❌ — Android shows the badge in birthday hub; the management screen was not found [I] — S — yes — birthday_hub_friend_birthday_close_friend_badge; key "isclosefriend" — **Left: answer shape of the PC call (`getclosedfriends`) not read.**

### Profile, cover, birthdays
- [ ] Profile cover: show, change, "change cover" from an album — ❌ — zalor has no cover at all — M — yes (upload shape not traced) — profile_changecover; ProfileBaseView, PreviewUpdateCoverView, ProfileCoverBottomSheet — **Showing done (profile dialog and account window). Changing left: upload shape not traced, the PC has no such call.**
- [ ] Bio / "About me" (view and edit) — ❌ — parity says PC has none; zalor shows only the status line of others — S — yes — bio_hint, bio_view_title; UpdateUserInfoBioView — **Left: Android saves it over its socket and reads it with mobile-signed HTTP (`ext-profile`); not reachable from this session.**
- [ ] Avatar history: list, reuse, delete old pictures — ❌ — endpoints are in zalor's table only, nothing calls them — S — yes — `/api/social/avatar-list`, `del-avatars`, `reuse-avatar` — **List, view and reuse done (unverified). Delete left: needs user decision (deletes server-side history).**
- [ ] Extended info (hometown, school, company, position, relationship) — ❌ — may be legacy strings [I]; `GET_EXTRA_PROFILE` is live — S — yes — profile_hometown etc.; `/api/v1/ext-profile` on profile-userplatform.zaloapp.com — **Left: `ext-profile` needs the mobile-signed scheme.**
- [ ] Username: see and create — ❌ — zalor searches by username but never shows or sets one; creation screen not traced [I] — S — yes — des_username_title, btn_create_username — **Seeing done (profile dialog and account window). Creating left: screen and call not traced.**
- [ ] Birthday hub: month calendar, recent/upcoming, message or sticker shortcuts — 🟡 — zalor has a birthdays page and e-card; no calendar, no "past" list — S — yes — BirthdayHubView, BirthdayCalendarView — **Added "Recent birthdays" (7 days). Month calendar left.**
- [ ] Birthday wishes memory (wishes received, by year, delete) — ❌ — zalor has none — M — yes — birthday_memory_*; BirthdayMemoryView — **Left: where Android gets the wishes was not traced.**
- [ ] AI birthday card / send a gift — ⛔ — AI service; gift MOVES MONEY — M — no — birthday_hub_friend_birthday_send_card_button, ..._send_gift_button — **Left:** AI service; the gift moves money.
- [ ] Profile music — ⛔ — Zing MP3 (third party) and zStyle (paid) — M — adapted — profile_music_* — **Left:** third-party and paid.
- [ ] zStyle profile themes, call background, decorated avatar/frames — ⛔ — paid, zinstant/mini-app runtime — L — no — feed_style_*, decorate_your_avatar; `ZBProfileCoverView`, `/zapps/...` — **Left:** paid.

### Timeline (diary)
- [ ] Timeline feed: friends' posts, paging, refresh, new-post marker (S) — ❌ — zalor has no feed — L — yes — TimelineView; cmd 1230
- [ ] A person's profile timeline, photo and video tabs; own posts (S) — ❌ — zalor has none — L — yes — UserProfileView, MyProfileView, profile_feed_tab_label; cmds 1231, 2030 [I]
- [ ] Post detail, open a post from a chat link or notification (S) — ❌ — zalor has none — L — yes — FeedDetailsView; cmds 1232, 1248, 1236
- [ ] React to posts/photos, see who reacted (S) — ❌ — chat reactions only in zalor — M — yes — FeedReactionPanelView; cmds 189/157 add, 190/158 remove; 614/615/1901 likers. ACCOUNT RISK if automated
- [ ] Comments: list, add, reply, sticker/photo comment, delete, report (S) — ❌ — zalor has none — L — yes — comment_*, ImageCommentView; cmds 188/156 add, 191/159 list [I], 610/611 [I], 1900
- [ ] Create a post: text, photos, video, coloured background, link, sticker, voice (S) — ❌ — zalor has none — L — yes (voice needs mic) — post_feed, status_*; UpdateStatusView, `tpj` PostFeedBusiness cmds 1233, 1245, 1606, 1796, 2035
- [ ] Tag friends and place in a post; remove own tag (S) — ❌ — place picker needs location/maps (third party) — M — adapted — status_tag_label, status_location_add, feed_untag_*; PickLocationBottomSheet
- [ ] Post audience: all friends / some / friends except; allow strangers, visible time window (S) — ❌ — zalor has none — M — yes — privacy_except_friends, FeedVisibleTimeLimitOptions; SettingTimeLineView; cmd 1239
- [ ] Edit and delete own post, delete several (S) — ❌ — zalor has none — M — yes — feed_edited, profile_delete_feed; EditFeedView; cmds 1234/1913/2034/2036/2041/2042 edit, 296 delete, 197 delete several
- [ ] Share a post to chat, re-share to timeline, share from a group chat with limited viewers (S) — ❌ — zalor has none — M — yes — profile_share_feed, feed_share_from_group_chat_*; ShareProfileView cmd 1238
- [ ] Hide a post, hide a person's activities, hidden list — ❌ — HTTP, no socket needed — S — yes — feed_hide_*; `/api/feed/hide/{add,delete,getList}` — **Left: `api-talk` `/api/feed/hide/*` is signed with mobile-login keys (`session_key`, `sign`), which this session does not have.**
- [ ] Block-from-my-activities list in settings — 🟡 — zalor toggles per profile (`friend/feed/block`); no list page — S — yes — setting_privacy_block_timeline, SettingFeedPrivacyView; `/api/feed/blacklist/getList` — **Left: the list call is mobile-signed, and no PC profile field says who is blocked. Per-person toggle stays.**
- [ ] Report a post or comment (S) — ❌ — zalor has none — S — yes — feed_reportabuse, feed_comment_report_dialog_msg
- [ ] "Interested" / "Other" tabs and moving friends between them (S) — ❌ — zalor has none — M — yes — timeline_tab_*, setting_filter_timeline_title
- [ ] Shared timeline with one friend (S) — ❌ — zalor has none — M — yes — MutualFeedView, status_mutual_feed_empty; cmd 1244 [I]
- [ ] Albums: list, view, create, title/description, cover, add/remove, privacy, like/comment (limit 1000 items) (S) — ❌ — chat "albums" in zalor are unrelated — L — yes — profile_album_*; ProfileAlbum*View; cmds 2031 (`getListAlbumProfile`), 1792, 1811 [I]
- [ ] Album themes — ⛔ — zStyle-type server themes [I] — M — no — profile_album_preview_theme_*
- [ ] Memories ("On this day"), hide, share (S) — ❌ — zalor has none — M — yes — social_memory_*; SocialMemoryView
- [ ] Timeline notifications, per-friend mute, birthday/new-story toggles (S) — ❌ — zalor has none — M — yes — setting_noti_feed_*, hint_setting_story; SettingTimelineNotificationView
- [ ] Music on posts and autoplay setting — ⛔ — Zing MP3 — M — adapted — music_*; MusicListBottomSheet
- [ ] Sponsored posts, suggested apps/games, zinstant feed cards — ⛔ — ads and zinstant runtime; do not port — L — no — feed_suggest_*, FeedItemZInstantView

### Stories and status
- [ ] View friends' stories bar and viewer (24 h) (S) — ❌ — zalor has none — L — yes — StoryViewPager, StoryBarZinstantItemView; friends' stories fetch is socket cmd 1341 (`ilp` parses `story[]`), see `docs/re/social-feed.md`
- [ ] React or reply to a story (reply goes to chat) (S) — ❌ — zalor has none — M — yes — story_reaction_*, story_message_template
- [ ] Post a photo/video/text story, with stickers/doodle (S) — ❌ — upload file on desktop; camera on Android (CAMERA) — L — adapted — StoryRepositoryImpl, Story{Photo,Video,Status}Operation; cmd 1799 (text status story)
- [ ] Emoji status ("New status") shown on friends (S) — ❌ — zalor has none — S — yes — update_emoji_status_success, story_owner_create_emoji_status_prompt; `bua` cmds 10290, 10291
- [ ] Who saw / reacted to my story, delete, save, re-post to timeline (S) — ❌ — zalor has none — M — yes — story_no_views_yet, story_save_this_story, story_post_on_timeline
- [ ] Story audience and hide-from list (S) — ❌ — zalor has none — M — yes — story_privacy_*, StoryBlockedListView
- [ ] Story archive (S) — ❌ — zalor has none — M — yes — story_archive_*; StoryArchiveView
- [ ] Highlights on profile (S) — ❌ — presence inferred from class only [I] — S — yes — StoryHighlightView
- [ ] Story music and ads — ⛔ — Zing MP3 / ads — M — no — story_music_*, story_ads_*

### Video channel (Zalo Video)
**Checked, not built.** Every sign-in needs the Android login's secrets: `GET zsp.zaloapp.com/token` is signed with the mobile
`api_key`, `session_key` and `sign` (`k8m.java`, `x8s.java`), takes no cookie and no `zpw_enk`, and the PC bundle has no Zalo Video
client. Whether the feed answers without any `session` header is untested; trying it would present zalor as the Android app, so
it needs a user decision.
Own REST platform, independent of the chat socket, so it is the cheapest "feed" to build. Native UI. Base `https://api.zalo.video/`, uploads `https://uploadapi.zalo.video`.
Sign-in: `{zsp.zaloapp.com}/token` (needs the Zalo session) then `v1/auth/my/login/by_token` with `accessToken`, `refreshToken`, `authenSource`
(`k8m.java`). Whether a PC-type session is accepted by `/token` is untested.
- [ ] Watch feeds: For you, Following, Friends, Trending; next/similar; auto-advance — ❌ — zalor has none — L — yes — `v1/home/{following,friend,trending}/get/...`, `v1/home/for_you/get/list_video_following`, `v1/video/core/get/{detail,list_similar}` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Open a shared video link in-app (chat cards, profiles) — ❌ — zalor has none — S once signed in — yes — `v1/video/core/get/detail` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Like, unlike, save, recommend/repost, not interested — ❌ — zalor has none — M — yes — `v1/video/user/{do/like,do/unlike,add/to_bookmark,do/repost,do/uninterested}` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Comments: list, reply, quick comment, like, pin, delete, comment identities including anonymous — ❌ — zalor has none — M — yes — `v1/comment/{core/get/list_latest,user/add/comment,user/add/reply,user/do/like}`; zch_bts_comment_*, zch_*_identity_* — **Left:** see the section note (mobile-signed sign-in).
- [ ] Channel pages, follow/unfollow, playlists, collections, block — ❌ — zalor has none — M — yes — `v1/channel/core/get/{channel,list_playlists,collection}`, `v1/channel/user/do/{follow,unfollow}` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Search videos, channels, hashtags, trending; by place — ❌ — zalor has none — M — yes — `v1/search/...`, `v1/video/core/get/{list_by_hashtag,list_by_location}` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Own channel: create, edit name/alias/bio/avatar/privacy, followers, liked/saved/private lists — ❌ — zalor has none — M — yes — `v1/channel/my/{create/channel,update/*,put/privacy,get/list_follower}`, `v1/video/my/get/list_private` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Upload a video (cover frame, sound, privacy), lock comments, pin, delete — ❌ — file upload on desktop — L — adapted — `v1/upload/{user/put/photo,channel/put/video}`, `v1/video/my/*`, `v1/channel/s3/get/temp_credential` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Watch livestreams with chat — ❌ — stream format not traced — L — yes — `v1/live/core/get/{info,list_streaming,status}`, `v1/live/{view,event}` — **Left:** see the section note (mobile-signed sign-in).
- [ ] Channel notifications, share by QR — ❌ — zalor has none — S — yes — NotificationPageView, ShareQRView — **Left:** see the section note (mobile-signed sign-in).
- [ ] Picture-in-picture / floating player — ❌ — zalor has none — S — adapted — zch_bts_video_action_pip_mode — **Left:** see the section note (mobile-signed sign-in).
- [ ] Voice dictation in comments — ⛔ — AI service — M — adapted — zch_dictation_* — **Left:** see the section note (mobile-signed sign-in).

### Flags
- Money: birthday "Send gift"; bank/QR wallet strings near QR scanning (scan results can lead to payment).
- Government ID: none of the above; `nfc` package and "Citizen Identity Card" send are outside this area, check the wallet/eKYC audit.
- Ban risk: a second mobile-type login for the socket; automated likes/comments/follows; bulk unfriend; SMS invites; phonebook upload of others' data.
- KYC gate: Vietnamese accounts may be refused timeline access until verified (social_kyc_error_*); handle that error.
- Not listed: "Matches" (people_discovery_*) dating strings exist (also in a lookup table, `n4l`) but no screen was found; likely retired [I].

### Appendix: endpoints and request shapes
The timeline, story, comment and album commands, and how to test them, are in `docs/re/social-feed.md`.

HTTP (signed, `session_key`; params as passed to `t0m.h`; hosts in `a37.java`):
- `api-talk.api.zaloapp.com/api/feed/blacklist/add` and `hide/add`: `userIds, sourceType, sourceParams, lang`; `.../delete`: `userId, sourceType, sourceParams`; `.../getList`: `avtSize=75, page, records` (gfv, dqc, b72)
- `tapi.api.zaloapp.com/api/contact/submitContact`: `check_sum, c, phone_book_status, type, phone_book_timestamp, device_status, submit_type, client_version, client_type`
- `.../api/contact/getCurrentPhonebook`: `client_version, client_type, page, uid_from`; also `discoverContact`, `searchProfile`
- `friend.talk.zing.vn/api/friend/loginfriend`: `avatarSize=160, actiontime, isSorted`; blocked list: `actiontime, isSorted`
- `photo.api.zaloapp.com/api/photo`, `/api/photo/delete`; `photo.talk.zing.vn/api/v1/photo/push_viral_story` (params not traced)
- zinstant story/friend-repost cards: `channel-zinstant.api.zaloapp.com/api/channel/zinstant-data`

Socket (binary, little-endian; int=4, short=2, long=8 bytes (`vl20`); header f=3, g=cmd, h=sub; replies are JSON `{data:...}`):
- 1230/6 timeline: `u8 1, int clientVersion, int X(device type), u8 tab, int page, int 20, long lastServerFeedId, long lastLocalFeedId, long feedVersion, long maxFeedId, short` (`de9.d`)
- 1232/7 post detail: `long feedId, int 2, int X, trackingSource, long, long ownerUid` (`h2a.e`)
- 1248/4 detail/comment page: `long feedId, long lastId|0, int X, int n, trackingSource, long ts, u8, short 0, u8 1, int clientVersion, short 0, long ownerUid` (`h2a.h`)
- 1236 `long feedId, int n, int X, short src, short len, bytes` (`h2a.f`); 1231/9 list: count 20, uid (`h2a.i`)
- 189/5, 157/5 react: `long id, trackingSource, short 0, int reactType`; 190/3, 158/4 unreact (`m330`)
- 188, 156 add comment: id strings as longs, avatar size 160, `int len + UTF-8 text`, sticker id, flags, client timestamp (`ji5`)
- 1799/1 status story: `short 0, int clientVersion, short 0, content, tags, int, long id, ...` (`elp`, `ql20` helpers)
- trackingSource = `short id, short len, bytes` (`jl20.b`); exact per-field meanings above are read from code, never captured.
- Other ids: see the lines above. `[I]` = inferred from caller names only.

## Left over from screen reader, large screens and system integration

- Nothing has run on a device: [device-checks.md](device-checks.md).
- Foldables without the vendor's `androidx.window.extensions`: no hinge or posture. Telling
  where the fold is there needs Jetpack WindowManager, which brings the Kotlin runtime into an
  app that has none. An unfolded screen narrower than 660 dp shows one pane.
- Dragging pictures or text out of zalor into another app.
- "Translate" and the other system actions on text selected inside zalor: the selection is
  egui's, and no system toolbar is shown for it.
- TalkBack does not scroll a list by swiping past its end (the tree has no scroll containers).
- Voice message controls work only while zalor is visible: the player lives in the UI's frames.
  No media notification.
- A chat in its own window ("Open in new window", two chats side by side) and several main
  windows: winit draws one window per process. They need the surface host of the bubbles work
  with: an activity of their own (`documentLaunchMode="always"`, resizeable, started with
  `FLAG_ACTIVITY_LAUNCH_ADJACENT | FLAG_ACTIVITY_NEW_DOCUMENT` and only the account and chat
  id), a `SurfaceView` showing one conversation with its own `ImeView` and input layer, pickers
  and permission results that come back to that window, one composer per chat across windows,
  `FLAG_SECURE` and the app lock per window, hidden chats never offered, and the windows closed
  on lock, sign-out or account switch. Ctrl+Shift+O and the menu entry then come back.
- A desktop window's title stays "zalor": a chat's name there would also show in the recent apps.
- Stylus: handwriting needs the field to have the focus already, and does not start through the
  input layer (mouse or screen reader attached). Handwriting's editing gestures (strike out to
  delete and the like) are not declared: the view would have to tell the keyboard where the
  text is drawn.