# Link preview when sending a URL (parity #4)

Source: `~/Projects/zalo-for-linux/app/pc-dist`. `PC@n` is a byte offset in
`compact-app-pc.6ed8ac72dac5ca3df561.js`, `MS@n` one in `lazy/main-startup.37664a5491452dc8e034.js`.
Nothing here was captured live: every request shape is read from the bundle (**unverified**).

## What PC does

1. **Detect** (`_controlPreviews` PC@5373569, `_checkInputLink` PC@5374000). `handleCallbackTextChange(text, pos,
   isPasted, ...)` (PC@16771582) runs on every change of the input and passes `_isPasted`
   (true when the change came from a paste). There is **no debounce**: the guards are
   - a link only counts when a space or a newline follows it (`findFirstUrl(text, allowAtEnd=false)`, PC@18031387);
     a pasted text, or a text that already has a card, accepts a link at the very end;
   - `isLastCheckLinkOfConv`: the link last looked at is not fetched again (so closing the card keeps it closed);
   - a version counter (`_getNewVersion(In.LINK)`): an answer for an older link is dropped;
   - a pending reply (`_quoteBannerData.quote`) closes the card and suppresses detection.
2. **Which link**: the first one. `isMultiURL(text, true, false)` (PC@8961727): with two or more links the card is
   closed and nothing is fetched. A link longer than `max_url_character` (500, MS@1526017 `gq`) closes the card too.
   `findFirstUrl` scans for `scheme://` (267 schemes, PC@2184000), `www.`, or `name.tld` with tld in
   `vn com net info io ai org uk in jp my edu me sg` (PC@2181895); a trailing `, .` and the closer of an open bracket
   are not part of it; a link right after `@` or containing `@` is skipped.
3. **Fetch**: `Ot.c.create(url).do("parse").do("download-thumb")` (MS@1510500..1520700). With the default config
   (`enable_force_parse_link_server: true`, `enable_parse_link_client: true`, MS@1526017) the **server parser** is used
   (`isMatchParser`): `fetchLinkInformation` -> `getLinkInformation` (PC@15506500):
   `GET {file}/api/message/parselink?{common}&params=<AES>`, id 11285, params
   `{link: encodeURI(url) unless already URI-encoded, version: 1, imei}`. Answer (decrypted): `{data: {title, desc,
   thumb, src, media, stream_icon}, error_maps}` (`_H.transformResponse` MS@1510900). It is a failure when
   `error_maps[3]` (document) is 2 (download error), or when there is neither a thumbnail nor both title and
   description; `error_maps[2]` in 0..2 blanks the thumbnail. A failure closes the card (`_closePreviewLink`), the draft
   is then sent as text. The card's href is `getUrlWithHttpProtocol(url)` (`https://` added when there is no scheme).
   (`.pdf` links get the file name as title and the size as description via a HEAD request; zalor does
   not send it, see below.)
4. **Card above the composer** (PC@7070900, CSS `.chat-input-link-preview`): 64 px thumbnail (4 px corners, spinner
   while loading), title (14 px, 500), description (14 px, only when non-empty), site `src` (14 px, information colour),
   close X top-right (`closeLinkPreview`, 24 px icon, 8 px inset). The card has a subtle surface fill, 4 px corners, 8 px
   padding, 12 px gap. Clicking it opens the link. No debounce, no tooltip string.
5. **Send** (`_sendPlainText` PC@5450300): with a loaded card (`linkPreviewData.content`, not `loading`) and a single
   unformatted text item, `_processSendMessage(MSG_LINK_CLIENT, text, mentions, ...)` sends one link message whose
   `msg` is the **whole draft text** (the URL stays in the text). With formatted text or several items the link message
   goes with an empty text and the items follow as text messages. Without a card (closed, still loading, failed) the
   draft is a text message (`MSG_TEXT`, with `paramsExt {containType: 2, shouldParseLinkOrContact: 1}` when it has a
   link, PC@14977300). While the card is still loading PC converts at send time, waiting `max_delay_send_message` = 2 s
   (PC@5430000); zalor sends text instead.
6. **Wire** (`sendLinkMessage` PC@14975071 area / `PC@15537471`):
   - 1-1: `POST {chat}/api/message/link?...&nretry=0` (11286). Params in order: `msg, href, src, title (or href),
     desc, language ("en"/"vi", PC@14347926), thumb, type (media.type, 0), media (JSON text of the media object), ttl,
     toId, clientId, mentionInfo ("")`.
   - group: `POST {group}/api/group/sendlink` (11193): same base keys then `grid, clientId, mentionInfo (JSON of the
     text's mentions), imei`.
   - Encrypted chats use `/api/e2ee/pc/{message,group}/link` (16002 / 16102) with the card's fields encrypted (docs/re/e2ee.md §5.6), unverified.
7. **How a sent link looks**: the server's message is `chat.recommended` / `recommened.link` with
   `{title: <the msg text>, description: <desc>, href, thumb, params: JSON {mediaTitle: <title>, src, type, ...}}`
   (seen in the cached history, `~/.local/share/zalor/history`). PC's card shows `params.mediaTitle` as title,
   `params.src` as site and the description (PC@5073053 `lt`: `title: mediaTitle, src, desc`), the content's `title`
   being the text above the card.

## What zalor does

- `crates/zalor-model/src/message/link_preview.rs`: URL detection port, per-conversation state, the commands and events.
- `crates/zalo-client/src/api/link.rs`: `ParseLink`, `SendUserLink`, `SendGroupLink` (unverified-api).
- `crates/zalor-backend/src/real/composer/link.rs`: the backend.
- `crates/zalor-ui/src/conversation/composer/link_preview.rs`: the card.
- Receive side fix, `crates/zalo-client/src/content.rs` `link()`: the card title is `params.mediaTitle` and the site
  `params.src` (before, the content's `title` - the sender's text, often the URL itself - was the title and the media
  title was the site).

- The text typed with a link stands above its card, pending and received: `LinkPreview::text`, from the content's
  `title` when the card has a media title of its own.
- A `.pdf` link gets its preview from `parselink` like every other link; when the preview has no title, the card
  takes the file name from the address. PC's `HEAD` request (file name and size) is left out on purpose: it would
  show this computer's address to the site for a link in a draft.
- Composing makes no request to the linked host. The draft's card therefore loads no picture whose host is the
  link's own (`OutLink::draft_thumb`); the sent message still carries it, and the log loads it like any picture.

Not done: the delayed conversion at send time; E2EE link messages; the "link preview" settings toggles
(STR_LINK_PREVIEW_CONFIG, STR_SETTING_MSG_PREVIEW).
