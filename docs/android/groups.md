# Zalo Android 26.12.01 vs zalor: chat list, search, groups, communities, group tools

Compared with `/home/coder/zalor-wt/winfix`. Strings are keys of `res/values-en/strings.xml`. Static analysis only: REST paths are mostly
obfuscated on Android, so evidence is a string key. Any item that needs a new request also needs its wire shape captured first
(endpoint names marked "zalor table" are in `crates/zalo-client/src/endpoints_table.rs`). Sizes assume the shape can be recovered.
Flags: [MONEY], [ID] government ID, [BAN] account risk.

## 1. Chat list

- [x] Select several conversations for bulk delete, mark read, label, move to Other, leave group — ✅ — "Select conversations" in the row menu (click rows to tick them; no long press); delete and leave ask first; leaving skips groups you are known to own; the list and Strangers rows, not search results — `str_confirm_delete_multi_conversation_msg`, `n_conversations_added_to_label`, `str_ask_to_leave_group_multi`
- [x] "Mentions me" chat-list filter with a look-back window — ✅ — "Mentions me" in the Labels dropdown, looking back 1, 7 or 30 days over the messages zalor has loaded (not the whole server history) — `str_chat_filter_setting_desc`, `latest_mentions_filter_description`
- [x] Mute with exceptions (still notify @me, @all, reminders) — ✅ — "Still notify for" in a muted chat's row menu; kept on this computer only; a chat without a choice follows the global mentions switch — `str_mute_chat_advance_exception_section_title`, `str_right_menu_noti_exception`
- [x] Hidden/locked chats: private notifications — ✅ — confirmed and fixed: a hidden chat's notification says only that there is a new message (no sender, group, text, picture, reply or mark-read), a click shows the window without opening the chat, a call rings without the caller, the tray menu and the notification center leave hidden chats out — `str_desc_locked_chat_suggest_mute`, `str_locked_conversation`
- [ ] Hidden chats: forgot PIN / delete PIN (removes all hidden chats) — ❌ — `hidden_chats.rs` offers open, unhide, change PIN only — S — yes — `str_forgot_pin_hidden`, `str_title_delete_pin_hidden_chat` — left: needs user decision: it deletes every hidden conversation's history on the account (`hiddenconvers/reset`, response shape not read)
- [x] Undo after deleting a conversation — ✅ — optional setting "Undo delete conversation": the delete is sent 5 seconds later, with an Undo button until then; quitting in that time keeps the conversation — `str_private_settings_undo_delete_conversations`, `str_undo_delete_conversations`
- [x] Reaction line in the row preview ("X reacted ...") — ✅ — "X reacted ❤️ to your message" for reactions of others to my messages, live only (not kept over a restart); the row moves up until a newer message — `str_tab_msg_reaction_content`
- [ ] "Recording" and "on computer" indicators — 🟡 — zalor shows typing only (`presence.rs` has no recording state) — S — yes — `str_typing_voice_1_friend`, `str_typing_text_1_friend_on_PC` — left: "on computer" is done (✅, the typing line says it); Zalo PC's realtime protocol has no "recording" activity, so none to show or send
- [x] Banner when message or call notifications are off — ✅ — a strip above the list with Turn on, also when group messages are switched off; closing hides it until restart — `str_tab_msg_banner_notify_group_muted`
- [ ] Upcoming reminder strip on top of the Messages list — ❌ — today's events and reminders from all chats, hideable — M — yes — `str_action_mute_calendar_thread`, `str_instruction_calendar_hide_thread_title` — left: not reached; needs a reminder list per conversation at sign-in (`board/listReminder` is per group), many requests
- [x] Bulk actions on the Strangers folder (delete all, mark all read) — ✅ — "…" menu in the Strangers folder: mark all as read, delete all (asks first) — `str_stranger_delete_all`, `str_mark_as_read_stranger_folder_confirm`
- [ ] Media Box folder for Official Account chats (mark read, delete all) — ❌ — zalor lists OAs as ordinary chats — M — yes — `str_delete_oa_folder_confirm`, layout `item_channel_media_box` — left: not reached; a local folder like Strangers would do
- [ ] Business Box folder — ❌ — separate folder for business chats — S — yes — `biz_box_thread_title`, `str_delete_biz_box_folder_confirm` — left: zalor does not know which chats are business accounts
- [ ] Separate text size for the chat list and for messages — 🟡 — zalor has whole-app zoom only — S — yes — `str_setting_font_section_title_message` — left: not reached; rows and message layout use fixed sizes
- [x] Speed-dial contacts grid — ✅ — a quick contacts strip above the list, marked from a chat's row menu, kept on this computer — `str_contact_menu_mark_speed_dial`, `str_label_grid_speed_dial`
- [ ] Conversation shortcut on the home screen / launcher — ❌ — desktop: `.desktop` file or jump list (zalor has tray top chats); Android: `ShortcutManager` pinned shortcuts — S — adapted — `str_create_shortcut_mini_chat_v2` — left: not reached; needs a launch argument that opens a chat, passed to the running instance (tray top chats cover part of it)
- [ ] Chat bubbles / mini chat over other apps — ❌ — Android Bubbles API or `SYSTEM_ALERT_WINDOW`; desktop counterpart is the already listed "open in own window" — L — android-only — `str_setting_message_bubble_chat`

