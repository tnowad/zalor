# Rich text, mentions, replies, stickers and quick messages (composer wire formats)

This note is about what the composer sends and how formatted messages are shown. Sources:

- **PCUI**: the official PC bundle's UI script, `app/pc-dist/compact-app-pc.<hash>.js`.
- **PCW**: the PC request layer, `app/pc-dist/lazy/default-login-main-startup-shared-worker.<hash>.js`.
- **ZCA**: zca-js (MIT), `src/apis/sendMessage.ts` and its siblings.

Tags:

- **[PC]**: read in the PC bundle.
- **[ZCA]**: prior art only.
- **[inferred]**: our reading, not checked.
- **[live]**: confirmed against a real session.

None of the sends below has been seen on the wire by zalor. The code calls them *unverified* (`zalo-client` `api::composer`, feature `unverified-api`).

## 1. Offsets are UTF-16 code units

PC computes every `pos`, `len` and `start` from JavaScript string lengths and DOM range offsets. Examples: `addMention(t, i.length, a)`, `{pos:e.startOffset,len:e.length}`, and the line offsets in the ProseMirror serializer (`a+=e.length+1`). There is no `codePointAt` or `Array.from` in either serializer. **[PC]**

So all offsets are **UTF-16 code units of `message`**:

- An emoji outside the BMP (😀, 👋) counts 2.
- A precomposed Vietnamese letter (ệ, U+1EC7) counts 1.
- A decomposed letter (e + U+0302 + U+0323) counts 3.

zalor stores the wire units in the model (`zalor_model::compose`). The editor converts from char indices when it sends (`utf16_len`, `byte_to_utf16`, `utf16_to_byte`).

## 2. Formatted text: `textProperties`

### Send

`buildParams` and `transformQuoteMessage` add the key **[PC]**:

```
textProperties = JSON.stringify({styles: [{start, len, st}], ver: 0})
```

- It is a JSON **string** inside the encrypted params.
- `st` holds **one or more codes joined by `,`** for one range, e.g. `"b,i,c_db342e"`. PC writes `n.join(",")` **[PC]**.
- zalor sends one entry per range with the codes joined, the same way.
- The newer ProseMirror editor writes `ver:1`. The classic path and ZCA write `ver:0`. zalor sends `0`.
- Formatted text goes to the usual endpoint:
  - group: `sendmsg`, or `mention` when it has mentions;
  - 1-1: `sms`;
  - a reply: `quote`.

### Codes

| `st` | Meaning | Notes |
|---|---|---|
| `b` | bold | rendered at font-weight 500 **[PC]** |
| `i` | italic | |
| `u` | underline | `text-decoration-skip-ink: none` |
| `s` | strikethrough | |
| `c_<rrggbb>` | colour, lowercase hex, no `#` | palette below; black is the default and is not sent |
| `f_<px>` | font size in px | 13 small, 15 medium (default, not sent), 18 large, 20 extra large; rendering clamps to 12..20 |
| `lst_1` | bulleted list | block level: whole lines |
| `lst_2` | numbered list | block level |
| `ind_<n>` | indent | the new codec writes level×10 (`ind_10` … `ind_50`, at most 5 levels); the old renderer uses `n` as px of `text-indent` |

**Palette** (PCUI `{BLACK:"#050a19",GREEN:"#15a85f",YELLOW:"#f7b503",ORANGE:"#f27806",RED:"#db342e"}`). The picker order is red, orange, yellow, green, black. **[PC]**

**Format toolbar**, classic layout, in order **[PC]**:

1. Bold, Italic, Underline, Strikethrough
2. Colour, Font size (Extra large 20, Large 18, Medium 15, Small 13), Clear formatting
3. Bullet list, Numbered list, Indent (Tab), Outdent (Shift+Tab)
4. Undo (Ctrl+Z), Redo (Ctrl+Y)

### Receive

A formatted message arrives with `msgType` `"webchat"`, but `content` is an **object** instead of a string **[PC]** (`updateMessageFormat`):

```
{action: "rtf", title: <plain text>, params: "{\"styles\":[…],\"ver\":N}",
 childnumber: 0, description: "", href: "", type: ""}
```

- Mentions stay in the message's top-level `mentions` array, not in `params`.
- Plain text keeps `content` as a string.
- zalor maps `rtf` content to `MessageBody::RichText` (`crates/zalor-backend/src/real/composer/rich.rs`, `rich_body`). Bad offsets are dropped (`RichText::sanitized`).

### Rendering (PCUI `genStyle`)

