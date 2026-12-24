# UI reference: the official desktop client vs zalor

Status: analysis, 2026-12-06. Source: 8 screenshots of the official client (Zalo PC / web build,
1916×931 px window, light theme, Vietnamese and English locales). The screenshots stay outside
the repo because they contain private data. This document describes the UI generically: no names,
messages, avatars or numbers from them are reproduced.

Pixel sizes are estimated from screenshots at 1× scale and should be read as ±2 px. Colours are
eyeballed approximate hex values, not sampled exactly. zalor uses its own branding
(`packaging/icons/io.github.tnowad.Zalor.svg`: indigo-to-teal square, white "Z", amber dot) and
must never use the official logo, wordmark or mascot artwork. Layout and interaction patterns may
follow the official app.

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

---

## 4. Gap list: zalor today vs the reference

File refs are into `crates/zalor-ui/src/` unless noted; they name where the behaviour lives.
This list is as first written, and much of it has been built since. "Has" means the behaviour exists in some
form.

### 4.1 Shell and theme

| Item | zalor | Ref |
|---|---|---|
| Nav rail (avatar, Messages, Contacts, settings) | **Lacks.** The window is a top status bar + left list + centre. | `app/screens.rs` (`UiApp::main_screen`) |
| Top status bar with name, connection, Log out, Sync | Has, but the reference has no such bar: account goes to the rail avatar, sync to a banner in the list, connection to a banner. | `app/screens.rs` (`UiApp::main_screen`) |
| Chat-list width | 300 px default, resizable 220–480 (reference: fixed ~345). Fine to keep resizable. | `app/screens.rs` (`UiApp::chat_list_pane`) |
| Info panel on the right | **Lacks.** | — |
| Empty state when nothing is open | Has a plain "Select a conversation" label. | `app/screens.rs` (`UiApp::conversation_pane`) |
| Theme / palette | **Lacks.** No `set_visuals`/`Style` anywhere; stock egui light/dark visuals. Only bubble colours are custom. | `messages/message_log/mod.rs` (`MessageLog::show`) |
| Dark mode | Follows egui's default theme switch; no tuned dark palette. | `messages/message_log/mod.rs` (`MessageLog::show`) |
| Default window size | 1040×720, min 640×420. With rail+list+panel the min should be ~900 wide or the panel must auto-hide. | `app/mod.rs` (`WindowSpec`) |
| Icons | **Lacks** an icon font; uses emoji (`👥`, `🟢`, `✕`). | `chats/chat_list/rows.rs` (`row`), `app/screens.rs` (`UiApp::main_screen`) |
| Font weights | Inter Regular only; no semibold for names/titles. | `style/fonts.rs` (`install`) |

### 4.2 Chat list

| Item | zalor | Ref |
|---|---|---|
| Search field | Has (stock `TextEdit`, no icon, no fill styling). | `chats/chat_list.rs` (`ChatList::show`) |
| Add friend / create group buttons | Lacks (no model support either). | — |
| Focused / Other tabs, Labels filter | Lacks (no model data). | — |
| Row height / avatar | 60 px / 40 px (ref 78 / 48). | `chats/chat_list.rs` (`ROW_HEIGHT`) |
| Avatar images | Lacks: initials on a hashed colour only; `Conversation::avatar_url` unused. | `chats/chat_list/rows.rs` (`row`), `zalor-model/src/domain.rs` (`Conversation::avatar_url`) |
| Group composite avatar | Lacks; groups get an emoji prefix on the name. | `chats/chat_list/rows.rs` (`row`) |
| Name weight when unread | Lacks (always strong colour, 14.5 px). | `chats/chat_list/rows.rs` (`row`) |
| Time | Has: `HH:MM` today, else `dd/mm` (ref: relative "N mins/hours", "Yesterday"). | `time_fmt.rs` (`list_time_relative`), `chats/chat_list/rows.rs` (`row`) |
| Preview with sender prefix | Has ("You: ", "Name: "). Lacks type icons (image/file/call). | `chats/chat_list/rows.rs` (`preview_parts`) |
| Unread badge | Has (red pill, 99+ cap). Ref caps at "5+" for rail and uses grey when muted. | `chats/chat_list/rows.rs` (`row`) |
| Pin icon | Lacks in UI; model has `pinned` and sorts by it. | `zalor-model/src/domain.rs` (`Conversation::pinned`), `State::conversations` |
| Mute icon | Lacks (no model field). | — |
| Mention "@" marker | Lacks (no model field). | — |
| Selected / hover fill | Has (selection colour at 50 %, radius 6, no horizontal inset). | `chats/chat_list/rows.rs` (`row`) |
| Sync banner in the list | Has as a top-bar button + an in-conversation notice; not a list banner. | `app/screens.rs` (`UiApp::main_screen`), `conversation/mod.rs` (`ConversationView::show`) |

