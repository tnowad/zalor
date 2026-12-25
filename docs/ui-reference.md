# UI reference: measurements of the official desktop client

Measured 2026-12-06. Source: 8 screenshots of the official client (Zalo PC / web build,
1916×931 px window, light theme, Vietnamese and English locales). The screenshots stay outside
the repo because they contain private data. This document describes the UI generically: no names,
messages, avatars or numbers from them are reproduced.

Pixel sizes are estimated from screenshots at 1× scale and should be read as ±2 px. Colours are
eyeballed approximate hex values, not sampled exactly. zalor uses its own branding
(`packaging/icons/io.github.tnowad.Zalor.svg`: indigo-to-teal square, white "Z", amber dot) and
must never use the official logo, wordmark or mascot artwork. Layout and interaction patterns may
follow the official app. Where a note says what zalor has or lacks, it is as of that date; the
current state is in [parity.md](parity.md), and zalor's own values are in
`crates/zalor-ui/src/style/`.

Screens covered:

| # | Screen | Shown in |
|---|---|---|
| S1 | QR login (web) | 1 screenshot |
| S2 | Main shell, no conversation open (welcome carousel) | 1 |
| S3 | Group conversation + group info panel | 2 (VI and EN locale; EN shows the media-storage sub-panel) |
| S4 | Self "cloud notes" conversation (file messages) + conversation info panel | 1 |
| S5 | Account-info modal over S4 | 1 |
| S6 | Settings modal over S4 | 1 |
| S7 | Contacts: friends list | 1 |

Not visible in any screenshot: a 1-1 conversation header (call/video buttons), dark mode in use
(only a preview card of it), stickers/images inline in the log, reply quotes, typing indicator,
group read receipts with avatars, the "text typed" state of the composer. Where this document
mentions those, it says so and falls back to the commonly known pattern.

---

## 1. Global shell

```
+------+----------------------------+------------------------------------------+------------------+
| NAV  | CHAT LIST                  | CONVERSATION                             | INFO PANEL       |
| RAIL | [search......] [+p] [+g]   | [av] Name                 [+m][Q][≡]   | Title (centered) |
| 70px | Focused  Other  Labels v ..| ---------------------------------------- | ---------------- |
|      | (sync banner)          [x] | [pinned-message banner            ...]  | avatar, name ✎   |
| [me] | [av] Name          time    |                                          | (o)(o)(o)(o)     |
| [💬5]| [  ] preview...      (3)  |   chat background (light grey)            | quick actions    |
| [👤] | [av] Name          time    |     [av] [bubble        ]                | ==== 8px gap === |
|      | [  ] preview...           |                    [own bubble]          | Section      v   |
|      |  ...  ~78px rows           |              ( 04/11/2026 )              |  rows / grid     |
|      |                            |                                          | ==== 8px gap === |
| [☁]  |                            | ---------------------------------------- | Section      v   |
| [📁] |                            | [☺][▣][📎][👤][⛶][A][⚡][▤][…]  toolbar   |                  |
| [🧰] |                            | Type @, message to <name>     [☺] [👍]   |                  |
| [⚙]  |      ~345px                |         flexible (≈1157px here)          |     ~344px       |
+------+----------------------------+------------------------------------------+------------------+
```

| Region | Width / height | Notes |
|---|---|---|
| Nav rail | 70 px wide, full height | Solid brand blue. No window title bar inside the app. |
| Chat list | ~345 px (x 70→415) | White. 1 px divider `#e1e4ea` on its right. Fixed width (not visibly resizable). |
| Conversation | flexible | Header 68 px, toolbar 42 px, input row ~50 px. |
| Info panel | ~344 px (x 1572→1916) | Toggled by the header's panel button. 1 px left divider. |
| Top-of-list header | ~64 px (search row) + ~32 px (tabs row) | Aligns with the 68 px conversation header. |

### Colour palette (light)

