# Touch

One set of gestures on Android, on touchscreen laptops (Windows, Linux) and in the browser.
`input_mode` follows whatever was used last, so a finger and a mouse can take turns in one
session. Nothing here has been tried on a touchscreen laptop or a phone by hand: it is checked
by tests that play touch events (`ui_tests/touch_flows.rs`, `ui_tests/media_touch_tests.rs`,
`ui_tests/menu_check.rs`).

## Gaps that were open

| Gap | Now |
| --- | --- |
| Two fingers could press a button (and send) | The second finger takes the click away (`style/touch_guard.rs`) |
| A long press took 0.8 s outside Android | 0.5 s wherever a finger is in use |
| A chat row had no swipe | Swipe left opens the row's menu (`components/row_swipe.rs`) |
| Folder tabs were sorted by buttons only | Drag the grip in "Folders"; the buttons stay |
| A panel's splitter was 10 points wide | 44 points with a finger |
| Three sliders (sticker maker, background dimming) were mouse sized | Finger sized |
| Locking at once needed Ctrl+L | Tools menu, "Lock now" |
| Selecting everything in the gallery needed Ctrl+A | "Select all" beside the count |

## Still open

- Pinned chats have no order of their own (Zalo sorts them by the last message), so there is
  nothing to drag.
- The command palette opens by keys only. Each of its entries has a control of its own, so a
  finger misses nothing but the palette.

## Actions that ask more than a click

| Needs, with a mouse or keyboard | What it does | By finger |
| --- | --- | --- |
| Right click | Menus of messages, chat rows, stickers, GIFs, gallery tiles, notifications, starred messages, call tiles, group files, spelling | Long press; a chat row also swipes left |
| Hover | Reply and "more" beside a bubble | Long press (the menu has both); swipe the message to reply |
| Hover | React button and its palette | Tap the bubble, then the button; long press has the palette |
| Hover | Tooltips: who reacted, why a message failed, what expired | Hold the thing; the reaction list is also in the menu |
| Hover | Highlights of rows and buttons | Nothing is revealed by them |
| Double click | Zoom a picture | Double tap, or pinch |
| Double click | Seek or full screen in the video player | Double tap |
| Double click | React to or select a message | Double tap |
| Middle button | Nothing uses it | |
| Wheel | Scrolling | Drag, with momentum |
| Wheel, Ctrl+wheel | Zoom in viewers, gallery tile size | Pinch; "Smaller" and "Larger" buttons |
| Drag | Pan a picture, crop, move the mini player, scrubbers, sliders | The same, with a finger |
| Drag | Select tiles in the gallery | Long press, then drag |
| Drag | Select text in a message | Long press, "Select text", drag the handles |
| Drag | Width of the chat list | Drag the edge (44 points) |
| Drag | Drag a file or picture out | Android: hold, then drag. Elsewhere: "Save" or "Share" in the menu |
| Drag and drop | Drop files into a chat | The attach button |
| Arrows, Esc | Move between pictures, close a viewer or dialog | Swipe sideways; drag down; the close button; Back |
| Keys (+, -, 0, 1, L, R, C, S) | Picture viewer: zoom, rotate, copy, save | Toolbar buttons and pinch |
| Keys (F, M, P) | Video: full screen, mute, mini player | Player buttons |
| Ctrl+B, I, U, Z, Y | Format, undo and redo in the message box | The "Format text" bar |
| Ctrl+A, Ctrl+C | Select and copy recognised text | "Copy all" and "Copy" |
| Ctrl+F, N, K, comma, slash | Search, new group, palette, settings, shortcut list | The search field, its buttons, Settings |
| Ctrl+Shift+A, M, L, O | Catch up, unread filter, filters, own window | The list's chips and menus; a window only on desktop |
| Ctrl+Shift+B | Hide the chat list | The rail's button |
| Ctrl+1 to 9, Ctrl+Tab | Go to a chat | Tap it |
| Ctrl+L | Lock | Tools menu, "Lock now" |
| Ctrl+W | Close a chat window | The window's close button |

## No accidents

- A drag that starts on a button scrolls and presses nothing.
- A long press is not followed by a click.
- Once a second finger lands, the press is no click, and two resting fingers open no menu.

## For new code

Use `response.context_menu` for menus (a long press opens it), call
`row_swipe::opens_menu` before it on list rows, send on `clicked()` and never on press, and
reveal nothing on hover that has no other way in.