### 4.3 Conversation header

| Item | zalor | Ref |
|---|---|---|
| Avatar | Lacks. | `conversation/mod.rs` (`header`) |
| Name + subtitle | Has (`heading()` + "Direct message" / "Group · N members"). Ref: 17 px semibold, members icon, no "Direct message" text (shows online/last-seen for 1-1). | `conversation/mod.rs` (`header`) |
| Header height | Content-driven (~50 px); ref 68 px with a bottom divider. | `conversation/mod.rs` (`header`) |
| Action buttons (call, video, add member, search, info panel) | Lacks all. **Call button is being added by another agent** (see §5, step 0). | — |
| Pinned-message banner | Lacks (no model data). | — |

### 4.4 Message log

| Item | zalor | Ref |
|---|---|---|
| Own vs other alignment | Has. | `messages/message_log/blocks.rs` (`row_specs`) |
| Bubble colours | Own `#dbeaff` / dark `#1d457f`; other = `weak_bg_fill` (grey on white). Ref: other white on grey log, own `#e5efff` + border. | `messages/message_log/mod.rs` (`MessageLog::show`) |
| Log background | Panel default (white); ref `#eef0f1`. | `conversation/mod.rs` (`ConversationView::show`) |
| Bubble radius / padding | 10 / (10,6). Ref 8 / (12,10). | `messages/message_log/metrics.rs` (`RADIUS`, `PAD`) |
| Max width | 72 %. Ref ~75 %. OK. | `messages/message_log/rows.rs` (`max_bubble_width`) |
| Body font | 14 px. Ref 15 px. | `messages/message_log/metrics.rs` (`BODY_SIZE`) |
| Sender avatar beside first bubble | **Lacks.** | `messages/message_log/blocks.rs` (`row_specs`) |
| Sender name | Has, but **outside** the bubble above it; ref inside, top. | `messages/message_log/blocks.rs` (`row_specs`) |
| Grouping | Has runs (same sender, < 5 min). Gap is uniform 4 px; ref 6 px in-run, 16 px between runs. | `messages/message_log/metrics.rs` (`GAP_SAME_SENDER`, `GAP_OTHER_SENDER`), `messages/message_log/blocks.rs` (`row_specs`) |
| Timestamp | In every bubble, bottom-right, with status text. Ref: bottom-left, only on the last bubble of a cluster. | `messages/message_log/layout.rs` (`RowLayout`), `messages/message_log/blocks.rs` (`row_specs`) |
| Read receipts | Text per own bubble ("✓", "✓✓", "Seen"). Ref: one status pill under the last own message only. | `messages/message_log/layout.rs` (`RowLayout`) |
| Failed + retry | Has (clickable meta). Ref equivalent is a red "!" with retry; keep. | `messages/message_log/mod.rs` (`MessageLog::show`) |
| Reactions | Has as a raw emoji string under the bubble. Ref: chip(s) overlapping the bubble's bottom corner with counts, plus a hover "like" button. No way to react from the UI (model has `Command::React`). | `messages/message_log/mod.rs` (`MessageLog::show`), `Command::React` |
| Day separators | Has a chip (`faint_bg_color`, radius 8). Ref: grey pill with white text, plus time separators after long gaps, weekday format. | `messages/message_log/rows.rs` (`Separator`), `messages/message_log/blocks.rs` (`row_specs`), `time_fmt.rs` (`time_separator`) |
| Replies / quotes | Lacks (no model data). | — |
| Images / files / stickers | Rendered as text placeholders (`[Image] …`). Ref: file cards, thumbnails, stickers. | `messages/message_log/layout.rs` (`RowLayout`) |
| Links | Plain text, not clickable. | `messages/message_log/mod.rs` (`MessageLog::show`) |
| Hover actions (react, reply, more) | Lacks. | — |