| Token | Approx hex | Used for |
|---|---|---|
| `primary` | `#0068ff` | Active tab underline, links, primary buttons, selected nav tile fill (darker variant). zalor draws accent text and outlines a step darker (`#0061ec`) for 4.5:1 and keeps this value for fills |
| `rail_bg` | `#0a5fe8` (flat) | Nav rail background |
| `rail_active` | `#0046b8` | Selected nav tile (rounded 8 px square, ~54×46) |
| `rail_icon` | `#ffffff` | Rail icons (outline, 24 px) |
| `surface` | `#ffffff` | Chat list, header, composer, info panel, other bubbles |
| `chat_bg` | `#eef0f1` | Message log background |
| `page_bg` | `#ebecf0` | Settings content area, contacts page, section separators (8 px bands) |
| `input_bg` | `#ebecf0` | Search field fill |
| `text` | `#081c36` | Primary text (near-black navy) |
| `text_secondary` | `#7589a3` | Previews, times, subtitles, bubble times |
| `divider` | `#e1e4ea` | 1 px separators |
| `row_selected` | `#e5efff` | Selected chat row, selected contacts/settings nav item, active header toggle |
| `row_hover` | `#f3f5f6` | Hovered rows |
| `bubble_own` | `#e5efff` (border `#c7e0ff`, 1 px) | Own messages |
| `bubble_other` | `#ffffff` (soft shadow) | Others' messages |
| `badge` | `#e5383b` | Unread count, rail badge |
| `mention` | `#0068ff` | "@" marker in a chat row |
| `day_pill` | `#a9b1bc` at ~85 % with white text | Date/time separators |
| `tag_green` / `tag_red` | `#3bb54a` / `#e5383b` | Label (category) tags |
| `scrim` | black at ~30 % | Modal overlay |

Dark mode: not in use in any screenshot. The welcome carousel previews it: near-black panels
(~`#1e1f22` list, ~`#2b2d31` log), blue own bubbles (~`#2f5fb3`), grey other bubbles.

### Typography

The face looks like a neo-grotesque with good Vietnamese coverage (Inter is a close match and is
already bundled in zalor). Sizes at 1×:

| Element | Size | Weight |
|---|---|---|
| Chat-list name | 16 px | Regular; **Semibold** when the row has unread messages |
| Chat-list preview | 14 px | Regular, `text_secondary`; `text` when unread |
| Chat-list time | 12 px | Regular; semibold when unread |
| Conversation header name | 17 px | Semibold |
| Header subtitle | 13 px | Regular, secondary |
| Message body | 15 px | Regular, line height ~22 px |
| Sender name in bubble | 13 px | Regular, secondary |
| Bubble time | 12 px | Regular, secondary |
| Day pill | 12 px | Regular, white |
| Panel titles ("Group info") | 17 px | Semibold, centred |
| Panel section headers | 15 px | Semibold |
| Quick-action labels | 12 px | Regular, two lines, centred |
| Modal title | 16 px | Semibold |
| Tabs (Focused/Other) | 14 px | Semibold active (blue), regular inactive (secondary) |

---

## 2. Screens

### S1. QR login

```
                       [ brand wordmark ]
                 Sign in to your account
               to connect with the web app
        +-------------------------------------------+
        |        Sign in with QR code          [≡]  |  48 px header, 1 px divider
        |-------------------------------------------|
        |            +-----------------+            |
        |            |   QR  ~236 px   |            |  QR framed: 1 px #e1e4ea, radius 8
        |            |                 |            |
        |            |  blue caption   |            |
        |            |  black caption  |            |
        |            +-----------------+            |
        |  +-------------------------------------+  |
        |  | [art] promo title / 2 lines  [Btn]  |  |  promo row, 1 px border, radius 8
        |  +-------------------------------------+  |
        +-------------------------------------------+   card 540 px, radius 12, soft shadow
                    Tiếng Việt   English
```

- Page background `#e8f3ff` (pale blue). Card `#ffffff`, radius 12, shadow ~0 4 16 rgba(0,0,0,.08).
- Header menu button (≡, 42×32, 1 px border) opens other login methods.
- QR finder patterns are tinted blue; the QR sits inside a bordered rounded box with a two-line
  caption ("only for logging in" in `primary`, second line in `text`).
- Language switch links at the bottom (12 px, `primary`, current one bold).

### S2. Main shell, nothing open

- Nav rail top: own avatar (40 px circle, ~12 px from top). Then tiles: Messages (with a red
  "5+" badge, 16 px tall, top-right of the icon), Contacts. Bottom group: cloud storage, "My
  documents" folder, toolbox, settings gear. Tiles are ~70×56, icon 24 px white outline.
- Chat list header: search field (240×32, fill `#ebecf0`, radius 6, magnifier icon, placeholder
  "Search"), then two 32 px icon buttons: add friend, create group.
- Tabs row: "Focused" / "Other" (active: blue text + 2 px blue underline), right side "Labels ⌄"
  dropdown and "…" menu.
- Sync banner under the tabs: `#f3f5f6` strip ~28 px, spinner icon, "Syncing messages…", close ×.
- Centre: welcome carousel (title 22 px, 2-line description 14 px, illustration ~320×260,
  feature title in `primary` 18 px, description, tonal button `#e5efff` / `primary` text, pager dots,
  left/right chevrons at the far edges). zalor can replace this with a much simpler empty state.

