# The message view: the official client's spec and zalor's port

Status: 2026-12-06. This document describes the open conversation's message area of the official
desktop client. In its DOM, each row's content column is
`chat-content flx flx-col flx-cell chat-content-audit`. The document also maps that area onto
zalor's egui code (`crates/zalor-ui/src/message_log/` and the files around it).

Sources (read-only, nothing copied into the repo):

- The PC bundle in `~/Projects/zalo-for-linux/app/pc-dist/`:
  - `compact-app-pc.<hash>.css` holds the stylesheet: the selectors and the theme variables
    (`:root`, `:root .light`, `:root .dark`).
  - `compact-app-pc.<hash>.js` holds the message list renderer, the chat item, the message
    wrapper, the date separator and the floating menu.
  - `lazy/main-startup.<hash>.js` holds `chat-list-render-service`, which builds the blocks.
- Screenshots of the official client at 1× (1916×931), light theme only. They stay outside the
  repo.

Values come from the CSS or JS unless marked *measured*, which means read from the screenshots
pixel by pixel. The rules and numbers below are restated in our own words. zalor reimplements
them; it vendors none of the client's code or artwork.

---

## 1. Design tokens (light / dark)

The CSS variables used by the message view, resolved through the theme blocks. The last column
names the `theme::Palette` field that carries each one.

