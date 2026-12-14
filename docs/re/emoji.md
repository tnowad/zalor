# Emoji: how Zalo draws them, and how zalor gets the same art

Sources: the Zalo PC bundle (`app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js`, read-only),
the Zalo Web page and bundles (`https://chat.zalo.me/`, fetched with plain GETs on 2026-12-06),
and the web capture in `capture-2026-12-06-web-1-ws.md`. **[V]** = verified, **[I]** = inferred.

## 1. What the official clients do

- **[V]** Emoji are not drawn with a font. Text is split into the classic emoticons and Unicode
  emoji (`getListEmoji`, a regex of about 95 emoticon spellings such as `:)`, `:((`, `/-heart`,
  `/-strong`, `_()_`, followed by a generated Unicode emoji regex). Each piece becomes a `<span>`
  whose background is a cell of one sprite sheet.
- **[V]** The config object (same in the PC and web bundles) holds:
  - `emojiImg: "assets/emoji.1e7786c93c8a0c1773f165e2de2fd129.png?v=20180604"`: the 64 px sheet;
  - `emojiXS` / `emojiMD`: smaller copies (`emoji-xs.*.png` 900 x 724, `emoji-md.*.png`
    1366 x 1098);
  - `emojiRC`: `key -> "col row"` (1-based), 2735 keys;
  - `emojiMapPos`: `key -> "x% y%"`, the CSS background position of the same cell;
  - `emojiData` / `emojiDataInvert`: emoticon spellings and aliases.
- **[V]** A cell is drawn with `background-size: 5100%` and the `emojiMapPos` position, so the
  sheet is **51 cells across**. `x% = (col-1)/50`, `y% = (row-1)/40`. For example, `:)` is
  `"42 8"` and `"82.00% 17.50%"`.
- **[V]** The PC app also ships per-cell tiles (`emoji/emoji-<size>/row-R-column-C.png`), used
  only when `emoji_sizing` is set and for the composer (`"input-tile"` mode). The web client
  uses the sheet only.

## 2. Sheet layout

- **[V]** `emoji.<hash>.png` is 3264 x 2624, which is 51 x 41 cells of 64 px.
- Columns 1 to 40 hold the Unicode emoji, column-major in roughly code point order: `©` is
  `1 1`, `®` is `1 2`, and so on. Column 41 is empty.
- Columns 42 to 44 hold Zalo's own emoticon art. `:)` is `42 8`. `/-heart`'s cell is in the
  table (column 43).
- **[V]** The keys are Unicode emoji sequences (1295 of them, as UTF-16 escapes in the bundle),
  the emoticon spellings in both cases (`:d`, `:D`), and `:shortcode:` names.
- **[I]** The art matches the Apple-style sheet of an iamcal/emoji-data 2.x release. It is not
  an exact copy of any release I checked (2.2.0 and 2.4.5 disagree on many cells), so zalor
  uses Zalo's table rather than iamcal's.

## 3. Where the sheet is served (CDN)

- **[V]** Zalo Web loads it from `https://chat.zalo.me/assets/emoji.1e7786c93c8a0c1773f165e2de2fd129.png`.
  It appears in the web capture, and a fresh GET returned `200 image/png`, 1,672,754 bytes,
  byte-identical to the PC bundle's file.
- **[V]** The `emojiRC` table is not a separate file (`/emoji/emoji-rc.json` returns 404). It
  sits inside a web bundle as a webpack module:
  `tDit:function(e){e.exports=JSON.parse('{":)":"42 8",...}')}`. The config refers to it as
  `emojiRC:n("tDit")`. On 2026-12-06 that bundle was
  `https://zalo-chat-static.zadn.vn/v1/lazy/default-embed-render.2d792f06c15896eab3b4.js`, which
  `https://chat.zalo.me/` names in a `<script src>`.

## 4. What zalor does

Licensing rule: nothing of Zalo's (sheet, table) is in the repository. zalor fetches both at
runtime, as the web client does, and caches them per user.

1. `zalo_client::emoji_sheet::discover` (`crates/zalo-client/src/emoji_sheet.rs`):
   - GET `https://chat.zalo.me/` and collect its `<script src>` URLs;
   - try up to 8 of them, last first, until one contains both `emojiImg:"…png"` and
     `emojiRC:<loader>("<id>")`;
   - read the `JSON.parse('…')` literal of module `<id>`, unescape it, and parse the
     `"col row"` table;
   - resolve the sheet path against `https://chat.zalo.me/`.
