# GIFs: the picker tab, sending, receiving

Source: the PC client, `compact-app-pc.6ed8ac72dac5ca3df561.js` (offsets are into that file) and
`lazy/lang-{en,vi}.*.js`. **[B]** = read in the bundle, **[U]** = not verified on the wire (no
capture; zalor makes no live calls for it), **[Z]** = zalor's own choice.

PC has the feature: the GIF tab of the media dock is live (`render` of the dock, @13164500:
`a&&p.push({text:"GIF",content:d,value:ke.b})`; the tab is hidden only through `exceptTab`).

## 1. The GIF tab (`Le`/`De`, @13149000 .. @13157200)

| Rule | Value |
|---|---|
| Tabs of the dock | STICKER, EMOJI, GIF [B] |
| Search box | `STR_SEARCH_GIF` ("Search GIF" / "Tìm kiếm GIF"), `appearance: rounded`, X to clear, spinner while searching [B] |
| Search trigger | `_searchChange`: text of 0 or 1 character clears the search; otherwise `throttle(_searchGifs, 200)` [B] |
| Search call | `searchGifsByKeyWord("#"+text, search_by_kw_limit=50)` -> `fetchGifsByKeyword(text, offset)` -> `searchGif(keyword, offset)` with the API default `limit` 10 [B]; results cached 24 h (`gif.expired_cache_time` 864e5) [B] |
| Next page | scroll to the bottom: `offset` = items shown [B] |
| No results | `STR_NOT_FOUND` ("No result found" / "Không tìm thấy kết quả") and the empty-list icon [B] |
| Empty box | "Trending" (`STR_GIF_TREND`, "Xu hướng"): `getGifTrending(0, get_trending_limit=50)`, shows `chat_box_gif_trending_limit=50`; scrolling asks `getGifTrending(offset=n)` (limit 10) [B] |
| Recent | `STR_GIF_RECENT` row exists but `getRecentGifs()` returns `[]`: never shown [B] |
| Categories | `getGifCategories`, `getGifByCategory`, `getGifByDictId` (`giphy/cates`, `giphy/gifs`, `giphy/gifsbydict`) are only used by dead `_selectCategory`/`_getGifByCategory` code; `_changeSelectedIndex` has no UI [B]. zalor has none |
| Tiles | `.gif__thumb` 147x65, margin 2, float left (so two to a row at 340 px), background `preview.url`, replaced by `normal.url` once preloaded (`Oe._doWork`) [B] |
| Click | `Ce._sendGif`: `setGifSrc(docked ? SGG_SRC_RIGHTMENU(3) : SGG_SRC_CHATBAR(1))`, `handlerSendGif(item)` [B] |
| `#word` in the input | `_changeMode`/`_searchGif`: typing `#keyword` in the chat input shows a GIF strip above it (`searchGifsByKeyWord`). Not in zalor [Z] |

Provider: the endpoints are `giphy/*` on `apiGifDomain`, which `setEndpoints` sets to the sticker
domain (`sticker-wpa.<zalo host>`, @15490908): Zalo's server proxies Giphy. `guggy/*` (Guggy) is
a second, older provider (`getDefaultGuggies`, `sendGuggy`, `_sendGuggy`); the dock's GIF tab does not use it. Tenor is only the sticker mapping (`sticker/tenor/mapping`, 12015) [B].

### Endpoints (all [U] in zalor)

| Call | Method, path | cmd | Params |
|---|---|---|---|
| trending | `GET {sticker}/api/message/giphy/trending` | 11296 | `{offset, limit, imei}` |
| search | `GET {sticker}/api/message/giphy/search` | 11297 | `{keyword, offset, limit}` |
| categories | `GET .../giphy/cates` | 11294 | `{offset, limit}` (unused) |
| by category | `GET .../giphy/gifs` | 11295 | `{cate_id, offset, limit}` (unused) |
| by dictionary | `GET .../giphy/gifsbydict` | 11299 | `{dic_id, offset, limit}` (unused) |

PC builds the search JSON by string concatenation (`'{"keyword":"'+e+'",...`), so a keyword with a
quote breaks it; zalor escapes it. The answer's `data` has `data_list[]` of GIF objects; the picker
reads `id`, `normal.url`, `preview.url`, `original.{url,width,height}`, `hd.url` (`Oe`, `Ce`, the
`MSG_GIF` mapper @2162638). The exact server field set was not captured.