### 4.5 Composer

| Item | zalor | Ref |
|---|---|---|
| Toolbar (sticker, image, file, …) | **Lacks.** | `conversation/mod.rs` (`ConversationView::show`) |
| Input | Has multiline, Enter sends, IME-safe, per-conv drafts. Hint text is instructional; ref uses "Type @, message to <name>". | `conversation/mod.rs` (`ConversationView::show`) |
| Send button | A text "Send" button 64×32. Ref: emoji + quick-like, Send icon when non-empty. | `conversation/mod.rs` (`ConversationView::show`) |
| Emoji picker | Lacks. | — |

### 4.6 Info panel, contacts, modals

| Item | zalor | Ref |
|---|---|---|
| Info panel (avatar, quick actions, members, media, files, links) | Lacks. | — |
| Contacts screen | Lacks (`Profile` list exists in the model). | `State` (`zalor-model/src/state.rs`) |
| Account modal | Lacks; account name sits in the status bar. | `app/screens.rs` (`UiApp::main_screen`) |
| Settings | **Lacks entirely** (no settings screen; Log out is a top-bar button). | `app/screens.rs` (`UiApp::main_screen`) |

### 4.7 Login

| Item | zalor | Ref |
|---|---|---|
| Layout | Has centred column: heading, QR 260 px, status text, buttons. No card, no brand mark, default background. | `account/login.rs` (`LoginScreen::show`, `QR_SIDE`) |
| States (requesting, waiting + countdown, scanned, expired, failed) | Has, more explicit than the reference. Keep. | `account/login.rs` (`LoginScreen::show`) |
| QR framing | Raw image. Ref: rounded bordered frame with caption. | `account/login.rs` (`qr`) |
| Branding | Text "Sign in to Zalo". Use the zalor icon above the card and keep "Zalo" only as the account/service name. | `account/login.rs` (`LoginScreen::show`) |

---

## 5. Prioritised implementation plan

Each step is independently mergeable, keeps the headless tests in `app/mod.rs` passing, and is ordered
smallest-change / highest-impact first. Put shared constants in a new `crates/zalor-ui/src/style/theme.rs`
so later steps do not scatter colours (step 1 creates it).

### Step 0. Coordinate with the call-UI work (in progress elsewhere)

Another agent is adding a call button in the chat header, an incoming-call prompt and an in-call
bar (in `conversation/mod.rs`, `app/mod.rs` and zalor-model). To avoid conflicts:

- Land the call work first, then do step 4 (header) on top of it. Step 4 must keep their call
  button and its action variant; it only restyles it into the icon-button row (voice and video
  call slots go before search and the panel toggle, 1-1 chats only, unless the call work decides
  otherwise).
- The in-call bar should be an `egui::Panel::top` inside the conversation area **below** the
  68 px header and **above** the pinned banner (step 9), full width, `primary` fill with white
  text, ~40 px. The incoming-call prompt should use the same modal frame as step 11 (centred
  card, 8 px radius, scrim) so the styles match; if it already exists as a different widget, step
  11 restyles it rather than replacing it.
- Steps 1-3 only touch `style/theme.rs`, `style/fonts.rs`, `chats/chat_list.rs` and `message_log/`, which the call
  work should not need; they can proceed in parallel.

### Step 1. Theme module and visuals (small, high impact)