2. `emoji_sheet::load` serves from the cache when it can. Otherwise it downloads the sheet,
   checks the PNG signature, and writes it to `<cache dir>/zalor/emoji/`
   (`~/.cache/zalor/emoji/` on Linux): `index.json` (URL and table, zalor's format) and
   `emoji.<hash>.png`. Sheets of older versions are removed.
3. The desktop backend (`apps/zalor/src/real/emoji.rs`) starts this at startup with a
   cookie-less transport, so no session data goes to the CDN. It decodes the PNG off the
   runtime and sends `ClientEvent::EmojiSheetLoaded`. On any failure it only logs, and the UI
   keeps using fonts.
4. The UI (`crates/zalor-ui/src/emoji_art.rs`) uploads the sheet as one mipmapped texture:
   - Text layout puts each emoji cluster (ZWJ, skin tone, flag and keycap sequences) in hidden
     sections: the first code point at text size, the rest about zero wide.
   - Classic emoticons get a zero-width marker (U+F0000 + index), so they use Zalo's own cell
     rather than the Unicode fallback.
   - After a galley is painted, each cluster is drawn from its cell, or with the emoji font if
     there is no sheet or no cell.
   - This is used in message bubbles, formatted messages, the composer input, the emoji picker,
     the reaction palette and reaction chips.

Lookup tolerates U+FE0F differences (`EmojiSheet::cell`): exact key, then the key without
variation selectors, then with one after the first character.

## 5. The picker's order (research notes, 2026-12-11)

- **[V]** The official picker (PC bundle, component with `STR_EMOJI_ZALO`, `STR_EMOJI_PEOPLE`, ...)
  builds its list from the key order of `emojiMapPos` (the same table the web bundle has as module
  `owK0`, 2735 keys): it skips entries 87 to 145 (counted from 1) and the hidden codes `:-|`,
  `:+`, `;8`, `/-jj`, `/-JJ`, and stops at 1440. Sections start at offsets 0 (Zalo), 86 (People),
  290, 437, 504, 561, 676, 854 and 1124 (Flags). 8 emoji per row.
- **[V]** So "Zalo" is the first 86 keys: `:)`, `:~`, `:b`, `:')`, `8-)`, `:-((`, `:$`, `:3`, `:z`,
  ... up to `/-no`, `/-bad`, `/-loveu`. They are the 88 cells of sheet columns 42 to 44
  (column-major: column 42 rows 1-41, column 43 rows 1-41, column 44 rows 1-6); `:-|` and `:+`
  are the two hidden ones. The grid of picture-4 matches this order cell for cell.
- **[V]** A picker item is `<span class="emoji-sizer" style="background-size: 5100% auto;
  background-position: X% Y%; width: 26px; height: 26px; margin: -1px">:d</span>`; `:d` is
  `82% 0%`: zero-based column 41 of 51 (`82 / 100 * 50`), row 0, i.e. `emojiRC[":d"] = "42 1"`.
  The inverse is `x% = (col-1) / 50 * 100`, `y% = (row-1) / 40 * 100`.
- zalor writes down only these facts by hand: `zalor_model::emoji_set::ZALO_SET` (88 codes in
  picker order with their cells), the sheet URL and the 51 columns. The Unicode emoji cells still
  come from the web bundle at runtime (section 4); the Unicode categories of the picker use
  zalor's own generated table (`emoji_data.rs`), not Zalo's order.
- Picking a Zalo emoticon inserts its code (`:d`), which is what the official client sends and
  other clients draw from the sheet; picking a Unicode emoji inserts that emoji.

### Offline, tests and fallbacks

What is drawn for an emoji: Zalo's sheet if it has the cell, else zalor's own procedural art
(`emoji_art/faces.rs`, nothing traced from the sheet), else the emoji font. Tests use a synthetic
sheet built in the test (a 51 x 41 grid of 2 px cells), never Zalo's image. If the bundle
changes shape so the table cannot be read, `load_with_fallback` still downloads the sheet from
the known URL and uses the built-in table of Zalo's own emoticons (Unicode emoji then use the
fonts until a later start finds the table). The request is cookie-less with a generic user agent.

To look at the real sheet in a headless render (the sheet is never committed; it must be fetched
by hand into an empty folder, with `cells.tsv` holding `key<TAB>col<TAB>row` lines from the
bundle's `emojiRC`):

```sh
ZALOR_EMOJI_SPRITE_DIR=/tmp/zemoji-sprite ZALOR_SNAPSHOT_DIR=/tmp/zemoji-out \
  ZALOR_SNAPSHOT_ONLY=emoji-recent,emoji-inline \
  cargo test -p zalor-ui --release snapshot_new_screens
```

## 6. Live check (read-only)

```sh
curl -sI 'https://chat.zalo.me/assets/emoji.1e7786c93c8a0c1773f165e2de2fd129.png'   # 200 image/png
```

Run the app once, then expect `~/.cache/zalor/emoji/index.json` (about 2.7k cells) and
`emoji.1e7786c93c8a0c1773f165e2de2fd129.png`. If Zalo changes the hash, the next empty-cache
start finds the new one. To force a refresh, delete the directory.
