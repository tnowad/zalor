# Message actions and the open conversation's extras

Status: 2026-12-06. How the official PC client forwards, deletes and searches messages, adds
group members and draws widget cards, and how zalor does the same. Sources, all read-only and
restated in our own words:

- The PC bundle in `~/Projects/zalo-for-linux/app/pc-dist/` (`compact-app-pc.<hash>.js`, the
  `lazy/` chunks). Reimplemented, nothing copied.
- zca-js (MIT) for the shapes the bundle builds elsewhere (`msgs[]` of a delete).
- The structure (never the content) of the widget documents the official client caches on disk.

Marks used below: **[V]** read in the bundle's code, **[I]** inferred (from zca-js, from the
bundle's other paths, or by analogy), **[N]** not found. **Nothing here was sent live**: no
forward, delete, invite or edit was made against a real account; the request shapes are
unit-tested only (`crates/zalo-client/src/api/message_actions/tests.rs`).

The calls are in `crates/zalo-client/src/api/message_actions.rs` (behind `unverified-api`, like
reactions and pins). The backend is `crates/zalor-backend/src/real/chat/actions.rs`. The model side is
`crates/zalor-model/src/state/message/msg_actions.rs`.

## 1. Forward

| | Value |
|---|---|
| Several 1-1 targets | `POST {file}/api/message/mforward`, command 12440 [V] |
| Several group targets | `POST {file}/api/group/mforward`, command 12442 [V] |
| One target (not used by zalor) | `/api/message/forward` 11199, `/api/group/forward` 11818 [V] |
| E2EE variants | `/api/e2ee/pc/message/forward` 16012, `/api/e2ee/pc/group/forward` 16112 [V], used for new cards, videos and voice messages (e2ee.md §5.6); forwarding a message does not use them |

Into an E2EE chat (a peer on E2EE, a group with sender keys) zalor sends the message again,
encrypted, by its kind, and adds the row itself (the echo of an E2EE send does not come back to the
sending device): a text (and the note) as a new text; photos, files, videos and voice messages
downloaded to a temporary folder (decrypted when they came from an encrypted chat) and sent as new
attachments; stickers, GIFs, links, contact cards and locations from their fields. Other kinds are
refused for those targets. An attachment of an E2EE chat (its URL carries `e2esession`) is not
forwarded to plain chats. **Unverified.**

Params of the multi forward [V: `forwardMultiMessage`, `transformForwardMessage`]:

- 1-1: `toIds` (a list of recipients), `imei`, then the common part. Groups: `grids`, no `imei`.
- A recipient is `{clientId, toUid | grid, ttl}`: a `clientId` that is unique per recipient (a
  millisecond time counted up) and `ttl` 0 [I: key names from zca-js; the bundle builds the
  list in a helper that was not followed].
- Common part, in this order: `ttl` 0 [I], `msgType` (the forward type, below, as a string),
  `totalIds` (the number of recipients), `msgInfo` (a JSON **string**).