zalor adds two rows PC does not show: "Favourites" (right click or long press on a tile) and
"Recent" (sent from the picker or `@gif`), both on this device, with a button that pauses
animations and a line saying that a search goes to Zalo [Z].

## 2. Sending a picked GIF

`_sendGif` (@5370208): `addGifsToRecent`, `_sendMessage(conv, MSG_GIF, item)`,
`_clearBoxChatAndClosePopup()`. `MSG_GIF` -> `sendGifv2(toid, clientId, normal.url, original.width,
original.height, "", 0, isGroup, original.url, retry, {src, contentId: id}, ...)` (@14976500) ->
`sendGif` (@15512466):

`POST {file}/api/message/gif` (11292) or `{file}/api/group/gif` (11194), query `nretry`; params
`{thumb: normal.url, width, height, msg: "", type: 0, href: original.url, contentId: id,
[visibility], src, ttl, toid | grid, clientId: String}`. Group: `visibility` before `src`, `grid`
without its `g` prefix. PC puts `params` in the query of an empty POST; zalor sends it as the form
body like its other sends [U]. The answer is the usual `{msgId}` [U]. End-to-end encrypted chats
use `signalProtocolManager` (`sendGif` @13051482): zalor sends `.../e2ee/pc/{message,group}/gif` (docs/re/e2ee.md §5.6), unverified.

A pending message shows at once as a `chat.gif` attachment (`url` = original, `thumb` = normal);
the server's copy replaces it. Retrying a failed one sends the same item again.

## 3. Receiving: how a GIF message is drawn (`we.render`, case `MSG_GIF`, @993890)

- The message is `chat.gif` (`msgType` 7 / 49); `oriUrl` is the animated file, `thumbUrl` a still
  frame, `params` `{width, height}` [B].
- It is a plain `<img src=oriUrl>` (`isGif: true`): the browser plays it at once, in a loop, with
  no pause, play button, "GIF" badge or click action (no `onClick` on the GIF branch; the photo
  branch has `_selectedPhoto`). Over it a `gif-preload` layer with a spinner and the `thumbUrl`
  still shows until the picture has loaded (`!isStopped`) [B].
- Size: `_estimateSize` (@21899188): minimum 160x110, at most 368 high and the chat width (at most
  798) wide, aspect kept; unknown size 368x368 [B]. zalor: `gif_anim::bubble_size`.
- Reply/forward/preview line: `STR_GIF` = "[GIF]" in both languages.
- Saving: the file name ends in `.gif` (`getStoresByMess`, `Gif`, @9076500).

zalor: the media decoder threads decode every frame of a GIF (`gif_anim`), at most 400 px and 32 MB
of frames per GIF (a longer one plays its first part again), 24 animations kept. A delay of 10 ms
or less plays as 100 ms, as browsers do. The loop count of the file is ignored (always loops)
[Z].

## 4. Sending a local `.gif` file

PC (`_uploadImg`, @5384500 .. @5404500): a `.gif` file is a photo with `gifFile` set; it is never
part of an album (`photoBundle` is null for it). `handleGif` limits it to `maxGifSize` = 3 MB
(`sharefile.max_size_gif`); a bigger one is offered as a file: `STR_GIF_OVER_SIZE_PRE`/
`STR_SEND_GIF_OVER_SIZE_PRE` "GIF over 3 MB will be sent as files" / "Ảnh GIF có dung lượng trên 3 MB
sẽ được gửi dưới dạng file." [B]. The send is `sendGifByChunk` (@15511195): first the first frame
as PNG to `POST {file}/api/message/upthumb` (11293, `fileContent`, params `{clientId, imei}`), then
the file in 512000-byte chunks to `{file}/api/message/gif` (11292) or `{file}/api/group/gif`
(11194), query `type=1`, params `{clientId, fileName, totalSize, width, height, msg, type: 1,
thumb: <upthumb url>, checksum, totalChunk, chunkId, toid | grid}` [B] [U].

zalor still sends a local GIF through the photo upload unchanged (`real/attach/photo.rs`, up to 3 MB, no
album) and refuses a bigger one with a message. The `upthumb` + chunked `gif` path and the
"send as file" fallback are not implemented [Z].