## 2. Search

- [x] Find a stranger by phone number from the main search box — ✅ — a phone number in the search box offers "Find friend via phone number", which opens Find friend with it; one lookup per click, nothing while typing — `global_search_tab_contact_section_new_friend`, `str_searching_phone_numbers_too_many_times_in`
- [x] Search history: searched keywords, delete all, pause saving — ✅ — keywords of searches that opened a result are listed under the empty box, with Delete all and Pause/Resume saving; kept on this computer — `str_search_global_pre_state_searched_queries`, `str_search_global_ask_pause_search_history`
- [x] Filter search by "mentions" — ✅ — "Mention…" beside the sender filter, in global and in-chat search (@All counts) — `str_prefix_search_filter_by_mention_full`
- [x] Date presets (yesterday, last 7 / 30 days) — ✅ — Yesterday, last 7 days, last 30 days in the date filter — `str_chat_filter_date_last_7_days`
- [x] "Search in" summary: result count per conversation, then open it — ✅ — "Search in" lists the matching messages per chat with counts; picking one shows only its hits — `str_search_global_section_search_in`
- [x] Settings and features as search results — ✅ — a "Settings" section in the search results opens the page that has the setting (main settings only, not every feature) — `str_search_global_section_setting`, `str_search_setting_theme_dark`, `str_search_global_section_feature`
- [ ] Quick access items and "most accessed" before typing — ❌ — user-pinned friends, groups, OAs, utilities — M — yes — `str_search_global_pre_state_quick_access`, `str_search_global_section_top_most_results` — left: pinned friends and groups are the quick contacts strip (✅); OAs, utilities and "most accessed" not reached
- [ ] Find Official Accounts by name / @username — ❌ — discover OAs not yet chatted with — M — yes — `global_search_tab_explore_oa_username_section_title`, `str_search_global_section_discover_oa` — left: needs a server search whose wire shape is not read
- [ ] Phonebook names in search results — ❌ — `READ_CONTACTS` — M — android-only — `str_search_result_from_phonebook`
- [ ] Explore tab / Mini Apps search — ⛔ — embedded web/mini-app runtime — L — no — `global_search_tab_mini_app`

## 3. Groups: joining, members, administration