- A forward to a single conversation uses `clientId` where the multi forward has `totalIds` [V].
- A forward of a reply or a forwarded message also carries `msgInfo.reference`
  (`{type, data}` from the message's forward log) [V]. zalor does not send it.

`msgType` of a forward (the bundle's `MSGTYPE_FORWARD_*`) [V]: file 1, photo 2, voice 3, gif 4,
video 5, contact 6, location 7, text 8, sticker 9, link 10, group photo 11 (not used).

`msgInfo` per type. Key names come from the bundle's own rebuild of a forward (the E2EE path
reads and rewrites the same object), so they are **[I]** for the plain path:

| Type | `msgInfo` |
|---|---|
| text | `{message}` |
| photo | `{title, oriUrl, thumbUrl, hdUrl, width, height, rawThumbUrl}` (+ `properties`, `fileSize`, `hdSize`, `thumbSize` when known) |
| file | `{url, thumbUrl, fileName, extension, checksum, size, fType}` |
| sticker | `{emoId, catId, type}` |
| link | `{link, linkTitle, linkThumb, linkDesc, message, extData}` |
| contact | `{title, thumb, href, contactUid, phone, qrCodeUrl}` |
| voice | `{voiceUrl, m4aUrl}` |
| video | `{videoUrl, thumbUrl, title, duration, width, height, fileSize}` |
| gif | `{msg, href, thumbUrl, hdUrl, width, height}` |
| location | `{title, desc, lat, lon}` |

zalor builds the item from the message as the server described it (`forward_item`), so the
original must be in the backend's known-messages memory; otherwise the forward fails with a
reason. Calls, polls, cards, notices and recalled messages cannot be forwarded
(`zalor_model::forwardable`). The official client re-uploads a photo or file whose link
expired (`isClone`); zalor does not. The note typed in the dialog is sent as a separate text
message after the forward, to each conversation the forward reached [I: the official dialog
sends the comment as its own message].

## 2. Delete for me

| | Value |
|---|---|
| 1-1 | `POST {chat}/api/message/delete`, command 11779 [V] |
| Group | `POST {group}/api/group/deletemsg`, command 11834 [V] |

Params [V]: 1-1 `{toid, cliMsgId, msgs, onlyMe, imei}`, group `{grid, cliMsgId, msgs, onlyMe}`.
`onlyMe` is `1` for "delete for me" and `0` otherwise. `cliMsgId` is a millisecond time as a
string [I]. Each `msgs[]` entry is `{cliMsgId, globalMsgId, ownerId, destId}` [I: zca-js; the
bundle builds it in a different module].

This is **not** a recall: recall is `message/undo` / `group/undomsg` (`unverified.rs`), removes
the message for everyone and leaves a notice. A delete with `onlyMe` 0 is the official
"delete for everyone" for group admins; the bundle's cache code treats it as an *edit* of the
cached message to a deleted type (`MSG_DEL_EVERYONE`, `uidSenderDel`). zalor sends `onlyMe` 0
only for that admin deletion (`recall::admin_deletable`), `onlyMe` 1 otherwise.

Realtime (other devices): the delete arrives as a **chat message** with `msgType` `chat.delete`
(command 521/522 in the message list, not a control `act`; the phone sync carries the same type as
33). Its `content` is an array of `{uidTo, uidFrom, destId, globalDelMsgId, clientDelMsgId, type,
actionType, msgDelTime}` [B: the PC's message reducer reads exactly these in the `chat.delete` case and
hands them to `_processDeleteMessages`, with the conversation as the group `uidTo` or, for a person,
the end of `uidTo`/`uidFrom` that is not the account]. `type` 1 or 3 deletes the message
`globalDelMsgId`; 2 or 4 deletes the conversation up to it; `actionType` 1 is "delete for everyone"
(the PC keeps a "message deleted" line when its `enable_keep_msg_info_DFE` flag is on). I: the wire
form was not captured (no other device deleted anything while a frame log was open), so the shapes
are the bundle's.

zalor (`crates/zalor-backend/src/real/chat/remote_delete.rs`) intercepts these messages before they reach the log
and maps them: `type` 1 or 3 -> `ClientEvent::MessageDeleted`, with `actionType` 1 ->
`ClientEvent::MessageRecalled`; `type` 2 or 4 is logged and left alone (the list reloads at the next
sign-in). `content` may be an array, a single object, or a JSON string of either. Before this, such a
message would have shown as an empty "recalled" row. In E2EE chats each device's copy of a message
has its own `msgId` and shares `realMsgId` and `cliMsgId`, so `globalDelMsgId` is looked up as this
device's `msgId`, then as a `realMsgId`, then `clientDelMsgId` as a `cliMsgId` (PC's delete falls
back to `cliMsgId` the same way; `KnownMessages::local_id`).

## 3. Edit

