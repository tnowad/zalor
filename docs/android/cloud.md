# Zalo Android 26.12.01 vs zalor: My Documents, files/storage, backup, sync, E2EE, accounts

Static analysis only. zalor = /home/coder/zalor-wt/winfix. Android strings: jadx/resources/res/values-en/strings.xml;
classes under jadx/sources. "free"/"server side" marked [I] where inferred. Nothing tried live.

## Multi-account and logged-in devices

- [ ] Remember several accounts and switch quickly — ❌ — Android: "Add account", switch sheet, max N, password required to add, "back up before switching" prompt; zalor: one session, keyring already keyed by uid (parity.md §1) — L — yes — str_header_switch_account, str_add_account, str_max_switch_account, str_btn_dialog_set_pass_switch_account. FLAG: ban risk (several accounts from one client) — NOT BUILT, needs user decision (ban risk). Work it would take: several stored sessions (today one session file, keyring by uid), a sign-out that keeps the account's data, and per-account queue cursors and sync key, which are shared files today
- [ ] Logged-in devices list, log out one device, log out all others — ❌ — Android Settings > Account security; zalor has none (parity.md ⛔ only because PC lacks it) — M — adapted (Android uses its binary socket; whether the web/PC session may call these is untested) — str_history_login, str_logout_all_success, ui/zviews/LoginDevicesView; socket cmd 1980 list, 1981 action (defpackage/gfv Z0/m0) — NOT BUILT: Android uses binary socket commands; no web/PC endpoint is known
- [ ] Report a logged-in device while logging it out — ❌ — the device then gets a security question at next login — S — adapted — str_checkbox_report_device, str_content_popup_report_device; cmd 1981 mode arg 1/2. FLAG: security action on the account — NOT BUILT: same socket commands
- [ ] Manage trusted companions as the primary device (authorize, sign device list, remove) — ❌ — zalor implements only the companion side — L — android-only (primary phone role; overlaps login area) — NativeE2ee.NativeAddNewTrustDevice/RemoveTrustDevice, libzproto_trust_ffi, defpackage/fkr. FLAG: getting it wrong can unlink the user's devices — **Left:** android-only (primary phone role).

## My Documents (free part)

