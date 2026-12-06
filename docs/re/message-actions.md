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
reactions and pins). The backend is `apps/zalor/src/real/actions.rs`. The model side is
`crates/zalor-model/src/state/msg_actions.rs`.

## 1. Forward

| | Value |
|---|---|
| Several 1-1 targets | `POST {file}/api/message/mforward`, command 12440 [V] |
| Several group targets | `POST {file}/api/group/mforward`, command 12442 [V] |
| One target (not used by zalor) | `/api/message/forward` 11199, `/api/group/forward` 11818 [V] |
| E2EE variants | `/api/e2ee/pc/message/forward` 16012, `/api/e2ee/pc/group/forward` 16112 [V], not used |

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
cached message to a deleted type (`MSG_DEL_EVERYONE`, `uidSenderDel`). zalor only sends
`onlyMe` 1.

Realtime: **[N]** no realtime event for "deleted for me on another device" was found in the
bundle (no `delete_msg`-like control `act`, only recalls with `content.deleteMsg`). The phone
sync has a `chat.delete` type (33, `sync2/convert.rs`) which suggests deletions travel with the
message sync. zalor's model applies `ClientEvent::MessageDeleted` whatever its source (the
confirmation of its own delete, or a future mapping); the wire mapping for other devices is
open.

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
`State::search` lists the matching messages oldest first. The bar (`search_bar.rs`) goes to the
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

- Decoders: **WAV** (own code) and **MP3** (`nanomp3` 0.2, MIT OR Apache-2.0, a safe pure-Rust
  port of minimp3). Output through `cpal` (already in the tree for calls), resampled linearly to
  the device.
- **AAC (ADTS and M4A), AMR and Ogg Opus have no decoder.** AAC is what Zalo voice messages
  usually are. The usual pure-Rust decoders are `symphonia-codec-aac` / `symphonia` (MPL-2.0),
  and `deny.toml` allows MPL-2.0 only for named crates (`option-ext`). **Proposal, not done:**
  add `{ allow = ["MPL-2.0"], crate = "symphonia" }` and the same for each `symphonia-*` crate
  used (`-core`, `-codec-aac`, `-format-isomp4`, `-bundle-mp3` if wanted), MPL being file-level
  copyleft and the crates unmodified, then add a `Decoder` for AAC in `decode.rs`. AMR has no
  permissive pure-Rust decoder known; Ogg Opus would need an Ogg demuxer (`ogg`, BSD-3) in front
  of `opus-pure` (BSD-3, already used by calls) and is a small addition.
- A voice message that cannot be decoded keeps the old behaviour: a click downloads it and opens
  the system's player, and the card says so.

Video stays on the **external player**. A permissive path exists in principle (`mp4` crate, MIT,
for the demux and `openh264`, BSD-2, already in the tree for calls), but the audio track is AAC,
so the picture would play silently without the symphonia exception above, and a player also
needs frame pacing, A/V sync, seeking and a controls bar. It is a follow-up once the AAC
decision is made.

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

zalor (`widget_card.rs`) parses that subset (flex rows and columns, width/height/max-width,
padding and margin, colours, font size and weight, corner radius, aspect ratio, images), lays it
out (cards are at most 360 points wide) and paints it, light and dark. The document is fetched
through the model like pictures (`FetchMedia`); until it arrives, and when the download or the
parse fails, the card keeps its fallback line and buttons. Rows holding a widget are measured
again when a document arrives (the row height key follows the widget registry's revision).
Links in the document are not followed yet (the official client's overlay opens the post).

## 10. Fonts

Segoe UI is proprietary and is **not** bundled. `system_font.rs` looks for it among the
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
6. Voice: play an MP3 voice file if any exist; an AAC one should open the system player.
7. Widget: open an Official Account chat with a `chat.webcontent` message; the card should draw
   like the phone's, and fall back to its text when offline.
