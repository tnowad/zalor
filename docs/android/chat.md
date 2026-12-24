# Zalo Android 26.12.01 gaps: messaging, composer, message types, stickers/emoji/GIF, capture/editing, media viewer

Baseline: zalor `/home/coder/zalor-wt/winfix` (origin/main), static reading only. "key:X" = string `str_X` or `X` in
`jadx/resources/res/values-en/strings.xml`; "layout:X" = `res/layout/X.xml`. Most Android send paths and endpoints are
obfuscated or socket-based and were NOT traced: an item with only key/layout evidence needs wire RE before building,
and may be server-gated or legacy (noted where suspected).
Android build note: zalor's file dialogs (rfd), screen capture (xcap/portal), camera (nokhwa) and audio layers need
Android equivalents before the items below can be built there.

## 1. Composer and sending
- [x] HD / Standard photo choice (plus "always HD", "remember quality") — ✅ — composer "HD" button, remembered until switched off; covers picked, dropped, pasted, screenshot and "Send to" photos. HD is 4096 px / 10 MB, re-encoded (not the paid original); larger size unverified live
- [x] Photo editor before sending (crop, rotate, doodle, text, sticker, blur, filters) — ✅ — More menu "Edit and send photos", or click a pasted image chip: crop, rotate, flip, pen, box, arrow, mosaic, text (emoji too, as the sticker), filters, undo. No overlay of server stickers
- [ ] Beautify and photo effects/filters on faces — ❌ — Android camera/editor effects; desktop only for still-photo filters — L — adapted — key:editor_overflow_beautify, editor_overflow_filter, effect_turn_on_guide_msg. Note: still-photo colour filters are in the photo editor; face beautify left out (needs a face model)
- [x] Draw and send a doodle (free draw, handwriting) on a blank canvas — ✅ — More menu "Draw a doodle": the editor on a white canvas, sent as a photo (not the Android-only `chat.doodle` type, which PC never sends)
- [ ] Take a photo or video from the composer and send it — ❌ — zalor uses the camera only in calls; reuse the capture layer on desktop; Android CAMERA, RECORD_AUDIO — M — adapted — layout:camera_main_view, video_mode_picker_item; permission CAMERA. Note: left: needs a camera capture UI
- [ ] Video editing before sending (trim/cut, mute, compress when too big) — ❌ — zalor sends the file as is, over 300 MB as a plain file; Android MediaCodec — L — yes — layout:camera_video_crop_layout; key:editor_video_mute, video_big_size_confirm_dialog_msg; lib `libzvideotranscode`. Note: left: needs a video transcoder
- [ ] Round/instant video message (hold to record, hands-free) — ❌ — no send and no display (falls to Unsupported) — L — adapted (webcam) — msgType `chat.video.memo` (type 28, `jog`/`sc`); key:video_memo_release_to_send, hold_to_record_video. Note: receiving done (played as a video when it names a file, else a named line; content keys not traced); sending not built (the desktop client never sends it)
- [ ] Capture effects: speed, loop, reverse, text/colour status-style cards — ❌ — camera-mode fun effects — L — android-only — key:camera_mode_speed, camera_mode_looping, camera_mode_reverse; layout:camera_video_speed_layout
- [x] Voice recording: preview before send, delete gesture, hands-free — ✅ — the recording bar has a stop button; the recording is then played back and sent or discarded. Hands-free was already so (click to record); Android's delete gesture is the cancel button
- [ ] Voice typing (dictation: speak, send as text) — ❌ — server speech-to-text; endpoint not traced (possibly the voice2text family) — M — yes — key:record_dictation, max_recording_voice_to_text_description_dialog, setting_consent_voice; RECORD_AUDIO. Note: left: endpoint not traced
- [ ] Send current location / pick a place — ❌ — zalor only shows received locations; desktop would be a map picker (mock-location/ban risk, see flags); Android ACCESS_FINE_LOCATION — M — adapted — key:location_current_location, location_dialog_title, share_location_nearby_places; msgType `chat.location.new`. Note: left: needs user decision (location spoofing risk)
- [ ] Live location (share for N minutes, map of who is sharing, stop, invite others) — ❌ — not sent, received ones are Unsupported; viewing works on desktop, sharing needs GPS; Android ACCESS_FINE/BACKGROUND_LOCATION, foreground service type location — L — android-only (viewing: yes) — msgType `chat.livelocation` (type 32); key:live_location_*; `location.LiveLocationServiceKt`. Note: receiving done (a location card titled "Live location" at the reported point, unverified live); sharing is android-only
- [x] "Enter to send" setting (off = Enter inserts a newline) — ✅ — Settings > Messages; off, Enter is a new line and Ctrl+Enter sends
- [ ] Suggest newly taken photos to send — ❌ — bar offering recent gallery photos; Android READ_MEDIA_IMAGES — S — android-only — key:setting_suggest_new_photo_title; layout:multi_photo_suggest_layout. Note: left: android-only
- [ ] Receive shares from other apps (Share sheet into a chat) — ❌ — zalor has Linux "Open with/Send to" only; Android ACTION_SEND/SEND_MULTIPLE intent filters — S — android-only (desktop done) — manifest `ui.TempShareViaActivity`. Note: left: desktop already done, the rest is android-only
- [ ] "Say hi" / wave sticker suggestions in an empty or new chat — ❌ — tap-to-send greeting stickers — S — yes — key:wave_to_hello, suggest_context_hint_text; layout:say_hi_box_sticker_item. Note: left: the greeting stickers' source was not traced