- New `style/theme.rs` with the palette in §1 as `Color32` consts (light + dark sets) and a
  `pub fn apply(ctx: &egui::Context)` that sets `Visuals` for both themes via
  `ctx.set_visuals_of(Theme::Light, ..)` / `Theme::Dark`: `panel_fill = surface`,
  `extreme_bg_color = input_bg`, `selection.bg_fill = row_selected`, `hyperlink_color = primary`,
  widget corner radius 6, window corner radius 8, `window_shadow` soft. Call it next to
  `fonts::install` (`lib.rs`, and the headless test contexts at the tests in
  `app/mod.rs`).
- Dark set: list `#1e1f22`, log `#16171a`, surface `#25262a`, own bubble `#2f5fb3`, other bubble
  `#2e3036`, text `#e6e8eb`, secondary `#9aa3ae`.
- Replace `bubble_fill` (`message_log/`) with `theme::bubble_own(dark)` /
  `bubble_other(dark)`. Fill the log's `CentralPanel` (`conversation/mod.rs`) with
  `egui::Frame::NONE.fill(theme::chat_bg(dark))`.

### Step 2. Fonts and icons (assets)

- Add **Inter SemiBold** (`Inter-SemiBold.ttf`, SIL OFL 1.1, same upstream and `OFL.txt` as the
  bundled Regular) as `FontFamily::Name("inter-semibold")` with the proportional fallbacks after it.
  Add `theme::semibold(size) -> FontId`. Extend the Vietnamese coverage test in `style/fonts.rs`.
- Icons: **Phosphor Icons** (MIT, © Phosphor Icons). Two options:
  - `egui-phosphor` crate (MIT/Apache-2.0). It pins an egui version; with egui 0.37 from the
    storytold fork via `[patch.crates-io]` it only works if a release targets 0.37. Check before
    adding.
  - Preferred if not: vendor `Phosphor.ttf` (regular weight) into `crates/zalor-ui/assets/fonts/`
    with its MIT `LICENSE`, add it as a fallback in the proportional family, and a small
    `style/icons.rs` with `pub const` codepoint strings for the ~30 glyphs used (chat-circle,
    address-book, gear, cloud, folder, briefcase, magnifying-glass, user-plus, users-three,
    phone, video-camera, sidebar-simple, push-pin, bell-slash, smiley, sticker, image, paperclip,
    identification-card, selection, text-aa, lightning, check, checks, caret-down, dots-three,
    thumbs-up, paper-plane-right, arrow-clockwise, x, download-simple, file, play).
    Update `deny.toml` / packaging licence lists if they enumerate bundled assets.
- **Noto Color Emoji 2.057** (Unicode 18.0, SIL OFL 1.1, ~5.0 MB COLRv1) is bundled as
  `assets/fonts/Noto-COLRv1.ttf` with its `NotoColorEmoji-OFL.txt`, after Inter and before the
  monochrome `NotoEmoji-Regular` in the proportional family. The fork's epaint `color_fonts`
  feature (see `docs/stage2-ui.md` §3 table, "Colour emoji") is enabled, so UI text renders
  colour emoji. The picker and reactions still prefer Zalo's sprite sheet when it is loaded.
- Do not bundle any official artwork, wordmark, mascot or sticker image.

### Step 3. Chat-list row polish (`chats/chat_list.rs` only)

- `ROW_HEIGHT` 60→72 (78 if it fits the 720 px default window comfortably), `AVATAR` 40→48;
  8 px horizontal inset on the selection/hover rect, radius 6, fills `row_selected` / `row_hover`.
- Name 16 px, semibold when `conv.unread > 0`; time 12 px, semibold + `text` when unread.
- Replace the `👥` prefix (`chats/chat_list.rs`, `row`) with the Phosphor users icon in secondary colour.
- Pinned: draw a push-pin icon left of the time when `conv.pinned` (model already has it).
- Badge: keep red; cap label at "99+"; 18 px height. Leave room in the code for a muted (grey)
  variant once the model has `muted`.