**Not supported.** The bundle has no edit endpoint (searched: `message/edit`, `msg/update`,
`modify`, `editMsg`, `chat.edit`, `isEdited`; the endpoint table has none) and no "edited" flag
on messages. The only code named "edit content" (`editContentMessage`) changes a cached message
into a *deleted for everyone* one. So there is no edit action and no "edited" label in zalor.

## 4. Search inside a chat

**No server search.** The endpoint table has no message-search call (only friends, stickers and
recent searches). The PC client searches its own database in a worker (`search-worker`). zalor
does the same over what the model has: the loaded window of the chat, which grows when history
is paged in from the server or the synced store. `zalor_model::search::find_matches` folds case
and accents with the fold every search shares (`zalor_model::text::fold_vietnamese`: Vietnamese,
`đ`, Latin-1 and Latin Extended-A, combining marks) and returns byte ranges; the global search
(chat-list-actions.md §9) is the same module;
`State::search` lists the matching messages oldest first. The bar (`search/search_bar.rs`) goes to the
newest match, Up goes older and pages in more history when the loaded matches run out (up to 20
pages by itself while there is no match at all), Down goes newer, Enter and Shift+Enter do the
same, Escape closes. Matches are highlighted in the bubbles.

## 5. Add member

`POST {group}/api/group/invite/v2`, command 12444 [V: `inviteMemberV2`]. Params [V]:
`{grid, members, memberTypes, imei, clientLang}`. `memberTypes` is `-1` per member picked from
friends [V: the same constant `group/create/v2` uses]. The answer is parsed like group creation:
`error_data` maps an error code to the members that could not be added [I]. The older
`group/invite` (11186) and `group/invite/multi` (12605) exist; zalor uses v2.

## 6. Seen / Received dialog (groups)

Clicking the delivery pill ("Seen by N", "Received") of the newest own message in a group opens
a dialog with All, Seen and Received tabs. Seen is `State::seen_by` (the read marks the model
already keeps). Received is the group's members, from `GroupMembersLoaded`, minus the readers
and the account [I: the official dialog lists per-member delivery from `group/delivered`; zalor
does not fetch that list yet, so "Received" means "members who have not read it"]. The member
list is requested when the dialog opens.

## 7. Voice and video playback

Voice messages play in the app through `crates/zalor-audio`:

- Decoders: **WAV** (own code), **MP3** (`nanomp3` 0.2, MIT OR Apache-2.0, a safe pure-Rust
  port of minimp3), **AAC** and **Ogg Opus**. Output through `cpal` (already in the tree for
  calls), resampled linearly to the device.
- **AAC-LC**, Zalo's usual voice format, decodes with `symphonia-codec-aac` 0.6 (MPL-2.0). It
  reads ADTS files itself (`AdtsReader`); M4A/MP4 files are demuxed by the `mp4` crate (MIT) and
  the raw frames go to the same decoder, with the `AudioSpecificConfig` rebuilt from the `esds`
  box. The user approved adding symphonia on 2026-12-07; `deny.toml` allows MPL-2.0 per crate
  for exactly the four symphonia crates in the tree (`symphonia-core`, `-codec-aac`, `-common`,
  `-metadata`), file-level copyleft, used unmodified.
- **Ogg Opus** (`.opus`, `.ogg`): the `ogg` crate (BSD-3-Clause) splits the pages into packets and
  `opus-pure` (BSD-3-Clause, the call codec) decodes them at 48 kHz; the pre-skip and the header's
  output gain are applied. Mono and stereo (channel mapping family 0) only.
- **Not supported:** **AMR** (symphonia has no AMR decoder and no permissive pure-Rust one is
  known), Ogg Vorbis, HE-AAC (SBR), AAC Main/LTP and more than two channels. These keep the old
  behaviour: the card says "<format> cannot be played here: click to open in the system player"
  and a click downloads the file and opens it in the system's player.

Video messages play in the app through `crates/zalor-video` (MP4, H.264 + AAC):