## 2. Message actions and conversation view
- [x] Extended reaction picker (any icon) and custom default reaction — ✅ — the hover palette's "+" opens every Zalo icon with art; right-click one to make it the react button's default (stored on this computer). No search box: the icons have no names
- [x] Jump buttons for unread mentions, reactions to my messages, first unread — ✅ — round buttons above scroll-to-bottom with counts; covers loaded messages only (older unloaded ones are not offered)
- [x] Setting: open a chat at last-seen or newest message — ✅ — Settings > Messages "Open chats at the first unread message" (off by default); reaches loaded messages only
- [ ] Per-conversation chat theme / background, shared with the other side — ❌ — zalor has one local avatar background; incoming theme changes are Unsupported — M — yes — msgType `chat.sync.theme` (type 29, `ih4`: id, backgroundUrl, actionBarColor); key:chat_theme_changed_by_friend, optionM_bg; layout:sticky_chat_themes_content. Note: left, needs user decision (desktop never sends this type); an incoming change now reads "The chat theme was changed"
- [ ] Quick personal "remind me about this message" (1 h, later today, tomorrow) — 🟡 — zalor makes a shared reminder through the full dialog only — S — yes — key:remind_chat_msg_item_*; layout:remind_chat_message_view. Note: left: Android's personal reminder was not traced, and zalor's reminder is shared with the chat, so a one-click preset would notify the other side
- [x] Copy caption of a photo/video/file — ✅ — message menu "Copy caption" (photos and videos; a file has no caption)
- [x] Forward with or without the caption — ✅ — "Show caption" checkbox in the forward dialog when a photo or video has one; off, `msgInfo.title` is sent empty (unverified live)
- [ ] Read a message aloud ("Speak") — ❌ — server TTS with a quota (endpoint not traced); desktop could use system TTS instead — M — yes — key:item_cm_text_to_speech, text_to_speech_limit_quota. Note: left: server endpoint not traced
- [x] Auto convert incoming voice to text — ✅ — Settings > Messages (already built before this pass; off by default)
- [ ] Quick-reply chips under messages (mainly Official Accounts) — ❌ — — M — yes — `ui/chat/widget/quickreply/QuickReplySuggestionContainer`, envelope field `quickReply` (`h04`, `qa4`). Note: left: the envelope field's shape on the web session was not traced
- [ ] Unsafe-link warning on messages and before opening/sharing — ❌ — links open directly; data source of the verdict not traced — M — yes — key:unsafe_link_warning, unsafe_link_warning_bubble, unsafe_link_share_subtitle_dialog. Note: left: verdict source not traced
- [x] Separate chat text size (and font) — ✅ — Settings > Messages: four sizes for message text and captions (no font choice)
- [x] Highlight owner/admin messages in groups — ✅ — already built: the group setting (`signAdminMsg`, Group management) outlines their bubbles and marks the avatar
- [x] Show/hide floating react button setting — ✅ — Settings > Messages; reactions stay in the menu
- [ ] Inline video autoplay (muted) with Always/Wi-Fi/Off — ❌ — also a PC gap in parity.md — M — yes — key:setting_video_auto_play, setting_video_mode_auto_play_*; layout:chat_row_video_inline. Note: left: needs inline video playback in the message log (larger than this pass)
- [ ] View-once / self-destructing "secret" photo or message (open once, replay once, screenshot notice) — ❌ — zalor has conversation TTL only; strings look LEGACY, confirm live before building — L — adapted (screenshot detection android-only) — key:snap_*, secrete_dialog_title, secrete_3_secs. Note: left: needs confirmation on a live account first
- [ ] Chat bubbles / mini chat over other apps — ❌ — Android SYSTEM_ALERT_WINDOW / Bubbles API; desktop equivalent is a pop-out chat window (parity gap; may overlap notifications audit) — L — adapted — key:setting_chat_head_title, setting_bubble_chat_title; `ZaloBubbleActivity`. Note: left: a pop-out chat window is a multi-window change (larger than this pass)

