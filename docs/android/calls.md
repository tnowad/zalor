# Gap list: calls, notifications, settings, privacy, security, account (Zalo Android 26.12.01 vs zalor winfix)

Format: `- [ ] feature — status — notes — size — desktop fit — evidence`. FLAG = money, government ID, or ban / account-loss risk.
Paths: `defpackage/` under `~/zalo-android/jadx/sources/`; strings in `res/values/strings.xml` (Vietnamese default).
Wire shapes are read from decompiled code, never exercised. "zalor lacks it" was checked by grep in `crates/` and `apps/`.
An Android build of zalor additionally needs the permissions noted per line.

## A. 1-1 calls

- [x] Audible ringtone for incoming calls — ✅ — zalor's own synthesized tone, looped while a call rings (follows the call-notification and sound switches; `apps/zalor/src/notify/sound.rs`). No ringtone chooser.
- [x] Ringback tone while the callee rings — ✅ — 425 Hz, 1 s on / 3 s off, while our call rings (`notify/sound.rs`).
- [ ] Voice call to video upgrade (ask, peer accepts or declines) — ❌ — button, confirm dialog, 30 s wait for the answer, 60 s for the peer's prompt, refusal and "version unsupported" notices; gated by server flag `enableA2V`. zalor greys the camera button (`call.no_video_switch`). Wire in section H — M — yes — str_call_switch_vi_*, q8t.D1/f/j2, igj case 15, cmd 412 + 421 — left: Android uses socket cmd 412/421; the PC session's 12056 has no known params and the incoming control's name is unknown, so it cannot work here without a capture (docs/re/calls.md §10.11). The rules of the exchange (time limits, no camera before both agree) are in `zalo_call::upgrade`, unwired.
- [x] Hold / resume — ✅ — Hold button in 1-1 calls (not on a narrow video window); `docs/re/calls.md` §10.9. The incoming control's name is assumed; never exercised live.
- [x] Connection quality and reconnect notices — ✅ — unstable (theirs / yours), reconnecting, and a weak-network bar with Call again (`docs/re/calls.md` §10.10). No always-on excellent/poor meter and no 'switching network' line. A pill over the peer's video too; a network change gets a new socket (whether the relay follows it is unverified).
- [ ] Mid-call relay change — ❌ — either side asks for new servers and the session re-keys without dropping — M — yes — cmd 440/441 (`{id, extraData}`), 418/419 change ZRTP (`sessId, servers[]`), 447 `zrtcConfig` update; setting `changeZRTP.enable` — left: socket cmds 440/441, 418/419, 447; no PC request or control known.
- [x] No-answer actions: call again, leave a voice message — ✅ — bar with Call again and Voice message after an unanswered or busy call; no automatic countdown into recording.
- [ ] Partner device status — 🟡 — zalor shows peer mic muted and camera off; Android also shows camera/mic/speaker failure and "camera paused" — S — yes — str_call_*_error_partner, str_call_other_pause_cam_status, cmd 448 `{id, err_type, err_code}` — left: socket cmd 448; no PC control known.
- [ ] Low-data mode (synced to the peer) — ❌ — M — yes — str_call_low_data_*, `zrtc_peer_enable_low_data_mode` — left: syncs through the Android media engine; wire not visible.
- [ ] Stickers / reactions during a call — ❌ — M — yes — str_call_sticker, cmd 444 `{id, type, data:{Sticker_id, Cate_id, sticker_type}}` — left: socket cmd 444 only; no PC counterpart.
- [x] Snapshot the peer's video and send it to the chat — ✅ — 'Send snapshot' sends the peer's current picture to the chat as a photo.
- [x] Full-view / split-screen video layout — ✅ — 1-1 video switch between full view and side by side.
- [ ] Live AI captions in calls (and share them with the peer) — ⛔ — Zalo AI service; consent setting — L — yes — str_call_transcript*, str_setting_consent_caption
- [ ] Video beauty filter (skin smoothing) — ❌ — local video processing — M — adapted — str_call_filter_btn_tip, ZVideoFilterManager — left: not done: needs a video processing stage; lower priority.
- [x] "Turn up the volume?" prompt in noisy places — ✅ — offered once when the background stays loud for six seconds (zalor's own threshold); doubles the call's playback — S — adapted — str_call_boost_*
- [ ] Official Account calls (in and out, DTMF keypad, "OA does not take calls") — ❌ — M — yes — str_call_calloa_*, KeyboardDTMFView, `zrtc_peer_play_dtmf`, fields `withOA`/`showDtmf` — left: no PC signalling known for OA calls.
- [x] Minimised call over other apps (PiP / bubble) — ✅ — desktop: "Small window" in a call opens a second window kept on top (most Wayland compositors ignore that), with mute, camera, hang up; the window also stays when the main one is closed to the tray. Android: picture in picture on leaving the app during a call (not for a file picker or a permission question), with the same buttons. Neither has been tried on a real desktop session or phone — M — adapted — str_setting_call_mini_mode, FloatingVideoCallView
- [ ] Custom ringtones, waiting background, ringback from a song library — ⛔ — Zing MP3 VIP / zStyle paid — L — yes — str_call_rbt_*, str_call_ringtone_setting_zing_mp3. FLAG money
- [ ] Phone integration: system call screen, full-screen incoming, hardware/headset buttons, Bluetooth/speaker routing — ❌ — L — android-only (MANAGE_OWN_CALLS, USE_FULL_SCREEN_INTENT, BLUETOOTH_CONNECT, FOREGROUND_SERVICE_PHONE_CALL) — CallConnectionService (s03), zm.voip.service.CallService
- [ ] Call shortcut on the home screen, `tel:` handling, "call with Zalo" from phone contacts — ❌ — M — android-only (READ/WRITE_CONTACTS) — str_shortcut_call_*, CallIntentHandlerActivityAlias
- [ ] Caller ID / missed phone-call notice and SIM call history sync — ❌ — L — android-only (READ_CALL_LOG, READ_PHONE_STATE) — setting_sync_history_call_title, setting_noti_miss_call_title. FLAG privacy: uploads phone call data

Adding a person to a 1-1 call: not found on Android 26.12.01. `ZmInCallActivity` has no add-partner control; add-partner exists only in `GroupCallActivity`. Not listed as an Android gap (PC parity item stays open).

## B. Group calls

- [x] Join an ongoing group call that never rang this device — ✅ — the group's call line now offers Join and sends 12043 (`docs/re/calls.md` §10.8); never exercised live. Fake backend does not simulate group calls.
- [ ] Start a group call with chosen friends, without a group — ❌ — from the Messages "+" menu; zalor starts only from a group — M — yes — CreateGroupCallZView from MainTabView (`extra_source_call`), str_call_groupcall_select_list_title — left: 12433 needs a group id; how a group-less call is asked for is unknown.
- [x] Speaker view vs grid view — ✅ — switch at the top of a connected group call (window at least 560 wide).
- [ ] Mute one participant locally; remove a participant (host) — ❌ — native calls exist; a visible menu item was not confirmed — S — yes — `group_call_peer_mute_partner_audio`, `group_call_peer_kick_partner` — left: local mute done (right-click a tile); removing a member has no known request.
- [x] Per-member outcome notices (busy, declined, no answer, unreachable, unsupported, blocked, lost connection) — ✅ — on the member's tile with "Ring again", and in the conversation when nobody joined; codes read from Android, unverified on the PC session (`docs/re/calls.md` §10.12) — S — yes — str_call_partner_*_incall_noti_text
- [ ] "Turn camera on when joining?" preview — 🟡 — zalor previews on the incoming prompt, not on join from the banner — S — yes — str_gc_preview_camera_* — left: the banner has 'Join' and 'Join with video'; no preview before joining.
- [x] Communities: may call only owner / deputies — ✅ — a member of a community with a hidden member list rings the owner and deputies only — S — yes — str_hide_members_group_call_for_other

## C. Notifications

- [x] Separate switches and previews for 1-1 and group messages — ✅ — under the master and preview switches in Settings > Notifications, kept on this device — S — yes — setting_chat_11_title, setting_noti_group_title, setting_preview_chat_11_title
- [x] Mute a conversation but keep exceptions (@me, @all, reminders) — ✅ — already built: chosen per chat in the chat row's menu, kept on this device (Android's storage not traced) — M — yes — str_mute_chat_advance_except_*
- [x] Reaction notifications ("X reacted to your photo") — ✅ — switch in Settings > Notifications; only for messages loaded in this run (the event names just the message id) — S — yes — str_noti_reaction_content*
- [x] Mute call notifications from chosen friends — ✅ — Settings > Notifications list (at most 100): no ringtone or notification, the call bar still shows. Kept on this device (Android syncs setting 44 over its socket). No suggestion banner — S — yes — str_call_setting_notif_except*, SettingMutedCallersView
- [x] Friends' birthday reminders as notifications — ✅ — once per run and day, when the friends list loads; switch in Settings > Notifications — S — yes — setting_noti_birthday_title, str_setting_notify_me_about_friend_birthday
- [x] Banner "message / call notifications are off" with one-click re-enable — ✅ — strip above the chat list with Turn on; closing it hides it until the next start — yes — str_tab_msg_banner_notify_message_call_muted, str_banner_notify_cta_unmute
- [ ] In-app message banner while another chat is open — ❌ — S — yes — setting_noti_in_app, InAppNotificationView — Left: on desktop the system notification already shows for chats other than the open one
- [ ] Friends' new feed / story notifications, per friend exceptions — ❌ — depends on the timeline feature (other area) — M — yes — setting_noti_feed_* — Left: depends on the timeline, another area
- [ ] Android notification stack: channels, direct reply, bubbles, full-screen call, background connection — ❌ — L — android-only (POST_NOTIFICATIONS, FOREGROUND_SERVICE_*, RECEIVE_BOOT_COMPLETED) — manifest, str_setting_message_bubble_chat
- [ ] Zalo's push (wake a killed app) — ⛔ — FCM registration tied to Zalo's app; an unofficial client cannot use it — L — no — ZaloFirebaseMessagingService

