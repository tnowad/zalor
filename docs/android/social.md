# Android gap list: social (timeline, stories, video channel, profile, contacts, discovery)

Sources: Zalo Android 26.12.01 (static only), zalor = /home/coder/zalor-wt/winfix. Status: ❌ missing, 🟡 partial, ⛔ paid / third party / embedded runtime.
Fit: yes / adapted / android-only / no. Sizes assume the transport in "Blocker" already exists.

## Blocker to settle first (affects timeline, stories, comments, reactions, albums)
Android sends these as **binary commands on its mobile chat socket** (raw TCP, app-layer crypto, login as a mobile client), not as REST
(`defpackage/h2a.java`, `de9`, `tpj`, `ji5`, `m330`; `docs/re/socket-transport.md`). zalor speaks the PC/web websocket. Whether that
websocket answers these cmd ids is **untested [I]**. If it does not, the choices are a mobile-type session (risk: it can displace the phone
and get the account flagged) or not doing the feed. Spike this before planning any item marked (S) below, "(S)" = needs the socket.
The same applies to a future zalor Android build. The video channel (REST) and contact/privacy calls do not depend on it.

## Contacts and friend discovery
- [ ] Scan a QR code (camera, or from a picture) — ❌ — Android scans to add friend, join group, open link; zalor only shows "My QR code" (and already confirms nothing by scanning). Desktop: decode an image file, clipboard or screen grab; camera on Android needs CAMERA — M — adapted — STR qrcode_scan_qrcode, qrcode_gallery; `zqrcode`, ScanQRCodeView — **Left: another agent owns QR reading.**
- [ ] My QR: save, share, change/revoke the code — 🟡 — zalor shows it (`friend/mget-qr`), no save/share/change — S — yes — qrcode_save_to_gallery, qrcode_share, qrcode_change_code_warning; MyQRView — **Save and copy done (click the code, the picture viewer opens). Change/revoke left: no call read for it.**
- [x] "Allow them to view my activities" choice when sending/accepting a request — ✅ — zalor sends and accepts without it — S — yes — friend_request_allow_view_activity; SettingAllowViewSocialView — **Done: box on send and accept; unticked sends `friend/feed/block` afterwards, as the PC does (unverified).**
- [ ] Reject all requests / delete several or all suggestions — ❌ — zalor dismisses one at a time — S — yes — suggestfriend_ask_to_delete_all; `/api/friend/rejectall`, `/api/friend/removeallsuggest` — **Left: `rejectall`/`removeallsuggest` are signed with mobile-login keys; looping single rejects would be automation.**
- [ ] Least-interacted friends review (no contact 90 days; bulk unfriend or block from activities) — ❌ — ACCOUNT RISK if bulk unfriend is unthrottled — M — yes — relation_review_*; RelationReviewView — **Left: needs full message history to be truthful, and bulk unfriend needs a user decision.**
- [ ] Phonebook sync: upload contacts, find friends from them, "From phone contacts" list, filter strangers — ❌ — zalor has no address book. READ_CONTACTS; sends third parties' numbers to the server — L — android-only (desktop could import vCard: adapted) — PhoneBookView; `/api/contact/{submitContact,getCurrentPhonebook,discoverContact}` on tapi.api.zaloapp.com — **Left:** android-only; sends other people's numbers.
- [ ] Zalo entries in the phone's contacts app, write alias back to phonebook, auto-add phonebook friends, "you deleted N numbers, unfriend?" — ❌ — WRITE_CONTACTS, GET_ACCOUNTS, sync adapter — M — android-only — `service.SyncService`, alias_sgg_save_to_phonebook, suggest_delete_friend_*, setting_privacy_auto_add_friend_from_native_phone_book — **Left:** android-only; sends other people's numbers.
- [ ] Invite non-users by SMS / from phonebook — ❌ — uses the server's SMS quota; spam ban risk — S — android-only — invite_sms_title; `/api/sms/{getListInvitationMsg,getQuota,sendInvite}` — **Left:** needs user decision (bulk SMS).
- [ ] People nearby (list, gender/age filter, visibility), nearby groups and OAs — ❌ — location permission; publishes own position — L — android-only (desktop coarse location: adapted) — nearby_*; UserNearbyListView, OANearbyZView; socket cmd 504 (S) — **Left:** android-only; publishes own position.
- [ ] Friend radar (scan people around) — ❌ — parity notes `/api/lan/*` shapes unknown; sends hardware addresses — M — android-only — friend_radar, friend_radar_desc — **Left:** android-only; needs user decision (sends hardware addresses).
- [ ] Official Accounts: follow from profile, followed list, bot info — 🟡 — zalor has block/unblock and profile; follow is over socket (S) — M — yes — suggest_func_follow_page; `km` FollowOAProfile cmd 623 — **Left: follow goes over the mobile socket.**
- [ ] Close friends badge/list — ❌ — Android shows the badge in birthday hub; the management screen was not found [I] — S — yes — birthday_hub_friend_birthday_close_friend_badge; key "isclosefriend" — **Left: answer shape of the PC call (`getclosedfriends`) not read.**