- Relative time: add `time_fmt::list_time_relative(ts, now)` → "now", "N min", "N h",
  "Yesterday", weekday for < 7 days, else `dd/mm`. Unit-test it like `day_labels`.
- Search field: `TextEdit` with a magnifier icon prefix (draw icon, then `TextEdit` with
  `.margin()` left padding), fill `input_bg`, no stroke, 32 px tall, radius 6. Hint "Search".
- Preview type icons: when `last_message.text` starts with the `[Image]` / `[Video]` / `[File]`
  markers from `MessageBody::preview_text` (`zalor-model/src/domain.rs`), draw the
  icon and the localised word instead of the bracket marker.

### Step 4. Conversation header (`conversation/mod.rs`, `header`) — after step 0

- Fixed 68 px `Panel::top` with `surface` fill and a 1 px bottom divider.
- Left: 48 px avatar (reuse a shared `avatar::paint(painter, center, size, conv)` extracted from
  `chats/chat_list.rs`, so both places later get images in step 10). Name 17 px semibold,
  elided. Subtitle 13 px secondary: groups "👤icon N members"; 1-1 nothing for now (later: online
  / last seen).
- Right, `Layout::right_to_left`: 32×32 icon buttons with hover fill `row_hover`, radius 6: panel
  toggle (active = `row_selected` fill + `primary` icon), search (disabled until implemented, with
  a hover hint), add member (groups, disabled), and the call/video buttons from step 0 (1-1).
  Add `ConversationAction::ToggleInfoPanel` and keep panel open/closed state in `UiApp`.

### Step 5. Message bubbles (`message_log/`)

All changes affect row height, so update `layout_row`/`RowLayout::height` and the height-cache key
(`HeightKey`, `message_log/`) together.

- Body 15 px; PAD (12,10); radius 8; own bubble 1 px border `#c7e0ff` (dark: none); other bubble a
  1 px `divider` stroke or a 1-2 px soft shadow (`epaint::Shadow`, cheap).
- Sender name inside the bubble at the top (13 px secondary) for group runs.
- Avatar column: reserve 48 px (40 px avatar + 8 px gap) on the left for **all** incoming rows in
  groups; paint the avatar only on the first row of a run (`RowSpec.sender`). 1-1 chats: same,
  or no avatar column (the reference shows it in 1-1 too; choose one and keep it consistent).
- Gaps: replace the uniform `GAP` with per-row top spacing: 6 px inside a run, 16 px at a new run.
  `Geometry::new(HEADER, heights, GAP)` takes a single gap (`messages/log_geometry.rs`); fold the variable
  spacing into each row's height instead and pass `GAP = 0`.
- Time: move to bottom-left inside the bubble, 12 px secondary, and show it only on the last row
  of a cluster (next message from another sender, or > 5 min later, or a new day). That needs a
  `RowSpec.time: bool` computed in `row_specs` (`message_log/`) by looking one row
  ahead; add it to `HeightKey`.
- Status: remove status text from per-bubble meta; for the newest outgoing message only, paint a
  small grey pill under it, right-aligned: "Sending…", ✓ "Sent", ✓✓ "Delivered", "Seen". Keep
  failed messages' meta in error colour with the retry click target on every failed bubble
  (`message_log/`). Add `RowSpec.status: bool` (last outgoing row) to the key.
- Day separators: pill with `day_pill` fill, white 12 px text, radius 11, 22 px tall. Add a time
  separator ("HH:MM dd/mm/yyyy") when the gap between messages is > 1 h on the same day, and a
  weekday prefix for dates within the last week (`time_fmt::day_label`).
- Reactions: draw a chip (white, 1 px divider stroke, radius 10, 20 px tall) overlapping the
  bubble's bottom-right edge by half: top emoji(s) + total count. Counts come from
  `m.reactions.len()` grouped by emoji.
- Links: build the body as a `LayoutJob` with URL ranges in `primary` + underline; hit-test with
  `Galley::cursor_from_pos` and open via `ctx.open_url`. Cache key unchanged (rev covers it).

