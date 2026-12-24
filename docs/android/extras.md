# Zalo Android 26.12.01 vs zalor: extras (OA, links/QR, payments, business, AI, Discover/mini apps, utilities, music)

Zalor = /home/coder/zalor-wt/winfix. Static reading only; nothing run. Wire shapes marked "capture" are not known.
Flags: [MONEY] moves or can move money; [GOV-ID] handles government ID; [BAN] account-risk if automated or imitated.
"String key" = res/values(-en)/strings.xml. defpackage/ = jadx/sources/defpackage/. Android endpoint paths are mostly
assembled at runtime, so most evidence is string keys and action names; OA/catalog paths come from zalor's PC endpoint table.

## 1. Official Accounts (OA)

- [x] OA message buttons and rows that act inside Zalo — 🟡 — Android runs card actions: send a keyword back to the OA (`action.query.show/hide[.v2]`), open chat/profile, follow, call, SMS, copy. zalor opens only http(s) links; every other button is drawn but does nothing (keyword sending needs a capture) — M — yes (call/SMS: adapted, `tel:`/`sms:` handler; android-only for direct `CALL_PHONE`) — defpackage `action.query.show`, `action.open.profile/chat/phone/sms`, `action.follow.oa`; zalor `crates/zalo-client/src/content/template.rs` (`oa_item`, `buttons`) ✅ Links, send keyword (straight away in an OA chat, asked elsewhere), copy, profile (also for follow buttons), chat, call/SMS with a confirm. `action.query.hide`, popups and zinstant actions stay inert.
- [ ] OA chat bottom menu — ❌ — persistent menu in an OA conversation (services, keywords, open mini app); Android draws it with zinstant and/or native items, so it needs a capture and may be only partly doable without the zinstant runtime — L — adapted — `oa_chat_menu_open_mini_app`, `btn_chat_input_zinstant_oa_menu`, `OAMenuItemHelper` in defpackage/rd4.java, `action.oamenu.show` (cz3.java); zalor has no OA menu
- [x] Quick-reply buttons under a message — ❌ — the `quickReply` array on a message becomes tappable chips (OA bots); zalor ignores the field — S/M — yes — defpackage/h04.java:508; no `quickReply` in `crates/zalo-client/src/content*` ✅ Chips above the composer under their last message, as Android places them; shape read from Android, not captured.
- [ ] Follow / unfollow an OA — ❌ — from profile, mini profile and card buttons, with confirm; zalor has block/unblock and the OA info only — M — yes — [BAN] do not bulk-follow; `oa_relation_menu_unfollow_*`, `str_mini_profile_oa_unfollow*`; zalor `contacts/profile.rs` (no follow) **Left:** Android follows over its own binary socket (commands 504/505, `defpackage/gfv.java`); the PC bundle has no HTTP call, so the web session cannot.
- [ ] Find OA (global search "OA" tab, by exact @username, recent OA searches) — ❌ — zalor finds people by phone/username only and searches local chats — M — yes — `global_search_tab_oa*`, `global_search_tab_explore_oa_username_*`; zalor `search_panel.rs` **Left:** exact @username already works on Contacts > Find (a leading `@` is now accepted); the OA tab (search by name) and its history have no HTTP call.
- [x] ✅ Official Accounts list (Contacts tab) and "My OA" management of followed OAs — ❌ — M — yes — `str_contact_tab_section_official_accounts`, `str_tabme_my_oa*`; zalor `contacts/pages.rs` has no OA page — **Done (adapted):** Contacts > Official Accounts lists the OAs you have chats with. The server's followed list and unfollow go over the mobile socket.
- [ ] Media Box: OA conversations folded into one chat-list folder (mark all read, delete all) — ❌ — zalor lists OAs as ordinary rows — M — yes — `oa_msg_thread_title`, `str_mark_as_read_oa_folder_confirm`, `str_delete_oa_folder_confirm`
- [ ] Rich server-rendered (zinstant) cards — ⛔ embedded runtime — Android renders layout + JavaScript (`libzinstant`); zalor shows fallback text and web-link buttons — L — no — `ci4`, `chat.webcontent`; zalor `docs/re/oa-templates.md`
- [ ] My OA's share QR ("search this OA" code, save/share) — ❌ — S — yes — `str_qr_oa_qr_hint`, `str_qr_oa_qr_download_subtitle`

## 2. Links, deep links, QR scanner