- [ ] Collections: create, rename, delete, add/remove messages, search inside, listing with size and date — ❌ — server synced [I]; zalor has no collection code — L — yes — str_my_cloud_onboarding_step2_*, str_my_docs_empty_collection_*, str_chat_context_menu_add_item_to_collection, str_context_menu_item_edit_collection; analytics ids mycloud_collection_list/detail (endpoint/cmd not found) — NOT BUILT: Android reads and writes collections as binary frames on its own socket (defpackage/zkh, kh0, ykh) and the PC bundle has no collection endpoint, so zalor's session cannot use them; a local-only copy would not match the phone
- [x] ✅ Text and link content in the My Documents screen, grid and message views with a switch ("use it like a conversation") — 🟡 — zalor's screen lists only photo/video/file/voice; chat view exists separately — M — yes — str_empty_my_cloud_text_msg_tab, str_empty_my_cloud_grid_tab, str_my_cloud_onboarding_step3_*; crates/zalor-model/src/my_docs.rs DocKind (texts and links are listed; the switch is a "Use as a conversation" button)
- [x] ✅ File-type filter (PDF, documents, spreadsheets, presentations, archives, audio, photo+video) and text search in My Documents — 🟡 — zalor: four kind tiles and sort; file types exist only in global search (search_filter.rs) — S — yes — str_my_docs_file_filter_bs_*, str_my_cloud_hint_search_message
- [x] ✅ "Send from My Documents" quick picker inside any conversation (multi-select, per-send cap) — ❌ — nothing in zalor's attach menu or composer — M — yes — str_my_cloud_picker_title, str_intro_quick_pick_my_cloud_desc, str_share_my_cloud_max_msg_toast (sends as a forward, at most 100; only texts can enter an encrypted chat)
- [ ] Full server-side My Documents contents (not just loaded history) — 🟡 — zalor builds the list from loaded messages; endpoints are in its table, unwired — M — yes — /api/media/oneone/{list,preview,remove} (12220-12222, endpoints_table.rs); Android local db <uid>/zalo_cloud.db — **Left:** request and answer shapes of /api/media/oneone/* not read this round.
- [x] ✅ "Save to My Documents" one-tap on a message, link or media — 🟡 — zalor can only forward to the My Cloud chat — S — yes — str_add_to_my_cloud_title, str_save_link_to_my_cloud_option_title (message menu)
- [ ] Storage quota: usage chart by type, 70%/almost-full/full/over-limit banners, "clean up" view — ❌ — zalor shows per-kind sizes of loaded items only — M — yes (quota API not identified) — str_my_cloud_quota_* — **Left:** no quota call identified.

## Files

- [x] File expiry: "Expires in N days / on date" on the card, explanation sheet, warning before expiry ✅ (card line and tooltip; fixed 14 / 7 days over 100 MB as both clients default to; server overrides are not read) — ❌ — zalor only says "expired" after a 404 — S — yes — str_msg_file_expire_after_multi_days, str_msg_file_going_to_expire_bottom_sheet_*
- [x] Expired or missing media sheet with next steps (ask sender to resend, find on another device, turn on auto-download) ✅ (adapted: the steps are in the placeholder's tooltip) — ❌ — zalor: plain "File is expired" — S — yes — str_bottom_sheet_rolled_*
- [x] ✅ Auto-download settings: choose photos/videos/files, size limits, off; applies to 1-1 and groups up to 20 members — 🟡 — zalor: one switch, files and voice up to 30 MB, no videos, no group-size rule — M — yes — str_desc_auto_download_*, str_desc_bottom_sheet_auto_download_2; docs/re/storage-management.md (photos always load to be shown; groups whose size is not known yet count as small)
- [ ] Separate auto-download rules for Wi-Fi and mobile data — ❌ — Android keeps one rule set per network type; zalor has one global switch — S — android-only (ACCESS_NETWORK_STATE; desktop metered flag optional) — str_setting_auto_download_wifi, _mobile_data — **Left:** android-only.
- [x] "Available on device" / "Download for long-term access" status kept across runs ✅ (reported from the download index at sign-in) — 🟡 — zalor only for files saved or opened this session — S — yes — str_msg_file_status_msg_available_on_device, _not_downloaded
- [ ] Receive files shared from other apps and pick a chat — 🟡 — zalor desktop has "Open with" for files (launch.rs %F); no Android share target, no shared text/links — M — android-only for the share sheet (SEND/SEND_MULTIPLE intents) — TempShareViaActivity in AndroidManifest.xml — **Left:** the Android share sheet is android-only; desktop takes files already, shared text has no desktop source.

## Shared media (files of a conversation; may overlap the chat-info auditor)

- [ ] Server-side Shared Media list (all items, not only loaded history) with jump to a date — 🟡 — zalor galleries come from loaded messages — M — yes — str_media_store_media_setting_title_jump_to_day, str_media_store_btn_load_more_from_cloud; /api/mediastore/{list,preview,remove} — **Left:** /api/mediastore/list shape not read; galleries already filter loaded items by sender and date.
- [ ] Group collections: by sender, videos, recently viewed, past group avatars, user albums — ❌ — Android groups shared media into ready-made and user albums; zalor has flat galleries — M — yes — str_media_store_collection_*, str_album_* — **Left:** sender and date filters exist in the chat's media/file/link galleries; user albums and past avatars need server calls not read.
- [ ] Weekly "old photo" memories from chosen groups — ❌ — weekly reminder of random past photos from groups you add; zalor has nothing — M — adapted — str_media_store_memory_* — **Left:** not built this round; would only see loaded history.

## Storage management

- [x] ✅ Clean up by media type and per conversation by type (photo, voice, other), single items — 🟡 — zalor deletes a conversation's media as a whole, no type tabs — M — yes — str_tool_storage_detail_*, str_cloud_media_clean_by_media_type — **Done:** type boxes on the clean-up page and a single-files list (tick, delete).
- [x] ✅ "Media larger than X" review list — ❌ — lists big items to delete; zalor cleans by conversation only — S — yes — str_tool_storage_overview_media_larger_than — **Done:** single-files list with 10/30/100 MB limits.
- [x] ✅ Free-space overview, % of disk used by Zalo, low-storage warning and free-up prompt — ❌ — Android shows free space and warns when low; zalor shows its own usage only — S — yes (Android StatFs) — str_tool_storage_overview_using_size_of_phone_storage, str_err_storage — **Done:** free/total disk and zalor's share on Data & storage, low-space warning with a free-up button (on that page; no startup prompt).

## Backup and restore

- [ ] Free cloud text-message backup to Zalo's server and restore on a new device (zCloud basic) — ❌ — would give zalor history without the phone online; zalor has only the unused zcld/bkpc2mb hosts — L — yes [I: that the basic tier is free and usable by a non-phone client is unverified] — str_zcloud_basic_*, str_syncmes_text_message_backup_title; /api/msgbackup, /queue/mb/{verify,submitMediaExtInfo,v1/reset}. FLAG: writes to the account's backup; a bad upload or reset could destroy the phone's backup — **Left:** needs user decision (writes to the server backup).
- [ ] Data access code (6 digits) for that backup: create, change, delete, enter on restore — ❌ — unrecoverable if forgotten — M — yes — str_zcloud_create_six_pin, str_zcloud_setting_access_code_*. FLAG: key material — **Left:** needs user decision (writes to the server backup).
- [ ] Automatic backup with schedule and network condition, "last backup" and failure banners — ❌ — zalor has manual .zalorbak export only — M — yes (WorkManager on Android) — str_ask_if_wanna_autobackup, str_syncmes_sync_mes_setting_title — **Left:** not built this round: a schedule for the local export would need somewhere to keep its password.
- [x] ✅ Backup password: set, change, turn off, warnings — ❌ — zalor's archive is unencrypted (apps/zalor/src/backup.rs) — M — yes — str_backup_msg_set_pass_*, str_setup_backup_force_set_pass_* — **Done for zalor's own archive** (optional password on export, asked on restore; Argon2id + AES-GCM). There is no server backup to put one on.
- [ ] "Include end-to-end encrypted messages in backup" switch — ❌ — choose whether encrypted messages go into the backup; zalor has no server backup — S — yes — str_setting_backup_e2ee_v2, str_off_setting_backup_e2ee_* — **Left:** there is no server backup; the local archive keeps no per-message encryption flag.
- [ ] Restore a Zalo PC backup onto the phone (PC to phone) — ❌ — Android side lists and restores it; zalor cannot produce one either (parity.md PW_BACKUP) — L — android-only to restore; producing it is desktop — str_backup_pc_*, /api/backuppc2mb; zalor has 12096 /api/message/get_backupmsginfo unused — **Left:** android-only to restore.
- [ ] Photo/video backup to Google Drive — ⛔ — third-party service (Google account) — L — no — str_syncmes_sync_media_title, str_backup_media_* — **Left:** third-party service.
- [ ] zCloud paid plan: cloud media storage, per-conversation/community rules, migration, auto free-up of device storage, AI photo search, family — ⛔ — paid service. FLAG: moves money — L — no — str_zcloud_*, str_cloud_media_*, com/zing/zalo/zalocloud/ — **Left:** needs user decision (paid).

## Phone to PC sync

- [ ] Act as the sync source: get a PC's request, ask the user, encrypt and upload history, report status/errors — ❌ — zalor only requests and downloads — L — android-only (needs zalor-Android to hold the history) — str_sync_mes_pc_request_*, defpackage/z7q, qpn, n8q; POST transfersync.zaloapp.com/api/transfer-sync-v2/{upload,status,error}. FLAG: sends message history off the device — **Left:** android-only.

## E2EE

- [ ] Group E2EE beyond plain text: photos, files, stickers, replies, mentions — 🟡 — zalor sends these plain or fails (docs/re/e2ee.md "Not done") — L — yes — group_cipher_encrypt in libznetwork.so. FLAG: privacy — PARTLY: replies, mentions, formatted text, stickers and links are now encrypted (before, they went in the clear); photos, videos and files are refused in encrypted groups because the group form of their params is not certain
- [x] Recall, and delete conversation, in encrypted chats ✅ (also message delete; this computer's own encrypted sends can be recalled until zalor exits) — was: zalor reports a failure for recall (message-actions.md) — M — yes — /api/e2ee/pc/message/undo (16007) etc. (PC endpoints)
- [ ] Turn E2EE on: upgrade a 1-1 or group (owner), with status screen (waiting, upgrading, failed, retry) — 🟡 — zalor follows 581 but never starts an upgrade; only intro and turn-off — L — yes — str_upgrade_e2ee, str_e2ee_state_*, str_contact_admin_to_enable_e2ee; 580/581/582 — **Left:** needs user decision (changes a chat's encryption on the server, not reversible from here); request shapes not fully read.
- [ ] Encrypted group at member limit: join waitlist, approve/decline, "remove encryption to add members" — 🟡 — zalor refuses and offers a new group — M — yes — str_request_pending_e2ee_*; 582 — **Left:** 582 waitlist shapes not read.
- [ ] Ask the sender to resend a message that cannot be decrypted — ❌ — zalor shows a placeholder — M — yes — str_e2ee_decrypted_failed_incognito, str_waiting_e2ee_decrypted_failed; zalo_restorable.db e2ee_sent_messages(retry_key) — **Left:** the retry request shape is not read.
- [ ] Forward attachments between encrypted and normal chats (download, re-upload) — ❌ — zalor refuses (crates/zalor-backend/src/real/actions.rs) — M — yes — str_download_file_to_forward_between_e2ee_and_normal_thread_desc — **Left:** depends on encrypted attachment upload, whose group form is not certain (see above).
- [ ] Voice, GIF, contact card, bank card, video message sent encrypted — 🟡 — zalor refuses or sends video as a file — M — yes (shapes need a capture) — str_e2ee_feature_not_support_msg lists Android's own limits. FLAG: bank card carries payment details — **Left:** encrypted shapes need a capture.
- [ ] Voice-to-text on an encrypted recording after a consent prompt — ❌ — zalor refuses (voice_text.rs) — S — yes — str_voice_e2ee_consent_title/_des. FLAG: privacy, plaintext audio goes to Zalo — **Left:** the upload of the decrypted audio is not read.
- [ ] Message info says whether the message was end-to-end encrypted — ❌ — zalor's details dialog has time and receipts only (msg_dialogs.rs) — S — yes — msg_details_e2ee, msg_details_non_e2ee — **Left:** messages keep no encrypted-or-not flag; the chat's current state would mislabel older ones.

## What Android answers for zalor's docs (from ~/zalo-android/docs/re/e2ee-sync-backup.md)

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

## Not covered / limits
- No collection or quota endpoints were located, so those sizes are estimates.
- DriveKeyPayload, DataProtectionCode and the /queue/mb request shapes were not examined.
- Nothing found in this area handles government ID. Money: only the zCloud subscription.

## Build status (android/cloud branch)

Open lines without a note were not attempted in this round. Nothing writes to the server backup.