### S3. Group conversation + info panel

```
+----------------------------------------------------------------------+
| [grp-av 48] Group name ❤                       [+👤] [🔍] [▮▯]       |  68 px
|             👤 30 members | 🏷                                       |
+----------------------------------------------------------------------+
| [💬] Message                                                    ...  |  pinned banner, white
|      Sender: first line of pinned message…                           |  card, ~52 px, radius 6
+----------------------------------------------------------------------+
|        +-----------------------------+                               |
|        | multi-line text             |                               |
|        | 08:14                       |                               |
|        +-----------------------------+                               |
|  (av)  +-----------------------------+                               |
|  40px  | Sender name                 |                               |
|        | multi-line text             |                               |
|        | 08:15                       |                               |
|        +---------------------------(👍)                              |
+----------------------------------------------------------------------+
| [sticker][image][file][card][capture][format][quick][task][…]        |  42 px toolbar
+----------------------------------------------------------------------+
| Type @, message to <name>                              [☺] [👍]      |  ~50 px input
+----------------------------------------------------------------------+
```

Header:
- Group avatar is a composite: up to 3 member avatars in a 2×2 grid inside a 48 px circle area,
  the 4th cell a grey circle with the member count. 1-1 chats use the single avatar (with an
  online dot when known).
- Name 17 px semibold, elided. Subtitle: person icon + "N members", a 1 px vertical divider, then a
  tag icon (assign a label).
- Right actions (32×32 icon buttons, 8 px apart): add member (groups), search in conversation,
  toggle info panel (active state: `#e5efff` square fill, `primary` icon). For 1-1 chats the
  official app also shows voice call and video call buttons here (not in these screenshots).

Pinned-message banner: white card under the header, chat-bubble icon, bold "Message" label, one
elided line "sender: text", "…" menu at right. Clicking jumps to the message.

Message log:
- Background `chat_bg`. Others' bubbles left, own right.
- Bubble: radius 8, padding 12/10, max width ~75 % of the log (text bubbles shrink to content).
  Others: white with soft shadow. Own: `#e5efff` with 1 px `#c7e0ff` border.
- Sender avatar (40 px) left of the **first** bubble of a run, top-aligned; subsequent bubbles in
  the run are indented to the same x without an avatar.
- Sender name (13 px secondary) **inside** the bubble, top, only on the first bubble of a run in
  groups.
- Time (12 px secondary) **inside** the bubble, bottom-left, on the last bubble of a time cluster
  (consecutive bubbles a few minutes apart show it only once).
- Reaction affordance: a 20 px white circle with an outline thumbs-up, overlapping the bubble's
  bottom-right corner by half; it appears on hover and stays when there are reactions (then shows
  the top emoji + count).
- Bubble gap: ~6 px within a run, ~16 px between runs.

Composer:
- Toolbar (white, 1 px top divider, 24 px outline icons, ~44 px apart): sticker, image, attach file,
  share contact card, screen capture, text formatting, quick messages, task/reminder card, more (…).
- Input: single line growing to multiple, placeholder "Type @, message to <conversation name>",
  no visible border. Right: emoji button, then a "quick like" thumbs-up that sends 👍 when the input
  is empty (known behaviour: it turns into a Send arrow when text is typed).

Info panel (group):
- Title "Group info" 17 px semibold centred in a 68 px header.
- Group avatar 56 px, name 16 px semibold, pencil (rename).
- Four quick actions in a row, each a 32 px grey (`#eaedf0`) circle with an icon and a 12 px
  two-line label: mute notifications, pin conversation, add members, group settings.
- Sections, separated by 8 px `page_bg` bands, each with a 15 px semibold header and a ⌄ collapse
  chevron: Members (row: icon + "N members"), Group board (reminders; notes, pins, polls),
  Photos/Videos (4-column grid of 72 px rounded thumbnails, then a full-width grey "View all"
  button, 32 px), Files (empty state text, centred secondary), Links (same).
- "View all" opens a sub-panel ("Media storage"): back chevron, centred title, "Select" at right;
  tabs Photos/Videos · Files · Links; two filter dropdowns (sender, time); thumbnails grouped under
  date headers ("06 Dec"); footer count.

### S4. Self cloud-notes conversation (files)

- Header: special folder avatar, name, one-line description, tag icon. Actions: search, panel toggle
  only (no add-member).
- File message card (own, `bubble_own`, ~400 px wide): file-type tile 38 px (audio: teal tile with
  "AAC"; video: purple tile with a play triangle), file name 14 px semibold (elided), second line
  "size · ☁ in cloud" 13 px secondary, download icon button at the right edge, time under it.