- [x] zalo.me person/OA links clicked inside a chat open in zalor — 🟡 — zalor intercepts only group links (`take_group_links`); `zalo.me/<phone>` works from the command line / URL handler, but a click in a message goes to the browser — S — yes — zalor `group_admin/mod.rs:72`, `apps/zalor/src/launch.rs` ✅ Phone and username links clicked in zalor run the lookup; nobody found opens the browser.
- [ ] Username, OA and catalog links (`zalo.me/<username|oaid>`, `catalog.zalo.me`, `zaloapp.com/qr/...`) — ❌ — Android routes all of them in-app; zalor's parser takes only `g/`, phone and `creategroup` — M — yes — AndroidManifest `IntentHandlerActivity` hosts; `launch.rs` `parse_link` **Left:** username links are done; numeric OA ids, `catalog.zalo.me` and `zaloapp.com/qr` still go to the browser (no HTTP call known that resolves them).
- [x] Read a QR code from a received or local image (chat, viewer, "scan from photo") — ❌ — result sheet: add friend, join group, OA, open link, call, copy text, show bank account; zalor's app only generates QR (`rqrr` is used by the CLI only) — M — yes — `qrcode_gallery`, `str_scan_qr_photo_setting_title`, `str_qr_noti_*`; `apps/zalor/Cargo.toml` ✅ "Scan QR code" on a picture (viewer menu, message menu): shows the text, Open for web links, Copy. No bank-account parsing.
- [x] Scan a QR shown on screen or by webcam; camera scanner — ❌ — Android: camera scanner with history; desktop: screen region (zalor already captures the screen) or webcam; Android build needs `CAMERA` — M — adapted — `str_scan_qr_code*`, `com/zing/zalo/qrcode/ui/scan`, `libzqrcode` ✅ screen only (Contacts > Find, "Scan a QR code on screen"); no webcam.
- [ ] Recent scans history — ❌ — S — yes — `str_scan_qr_code_history`, `com/zing/zalo/qrcode/ui/recent`
- [ ] My QR: save, share into a chat, change (invalidates old), turn off — 🟡 — zalor only shows it on the find page — S/M — yes — `qrcode_change_code_warning`, `str_title_dialog_disable_qrcode`, `str_qr_my_qr_download/share`; zalor `contacts/pages.rs` `my_qr`
- [ ] Group invite QR (show/save the code next to the link) — ❌ — zalor has link copy/regenerate/share but draws no group QR — S — yes — `str_qr_share_group_qr_*`; zalor `group_admin/link.rs`
- [ ] Approve a Zalo Web/PC login by scanning its QR — ❌ — Android confirms "Log in on device X?"; needs `CAMERA` and the phone-side login calls (capture) — L — android-only — [BAN] account takeover surface; show the device and never auto-approve — `str_loginpc_confirm`, `str_web_login_*`
- [ ] Share to Zalo from other apps (text, images, video, files) — 🟡 — zalor takes files ("Open with") and links, not shared text; Android build: `ACTION_SEND/SEND_MULTIPLE` + sharing shortcuts — S (desktop) / M (Android) — adapted — `TempShareViaActivity`, `res/xml/sharing_shortcut.xml`; `launch.rs`
- [ ] "Login with Zalo" provider for third-party apps (grant / revoke permissions) — ❌ — `zalo://login` and SDK activities — L — android-only — [BAN] issues tokens to other apps; not recommended — `thirdparty.ui.AuthorizationAppActivityAlias`, `com.zing.zalo.intent.action.THIRD_PARTY_APP_AUTHORIZATION`
- [ ] Report a fake/bad QR code — ❌ — S — yes (after scanning exists) — `str_title_bottom_sheet_report_qr`, `com/zing/zalo/reportbadqr`

## 3. Payments, wallet, identity

- [ ] QR Wallet (keep bank, business and other QR codes; send one to a chat; save from scanner) — ❌ — a local-only version is easy; server sync needs capture — M — yes (local) — [MONEY] payee QR codes; [GOV-ID] can hold the Citizen ID card — `str_tabme_qr_wallet*`, `str_qr_wallet_*`, `com/zing/zalo/qrwallet`, `action.open.qrwallet.attachment`
- [ ] Payment card on bill / bank messages (copy account, show QR), with the "show payment card" setting — 🟡 — Android turns bill messages into a card; zalor sends bank cards and shows a received one only as web card or link; no detection, no local VietQR — M — yes — [MONEY] a wrong parse shows a wrong payee — `str_bill_card_preview_text`, `setting_privacy_parse_invoice_card`; zalor parity "Bank card message"
- [ ] "Show QR card when sending bank account" option — ❌ — S — yes — [MONEY] — `str_setting_opt_in_out_bank_card_csc`; zalor `real/attach.rs` `SendBankCard` has no switch
- [ ] ZaloPay (My ZaloPay, transfer money in chat, bill pay, group collect) — ⛔ third-party wallet with its own SDK/runtime — L — no — [MONEY] [GOV-ID] (KYC) [BAN] — `str_my_zalo_pay`, `str_zalopay`, `transfer_money`, `action.payment.group_members`
- [ ] In-app purchases (sticker sets, zStyle, zCloud, business plans) — ⛔ paid, Google Play Billing / VNG — L — no — [MONEY] — `ziap.db`, `action.iap.requestpayment`, BILLING permission
- [ ] Citizen ID card NFC read (chip) — ❌ — needs `NFC` — L — android-only — [GOV-ID] [BAN]; recommend not building — `com/zing/zalo/nfc` (BAC/PACE), `nfc_bts_status_message_*`, `action.scan.nfc`
- [ ] Account verification (eKYC) prompts and flow — ❌ — some actions (communities, video posting) require it; the flow itself is a web/zinstant service; showing "verify on the official app" is the safe part — L (prompt only: S) — android-only — [GOV-ID] [BAN] — `popup_request_kyc_social_*`, `str_title_dialog_ekyc_*`, `/api/social/profile/verification/status`