## 3. Message types not shown
- [ ] Payment / bank-bill card parsed from messages (with Pay button) — ❌ — MONEY — M — adapted — key:bill_card_preview_text, bill_pay, setting_privacy_parse_invoice_card. Note: left: needs user decision (money)
- [ ] Save a received bank account for quick sending; show QR card when sending one — ❌ — zalor saves only accounts typed by the user — S — yes — MONEY; key:bankcard_save_suggest_*, setting_opt_in_out_bank_card_csc. Note: left: needs user decision (money)
- [x] Live-stream video message — ✅ — a link card to the stream's web address (opens in the browser); shape from static reading, unverified live
- [ ] Message-update packet (`chat.msg.update`) — ❌ — ignored/Unsupported; meaning NOT traced (could change shown content) — S (after RE) — yes — msgType type 44, `jog`. Note: left: meaning not traced, guessing could change shown content
- [ ] Game invitation / mini-game cards (incl. "Draw something") — ⛔ — embedded Cocos2d/mini-app runtime; a fallback card would be S — L — no — key:msg_recommend_game_set, chat_minigame_title; `recommened.game`, `Cocos2dxAnimationActivity`. Note: left: not feasible

## 4. Stickers, emoji, GIF
- [x] Sticker store: browse Featured/New/Event, search packs, download (free packs) — ✅ — the sticker panel's "+" button: all packs with name search, open to try, add. No Featured/New/Event tabs (Android hosts). `category/list/v2` + `personalized/update`, unverified live; paid packs are not marked (the PC list has no purchase flow, so the server has to refuse them)
- [x] Manage my packs: remove, reorder, share pack to a friend — ✅ — remove and reorder under Sticker store > My stickers, and add/remove in the pack dialog (unverified live). Sharing a pack to a friend left: the message shape was not read
- [x] Favourite stickers (long press/right click to add, own section, remove) — ✅ — right-click a sticker to add or remove, own section after Recent; kept on this computer, not synced with the phone
- [ ] Voice stickers (sticker with sound) — ❌ — — M — yes — key:tab_sticker_voice; layout:stickervoice_preview_dialog; `/api/emoticon/voice`. Note: left: the `/api/emoticon/voice` wire shape was not traced
- [ ] AI sticker generation / personalised pack — ❌ — server AI, may be gated or paid — L — yes — key:create_ai_sticker_button_txt; layout:layout_create_ai_sticker_row_item. Note: left: server AI, may be paid
- [ ] Live/animated emoji picker and "live emoji" setting — ❌ — full-screen or animated emoji effects; assets/protocol not traced — M — yes — key:live_emoji_title, live_emoji_setting; layout:live_emoji_picker_view; pref in `uuz`. Note: left: assets and protocol not traced
- [x] Turn sticker suggestions on/off from the suggestion popup itself — ✅ — an X on the suggestion strip turns the preference off