### Step 6. Composer (`conversation/mod.rs`, `ConversationView::show`)

- Toolbar row (42 px, 1 px top divider): icon buttons 32×32 for sticker, image, file, and "more".
  Wire only what the model supports; the rest are disabled with "Coming soon" hover text, or
  omitted. Return new `ConversationAction` variants (`PickImage`, `PickFile`) only when a
  `Command` exists for them.
- Input row: frameless `TextEdit` (no stroke, `surface` fill), hint `format!("Message {name}")`,
  desired rows 1 growing to ~6. Keep the IME handling and `composer_id()` as is.
- Right side: emoji button (opens step 8's picker) and a single icon button that is a thumbs-up
  "quick like" (sends "👍" via `ConversationAction::Send`) when the draft is empty and a Send
  arrow (`primary`) when it is not. Replace the "Send" text button.

### Step 7. Nav rail + move the status bar (`app/mod.rs`)

- `Panel::left("zalor-rail")` 64-70 px, `rail_bg` fill, before the chat-list panel. Top: own
  avatar (40 px, initials until step 10; click opens the account modal, step 11). Tiles 48×48
  radius 8 with Phosphor icons in white: Messages (badge = `State::total_unread`, "5+" cap),
  Contacts. Bottom: Settings. Selected tile `rail_active`.
- Keep a `Section { Messages, Contacts }` enum in `UiApp`; Contacts shows step 12's screen.
- Remove the top status bar (`app/mod.rs`): connection state becomes a thin banner at the
  top of the chat list when not Online ("Connecting…" spinner / "Offline" / "Disconnected" in
  error colour with the reason as hover text); `last_error` becomes a dismissible banner in the
  same place; "Sync messages from phone" and its progress move into the chat-list banner (the
  reference's "Syncing messages…" strip with × to dismiss) and the settings screen; "Log out"
  moves to settings and the account modal.
- Raise `with_min_inner_size` (`app/mod.rs`, `WindowSpec`) to ~[760, 480]; auto-hide the info panel when the
  central area would drop under ~420 px.

### Step 8. Emoji picker and reacting

- A popup (`egui::Popup` / `Area`) anchored to the composer's emoji button: a grid of ~80 common
  Unicode emoji (monochrome until colour emoji lands). Click inserts at the cursor.
- Message hover actions: on hover of a bubble, show the thumbs-up circle at its bottom-right
  corner; click sends `Command::React` (exists, `zalor-model/src/event/command.rs`) with 👍; long
  hover or right-click opens a 6-emoji strip (❤ 😆 😮 😢 😡 👍). Needs a `LogAction::React` and a
  `State` helper that builds the command; add it in zalor-model with a test.

### Step 9. Info panel (right)

- `Panel::right("zalor-info")` 320-344 px, toggled by step 4's button; remember per session.
- Content for now: centred 17 px title ("Group info" / "Conversation info"), 56 px avatar, name,
  quick actions row (Mute, Pin, Add members, Settings) as 32 px grey circles with 12 px labels,
  disabled where the model lacks support (Pin could call a future `Command::Pin`).
- Collapsible sections (`egui::CollapsingHeader` restyled, or a custom header with a caret icon):
  Members (count; list later), Photos/Videos (thumbnail grid from the open window's image
  attachments, 4 columns × 72 px), Files (list from file attachments: icon, name, size), Links
  (scan text messages for URLs). Empty states as centred secondary text. 8 px `page_bg` bands
  between sections.
- Pinned-message banner (S3) needs model data (pinned message per conversation); add it to the
  model first, then draw it as a top panel under the header.

### Step 10. Images: avatars, image bubbles, file cards

- The model already carries `avatar_url` on `Account`, `Profile` and `Conversation`, and `url`
  on attachments. Add a `TextureCache` in zalor-ui keyed by URL with a bounded LRU, filled by
  bytes the app crate fetches (the client owns cookies/headers; the UI must not do network I/O).
  Proposed contract: `Command::FetchMedia { url }` → `ClientEvent::MediaLoaded { url, bytes }`
  (zalor-model), decoded with `image` (add `jpeg` and `webp` features; MIT/Apache-2.0).
- Avatars: circle-clip the texture (paint as `egui::Image` with `corner_radius(size/2)`); fall back
  to initials. Group composite: 2×2 grid of member avatars when the conversation avatar is unset.
- Image bubbles: thumbnail sized from `AttachmentKind::Image { width, height }` (fit within
  ~320×320), radius 8, no bubble padding; click opens a viewer window. Row height is known before
  the image loads, so the height cache stays valid.
- File cards (S4): 38 px type tile (colour by extension), name 14 px semibold elided, size +
  status 13 px secondary, download icon button → `LogAction::Download(uid)`.
- Stickers: 120 px image, no bubble.

### Step 11. Modals: account info and settings

- A shared `modal(ctx, id, title, width, body)` helper using `egui::Modal` (scrim black 30 %,
  radius 8, 48 px header with × button). The incoming-call prompt from step 0 should use it.
- Account modal (S5): 400 px; cover area filled with the zalor brand gradient
  (`#4f46e5`→`#0d9488`, from the app icon — not the official artwork), 72 px avatar, display name,
  phone if present, a "Log out" button.
- Settings modal (S6): 760×560, left 200 px sidebar with icon rows (General, Notifications,
  Appearance, Sync, About) and content cards on `page_bg`. Appearance: theme Light/Dark/System
  (`ctx.set_theme`). Sync: the start/cancel/progress controls moved from `app/mod.rs`.
  About: the zalor icon (`packaging/icons/png/128x128.png`, include as bytes), version, licence.
  Persist choices once the app crate has a settings store (stage2-ui §1.4 `craft-settings`).

### Step 12. Contacts screen

- When the rail's Contacts tile is active: left column = nav list (Friends; others disabled until
  the model supports them), centre = header + card with search field and the friend list from
  `State`'s profiles, grouped by first letter (Vietnamese-aware collation via
  `zalor_model::text`), 72 px rows with 48 px avatars. Click opens/creates the 1-1 conversation
  (needs a model helper to find the direct conversation by peer).