- Link-only message: own bubble with the URL in `primary`, wraps, time under it.
- Date separators: centred pill, 22 px tall, radius 11, `day_pill` fill, white 12 px text. Three
  formats: `dd/mm/yyyy`, weekday + date (`T6 06/11/2026`), and time + date (`15:38 06/11/2026`)
  when a long gap happens within a day.
- Delivery status: a single grey pill under the **last own message only**, right-aligned: ✓ "Sent"
  (known variants: "Received", "Seen"; groups show small reader avatars instead).
- Info panel ("Conversation info"): big avatar, name, description; storage usage card (bar split by
  type with a legend); a tonal full-width "clean up" button; an info notice with a link button;
  a reminders row; Photos/Videos grid.
- The chat list footer shows a centred secondary note when local history is limited
  ("use the PC app to find messages before <date>").

### S5. Account-info modal

```
+------------------------------------+   400 px wide, radius 8, scrim behind
| Account info                    [×]|   48 px header
| [        cover image ~170 px       ]|
| (av 72)  Display name  ✎           |   avatar overlaps cover, camera badge
|====================================|   6 px band
| Personal info                      |
| Bio        value...                |   label column ~100 px secondary,
| Gender     value                   |   value column text, 14 px
| Birthday   value                   |
| Phone      value                   |
| helper note (12 px secondary)      |
|------------------------------------|
|            ✎ Update                |   full-width text button
+------------------------------------+
```

Opened from the rail avatar. zalor has `Account { display_name, phone, avatar_url }` only.

### S6. Settings modal

```
+-----------------+-------------------------------------------------+
| Settings        |                                             [×] |  ~800×800, radius 8
|                 |  Language                                       |
| [⚙ General    ] |  +-------------------------------------------+  |
|  🔒 Privacy     |  | Change language            [ Tiếng Việt ⌄]|  |  white card, radius 6
|  ⟳ Sync        |  +-------------------------------------------+  |
|  🖌 Appearance  |                                                 |
|  🔔 Notifications|                                                |
|  💬 Messages    |                                                 |
|  ⚙ Utilities    |                                                 |
+-----------------+-------------------------------------------------+
   228 px white       content on page_bg, 16 px padding
```

- Sidebar title 18 px semibold, items 36 px tall, 16 px icons, selected item `row_selected` fill
  radius 6. Content: section header 15 px semibold, white cards of rows (label left, control
  right, e.g. a 120 px dropdown).

### S7. Contacts

- The rail's Contacts tile is selected. The chat-list column becomes a nav list: Friends,
  Groups and communities, Friend requests, Group invitations (rows 60 px, 20 px icon, 14 px text,
  selected `row_selected` radius 6).
- Main: 64 px header (icon + "Friends list" 16 px semibold), then `page_bg` page with a count
  heading ("Friends (N)" 14 px semibold) and a white card: search field, sort dropdown
  ("Name A–Z"), filter dropdown ("All"); alphabetical letter headers (14 px semibold); rows ~72 px:
  48 px avatar, name 15 px semibold, optional label tag line (coloured 10×8 tag + 13 px label),
  "…" menu at the far right.

---

## 3. Chat-list item anatomy

```
 8px  48px        12px                                       right 16px
 |  (avatar)  [👥] Name text, elided…        [🔕] time       |  row 78 px
 |  (2x2 grid) [▰tag] Sender: preview, elided…   [@] (3)     |
```

- Avatar 48 px circle at x+8, vertically centred. Group: 2×2 composite with a member-count disc.
  Official accounts get a small verified badge at the bottom-right of the avatar.
- Line 1 (y+18): group icon (16 px, groups only), name 16 px (semibold if unread), elided; at the
  right, optional mute icon (bell with slash) then time 12 px.
- Line 2 (y+44): optional label tag (10×8 rounded coloured rect), optional type icon (missed
  video call ▶, call ☎, image 🖼, link 🔗, reminder ⏰), "You: " / "Sender: " prefix in groups,
  preview 14 px secondary (text colour when unread), elided; at the right a blue "@" when the user
  was mentioned, then the unread badge (red, 16–18 px circle, white 11 px semibold, "5+" / "99+"
  cap; grey badge when the conversation is muted). A plain red dot (8 px) for "new" without count.
- Time format: relative for recent ("2 mins", "7 hours"), "Yesterday", "N days" up to a week,
  then `dd/mm`.
- Pinned conversations: a pin icon replaces the time slot area in line 1 (not visible in these
  screenshots; known behaviour). No row dividers; selected row `row_selected` with radius 6 and
  8 px horizontal inset; hover `row_hover`.