Every span gets `white-space: pre-wrap`, and each code adds CSS **[PC]**:

- bold: `font-weight: 500`
- italic: `font-style: italic`
- underline: `text-decoration: underline`
- strikethrough: `text-decoration: line-through`
- size: `font-size: <n>px`, clamped
- colour: `color: #<hex>`
- indent: `text-indent: <n>px; list-style-position: inside`
- `lst_1`/`lst_2`: `<ul>`/`<ol><li>` blocks

Mentions, links, phone numbers and e-mails are tokenized separately over the same text. Mentions are drawn in the mention colour, `#0068FF` in the light theme and `#66A6FF` in the dark theme, and open the profile on click. **[PC]**

zalor's renderer (`crates/zalor-ui/src/conversation/composer/styled.rs`) builds an egui `LayoutJob`:

- **Weight.** Bold uses the semibold face, the closest to weight 500 that zalor bundles.
- **Italic.** zalor bundles no italic face, so italic text sets egui's `TextFormat::italics`, which skews the regular glyphs. **[inferred UI choice]**
- **Lines and colours.** Underline and strike are drawn as egui strokes. Colours are used as sent.
- **Sizes.** Sizes are clamped to 12..20.
- **Lists.** A list line gets a `• ` or `n. ` marker. Indent adds 16 px per level as leading space.
- **Mentions and links.** Mentions are drawn in the mention colour, and links stay clickable.

## 3. Mentions

**Endpoints.** A group text with mentions goes to `POST {group}/api/group/mention`, cmd 11198 **[PC]**. A text without mentions goes to `sendmsg`. Mentions are for groups only.

**Params.** PC `sendMentionMessage` sends:

```
{grid, message, clientId, mentionInfo, language, visibility} + buildParams (textProperties, …)
```

- `mentionInfo` is the JSON **string** `[{"pos":P,"len":L,"uid":"U","type":T}]`, keys in that order **[PC]** (`getRealListMention`).
- `type` is 0 for a member and 1 for `@All`, whose `uid` is `"-1"` **[PC]**.
- zalor does not send `language`; ZCA does not either.

**What a mention covers.** The mention text in `message` is `"@" + display name`, and `len` includes the `@` **[PC]**.

**`@All`.** Its text is `"@All"`. Owners and admins can always mention `@All`. Other members can when **[PC]**:

- the group's visibility is 0 and it has at most `maxMemberMentionAll` members (99 by default); or
- with the community flag on, the group is not a community.

zalor offers it to the owner and admins, and to everyone in groups of at most 99 members.

**Splitting.** PC splits a long text at 3000 characters and re-bases mentions and styles per chunk. zalor does not split. **[PC]**

**Receive.** The group message has `mentions: [{uid, pos, len, type}]` at its top level. **[ZCA]**

## 4. Replies (`qmsg`)

There are two endpoints:

- 1-1: `POST {chat}/api/message/quote`, cmd 11771
- group: `POST {group}/api/group/quote`, cmd 11197

**1-1 params** (PC `sendQuoteMessage`) **[PC]**:

```
toid, message, clientId, qmsgOwner, qmsgId, qmsgCliId, qmsgType, qmsgTs, qmsg, imei
```

**Group params** (PC `sendGroupQuoteMessage`) **[PC]**:

```
grid, message, clientId, language, qmsgOwner, qmsgId, qmsgCliId, qmsgType, qmsg, qmsgTs, visibility
```

**Added afterwards.** `transformQuoteMessage` then adds, in this order:

1. `textProperties`
2. `metaData` (urgency)
3. `qmsgAttach`: a JSON string. It is sent for every non-text quote, and for groups whenever there is one.
4. `mentionInfo`

ZCA also sends `qmsgTTL` and `ttl`.

**Field values:**

- `qmsgOwner`: the quoted message's sender uid
- `qmsgId`: the quoted message's server id
- `qmsgCliId`: the quoted message's client id
- `qmsgType`: the quoted message's `cliMsgType` (PCUI `CLI_MSG_TYPE_*`): text 1, photo 32, sticker 36, video 44, file 46
- `qmsg`: the quoted text (the rtf `title`; `""` for attachments)

**Received.** A reply carries `quote: {ownerId, cliMsgId, globalMsgId, cliMsgType, ts, msg, attach, fromD, ttl}`. **[ZCA]**

## 5. Stickers

Every catalogue call is a GET to the `sticker` domain with `params=<AES>` (catalogue §3.4 captured the requests):