### Step 13. Login screen restyle (`account/login.rs`)

- Page fill `#e8f3ff` (light) / `#16171a` (dark). zalor icon (64 px, from
  `packaging/icons/png/128x128.png`) + "zalor" wordmark in Inter SemiBold above a 480 px white card
  (radius 12, shadow). Card header "Sign in with QR code" 48 px + divider. QR in a bordered rounded
  frame (QR_SIDE 260→236 is fine either way) with the existing state texts as the caption. Keep all
  current states and buttons (`account/login.rs`, `LoginScreen::show`). Keep "Zalo" only where it names the user's
  account or the phone app ("Scan with the Zalo app on your phone").

### Not planned yet (need model or protocol work first)

Focused/Other tabs and labels, mute state, mention markers, replies/quotes, pinned messages,
typing indicator, group read receipts with avatars, reminders/notes/polls, cloud storage, the
toolbox. Each needs fields in `zalor-model/src/domain.rs` and the stage-1 protocol mapping before
UI work.

### Assets and licences summary

| Asset | Licence | Needed by |
|---|---|---|
| Inter Regular (bundled) | SIL OFL 1.1 | all |
| Inter SemiBold | SIL OFL 1.1 | step 2 |
| Phosphor Icons font (or `egui-phosphor` crate) | MIT (crate MIT/Apache-2.0) | step 2 onwards |
| Noto Color Emoji (optional) | SIL OFL 1.1 | step 8, if colour fonts are enabled |
| `image` crate `jpeg`/`webp` features | MIT/Apache-2.0 | step 10 |
| zalor icon (`packaging/icons`) | BSD-3-Clause (project) | steps 7, 11, 13 |
| Official logo, wordmark, mascots, stickers | trademarked / proprietary | **never** |