## 5. Media viewer and shared media
- [x] Edit / doodle on a viewed photo and resend — ✅ — viewer More menu "Edit and send": the photo editor, then sent to the photo's chat
- [ ] Text recognition in photos (select, copy, call numbers, open links) — ❌ — Android uses on-device ML Kit; desktop needs an OCR engine — L — yes — key:ocr_button_tooltip_desc; play-services-mlkit-text-recognition. Note: left: needs an OCR engine
- [x] QR code detection in photos (tap to open link/add friend/bank QR) — ✅ — viewer More menu and message menu "Scan QR code" (already built); on request only, no automatic badge. A bank QR only shows its text (payments need user decision)
- [ ] Minimisable / picture-in-picture video player — ❌ — full-window overlay only — M — adapted — layout:draggable_video_view, minimizable_video_player_view. Note: left: the video overlay would have to become a floating player that shares the window with the chat (larger than this pass)
- [x] Shared media: Voices tab — ✅ — own tab; voice messages left the Files tab
- [ ] Shared media: jump to a specific date, layouts (3/4 columns, by month, highlighted) — 🟡 — zalor has date-range and sender filters only — M — yes — key:media_store_media_setting_title_jump_to_day, media_store_media_setting_title_photo_layout. Note: left: the date-range filter already reaches a day; the column and highlight layouts are not built (low value on a resizable window)
- [ ] Collections / albums (group or My Documents: create, add messages/media/links, rename, delete) — ❌ — server feature, endpoints not traced; some limits may need zCloud — L — yes — key:album_create_new_new, btn_add_item_to_collection, my_docs_empty_collection_desc. Note: left: endpoints not traced
- [ ] AI photo categorisation and search by content/text — ❌ — on-device/zCloud AI (cloud part ⛔ paid; may overlap search audit) — L — adapted — key:ai_finding_and_category_with_ai; `/zcloud-ai*`, `/albums/v1/*`. Note: left: paid cloud or an on-device model
- [ ] Group "memories" (weekly old photos, share back to group) — ❌ — low value — M — yes — key:media_store_memory_*. Note: left: low value; the server source of the memories was not traced
- [ ] Recently viewed photos / "by sender" collection pages — 🟡 — sender filter exists, no recently-viewed list — S — yes — key:media_store_collection_recently_viewed_title. Note: left: low value on desktop; needs a new stored list and page
- [ ] Document scanner (capture, align corners, send) — ❌ — Android CAMERA; on desktop a webcam scan is poor — M — android-only — key:video_mode_picker_document, scan_document_guideline. Note: left: android-only

## 6. Excluded as ⛔
- [ ] Send original-quality photos — ⛔ — paid zCloud upgrade (backend pass-through exists in `real/photo.rs`); receiving works — S — yes — key:toast_msg_click_original_option. Note: left: paid upgrade
- [ ] Money transfer, ZaloPay, red envelopes, split bill — ⛔ — third-party payment service; MONEY — L — no — key:transfer_money, send_money, split_money, zalopay, cta_popup_split_bill_deny_transfer. Note: left: needs user decision (money)
- [ ] Auto-translate conversation / translate while typing — ⛔ — paid zCloud (same as PC) — L — yes — key:auto_translate_*. Note: left: paid

## Flags
- Money: bill card, save bank account/QR card, bank QR detection, transfers/red envelope/split bill.
- Government ID: none in this area as such; the document scanner and OCR could process ID cards if users point them at one (keep processing local).
- Account-ban risk: sending a map-picked or faked location from desktop (Android has a mock-location warning, key:warning_mock_location_detected); sending types the official desktop client never sends (location, live location, video memo, theme) from a "PC" session; sticker-store bulk downloads.