## Profile, cover, birthdays
- [x] View a profile picture / cover full size — ✅ — zalor's profile avatar is not clickable (`contacts/profile.rs` allocates it with `Sense::hover`) — S — yes — profile_avataralbum — **Done: profile dialog avatar (`profile/avatar`, unverified) and cover open in the viewer.**
- [ ] Profile cover: show, change, "change cover" from an album — ❌ — zalor has no cover at all — M — yes (upload shape not traced) — profile_changecover; ProfileBaseView, PreviewUpdateCoverView, ProfileCoverBottomSheet — **Showing done (profile dialog and account window). Changing left: upload shape not traced, the PC has no such call.**
- [ ] Bio / "About me" (view and edit) — ❌ — parity says PC has none; zalor shows only the status line of others — S — yes — bio_hint, bio_view_title; UpdateUserInfoBioView — **Left: Android saves it over its socket and reads it with mobile-signed HTTP (`ext-profile`); not reachable from this session.**
- [ ] Avatar history: list, reuse, delete old pictures — ❌ — endpoints are in zalor's table only, nothing calls them — S — yes — `/api/social/avatar-list`, `del-avatars`, `reuse-avatar` — **List, view and reuse done (unverified). Delete left: needs user decision (deletes server-side history).**
- [x] Report a person from the profile page — ✅ — zalor reports from the chat-list row menu only — S — yes — profile_reportabuse — **Done: in the profile dialog, when there is a chat with the person.**
- [ ] Extended info (hometown, school, company, position, relationship) — ❌ — may be legacy strings [I]; `GET_EXTRA_PROFILE` is live — S — yes — profile_hometown etc.; `/api/v1/ext-profile` on profile-userplatform.zaloapp.com — **Left: `ext-profile` needs the mobile-signed scheme.**
- [ ] Username: see and create — ❌ — zalor searches by username but never shows or sets one; creation screen not traced [I] — S — yes — des_username_title, btn_create_username — **Seeing done (profile dialog and account window). Creating left: screen and call not traced.**
- [ ] Birthday hub: month calendar, recent/upcoming, message or sticker shortcuts — 🟡 — zalor has a birthdays page and e-card; no calendar, no "past" list — S — yes — BirthdayHubView, BirthdayCalendarView — **Added "Recent birthdays" (7 days). Month calendar left.**
- [ ] Birthday wishes memory (wishes received, by year, delete) — ❌ — zalor has none — M — yes — birthday_memory_*; BirthdayMemoryView — **Left: where Android gets the wishes was not traced.**
- [ ] AI birthday card / send a gift — ⛔ — AI service; gift MOVES MONEY — M — no — birthday_hub_friend_birthday_send_card_button, ..._send_gift_button — **Left:** AI service; the gift moves money.
- [ ] Profile music — ⛔ — Zing MP3 (third party) and zStyle (paid) — M — adapted — profile_music_* — **Left:** third-party and paid.
- [ ] zStyle profile themes, call background, decorated avatar/frames — ⛔ — paid, zinstant/mini-app runtime — L — no — feed_style_*, decorate_your_avatar; `ZBProfileCoverView`, `/zapps/...` — **Left:** paid.

## Timeline (diary)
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

## Stories and status
- [ ] View friends' stories bar and viewer (24 h) (S) — ❌ — zalor has none — L — yes — StoryViewPager, StoryBarZinstantItemView; friends' stories fetch is socket cmd 1341 (`ilp` parses `story[]`), see `docs/re/social-feed.md`
- [ ] React or reply to a story (reply goes to chat) (S) — ❌ — zalor has none — M — yes — story_reaction_*, story_message_template
- [ ] Post a photo/video/text story, with stickers/doodle (S) — ❌ — upload file on desktop; camera on Android (CAMERA) — L — adapted — StoryRepositoryImpl, Story{Photo,Video,Status}Operation; cmd 1799 (text status story)
- [ ] Emoji status ("New status") shown on friends (S) — ❌ — zalor has none — S — yes — update_emoji_status_success, story_owner_create_emoji_status_prompt; `bua` cmds 10290, 10291
- [ ] Who saw / reacted to my story, delete, save, re-post to timeline (S) — ❌ — zalor has none — M — yes — story_no_views_yet, story_save_this_story, story_post_on_timeline
- [ ] Story audience and hide-from list (S) — ❌ — zalor has none — M — yes — story_privacy_*, StoryBlockedListView
- [ ] Story archive (S) — ❌ — zalor has none — M — yes — story_archive_*; StoryArchiveView
- [ ] Highlights on profile (S) — ❌ — presence inferred from class only [I] — S — yes — StoryHighlightView
- [ ] Story music and ads — ⛔ — Zing MP3 / ads — M — no — story_music_*, story_ads_*

## Video channel (Zalo Video)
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

## Flags
- Money: birthday "Send gift"; bank/QR wallet strings near QR scanning (scan results can lead to payment).
- Government ID: none of the above; `nfc` package and "Citizen Identity Card" send are outside this area, check the wallet/eKYC audit.
- Ban risk: a second mobile-type login for the socket; automated likes/comments/follows; bulk unfriend; SMS invites; phonebook upload of others' data.
- KYC gate: Vietnamese accounts may be refused timeline access until verified (social_kyc_error_*); handle that error.
- Not listed: "Matches" (people_discovery_*) dating strings exist (also in a lookup table, `n4l`) but no screen was found; likely retired [I].

## Appendix: endpoints and request shapes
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