1. A click on a video in the log (or "Play" in its menu) opens an overlay and sends
   `Command::FetchVideo`. The client downloads to a temporary file (`<open dir>/video/`) with
   `Transport::download`, which streams to disk in chunks, refuses bodies over **256 MB** (from
   `Content-Length` first) and reports progress; the overlay shows a progress bar meanwhile.
   Bigger videos fail with a message that points at the system player.
2. The `mp4` crate demuxes (sample tables from `stts`/`ctts`/`stss`, so seeking needs no scan);
   `openh264` (BSD-2-Clause, already in the tree for calls) decodes the pictures in a thread of
   its own and `symphonia-codec-aac` the sound. `openh264` outputs in decode order, so the pictures
   are sorted by presentation time (B-frames) and a fresh decoder starts at every key frame.
3. **A/V sync follows the audio clock**: the soundtrack is a streaming `zalor_audio::Feed`, and the
   clock is the media time of what has reached the speaker (it stalls on an underrun). A picture
   more than 12 ms early waits, one more than 90 ms late is dropped (at most 8 in a row). With no
   sound card, no sound track or an unsupported one (HE-AAC), or once the sound ran out, the wall
   clock takes over.
4. Controls: play/pause (Space or a click on the picture), a seek bar (click or drag; Left/Right
   skip 5 s; the decoder restarts at the key frame before the target and skips up to it), the
   time, mute and a volume slider (M, Up/Down), full screen (F or double-click). Escape leaves full
   screen, then closes; closing deletes the temporary file. The top bar keeps **Open in system
   player** (also in the message's menu), which downloads the file and hands it to the desktop's
   app as before. A video the player cannot open (not H.264, damaged) shows the reason with
   "Try again" and the system player button.

Limits: no fragmented MP4, no edit lists (a start offset from B-frames is removed, the audio
priming is not), H.264 only (no HEVC), the sound is AAC-LC only, no picture-in-picture, and
seeking inside a very long GOP decodes from its key frame. Third-party licences: README, "Third-party
notices".

## 8. The message log's own behaviours

These are client-side and were not captured; the numbers are zalor's.

- **"New messages" divider.** When a chat is opened with `n` unread, the model remembers `n` and
  puts the divider above the `n`-th newest incoming (non-system) message
  (`State::first_unread`), waiting for older pages when fewer are loaded. It stays while the chat
  is open and goes when it is left. The log still opens at the bottom (the first-frame anchoring
  is unchanged).
- **Scroll-to-bottom button.** Shown when the view is more than 240 points above the bottom;
  its badge counts incoming non-system messages after the newest one the user had in view at the
  bottom ("99+" past 99).
- **Sticky day pill.** The day whose separator pill has scrolled off the top stays at the top;
  the next day's pill pushes it out.
- **Album caption.** The first non-empty caption among an album's photos is drawn under the grid
  in the bubble.

## 9. Widget cards (`chat.webcontent`, zinstant)

The message carries `params.item.data_url` (a CDN link) and a fallback text in
`params.customMsg.msg`. The official client downloads `data_url` and draws it in a web view.
**The download is an HTML document with inline CSS, not JSON** [V: seen in the client's local
cache, structure only]:

- A `<style>` block of class rules (`._z…_N { flex-direction: column; padding: 12px; … }`) with
  a `…--theme-dark` variant per class, `<zinstant-attr-theme>` (JSON of tracking attributes) and
  `<meta name="template">` / `permission` tags.
- A `<body>` tree of `div`, `p` and `img` carrying those classes (plus utility class names with
  no rule, ignored), sometimes with a `style=""` attribute. An `img` has no `src`: its picture
  is the `content: url(...)` of its class. Sizes are in px or %, font sizes are bare numbers
  (`font-size: 15`), `font-weight: medium`, `aspect-ratio: 16/9`, and an absolutely positioned
  overlay `div` is the click target of the whole card.

zalor (`messages/widget_card.rs`) parses that subset (flex rows and columns, width/height/max-width,
padding and margin, colours, font size and weight, corner radius, aspect ratio, images), lays it
out (cards are at most 360 points wide) and paints it, light and dark. The document is fetched
through the model like pictures (`FetchMedia`); until it arrives, and when the download or the
parse fails, the card keeps its fallback line and buttons. Rows holding a widget are measured
again when a document arrives (the row height key follows the widget registry's revision).
Links in the document are not followed yet (the official client's overlay opens the post).

## 10. Fonts

Segoe UI is proprietary and is **not** bundled. `style/system_font.rs` looks for it among the
installed fonts with `fontdb` (MIT) on a thread at startup, and when it is found puts it in
front of the bundled Inter (Inter stays behind it for glyphs Segoe lacks; "Segoe UI Semibold"
leads the semibold family). Nothing is configured; when Segoe UI is not installed, nothing
changes.

## 11. Live test steps

All of these send something; run them on a throwaway account and group.

1. Forward: long-press or open the ... menu of a text message, "Forward", pick one 1-1 chat and
   one group, add a note, Forward. Both chats should show the message and then the note.
   Repeat with a photo, a file, a sticker, a link and a contact card. Look at the log for a
   refused call (`forward failed`).
2. Delete for me: "Delete for me" on an own and on someone else's message; it should leave the
   log and stay gone after a restart and on the phone. Check the other device removes it too.
3. Add member: in a group, the header's add-member button, pick a friend, Add. The member
   count and the chat's system line should follow.
4. Seen by: have a second account read a group message; click "Seen by N" under your newest
   message and check the tabs.
5. Search: open a long chat, search a word without its accents, step with Up/Down, and search
   for something only in older history (the bar should page it in).
6. Voice: play an AAC (M4A/ADTS) and an Ogg Opus voice message in the app (waveform, seek); an
   AMR one should still open the system player. Video: click a video, check the progress,
   sound, seek, volume, full screen and that closing leaves no `video-*.mp4` in the temp folder.
7. Widget: open an Official Account chat with a `chat.webcontent` message; the card should draw
   like the phone's, and fall back to its text when offline.

## 7. Recall and multi-select actions

Bundle offsets are into `compact-app-pc.6ed8ac72dac5ca3df561.js`. **Nothing sent live.**

| Rule | Source |
|---|---|
| Menu entry "Recall" (`STR_RECALL_MSG`, danger) sits before "Delete for me" | `RecallMessage` class 12408862, menu order enum 19357185 |
| Offered while `canRecall`: own message, not a call, not recalled/deleted, not failed/local, younger than `recallMessageMaxTime` | `canRecall` 3320649 |
| Window: 300000 ms default, server `chat.time_undomsg` seconds (86400 in the captured getServerInfo) | 8503759, 8528669 |
| Expired: toast `STR_RECALL_MSG_TOAST_EXPIRED_TIME` "You cannot recall message after $0$" with `getStringTime` (86400 -> "24 hours"; vi "trong vòng 24 giờ") | 5341500, 22791106 |
| 1-1 `POST {chat}/api/message/undo` 11281 `{msgId,toid,clientId,cliMsgIdUndo}`; group `{group}/api/group/undomsg` 11192 `{msgId,grid,clientId,visibility,cliMsgIdUndo,imei}` | `undoMessage` 15594497 |
| Several: `{chat}/api/message/multi_undo` 12115 `{toid,msgs}`, `{group}/api/group/multi_undomsg` 12116 `{grid,msgs}`, `msgs[]` = `{cliMsgId (fresh), cliMsgIdUndo, globalMsgId}` | `undoMultiMessage` 15595619, `MultiRecall.recall` 3320300 |
| Errors: code 211 -> `STR_ERR_UNDO_211`; other code -> `STR_ERR_UNDO_UNSUCCESS (code)`; offline -> `STR_CHECK_NET` | `_recallMessage` 5341500 |
| Own side placeholder `STR_UNDO_MSG` "Message recalled" / "Tin nhắn đã được thu hồi" | lang files |
| Groups: no admin condition for recalling your own message. Admin removal of others' messages is `canDFE` (creator, or admin vs. non-admin non-creator sender; flag `enable_DFE_admin`) via `deletemsg` `onlyMe` 0, within `expire_time_DFE_admin` (default 1800 s). Implemented; the flag is left to the server. | 21949873 |
| E2EE chats use `/api/e2ee/pc/message/undo` 16007, `multi_undo` 16008, `group/undoMsg` 16107, `group/multiUndoMsg` 16108, and for deletes `delete` 16009, `deleteconver` 16010, `group/deleteMsg` 16109, `group/deleteConv` 16110: the plain params on the E2EE host, `destType` 3 added to the 1-1 forms. Implemented (`api::e2ee::e2ee_action`). The `cliMsgId` of our own encrypted sends is kept until zalor exits | `undoE2eeMessage`, `deleteOneOneE2eeMessageV2` |

Selection mode (`SelectMessage`, chat list at 656300 and 579300): bar buttons Share
(`STR_FORWARD`; enabled only when every selected message can be shared), Recall (enabled when
`enable_multi_recall` and `canRecallMulti` and count <= `max_msg_per_recall` 50), Delete (`STR_DELETE`;
> `max_msg_per_del` 50 -> `STR_NOT_DEL_MULTIPLE_MSG`), Cancel. Recall confirms with
`STR_RECALL_SELECTED_MSG` / ok `STR_RECALL_MSG` / cancel `STR_NO`; Delete confirms with
`STR_DELTE_SELECTED_MSG` / ok `STR_DELTE_SELECTED_MSG_BUTTON` ("Delete for me only"). At most
`limit_selected_item` (100) can be selected (`STR_SELECT_LIMIT_MSG_ERR`). Forward-many order is
inferred: oldest first, one `mforward` per message to all targets, then the note once (the original's
batching in `forwardMessages` was not fully followed).
## 8. Recording and sending voice messages

**Zalo PC has no voice recorder.** In the renderer bundle (`compact-app-pc.6ed8ac72dac5ca3df561.js`,
26.11.20): the config sets `isOffVoiceRecord:!0` (offset 8501086, defined and never read);
there is no `MediaRecorder`, `getUserMedia` or `AudioContext`, and no recording string in the en
or vi lang files (only `STR_VOICE_MESSAGE` "Voice message" / "Tin nhắn thoại" and
`STR_CALL_NO_MIC` "Zalo cannot detect microphone on your computer. Please check and retry." /
"Zalo không thể tìm ra micro trên máy của bạn. Vui lòng kiểm tra và thử lại."). So the UI, the
duration limit and the encoder are zalor's choices, modelled on the mobile apps, and only the
wire shape comes from the bundle. [I]

**Since 2026-12-26** zalor uploads the recording as a file and sends it with `forward`, `msgType` 3
(`{voiceUrl, m4aUrl, fileSize}`), the way PC forwards voice (offsets 6128616, 15084757):
a voice message sent when zalor used `voicemp3` ended in HTTP 404. `voice/upload` finishes with the control
`voice_aac_success` (`{amr, aac}`, offsets 15013716, 15017985) and takes `fileType` `aac` or `amr`
only, so zalor's MP3 does not go there. The list below is the earlier reading.

The wire (all **unverified live**):

- `sendVoice(toid, blob, isGroup, clientId)` at offset 15545747 is dead code in the bundle but
  complete: POST `{file}/api/message/voicemp3` (11148) for a user, `{file}/api/group/sendmp3`
  (11169) for a group; the `params` query field is the AES-encrypted JSON
  `{"toid":..,"clientId":..}` / `{"grid":..,"clientId":..}`, `type` is 2 / 11, the body is
  multipart with the audio as `fileContent`, timeout 60 s. No duration field: the server derives
  it. `crates/zalo-client/src/api/voice.rs` builds it.
- The other route, `{file}/api/{message,group}/voice/upload` (12060 / 12063, `getInfoUploadVoiceFromData`
  at 4916148, `uploadMainType` Voice, chunk fields `fileId, checksum, totalSize, clientId, fType`),
  is the chunked asyncfile path for voice. Nothing in the bundle starts it, and its completion
  control is unknown, so zalor does not use it.
- The format: the endpoint is named for MP3, so zalor sends **MP3** (MPEG-1 Layer III, 44.1 kHz,
  mono, 64 kbps CBR, about 480 KB a minute), encoded in pure Rust by `audio2mp3-core` (MIT OR
  Apache-2.0, no dependencies). Received voice is AAC/M4A, which has no permissive pure-Rust
  encoder; Opus in Ogg would work with `opus-pure` (already a dependency) but the server may
  not accept it as voice. If the live check shows the server wants AAC, the encoder is the only
  piece to swap (`zalor_audio::record::encode`).

zalor's behaviour: the toolbar's microphone button starts recording (a click, not a hold); the
bar replaces the composer with cancel, a blinking dot, `m:ss`, a level meter and send. Esc
cancels. Recordings stop at 5 minutes (zalor's limit) and wait for send or cancel; under 1 second
is dropped with a notice. No preview. The pending bubble plays from the recording itself
(`State::send_voice` keeps the MP3 in the media store under `zalor-local:voice/<id>`), so the
card works before the server's copy exists. The microphone is the default input device through
cpal (ALSA, served by PipeWire), with no picker (`zalor_audio::input_devices` is there for one).
No device, a refused or busy device and a stream that dies are reported in the bar or under the
composer.

## 12. Reminder and task from a message

Menu entries `CreateReminder` and `AssignTask` (`STR_CREATE_REMINDER`, `STR_CREATE_TODO`). The PC
offers the reminder on text messages (not in a group whose members may not create posts) and fills
the content with the message; it also reads a time out of the text, which zalor does not. The task
editor gets the selected text, else the message, with the mentioned members as assignees. zalor
offers both on messages with text; the PC also needs the person of a 1-1 chat to be a friend before
it offers a task.

## 13. Quoting a selected part, double-click to reply

PC: with text selected, `QuoteSelectedContent` replaces Reply. The reply is an ordinary quote
(`qmsg` = the whole quoted text) plus `qmsgPartialQuote` = JSON `{"pos","len"}`, UTF-16 units in
that text, widened to whole mentions. At most 3000 bytes may be selected
(`max_quote_size_bytes`, `STR_QUOTE_TOO_LARGE_TO_SEND`). Received quotes carry `partialQuote` (or
`attach.partialQuote`). The PC ships the feature off and turns it on by remote config. zalor does
not offer it in end-to-end encrypted chats, and has no floating "Quote" button.

Double-click (`double_click_reply`, on by default): replies when the double click is beside the
message or off its text.

## 14. Reporting a message

The PC has no "report" entry on a message: its v2 report form about a person (`submitReport`)
lets the reporter attach up to 10 of their messages (`report_v2.max_msg_attach`) and 5 photos.
zalor adds a "Report" menu entry on the other person's messages in a 1-1 chat that opens the
report with that message attached. `POST {profile}/api/report/abuse-v2` (15295), multipart, one
field `params` = URL-encoded AES of `{idTo, objId:"person.profile", reason, content, msgList}`,
`msgList` a JSON string of `{gmi, msg}`; `msg` is the text, a link's title, or the address of a
picture, video or voice (`getContentMessageToReport`). The reason ids are those of the older
form (`reason_obj.person` = 1, 2, 3, 0). Never sent live.

## 15. Message detail

`STR_VIEW_MSG_INFO` ("View details"): sender, time, the message, and for an own message the seen
and received lists (the same roster as section 6).
