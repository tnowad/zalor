# Message types: wire shapes and zalor's mapping

This file covers every chat message type the official client renders: its wire `msgType`, the
shape of its `content`, and the zalor body it becomes. The parser is
`crates/zalo-client/src/content.rs`, and `crates/zalor-backend/src/real/map/body.rs::body` turns its result
into a `zalor_model::MessageBody`. Every message goes through that one path:

- history (`getrecentv2`);
- realtime messages (cmd 501/521 `msgs[]`/`groupMsgs[]`);
- phone-synced (Sync V2) history, which `sync2::to_group_msg` first converts to the web shape (§4).

**How each claim was established:**

| Tag | Meaning |
|---|---|
| **[B]** | Read in the PC bundle `compact-app-pc.6ed8ac72dac5ca3df561.js`. Offsets are approximate byte offsets; the code was reimplemented, not copied. |
| **[P]** | Prior art, zca-js / zcago (MIT). |
| **[D]** | Seen in the user's own data. Only key names and counts were inspected, never values or ids. |
| **[L]** | Checked live with read-only GETs. |

## 1. Inventory

**Where the PC client parses types [B]:**
- `normalizeMessageType` (~5262121) maps the wire string to the client's numeric type.
- `_normalizeMessageJSON` (~938900) normalises `content`.
- Unknown strings become `MSG_UNKNOWN` (-3).

**Common to every row:**
- `params` is a JSON **string** inside `content` unless noted. The parser accepts it either as a string or as an object.
- The "num" column gives two numbers: the client's internal type first, then the wire `cliMsgType` (used in `quote.cliMsgType` and when sending).