- [x] Admin deletes another member's message for everyone — ✅ — owner: anybody's; deputy: a member's; within the PC's default 30 minutes; `deletemsg` with `onlyMe` 0; the line then reads as recalled (no separate "Admin deleted" wording), one message at a time. The server flag `enable_DFE_admin` is not read, so the server may refuse — `str_admin_deleted_msg`, `str_delete_multi_for_all_members_message`
- [ ] Membership question: admin sets it, joiners answer it — ❌ — the answer shows in the approval list; zalor approves/rejects without it — M — yes — `str_join_pending_question_title`, `str_msg_mem_join_group`; `joinQuestion` in `bn2.java`, `j6c.java`; layout `group_members_approval_join_question` — left: the PC bundle has no join question and the Android request that sets or answers it is not readable (only the `joinQuestion` field of group info is); needs a wire capture
- [ ] Cancel my pending join request — ❌ — S — yes — `str_cancel_request_group_title` — left: no such request in the PC bundle; the Android one is not readable (needs a capture)
- [ ] "Block from being added to this group again" when leaving — ❌ — zalor's leave has the silent switch only — S — yes — `str_leave_group_prevent_add_setting_title`, `str_checkbox_dont_add_group_again_v2` — left: PC's `group/leave` sends only `grids, imei, silent, language`; the Android request is not readable (needs a capture)
- [x] Owner picks the new owner inside the leave flow — ✅ — the owner's leave dialog has "New owner"; the handover is sent first, and nothing is left if it fails (communities too) — S — yes — `str_leave_group_select_owner_title`
- [ ] Undo "add members" within a time window — ❌ — S — yes — `str_undo_add_member`, `str_undo_add_member_permission_message` — left: no undo request found; a plain remove would post a "removed" notice the official undo may not (needs a capture)
- [x] Group link as QR code (view, save, share) — ✅ — the link dialog shows the QR code and copies it as a picture (paste into a chat or a file; no separate save-to-file) — `str_qr_share_group_title`, `str_group_link_qr_code`
- [ ] Member list details: "Added by X", "Joined via link", Owner/admins and Invited tabs — 🟡 — Members / Owner and admins / Requests / Blocked tabs with role badges. Left: "Added by X", "Joined via link" and the Invited tab (no such field in the group info zalor reads) — S — yes — `str_subtitle_item_group_mem_tab_all`, `str_subtitle_item_group_mem_tab_all_join_by_link`
- [ ] Invited-not-yet-accepted list with "remove invitation" — ❌ — S/M — yes — `str_group_tab_invited_empty_desc`, `str_title_dialog_remove_community_invitation` — left: no list or cancel request found in the PC bundle (needs a capture)
- [ ] Nicknames inside a group — ❌ — visible to every member; admins can lock changing others' — M — yes — `str_nickname_in_group`, `str_nickname_no_permission_set` — left: not in the PC bundle, Android request not readable (needs a capture)
- [x] Block further invitations from a group (and inviter) when declining — ✅ — "Decline and block invitations from this group" in the invitation's menu (`mdel-inv` with `block` 1); blocking the inviter is the profile's block — S — yes — `str_block_invitation_from_group_checkbox_title`, `str_group_invitation_block_invitator_title`
- [ ] Suggested new members — ❌ — server suggestions with one-tap add [BAN: mass adds] — M — yes — `str_suggest_invite_to_group`, `str_msg_toast_add_suggest_invite_member_success` — needs user decision (mass adds)
- [x] "Set as group avatar" from a photo in the chat or gallery — ✅ — "Set as group avatar" in a picture message's menu, for who may change the group's picture — S — yes — `str_set_as_group_avatar`
- [x] "Create group with this person" / new group in common from a profile — ✅ — "Create group with this person" on the profile dialog opens New group with them picked — S — yes — `str_create_group_common_with`, `str_group_in_common_create_group`
- [x] Offer to mute instead when leaving — ✅ — "Mute the group instead" in the leave dialog — yes — `str_msg_leave_group_with_mute_hint`
- [ ] Custom group link — ❌ — choose the link text; eligibility unconfirmed (may be paid/business) — S — yes — `str_custom_group_link_title` — left: no request found; eligibility unknown, may be paid (needs user decision)
- [ ] Open (public) groups: create with category and tags, search, request to join — ❌ — may be retired server-side, check live first [BAN: content warnings] — L — yes — `str_group_discover_title`, `str_msg_hint_search_open_group`, `str_warning_msg_create_discover_group` — needs user decision (ban risk); may be retired server-side
- [ ] Nearby group by a shared code — ❌ — needs location permission — M — android-only — `str_group_rada_description`, `str_group_nearby_title` — left: android-only

## 4. Communities