## 4. Business tools (zBusiness)

- [ ] Product catalogs: create, edit, rename, delete catalogs and products (photos, price, description), move, duplicate, multi-select — ❌ — all endpoints are already in zalor's table — L — yes — `product_catalog_*`, `/api/prodcatalog/*` (`endpoints_table.rs`) **Done:** read-only view of the own catalogs and their products (own profile > Product catalogs; `unverified-api`, response shape read from the PC, not captured). **Left:** every create/edit/delete (not built).
- [ ] Send a catalog or products into a chat; share/copy product links — ❌ — M — yes — `product_catalog_send_*`, `str_gridmenu_product_catalog`
- [ ] View another account's catalog from its profile or a received product card — ❌ — M — yes — `catalog.zalo.me`, `product_catalog_bottom_sheet_*` **Left:** `catalog/list` and `product/list` take no owner id in the PC bundle; `catalog.zalo.me` links open in the browser.
- [ ] Business profile: create/edit category, address, website, description; view others' — ❌ — M — yes — `str_title_info_business_account`, `str_btn_create_business_account`, `com/zing/zalo/business_account`
- [ ] zBusiness hub page (tools with used/allowed counts, personal share link) — 🟡 — zalor has quick messages, auto reply and labels in separate places; no hub or personal link — S — yes — `business_tools_*`, `str_tabme_business_tools`
- [ ] Attach a picture to a quick message — 🟡 — zalor keeps existing media but cannot add it — S/M — yes — `str_qm_gallery_subtitle`; `crates/zalor-model/src/compose.rs` `QuickMessage.media`
- [ ] Business account badge and plan info (plan, start/expiry) — ❌ — display only; buying is paid — S — yes — `business_account_label_*`, `business_account_info_view_*`

## 5. AI features

