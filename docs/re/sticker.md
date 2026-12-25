# Stickers in the PC client (`compact-app-pc.6ed8ac72dac5ca3df561.js`, offsets are characters)

## Picture and animation (`StickerAnimation`, @728500..@736500)

- Still: `stickerWebpUrl ?? stickerUrl` (`_getStickerThumbUrl`). Sheet: `stickerSpriteUrl` when `ext == WEBP` or `totalFrames > 1` (`_getStickerUrl`).
- The sheet is `totalFrames` square frames side by side: `background-size: n*totalFrames px n px`, `background-position: -frame*n px 0` (`render`).
- `start()` (@731429) steps one frame every `duration || 250` ms; `duration` is the frame interval. `autoStop` counts rounds and `stop()` after `interation` (5) rests on frame `fkey`.
- `_loadSprite` only loads a sheet that has a `checksum`; zalor plays sheets without one too (the live answer had `checksum: null`).
- `_playSticker`: plays when `stickerSpriteUrl && (totalFrames >= 2 || WEBP)`, else the still.
- In a message (`StickerMessage`, @3112000): 130 px, `autoPlay`, `interation: 5`, no bubble. Pointer enter plays again (`_playWhenMouseOver`). A click calls `showStickerSet({stickerId, id: cateId})`; the context menu has "View sticker set". Details come from `getStickerIfNotExist(catId, id)` (`sticker_detail`).
- In the panel: 65 px, `autoPlay: false`, plays on hover (`_playWhenMouseOver`) and stops on leave.

## Panel (`chat-box-sticker`, @13090500..@13140000)

- Search box (`STR_SEARCH_STICKER`), debounce 500 ms, `searchSticker(kw, 40)`, results cached per keyword; no result shows `STR_NOT_FOUND`. Arrow keys move the focus (+-4 / +-1), Enter sends.
- One list: label rows 24 px, sticker rows 81 px (65 + 8 + 8), 4 per row; sections: Recent (`STR_STICKER_RECENT`), then a section per pack. Bottom bar 40 px: Recent icon (only when not empty), 44 px pack icons, prev/next arrows, store button. A click scrolls to the section; the scroll position selects the icon.
- Recent: local per user (`getRecentMediaItems`), most recent first; sent stickers and own stickers from the phone enter it (`addStickerToRecentList`); stickers with `effectId`/`extInfo` do not.
- Store / manager (`STR_DOWNLOAD_MORE`, `STR_STICKER_MANAGER`): `category/list/v2`, `personalized/update`. zalor has neither.

## Sending

`sendSticker` (@15543469): `{stickerId, cateId, type, clientId, imei}`, tracking adds `zsource` and, for a suggestion, `suggestKeyword`, then `ttl`, then `toid`/`grid`. Endpoints 11154 `/api/message/sticker`, 11165 `/api/group/sticker`. `zsource` = 100 + enum (`Anfm`): suggestion 101, recent 102 (emoji panel), panel 105, search 108, store 121. The bubble is optimistic (`msgType` 36 client side). A quoted sticker shows the sticker picture and the tag `STR_STICKER` ("[Sticker]").

## Suggestions while typing (`StickerSuggestionHandler`, @18193619)

- `suggest/keywords` (11740, `{imei}`) gives `{keywords, word_search}` (`initSuggestStickerData`).
- `getSuggestionFromSentencesV2` (@20733177): the whole text (trimmed, lower case, or diacritics stripped) must be a keyword, at most `word_search` words, not starting with `#`, no line break.
- `suggest/stickers` (11741, `{keyword, gif:1, guggy:0, imei}`) gives `sugg_sticker: [{cate_id, sticker_id}]`; the first 4 are shown (`DEFAULT_SUGGEST_SSG_LEN`), 65x78 cells in an 88 px strip above the input. Sending one clears the input.
- Setting "Sticker suggestions" (`STR_SETTINGS_STICKER_SUGGEST`).

## Store, pack list and favourites (zalor)

- Store: `category/list/v2` (12020) gives `{dataUrl, cs, data, exCateIds}`; zalor reads the file at `dataUrl`, else `data`, and drops `exCateIds`. Entries are read as pack info (`id, name, iconUrl, totalImage`) **[inferred from PC's built-in entry]**. The file's `cs` checksum is not checked (its salt was not read). PC sends an encrypted empty string as `params`; zalor sends an empty object.
- Pack list changes: `personalized/update` (11746) with `{version, sticker_cates, imei}`, applied to a fresh `personalized/list`.
- Favourites are local to this computer.

All unverified on the wire.

## Kept on this device (zalor's own, nothing sent)

`my-stickers/<uid>.json` (favourite stickers, GIF favourites and recents, hidden sets, the pause
choice) and `own-stickers/<uid>.json` (stickers made from a picture, PNG, at most 60 of 512 KB).
Both are removed at sign-out, are not part of "clear cache" and are in zalor's backup.

- Hidden sets are left out of the panel on this device only; the account's list is unchanged.
- **Own stickers have no documented form.** The bundle's "own stickers from the phone" (recent
  list) and the AI/photo stickers were not read, so zalor sends one as an ordinary photo
  (`message/photo_original`, JPEG): a transparent background arrives white, and the other side
  sees a picture, not a sticker.
- The panel's search also matches stickers already loaded, by their text or set name, without
  Vietnamese marks. In a chat that may be end-to-end encrypted (`State::may_look_up` is false),
  typed words go to `sticker/search` or `giphy/search` only on Enter or "Search Zalo".
- Animations: paused when the person says so, else with "reduce motion"; a paused sticker or GIF
  plays while pointed at. Nothing is redrawn for them in a window that is not visible.

## Not done in zalor

Sharing a pack, full-screen sticker effects, AI/photo stickers, voice stickers, the popup's gear button, the on-device suggestion model.