| cmd | Path | Params | Answer |
|---|---|---|---|
| 11745 | `/api/message/sticker/personalized/list` | `{imei}` | `{sticker_cates:[int], version, removeSticker, expired_time}`: the user's packs |
| 11156 | `/api/message/sticker/category/detail` | `{cid}` | `{id, name, desc, totalImage, thumbUrl, iconUrl, iconPreview, …}` |
| 11284 | `/api/message/sticker/category/sticker_detail` | `{"cid":"<id>"}` (string) | `[Sticker]` |
| 11279 | `/api/message/sticker/sticker_detail` | `{sid}` | `Sticker` |
| 11747 | `/api/message/sticker/search` | `{keyword, limit, srcType:0, imei}` | `[{sticker_id, cate_id, type}]` |
| 11741 | `/api/message/sticker/suggest/stickers` | `{keyword, gif:1, guggy:0, imei}` | `{sugg_sticker:[…], …}` (typing suggestions; not used) |
| 12020 | `/api/message/sticker/category/list/v2` | `""` | `{dataUrl, cs, exCateIds, data}` (the store; not used) |

**[live]** A read-only check on 2026-12-06 (key names and counts only) matched these answers for `personalized/list`, `category/detail`, `category/sticker_detail` and `search`. `stickerWebpUrl` and `checksum` came back `null` for a sprite sticker.

`Sticker` has these fields:

```
{id, cateId, type, text, uri, fkey, status, stickerUrl, stickerSpriteUrl, stickerWebpUrl|null,
 totalFrames, duration, effectId, checksum, ext, source, fss, fssInfo, version, extInfo}
```

**Pictures** **[PC]**:

- The panel thumbnail is `stickerWebpUrl ?? stickerUrl`.
- An animated sticker plays `stickerSpriteUrl` when `totalFrames > 1`.
- The fallback is `https://api.zalo.me/api/emoticon/sticker/webpc?size=130&eid=<id>`.
- zalor shows the still picture.

**Send.** The send calls are `SendSticker` and `SendGroupSticker` (api-verification.md).

**Recently used stickers.** These are local only. PC keeps them per user in local storage; there is no server list **[PC]**. zalor keeps them in memory for the session.

## 6. Quick messages ("tin nhắn nhanh")

These are GET calls to the `quick_message` domain with `params=<AES>`:

| cmd | Path | Params |
|---|---|---|
| 12025 | `/api/quickmessage/list` | `{version:0, lang:0, imei}` |
| 12029 | `/api/quickmessage/create` | `{keyword, message:{title, params:""}, type, media?, imei}` (type 0 text, 1 with media) |
| 12026 | `/api/quickmessage/update` | `{itemId, keyword, message, media, type}` |
| 12032 | `/api/quickmessage/delete` | `{itemIds:[…]}` |

**List answer** (**[live]**: same keys on 2026-12-06):

```
{cursor, version, items:[{id, keyword, type, createdTime, lastModified, message:{title, params|null}, media|null}]}
```

The source is **[PC]**, with values from **[ZCA]**. Error 821 means the limit is reached. zalor lists the messages and inserts one when you type `/keyword` or pick it from the toolbar panel. Create, update and delete are not wired.

## 7. Emoji shortcuts

The PC emoji table (webpack module `l/2e`, 1636 entries) has two parts **[PC]**:

- **147 classic Zalo emoticons that map to themselves.** Examples: `:)`, `:d`, `:(`, `:((`, `/-heart`, `/-strong`, `/-ok`, `/-rose`, `_()_`, plus upper-case aliases. The text goes on the wire unchanged; the display tokenizer swaps them for sprite images in the log and in the editor.
- **1489 `:shortcode:` entries that map to Unicode.** These are typing suggestions.

PC keeps the shortcut text on the wire because both clients render it. zalor has no sprite, so it converts the common emoticons to the nearest Unicode emoji **when it displays** a message, and the text it sends is unchanged. That follows PC's wire behaviour. **[inferred UI choice]**

**Emoji picker** **[PC]**:

- Categories: Zalo, People, Nature, Food, Activity, Travel, Objects, Symbols, Flags.
- Recently used: up to 24, stored locally. The picker opens on the Recent tab when there are any.

## 8. Composer toolbar order

The order of PCUI's toolbar **[PC]**:

1. Sticker
2. Photo
3. File
4. Name card
5. Screenshot (and its options)
6. Format (rtf toggle)
7. Quick message
8. Bank card (when `send_bankcard_config.isActive`)
9. More

The More menu has: poll (groups), reminder, note (groups), todo, create text file, then a separator, mark important and mark urgent.