| Variable | Light | Dark | `Palette` field |
|---|---|---|---|
| `--layer-background-CSC` (log background) | `#ebecf0` | `#16191d` | `chat_bg` |
| `--layer-background` (header, composer, panels) | `#ffffff` | `#22262b` | `surface` |
| `--white-message` (others' bubble) | `#ffffff` | `#282d33` | `bubble_other` |
| `--blue-message` (own bubble) | `#e5f1ff` | `#1f344d` | `bubble_own` |
| `--shadow-bubble` | `0 0 1px 0 rgba(21,39,71,.25), 0 1px 1px 0 rgba(21,39,71,.25)` | `0 0 1px 0 rgba(3,4,4,.5), 0 1px 1px 0 rgba(3,4,4,.5), inset 0 0 0 1px rgba(188,214,240,.08)` | `bubble_halo`, `bubble_shadow`, `bubble_inset` |
| `--text-primary` | `#081b3a` | `#dfe2e7` | `text` |
| `--text-secondary` (sender name, quote line) | `#5a6981` | `#9facbc` | `text_secondary` |
| `--N90` (send time) | `#44546f` | `#d4d7de` | `time_text` |
| `--timestamp` (separator and status pills) | `rgba(0,0,0,.2)` | `rgba(255,255,255,.05)` | `day_pill` (dark raised to .08 to stay readable) |
| `--text-on-color` (pill text) | `#ffffff` | `#ffffff` | `day_pill_text` (dark: `text`) |
| `--bg-message-info` (system lines, sender pill over media) | `rgba(255,255,255,.85)` | `rgba(255,255,255,.05)` | `notice_bg` |
| `--text-mention` / `--link` | `#0068ff` | `#0068ff` | `primary` (as text: light `#0061ec`, dark `#66a6ff`, for 4.5:1); `primary_fill` under white text |
| `--blue-quote` / `--white-quote` | `#c7e0ff` / `#ebecf0` | `rgba(0,0,0,.3)` / `#22262b` | `quote_own` / `quote_other` |
| `--reaction-background` | `#ffffff` | `#1d2025` | `reaction_bg` |
| `--floating-menu` | `rgba(255,255,255,.8)` | `rgba(255,255,255,.1)` | `floating_menu` |
| `--text-errors` | `#c31818` | `#e94949` | `error` |
| `--layer-background-selected` (selected chat row) | `#e5f1ff` | `#1f344d` | `row_selected` |
| `--layer-background-hover` | `#f1f2f4` | `rgba(255,255,255,.05)` | `row_hover` |
| `--icon-count-noti-enable-bg` / `-disable-bg` (badges) | `#c31818` / `#8b96a7` | `#e94949` / `#596473` | `badge` / `badge_muted` |
| `--layer-background-leftmenu` and its selected tile | `#005ae0` / `#0043a8` *measured* | `#121416` / white .05 | `rail_bg` / `rail_active` |
| `--divider` | `rgba(0,0,0,.15)` (`#d9d9d9` on white) | `rgba(255,255,255,.1)` | `divider` |

The font is `SegoeuiPc, Segoe UI, …` (`body`). The root font size is 16 px. zalor uses the
bundled Inter at the same pixel sizes. Inter is slightly wider than Segoe UI, so lines wrap a
little earlier.

## 2. Anatomy and metrics

```
 log x=0
 |<16>|<-- 50 -->|<------------- bubble (max: width - 16·2 - 50 - 88) ---------->|          |<16>|
 |    +--------+ +----------------------------------------------+                           |
 |    | avatar | |▒ 1 px border, 12 px padding                  |  ( )( )  hover menu: 24 px |
 |    |  40×40 | |  Sender name          13/19.5 text-secondary |  round buttons, 4 apart,   |
 |    +--------+ |  (4 px)                                      |  8 px beside, bottom 8 up  |
 |               |  Body text            15/22 text-primary     |                            |
 |               |  (4 px)                                      |                            |
 |               |  08:15                12/18 N90             |                            |
 |               +-----------------------------------[chip](👍)-+  ← react button / chip    |
 |                 radius 6, shadow 0 1px 1px            12 px      straddle the bottom edge |
 |                                                    (reaction room)                        |
 |  ↕ 4 px (same sender) · 8 px (another sender) · 16 px (system line) · 0 (separator)      |
 |                              ( 15:38 06/11/2026 )   pill 22 tall, ≥116 wide, 16 above/below|
 |                                        +----------------------------------------+        |
 |                                        | own bubble #e5f1ff, same padding        |<16>    |
 |                                        +----------------------------------------+        |
 |                                                              (4 px)  [✓ Sent] 22 px pill  |
 |  ↕ 20 px to the composer                                                                  |
```

| Selector | Values | zalor |
|---|---|---|
| `.chat-item` | `padding: 0 16px`; the avatar is absolutely placed at its top left; own rows `row-reverse` | `EDGE = 16` |
| `.chat-content` (`chat-content-audit`) | inline `margin-left: 50px` on every row, own rows too | `AVATAR_COLUMN = 50` |
| avatar | size `m` = 40 px, top aligned with the row | `AVATAR = 40` |
| `.message-wrapper` | `max-width: calc(100% - 88px)` | `WRAPPER_SLACK = 88` |
| `.card` + `.message-frame` | `padding: 12px`, `border: 1px solid transparent`, `border-radius: 6px`, `box-shadow: var(--shadow-bubble)` | `PAD = 13`, `RADIUS = 6`, `paint_bubble_frame` |
| `.chat-message-container` | `15px / 1.5`; message text lines are 22 px (*measured*, the rich-text theme's body line height) | `BODY_SIZE`, `BODY_LINE` |
| `.text-message__container` | `min-width: 40px` | `MIN_TEXT_BUBBLE` |
| `.message-sender-name-wrapper` | `13px / 1.5`, `padding-bottom: 4px`, `--text-secondary` | `NAME_*` |
| `.message-sender-name-bubble` (media) | pill, `border-radius: 18px`, `padding: 0 8px`, `--bg-message-info` | `sender_above` |
| send time (`.card-send-time`) | `margin-top: 4px`, `12px / 1.5`, `--N90`; left aligned in own bubbles too | `TIME_*` |
| `.chat-item-spacing.--s1/--s2/--s4` | `margin-bottom` 4 / 8 / 16 px | `GAP_*` |
| `.chat-date.--time` | `margin: 16px auto`, width 116 px; span `13px`, `border-radius: 10px`, `padding: 2px 10px 3px`, `--timestamp`, white text (22 px tall *measured*) | `PILL_*`, `SEPARATOR` |
| `.event-message > div` (system line) | `13px / 1.5`, `--bg-message-info`, `--text-secondary`, `border-radius: 16px`, `padding: 6px 12px 6px 8px`, max 90 % wide | notice rows |
| `.bubble-message-status` | `height: 22px`, `border-radius: 12px`, `padding: 0 8px 0 6px`, `--timestamp`, white `12px`; `margin-top: 4px`, right aligned | `STATUS_*` |
| `.seen-msg-stt__avt` | 15 px avatars, 3 px apart, left of the status | `presence::paint_seen_avatars` |
| reaction room (`height: 12`) | a 12 px spacer under own bubbles and under rows that show no time | `REACT_SPACE` |
| `.msg-reaction-icon.react-icon` (v2) | 24 px circle, `--reaction-background`, shadow; *measured* centred on the bubble's bottom edge, 4 px in from its right edge | `REACT_*` |
| `.reacts-list` (v2) | pill 22 px tall, `border-radius: 18px`, `padding: 0 .333rem`, shadow; 16 px icons, total `13px` 4 px after them; 4 px left of the react button | `reactions::paint_chip` |
| `.floating-menu-wrapper` | `bottom: 8px`, `gap: 4px`, `left: 100%` + 8 px (others) or `-100% - 8px` (own) | `MENU_*` |
| `.MSABtn-btn` | 24 px circle, `--floating-menu`, shadow; 16 px icon `--icon-secondary`, `--text-information` on hover | `menu_button` |
| `.message-quote-fragment__container` | `padding: 8px 8px 8px 11px`, 3 px `--text-mention` bar, `border-radius: 0 3px 3px 0`; title `13px` 600 `--text-primary`, line `13px` `--text-secondary`, 4 px apart; 40 px thumbnail, radius 3 | `parts::paint_quote`, `QUOTE_HEIGHT = 59` |
| `.card--file` | 376 px wide incl. padding (*measured* bubble 400); 38×48 type tile; name 14 px semibold; size line 13 px secondary; 24 px framed download button at the bottom right | `FILE_CARD_*`, `paint_file_card` |
| media (`card--picture/video/sticker`) | no padding, no fill, no shadow; time in a 26 px row below (`.message-content-send-time-wrapper`), left (others) or right (own) | `Visual::is_media`, `MEDIA_TIME` |
| captioned media | picture on top (top corners rounded); caption box in the bubble colour, `padding-top: 7px`, `padding-bottom: 10px`, 12 px sides; time inside | `CAPTION_*` |
| `.card--group-photo__row__item` | album cells, 2 px apart | `parts::paint_album` |
| `.message-view__scroll__inner` | `padding-bottom: 24px` (20 px when the newest row is own) | `BOTTOM_PAD = 20` |

*Measured* against the group screenshot. The avatar is at x+16, y = the bubble top, 40×40. Bubble
text starts 13 px in. Twenty 22 px lines with a name and a time give a 511 px bubble. Two blocks
from different senders are 8 px apart. In the self chat, own bubbles end 16 px from the log's
right edge, consecutive own rows are 12 + 4 px apart, separators have 16 px above and below, and
the status pill is 4 px under the bubble.

## 3. Render rules (from the renderer)

**Blocks.** `buildChatItems` walks the messages and starts a new block when one of these holds:
- the sender changes (`fromUid`);
- more than `time_to_break_block_messages` passes. The default is 1 800 000 ms, so 30 minutes;
- the day changes;
- a "standalone" message type starts or ends (system lines, polls);
- vanish mode starts or ends.

Photos of one album fold into one item (at most 50). Consecutive stickers within 5 minutes fold
into rows (at most 3, or as many as fit).

**Per row** (`UIData`):
- *first in block*: the avatar shows on incoming rows (`isAvatarShown`). In groups, the sender
  name shows too (`show-sender`).
- *last in block*: the send time shows.
- *time separator*: shown when the block broke on a long pause, a new day or the first block. A
  different sender alone shows none.

**Spacing** (`chat-item-spacing`), decided by the next item:
- none when the next item shows a separator;
- 4 px when the next item is from the same sender;
- 8 px when the next item is from another sender;
- 16 px after a separator, a system line, a poll or a to-do.

**Separators.**
- A new day shows the date, with a weekday when it is within the week-format range:
  `WD DD/MM/YYYY` (e.g. `T6 06/11/2026`), else `DD/MM/YYYY`.
- A long pause shows `HH:mm DD/MM/YYYY`.
- zalor writes the weekday in English and says "Today" / "Yesterday" for the latest days
  (`time_fmt::day_label`).

**Status.** The newest own message shows a status pill under it ("Sending", "Sent",
"Received", "Seen"). In groups it shows the readers' avatars instead. A failed send shows a red
retry line.

**Reactions.**
- Rows that can be reacted to reserve a 12 px space under the bubble. Own rows always do; others'
  rows do when they show no time.
- The react button straddles the bottom edge. It shows on hover, and always on the newest
  message from someone else.
- Reactions show as a chip left of the button.

**Hover menu.** Hovering a row shows round buttons beside the bubble: reply (quote), forward and
"more". zalor draws reply and "more" (the context menu's items), because it cannot forward yet.

**New-messages divider.** A separator is drawn before the first unread message (`my-8`). zalor
has no unread marker inside the log yet, so it does not draw one.

**Typing.** The client shows a 12 px line at the log's bottom left. zalor shows the same
information in the bar over the composer (`presence::typing_bar`).

## 4. zalor implementation notes

- **Density** (Settings > General > Message spacing). §2 and §3 above are the desktop client;
  Zalo web's list is tighter, which is zalor's default ("Compact"):

  | | Compact | Comfortable |
  |---|---|---|
  | bubble padding (x, y; border included) | 12, 8 | 13, 13 |
  | gap before the same / another sender | 4 / 8 | 4 / 8 |
  | 12 px react room under a bubble | only with reactions or under media | own rows and rows without a time |

  In Compact the react button of a hovered bubble lies over the next row.
- A text of more than 20 lines shows 15 and "Show more"; a search match unfolds it.
- A theme change (`chat.sync.theme`) is a system line naming who made it.
- Backgrounds (`conversation/chat_bg.rs`) are drawn in code; over a picture, whatever is written
  straight on the background gets a chat-coloured backing.

- `row_specs` computes blocks, separators, names, avatars, times, the status row and each row's
  bottom `gap`. `RowSpec::gap` is part of the height key, so a new neighbour re-measures the
  row.
- A row's height is the sum of these parts. The scroll geometry gap stays 0. Lazy measuring,
  the height cache and bottom anchoring work as before.
  - the separator (54);
  - the sender pill (media only);
  - the bubble;
  - `below` (react room, media time row or status pill);
  - `gap`.
- Line heights are set per section (`TextFormat::line_height`). egui centres the glyphs in the
  line, like CSS half-leading.
- The bubble shadow is drawn as a faint 1 px halo plus a 1 px offset fill under the bubble.
- `ui_tests/snapshot_tests.rs` rasterises the whole conversation view on the CPU. Set
  `ZALOR_SNAPSHOT_DIR` to get light and dark PNGs.

## 5. Remaining differences

- **Font.** Inter instead of Segoe UI. It is a little wider, so wraps differ by a few
  characters, and its numerals are taller. Sizes and line heights match.
- **Icons.** The hover menu's reply icon is Phosphor's "arrow bend up left", not the client's
  quote glyph. The forward button is left out.
- **Dark theme.** It follows the CSS variables, with no screenshot to check against. The
  separator pill is a little brighter than `--timestamp` (white .05 is almost invisible on
  `#16191d` in egui's blending).
- **Media.** Picture sizing keeps zalor's 320 px box. The client sizes by its own thumbnail
  rules, which were not traced in full.
- **Not drawn.** The new-messages divider, the in-log typing line, the scroll-to-bottom and
  unread floating buttons, and sticky separators.

---

## Additions: divider, sticky day, scroll button, album caption, search

How the log carries the features of `docs/re/message-actions.md` §4 and §8 (zalor's own numbers;
the official client's values for these were not captured):

| Feature | Where | Height / geometry |
|---|---|---|
| "New messages" divider | `RowSpec::divider`, drawn after the day separator | adds `DIVIDER_HEIGHT` (36) above the row; part of `HeightKey` and of `estimate_height` |
| Sticky day pill | `paint_sticky_day`, over the rows in the scroll area | 22 px pill, 8 px under the top, pushed out by the next day's pill |
| Scroll-to-bottom button | `log_extras::scroll_button`, over the scroll area | 40 px circle, 16 px from the right and bottom, shown past 240 px from the bottom |
| Album caption | `RowSpec::album_caption`, the first photo's row | caption under the grid in the bubble like a photo caption; its character count is in `HeightKey` |
| Search highlight | `paint_highlight`, from egui temp data | rectangles from the galley's glyphs; the current message's matches are orange |
| Widget card | `template_card` with `widget_card` | rows holding a widget follow the widget registry revision through `HeightKey::board` |

The `Rows` height cache, the first-frame bottom anchoring and the anchor correction are
unchanged: every new row part is part of the key or of the estimate, nothing is measured per
frame that was not before, and the sticky pill and the button are painted over the rows without
touching their geometry.