- [ ] Create a community — ❌ — name, description, owner quota; requires account verification [ID] — L — yes — `str_create_community_title`, `str_title_dialog_ekyc_before_create_community` — needs user decision (identity verification)
- [ ] Upgrade a group to a community — ❌ — 100-member limit popup leads here; verification [ID]; zalor table `/api/group/upgrade/community`, `quota/community` — L — yes — `str_popup_title_limit_group_members`, `str_right_menu_upgrade_to_community` — needs user decision (identity verification)
- [ ] Waiting room before joining a community — ❌ — read, then join to chat — M — yes — `str_community_lobby_hint` — left: the lobby request is not readable (needs a capture)
- [x] Community limits for ordinary members: call only owner/admins, search only own/admin messages — ✅ — with the member list hidden, ordinary members get the call buttons off and only owner, admins and themselves in the in-chat search's sender list — S — yes — `str_hide_members_group_call_for_other`, `str_community_search_msg_hide_members_title_for_other`
- [ ] Leave community: choose new owner, block re-invites, silent — 🟡 — new owner and silent leave are in the leave dialog; "block re-invites" is left (PC's `group/leave` has no such parameter, Android's request is not readable) — S — yes — `str_leave_community_select_owner_title`, `str_leave_community_prevent_add_setting_title`

## 5. Group board, pins, polls, reminders, notes, calendar

- [ ] One pin list holding notes, polls and reminders as well as messages — 🟡 — zalor's banner (`PinBoard` of `PinnedMessage`) holds messages only; notes show "pinned" in their own section — M — yes — `str_pin_this_poll`, `str_pin_this_time_reminder`, `str_pinned_message_and_poll` — left: the banner model carries messages only; pinned notes and messages are together on the board's Pinned tab; pinning a poll or reminder is not offered
- [x] Reorder pins (drag and drop) — ✅ — adapted as the PC does it: "Pin to top" in a group pin's menu (`board/pin/update`, not tried live); no drag and drop, and 1-1 pins cannot be reordered — `str_edit_pin_board_title`, `str_btn_done_reorder_pin_board`; layout `edit_pin_board_layout`
- [x] Quick "Remind" on a message: in 1 hour, later today, tomorrow; for me or everyone — ✅ — "In 1 hour", "Later today" and "9:00 tomorrow" chips in the form the message's Remind opens; "Everyone" / "Only me" picks who — S — yes — `str_remind_chat_msg_item_hour_later`, `str_btn_remind_pin_msg_group`
- [x] Reminder audience "Only me" in a group — ✅ — "Only me" in the group reminder form, sent as PC's `onlyMe` (not tried live) — S/M — yes — `str_reminder_notify_for_only_me`
- [x] Create yearly and weekly-on-chosen-days reminders — ✅ — both, sent with PC's `repeatRule` (not tried live) — S — yes — `str_repeat_type_yearly`, `str_repeat_type_weekly_custom`
- [ ] Lunar-calendar reminders — ❌ — repeats by lunisolar date — M — yes — `str_title_lunisolar`, `str_lunisolar_calendar_postfix` — left: the wire form of a lunisolar repeat is not known (needs a capture)
- [x] Reminder icon picker and timezone conversion note — ✅ — eight icons in the reminder form; a time-zone note when the computer is not on UTC+7 — S — yes — `str_group_reminder_emoji_picker_title`, `str_timezone_info_msg_convert`
- [ ] "Remind to vote" / "Remind to respond" — ❌ — nudges members who have not answered — S — yes — `str_remind_vote_poll_btn`, `str_remind_response_event_btn` — left: no such request found in the PC bundle (needs a capture)
- [ ] Send an existing poll or reminder into the chat again — 🟡 — polls: "Send to group again" in the poll's details (`poll/share`, not tried live). Reminders are left: no share request for a reminder was found in the PC bundle — S — yes — `str_poll_send_to_group_v2`, `str_msg_info_share_poll`, `str_msg_sb_share_time_reminder`
- [x] Poll: list of who has not voted — ✅ — "Not voted yet (n)" in the poll's details, when the voters are known (not anonymous) — S — yes — `str_poll_num_not_yet_vote_text`, `str_poll_option_not_yet_vote`
- [ ] Poll that forbids changing the vote — ❌ — not in `PollDraft`; show it and confirm before voting — S — yes — `str_msg_poll_lock_change_vote`, `str_poll_confirm_cannot_change_votes` — left: PC's poll create has no such field, the Android one is not readable (needs a capture)
- [x] Board screen with tabs (all, pinned, polls, notes and reminders) — ✅ — "Open the board" in a group's info panel: All, Pinned (messages and notes, read only), Polls, Notes and reminders, Calendar — M — yes — `str_board_tab_all_title`, `str_group_board`
- [ ] Calendar: month view of reminders across chats and per group — 🟡 — per chat: the board's Calendar tab (month grid, repeats included, a day's reminders). Left: one calendar across chats, which needs every chat's reminder list loaded (many requests) — L — yes — `str_calendar_titlebar`, `str_group_board_tab_calendar`; layout `group_calendar_overview_layout` — left: not reached (large)
- [ ] Group and personal anniversaries — 🟡 — a yearly reminder now does this and shows on the board's calendar; no separate "anniversary" kind — S (after calendar) — yes — `str_create_anni_event`, `str_calendar_create_new_anniversary`
- [x] Add a Zalo event to the system calendar — ✅ — "Add to calendar" on a reminder writes an `.ics` file and opens it in the calendar app — S — adapted — `str_calendar_event_to_native_desc`, `str_add_to_zalo_calendar`
- [ ] Follow Official Account event feeds in personal or group calendar — ❌ — niche — M — yes — `str_oa_event_following_title_group` — left: niche, request not readable
- [ ] Group memories (weekly old photos from chosen groups) — ❌ — low value, may belong to the media audit — M — yes — `str_media_store_mange_group_memory_title` — left: low value; belongs to the media audit