## D. Settings

- [ ] Chat and list font size — 🟡 — zalor has whole-UI zoom only — S — yes — str_setting_font_size_* — Left: whole-UI zoom covers most of it
- [x] Open a chat at the last-read or newest message (setting) — ✅ — switch in Settings > General, off by default (newest); on, a chat with unread messages opens at the first of them. Kept on this device (Android's is server setting 40) — S — yes — str_setting_display_msg_*
- [x] Auto-convert voice messages to text — ✅ — switch in Settings > General; received voice messages are converted as they are shown (Zalo AI endpoint, unverified) — S — yes — str_convert_voice_to_text_automatically
- [x] Auto-play voice messages in sequence — ✅ — switch in Settings > General, off by default, kept on this device — yes — str_setting6, server setting id 1 (AutoReceiveVoice)
- [x] Enter sends vs newline toggle — ✅ — switch in Settings > General; off, Ctrl+Enter or the send button sends — yes — setting_enter_send_msg_title
- [x] Send photos in HD by default — ✅ — switch in Settings > General — S — yes — setting_photo_hd_title
- [x] Detect QR codes in photos (with a switch) — ✅ — a photo opened in the viewer is searched on this device and a 'QR code in this photo' button shows what it says (desktop only); switch in Settings > General, on by default — S/M — yes — setting_privacy_auto_qr_photo
- [ ] Settings synced with the account — 🟡 — zalor syncs privacy keys and mutes; Android writes generic numeric settings (stickers suggest 19, suggestions 20, theme 31, labels 38, font 54, 2FA 43, ...) — M — yes — `j820.s(id, value)`, gfv.s3 cmd 271 — Left: the numeric settings go over Android's own socket
- [ ] Bank-card / payment-card suggestions when typing account or invoice info — ❌ — S — yes — str_setting_opt_in_out_bank_card_csc, setting_privacy_parse_invoice_card. FLAG money — Needs user decision (money)
- [ ] AI data consent page (voice-to-text, captions) — ❌ — S — yes — str_hint_setting_consent, SettingConsentView — Left: the consent is recorded by the server and its wire is not traced

## E. Privacy

- [ ] Block calls only (keep messages) — ❌ — separate blocked-callers list — S — yes — title_setting_block_call, setting_hint_block_call. Wire not traced — Left: wire not traced
- [ ] "Find me by username" friend-request source — ❌ — zalor has phone, QR, group, name card — S — yes — setting_friend_request_view.xml (str_username_tittle) — Left: not among the settings zalor's session can read or write (`setting/me` keys of PC); Android's wire not traced
- [ ] Tell friends about my birthday (switch) — ❌ — zalor has birthday visibility only — S — yes — str_setting_notify_friend_about_my_birthday — Left: not among the settings zalor's session can read or write (`setting/me` keys of PC); Android's wire not traced
- [ ] Email and profile-detail visibility — ❌ — S — yes — str_allowViewEmail, str_allowViewUserDetails — Left: not among the settings zalor's session can read or write (`setting/me` keys of PC); Android's wire not traced
- [ ] Stranger-scam warnings in chats from strangers — ❌ — S — yes — str_stranger_warning_prompt, str_scam_alert (trigger is server or client logic, not traced) — Left: trigger not traced
- [ ] Timeline / story privacy: stranger comment and photo access, visible period, hide a friend's posts, block from my stories — 🟡 — zalor only has "block from my feed" — M — yes — setting_privacy_block_story, setting_privacy_hide_timeline, str_limit_feed_visible_* — Left: depends on the timeline, another area; wire not traced
- [ ] Auto-add friends from the phone book — ❌ — L — android-only (READ_CONTACTS) — str_setting_auto_add_friend. FLAG uploads contacts
- [ ] Manage third-party apps that message you / have access — ❌ — S — yes — setting_privacy_app, game_center_manage_block_apps_activity_title — Left: not among the settings zalor's session can read or write (`setting/me` keys of PC); Android's wire not traced

## F. Security

- [ ] Logged-in devices list, log out one device, log out all others, recently logged-out list, "report this device" — ❌ — parity says PC has none; Android does, over the socket — M — yes — str_history_login, str_btn_logout_all, HistoryLoginView, cmd 1980 (list) / 1981 (log out). FLAG can sign you out everywhere — Left: cannot work on zalor's session. Android asks over its own TCP socket with its own session key, and neither PC nor web has any device-list request
- [x] Two-step verification on / off — ✅ — Settings > Privacy > Account security, confirmed first; PC request with the code step, behind `unverified-api`, never tried live (PC itself points to the phone for turning off) — S — yes — str_2fa_login_*, cmd 271 (43, value). FLAG lockout
- [x] Change login password; set one if the account has none — ✅ — same card, confirmed first; PC request (`/api/update/password`, `checkHasPassword`) read from the bundle, not Android's, behind `unverified-api`, never tried live; the server's password rules are not shown — S/M — yes — str_settingPassword, ChangePasswordView, SetPasswordView, `/api/login/setPassword`, `/api/login/isSetPassword`. FLAG lockout
- [ ] Emergency account lock (optionally disabling the password) — ❌ — S — yes — str_btn_lock_account, `/api/register/lockAccount` params `phone_num, token, lock_account_token, disable_password`; token and password use the same cipher as H4. FLAG destructive — Needs user decision (destructive); its token and password cipher is not recovered either
- [ ] Security checkup (open and resolved issues) — ⛔ — rendered by the Zinstant runtime (embedded) — L — yes — SecurityHubZinstantView, str_des_security_checkub
- [ ] Unlock app lock with fingerprint / face — ❌ — zalor: passcode only — M — adapted (Android USE_BIOMETRIC; Linux fprintd) — str_descheckBoxUseFingerprint — Left: adapted build (fprintd) not done
- [ ] Confirm a PC / web QR login from this client and manage trusted devices (phone role) — ❌ — L — android-only for scanning (CAMERA) — PcLoginView, cmd 81, str_content_popup_limit_trusted_device. FLAG account takeover surface — Needs user decision (account takeover surface)

## G. Account management

- [x] Several accounts: add and switch — 🧪 — as parity — L — yes — str_add_account, SwitchAccountView — Built (docs/accounts.md): one account connected at a time; not tried against Zalo
- [ ] Create a username (once, irreversible) — ❌ — 6-20 characters; zalor only searches by username — S — yes — str_create_username_*. Wire not traced — Needs user decision (irreversible); wire not traced
- [ ] Change phone number (notify friends) — ❌ — OTP by SMS or call — L — adapted — str_change_phone*, `/api/register/allowChangePhoneNumber`, status cmd 515. FLAG account loss — Needs user decision (account loss)
- [ ] Link / change / unlink email (OTP) — ❌ — M — yes — str_setting_email_*, str_email_otp_*. Wire not traced — Left: wire not traced
- [ ] Delete account (reason, password, grace period, cancel) — ❌ — M — yes — str_delete_account_*, `/api/update/deactivateAccount`. FLAG destructive — Needs user decision (destructive)
- [ ] Request a copy of account information — ❌ — S — yes — str_account_security_item_account_info_title. Likely a web page; not traced — Left: wire not traced
- [ ] Verify account identity — ⛔ — identity check flow (likely embedded or third-party; not traced) — L — adapted — setting_verify_account_title. FLAG government ID

## H. Wire shapes (the ones zalor's docs said need a capture)

Android sends call signals as socket commands (`RequestPacket`: version 1, sub 3, `uid` = own id, cmd = signal number), little-endian. The server presumably maps them to PC HTTP signals and controls; that mapping is inference. Source: `defpackage/cbt.java`, parser `b630.K(cmd, json)`, dispatch `jvd.java` / `q8t.java`.

H1. Hold / resume (`q8t`, `o8t`, `m8t`, `yat`)
- Send 411 (hold) or 413 (resume): `i32 peerId, i32 callId, i32 0`. On `error_code` 0 the sender holds (or resumes) its local audio.
- Receive 411 / 413: `{error_code, data:{id, status, needACK, ...}}`; `id` = callId.
- Server setting `settings.supportResumeCall`. PC wrappers send only `{toId}`; `callId` may be needed too.

H2. Voice to video
- Request 412: `i32 peerId, i32 callId, i32 0`.
- Reply and peer push, same cmd: `data:{id, config, status, needACK, msg}`. Reply `status` != 0 means refused (`msg` shown). `config` is an opaque string given to the media engine (`zrtc_peer_switch_to_video_call(isCaller, config)`); its content is not visible in Java.
- Peer: if `needACK`==1 send 423 `i32 0, i32 callId, i32 412`; then prompt. Accept: camera on, engine `switch_to_video_call_answer(true)`.
- Accept / decline and camera state go as 421: `i32 peerId, i32 callId, i32 type (1 on, 0 off), u16 len + string, i32 reason`; reason 10 = accepted, 11 = rejected, 13 = camera toggle, 15 = blocked.
- Gate: `enableA2V` in the 401 reply and in the incoming request.
- PC counterpart is probably `/api/voicecall/requestaudio2video` (12056). PC names signal 412 `holdresp`, but Android's 412 is the video switch, so do not equate the two numberings for 412 without a capture.

H3. Two-factor authentication (`r1m.java:436`, `ken.java`, `j820.java`)
- Cmd 271: `u16 settingId, u16 value`. Enable = (43, 1). The current value arrives in account settings as id 43.
- Disable presumably (43, 0) after verification; not seen.
- Server flags `2fa_setting.{enable_entrypoint, enable_biometric}`. The PC endpoint is `/api/update/setting/2FA`; its params remain unknown.

H4. Change / set password (`gfv.K2`, `ChangePasswordView`)
- `POST <register domain>/api/login/setPassword?` params `phone_num, old_password, new_password, error_code_fallback=1, login_type, login_type_id`; without `old_password` when none is set or after reset.
- Passwords are `eb20.c(MD5(CoreUtility.a + phone), password)`: AES with characters 5..21 of the MD5 hex as the key. `CoreUtility.a` is a native-supplied value that was not recovered, and this differs from zalor's PC cipher (`zalo-proto/src/password.rs`). PC `/api/update/password` still needs a capture.

H5. Group join, cmd 457 (zalor 12043 "values unknown")
- `i32 callId, i32 hostCall, i32 userId, u8 0 (status), i32 srcJoinCall, i32 0 (audiostate), i32 videostate, u16 len + data`. Order matches the PC keys.
- From the chat bubble `srcJoinCall` = 101; `callId`, `hostCall` (`hostId`), `data` (`extraData`) come from the bubble action JSON `{members, extraData, callId, hostId}`.

H6. Group add member, cmd 456 (zalor 12435 `data` was inferred)
- `i32 (hat.q, probably callId or calleeId), u16 len + session, i32 y, i32 hostCall, u8 callType=1, u16 len + data, u16 len + partners` (`["id"]`).
- `data` = JSON `{rtpAddress, rtcpAddress, rtpAddressIPv6, rtcpAddressIPv6, data:"{hostCall, maxUsers, groupName, groupAvatar, groupId}"}`.

## Additions of zalor's own

- Call history as its own list (Tools menu, Settings > Calls): all, missed or one chat, with call
  back. Built from the call lines of the loaded chats, so it goes as far back as they do.
- Settings > Calls checks the microphone, speaker and camera before a call.
- A broken or changed sound device is opened again without ending the call; a network change gets
  the call a new socket (whether Zalo's relay follows it is unverified; a group call whose media
  stops arriving after one ends after ten seconds).