| wire `msgType` | num (client / wire) | `content` keys read | zalor body |
|---|---|---|---|
| `webchat` | 1 / 1 | a string; or `{title, params}` when formatted (`params.styles`). Top level: `mentions`, `quote`; on send, `textProperties` | `Text`, or `RichText` (styles and mentions from the composer's parser, the quote from `content::parse`; drawn by `composer::styled::message_job`) |
| `chat.photo` | 2 / 32 | `title` caption; `href` normal; `thumb`; `params{width, height, hd, rawUrl, convertible:"jxl", group_layout_id, id_in_group, is_group_layout, total_item_in_group}` | `Attachment{Image}` (`url`, `thumb_url`, `full_url`, `album`) |
| `chat.doodle` | 5 / 37 | as photo; `href` may come as `oriUrl` | `Attachment{Image}` |
| `chat.gif` | 7 / 49 | `href` (.gif), `thumb` (.png first frame), `params{width, height, fileSize}` | `Attachment{Gif}` |
| `chat.video.msg` | 18 / 44 | `href` (mp4, no extension), `thumb` (jpg poster), `params{duration` ms, `video_width`, `video_height`, `video_rotation`, `fileSize}` | `Attachment{Video}` |
| `chat.voice` | 3 / 31 | `href` (AMR or AAC), `params{duration` ms, `fileSize}` | `Attachment{Voice}` |
| `share.file` | 19 / 46 | `title` file name; `href`; `params{fileSize` (string), `fileExt`, `checksum`, `fType` (2 = folder), `tWidth`, `tHeight}`; `thumb` | `Attachment{File}` |
| `chat.sticker` | 4 / 36 | `id`, `catId`, `type` | `Sticker` (URL in §3) |
| `chat.recommended` + `action` `recommened.link` (sic) | 6 / 38 | `title`, `description`, `href`, `thumb`, `params{src, mediaTitle, tWidth, tHeight, ...}` | `Link` |
| … `recommened.user`, `.vip` | 6 / 38 | `params` = the user id (plain string), `title` name, `thumb` avatar, `description` = JSON `{phone, qrCodeUrl}` | `Contact` |
| … `recommened.calltime`, `.misscall`, `.calling`, `.receivecall`, `.groupcall` | 6 / 38 | `params{duration` s, `calltype` (1 = video), `isCaller`, `reason}` | `Call` (outgoing = sent by us) |
| `chat.location.new` | 17 / 43 | `params{latitude, longitude}`, `title`, `description`, `href` (map), `thumb` (static map) | `Location` (card and dialog; `href` is not opened, `thumb` only from Zalo's hosts). **Unverified** live |
| `chat.livelocation` | 32 | `params` latitude and longitude as above (**unverified**); duration and sharing id not traced | `Location` with `live` |
| `chat.msg.update` | 44 | `action` `live.location.end`, `params{globalMsgId, lat, long, ...}` | no message: ends that live location in place (same sender only). Other actions ignored |
| `group.poll` | 26 / – | `action` `create`, `vote`, `update` or `close`; `params{pollId, question, msg}` | `Poll`: a card for create, a centred line for the other actions |
| `chat.todo` | 2506 / – | `action` `todo.*`; `params.item.content` | `Todo` |
| `chat.ecard` | 25 / – | `title`, `description`, `href`, `thumb`, `params{previewTxt}` | `Link` card |
| `chat.list.action` (Official Account templates) | 21 / – | an array of items `{title, description, href, thumb, type: l.a.header.*}` | `Link` card from the first titled item |
| `chat.webcontent`, `chat.webcontent.v2` (zinstant) | 52, 53 / 52, 61 | `zinstant_data`, `params.customMsg.msg{vi, en}` | `Notice` (the `customMsg` line), else `Unsupported` |
| `webchat` with `action` `msginfo.actionlist` | -1909 | `params{msg{vi, en}, highLightsV2, actions, iconUrl}`; reminders and calendar events | `Notice` |
| `chat.undo` | 20 / 45 | `{globalMsgId, cliMsgId, deleteMsg}`; realtime turns it into `UndoEvent` | the target becomes `Recalled` (`ClientEvent::MessageRecalled`) |
| `chat.delete` | 33 (phone sync) | live: an array `{uidTo, uidFrom, globalDelMsgId, clientDelMsgId, type, actionType}`, a delete made on another device (docs/re/message-actions.md §2); synced: `params.custom_message` | live: `MessageDeleted` / `MessageRecalled`; synced: `Notice` (line) or `Recalled` |
| anything else | -3 | – | `Unsupported{msg_type}` row: "Unsupported message (type X)". Content that is a plain string is shown as text. |

**Seen in the bundle, but no rendering in zalor:**
- `chat.vanish` (-28): a tombstone, shown as "[Message was deleted]" (`unsupported_text`).
- `chat.delete.everyone` (-27): falls to `Unsupported`.
- `chat.e2ee.replace` and `chat.reaction`: control-only.

**Searched for in the bundle and not found as `msgType` strings:** `chat.link`, `chat.forward`, `chat.call`, `chat.calendar`, `chat.bankcard`, `chat.qr.transfer`. Bank cards and templates appear to be zinstant cards (inferred). zalor still parses `chat.link` like `recommened.link`.

**Bodies that used to render badly, found by surveying the account's synced store (counts only):**
- Photo and video captions were parsed but never drawn. The bubble now shows `Attachment::caption()` under the picture (`message_log/`); synced captions come from the attachment `title`, else from the phone's `[Photo] caption` line.
- `chat.delete` (phone type 33): `params.custom_message.msg` has a `%1$s` placeholder; it is now filled from `highLightsV2` ("An removed this message").
- `recommened.link` without `title` (music links): `params.mediaTitle` and `artist` give the title and text, else the site.
- A finished call is logged twice: by the client when the call ends, and by the server as `recommened.calltime` / `.misscall`. The model merges them into one line (same direction, within two minutes; `State::ingest`, `State::call_ended`).
- Still plain: `chat.sticker` rows the phone synced without an id or URL (4 of 111; nothing to fetch) and `chat.webcontent` zinstant cards (shown as their fallback line; the layout needs `data_url`).

**Forwarded messages:** the bundle has no forwarded flag on received messages [B], so zalor shows no "forwarded" label.

### Group system notices

Group events are **not** chat messages. They arrive as cmd 601 controls with `act_type` `group` and an `act`, plus `data`:

- `data` fields: `groupId`, `sourceId` (the actor), `updateMembers[{id, dName}]`, `groupName`, `avt`. [B, P]
- The PC client turns them into a client-only `MSG_GROUP_NOTI` row (-6).
- zalor does the same: `content::group_event_text` makes a centred `Notice` with a local id `ev:<actionId>`. The model never uses that id as a paging or read cursor.

**Acts zalor shows:**
- membership: `join`, `leave`, `remove_member`, `block_member`;
- group info: `update` (rename), `update_avatar`, `new_link`, `update_setting`;
- admins: `add_admin`, `remove_admin`;
- pins: `new_pin_topic`, `pin_message`, `unpin_topic`, `update_pin_topic`;
- board: `update_board`, `update_topic`.

Join requests and other acts are logged and skipped. In synced history, these events come as phone type 20 (`msginfo.actionlist`) with the phone's own rendered line.

### Message-level fields

- **`quote`** has these keys:
  - `ownerId`, `globalMsgId`, `cliMsgId`, `cliMsgType`, `ts`, `fromD`, `ttl`;
  - `msg`: the quoted text;
  - `attach`: a JSON string of the quoted content (`thumbUrl`, `thumb`, `href`, `title`, `params`).

  zalor shows a quote block (sender, one line, thumbnail) above the reply text.
- **`mentions`** is a list of `{uid, pos, len, type}`. `uid` `-1` with `type` 1 means @All.
  - `pos` and `len` count **UTF-16 units**. The parser converts them to `char` indices.
- **Text styles** are `{styles:[{start, len, st}], ver}`. `st` is a comma list:

  | Token | Meaning |
  |---|---|
  | `b`, `i`, `u`, `s` | bold, italic, underline, strikethrough |
  | `c_<rrggbb>` | colour |
  | `f_<n>` | font size (13 small, 18 big) |
  | `lst_1`, `lst_2` | list (ignored) |
  | `ind_<n>` | indent (ignored) |

  Where the styles sit depends on the source:
  - on receive they are in `content.params` (the object form of `webchat`) [B];
  - on send, in `textProperties` [P];
  - in Sync V2, in an `rtf` attachment's `params` [D].

## 2. The user's data (counts only)

### Sync V2 store

The store is `~/.local/share/zalor/history/<uid>/`: 54 conversations and 2 850 messages [D]. Each message is a phone numeric type plus `meta.attachs[0]` with `{type, title, href, thumb, description, params, action}`. For non-text types, `content` is the phone's preview string (for example `[Photo] caption`, or the system line).

| phone type | count | → wire name | notes |
|---|---|---|---|
| 0 text | 1559 | `webchat` | 382 with mentions, 259 with quotes, 24 formatted (`rtf`) |
| 3 photo | 733 | `chat.photo` | 732 are JPEG XL (`convertible:"jxl"`); 112 are in albums (`group_layout_id`) |
| 4 photo | 2 | `chat.photo` | |
| 10 sticker | 68 | `chat.sticker` | stores from before this change lack `id`/`catId` (§4) |
| 12 recommended | 206 | `chat.recommended` | 169 `recommened.link`, 13 `.calltime`, 22 `.misscall`, 1 `.groupcall`, 1 `.user` |
| 19 video | 5 | `chat.video.msg` | |
| 20 system | 59 | `chat.system` | `msginfo.actionlist` |
| 22 file | 6 | `share.file` | |
| 23 gif | 7 | `chat.gif` | |
| 24 | 6 | `chat.link` | zinstant `customMsg` / `item` cards, shown as notices |
| 26 poll | 149 | `group.poll` | create 12, vote 127, update 9, close 1 |
| 33 delete | 1 | `chat.delete` | `custom_message` line |
| 36 undo | 49 | `chat.undo` | recalled |

Running the new parser over the whole store gives:

| Result | Count |
|---|---|
| Text | 1 559 (401 with spans, 259 with a quote) |
| Photo | 735 (112 in albums; every URL now `.jpg`) |
| Link | 169 |
| Poll | 149 (12 cards, 137 lines) |
| Stickers | 68 |
| Notice | 65 |
| Recalled | 49 |
| Call | 36 |
| GIF | 7 |
| File | 6 |
| Video | 5 |
| Contact | 1 |
| Unsupported | 1 (a type-24 card without a line) |

### Server history

Read-only `getrecentv2` for 40 groups returned 10 `webchat` messages and 1 `chat.photo` [L]. The server filters most of this account's group history. No 1-1 history comes from the server.

## 3. Media: why photos and videos did not show, and what fixes it

**Root causes:**

1. **Every non-text message became text.** `map::incoming` built `MessageBody::Text(m.preview())`, so a photo showed as `[chat.photo] …` and a video as `[chat.video.msg]`. Nothing ever asked for an image. The UI already had image and file widgets, but only the fake backend used them.
2. **Photos are JPEG XL.** Zalo stores photos as `…/jxl/<..>.jxl` (`convertible:"jxl"`, 732 of 733 synced photos) [D]. The `image` crate cannot decode JPEG XL, so fixing (1) alone would still give broken pictures.
   - The PC client swaps between `/jpg/<..>.jpg` and `/jxl/<..>.jxl?jxlstatus=1` depending on a feature flag [B].
   - The CDN serves the same picture as baseline JPEG at the `/jpg/…jpg` path: HTTP 200, `image/jpg`, `FFD8FFE0` [L]. Changing only the extension returns the JXL bytes again [L].
   - `content::displayable_url` makes that rewrite and drops `jxlstatus`. It applies to photo, thumbnail, hd and quote thumbnails.
3. **Sync V2 dropped the picture data.** The sync convert built `{title, href, thumb, description}`, losing `params` (sizes, hd, album, duration) and `action`. `meta_json` also dropped sticker `id`/`catId`. The whole attachment is now kept.

**CDN requirements [L]:**
- `photo-stal-*.zdn.vn`, `f*-zpg-r.zdn.vn`, `video-stal-*.dlmd.me`, `file-stal-*.dlfl.vn` and `zgif-v*.zdn.vn` all answer a plain GET with no cookies, referer or special user agent. The bundle adds no headers either [B]; images are plain `<img src>`.
- URLs from about a month ago return 404: media expires. zalor shows a warning placeholder, and a 404 download says "no longer on Zalo's server".
- Video `href` is an MP4 (`ftypisom`) served as `application/octet-stream`. Its `thumb` is a JPEG.
- GIF `href` is a GIF and its `thumb` a still frame.

**Stickers:** the PC client asks `sticker_detail` for sprite URLs. Its config fallback is `https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=<id>&size=130`, which answers a PNG without cookies [B, L]. zalor uses that fallback.

**Which URL is used where:**

| Use | URL |
|---|---|
| Inline bubble | `thumb` (photo, video poster, GIF frame) |
| Viewer and Save | `params.hd`, else `href` |

**Decoding:**
- Pictures decode on two worker threads (`zalor-ui/src/media.rs`).
- Inline pictures are capped at 1024 px and viewer pictures at 4096 px.
- The UI thread only uploads finished textures.

## 4. Sync V2 → web shape

`sync2::to_group_msg` turns a synced message into the web shape:

- `content` is the first attachment object as the phone sent it, plus `label`: the phone's preview line.
- `meta.quote` and `meta.mentions` become top-level `quote` and `mentions`.
- An `rtf` attachment's `params` becomes `textProperties`.
- `meta_json` keeps `id`, `catId` and `childnumber` when non-zero.

Synced stores written before this change have no sticker ids. Their stickers show a sticker placeholder until the next sync.