- [ ] Voice typing (dictation) in the composer, with "composing via dictation" for the other side — ❌ — record, transcribe, edit, send as text; Zalo AI server (capture) or a local model; needs a microphone only — M — yes — `str_record_dictation*`, `typing_dictation`; zalor has voice-message-to-text only (`api/voice_text.rs`) **Left:** needs user decision / no endpoint: Android dictation has no path on the web session (PC has only `voice2text` for a received message's URL).
- [x] ✅ Read a message aloud ("Speak") — ❌ — Zalo server TTS with quota, or OS speech (speech-dispatcher / SAPI / Android `TextToSpeech`) — S (OS) / M (Zalo) — yes — `str_item_cm_text_to_speech`, `str_text_to_speech_*` — **Done:** "Read aloud" on a text message, system voice only (speech-dispatcher, `say`, Windows speech); Zalo's server voice is not used; no voice on web or Android yet.
- [ ] AI photo categorisation and search by content — ❌ — on-device models over saved photos — L — adapted — `str_ai_*photo*`, `ai_search_media.db`, `com/zing/zalo/aisearch`
- [ ] AI birthday card / wishes — ⛔ Zalo AI service, rendered with the runtime — M — no — `str_birthday_hub_friend_birthday_send_card_button`
- [ ] AI consent settings ("Improve Zalo AI", dictation) — ❌ — only needed if the features above are built — S — yes — `str_title_setting_consent`, `str_setting_consent_voice`

## 6. Discover tab, mini apps, games

- [ ] Discover tab (hub for video, mini apps, games, shops, stickers) — ⛔ embedded runtime for most entries — a tab of plain browser links is the only cheap version — S (links) — adapted — `label_tab_discovery`, `str_connect`, `ui/maintab/more`
- [ ] Mini Apps: open, search, recent, favorites, permissions, share, QR, shortcut — ⛔ embedded web/mini-app runtime; opening `zalo.me/s/...` in the browser is what zalor already does for a link — L — no — phone number / location grants are [BAN]/privacy — `str_mini_app_*`, `global_search_tab_mini_app*`, `ui.WebViewMPActivity`
- [ ] Zalo Video / channels (feed, live, upload, comments, follow) — ⛔ separate service with its own runtime (social auditor may also list it) — L — no — `zch_*`, `ui.ZVideoActivity`
- [ ] Game center and "Draw something" chat game — ⛔ third-party games / Cocos2d runtime — L — no — `game_center_*`, `str_gridmenu_game`, `libcocos2dcpp`
- [ ] People nearby, friend radar, nearby groups, swipe discovery / secret like — ❌ — needs location/Wi-Fi/Bluetooth (`ACCESS_FINE_LOCATION`); several strings may be retired features (verify live; social auditor may own this) — L — android-only — [BAN] location spoofing / automation — `str_radar_*`, `str_people_discovery_*`, `str_zinder_*`, `str_group_nearby_*`

## 7. Calendar and birthdays

- [ ] Zalo Calendar: all reminders and events across chats in one month/day view, create reminder or anniversary — ❌ — zalor has per-chat reminder boards only — M/L (cross-chat list needs capture) — yes — `str_calendar_titlebar`, `str_calendar_create_new_*`, `zalo_calendar` DB
- [ ] Lunar dates and yearly lunar anniversaries — ❌ — computable locally — S/M — yes — `str_lunar_day`, `str_format_date_string_lunar_*`
- [x] ✅ Birthday hub actions (send sticker / message / wish from the list, recent birthdays, wishes received on own birthday) — 🟡 — zalor lists upcoming birthdays and offers the e-card sticker button in chat — S/M — yes — `str_birthday_hub_*`; zalor `contacts/pages.rs` `birthdays` — **Done:** Message and Send wishes (greeting typed in, not sent) on today's and recent birthdays; recent list was there; stickers via the chat's e-card button. Wishes received: not traced.
- [ ] OA and community event lists (follow holidays/leagues into personal or group calendar) — ❌ — L — adapted — `str_oa_event_*`, `str_add_oa_event`, `str_community_calendar`
- [ ] Calendar reminder row pinned in the chat list, hide/mute it — ❌ — S after the calendar — yes — `str_instruction_calendar_hide_thread_*`
- [x] ✅ Export a Zalo event to the phone calendar — ❌ — desktop: `.ics`; Android: calendar intent — S — adapted — `str_calendar_event_to_native_desc` — **Done:** "To calendar" on a reminder saves an .ics file (custom repeats write the first date only). No Android calendar intent yet.

## 8. Music

- [ ] Zing MP3 ringtones and ringback tones (search, set) — ⛔ third-party paid service (calls auditor may also list it) — M — no — `str_call_ringtone_*`, `str_call_rbt_*`
- [ ] Music on profile, posts and stories; play on Zing MP3; autoplay setting — ⛔ third-party service (social auditor may own the feed side) — M — no — `str_music_*`, `str_profile_music_*`

## 9. Other utilities

- [ ] Document scanner (crop to four corners, send as a flat page) — ❌ — Android: `CAMERA`; desktop: from an image file or webcam — M — adapted — `str_scan_document_guideline`, `str_document_scanner_invalid_bound`
- [x] ✅ Draw and send a doodle — ❌ — zalor only shows received ones (it annotates screenshots); upload shape needs capture (messaging auditor may also list it) — M — yes — `str_drawview_title`, `str_gridmenu_doodle` — **Done:** composer More menu > Draw a picture: a white sheet with pen/box/arrow and five colours, sent as an ordinary photo (not Zalo's doodle message type).

## 10. Android integration (for the planned Android build; other auditors may overlap)

- [ ] Push delivery while the app is closed — ❌ — FCM is third party and tied to the official app's sender id, so zalor would need a foreground service or its own relay; `POST_NOTIFICATIONS`, `FOREGROUND_SERVICE_DATA_SYNC` — L — android-only — [BAN] registering as the official push client — `service.ZaloFirebaseMessagingService`, `ZaloKeepAliveService`
- [ ] Home-screen shortcuts to a chat, call, QR scanner, calendar — ❌ — `INSTALL_SHORTCUT` / ShortcutManager; desktop equivalent: `.desktop` actions per chat — S/M — android-only (desktop adapted) — `str_shortcut_mini_chat_*`, `str_shortcut_call_*`, `str_scan_qr_code_create_shortcut`
- [ ] Chat bubbles / mini chat over other apps — ❌ — `SYSTEM_ALERT_WINDOW` or Bubbles API — M — android-only — `setting_bubble_chat_title`, `comm.chathead.*`
- [ ] App links for zalo.me / zaloapp.com and `tel:` call handling — ❌ — intent filters; unofficial apps cannot verify the domains, so the user must enable them — S — android-only — AndroidManifest `IntentHandlerActivity`, `CallIntentHandlerActivityAlias`
- [ ] Android account and contact sync ("Call via Zalo" in the system Contacts app) — ❌ — `READ/WRITE_CONTACTS`, `MANAGE_ACCOUNTS`, sync adapter — M — android-only — `service.AuthenticationService`, `service.SyncService`