## 6. Birthdays

- [ ] Birthday hub extras: upcoming and recent, send sticker or message from the list, month view — 🟡 — zalor has a Birthdays page and the chat card — S/M — yes — `str_birthday_hub_friend_birthday_send_sticker_button`, `str_birthday_hub_friend_birthday_incoming_label` — left: not in this pass (birthdays)
- [ ] Settings: remind me of friends' birthdays; show mine to friends — 🟡 — zalor has the birthday visibility privacy setting; reminder switches not found — S — yes — `str_setting_notify_me_about_friend_birthday`, `str_setting_notify_friend_about_my_birthday` — left: not in this pass (birthdays)
- [ ] Archive of birthday wishes received — ❌ — S/M — yes — `str_birthday_memory_title` — left: not in this pass (birthdays)
- [ ] AI birthday cards and gifts — ⛔ — AI/shop services; gifts [MONEY] — L — no — `str_birthday_hub_friend_birthday_send_card_button`, `str_birthday_hub_friend_birthday_send_gift_button` — left: AI/shop services

## 7. Money (flag)

- [ ] [MONEY] Bill-split / payment card: show it properly — ❌ — display only ("you're not in this split"); zalor has bank card and account sending, no bill card — S — yes — `str_bill_card_preview_text`, `description_popup_split_bill_deny_transfer`
- [ ] [MONEY] Create a bill split, pay, red envelope — ⛔ — third-party payment service (ZaloPay) — L — no — `str_bill_pay`, `str_split_money`

## Account-ban risk (flag)

Bulk or automated use of: suggested-member adds, invites to strangers or many groups, phone-number lookups, open-group posting.
The Android strings name server limits for these (`str_error_group_add_too_much_strangers`, `str_search_contact_error_reach_limit`,
`str_creator_banned_feature_discover_group`).

## Not listed

Label creation is PC-only on Android (zalor has it). Excluded as present in zalor: pin/mute/unread/hide/labels/Focused-Other/drafts,
group create/clone/link/approval/blocklist/deputies/settings, invitations inbox, poll options zalor already has, notes, join/decline reminders.
Obsolete: 11-digit phone number conversion. Group calls and chat themes are left to the calls and chat audits.
