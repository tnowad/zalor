# Accessibility

## What there is

| Platform | Screen reader | Keyboard | High contrast, reduced motion, text size |
|---|---|---|---|
| Linux, Windows, macOS | AccessKit (Orca, NVDA/Narrator, VoiceOver) | yes | yes |
| Android | none: eframe's AccessKit needs the game-activity backend, zalor uses native-activity | hardware keyboard | yes |
| Web | none: the page is a canvas with no accessibility tree | yes | yes |

- Every control has a name in the interface language. Chat rows, messages, system lines, day
  separators and the chat's title read as sentences (`messages/describe.rs`,
  `chats/chat_list/rows.rs`).
- New messages of the chat on screen are read politely (at most one announcement in 3 s, with the
  count); other chats are only named (at most one in 10 s). Hidden and muted chats, a locked
  window and a covered chat say nothing.
- Keyboard: Tab and Shift+Tab, arrows in lists and menus, Shift+F10 or the menu key for context
  menus (changeable in Settings, Shortcuts), Enter on a message with one link opens it, Escape
  closes the top thing only. Dialogs and picture or video viewers keep the keyboard and give it
  back. A ring shows where it is, until the mouse or a finger is used.
- Text and icons are measured against WCAG AA in both themes, every accent and high contrast
  (`style/theme.rs`, `style/contrast.rs`).

Zalo messages cannot be edited, so there is no "edited" state to say.

## Tests

`app/a11y_walk_tests.rs` fails on any stop without a name or role on the main screens, and on
text cut off at 320x568 with the largest text size. `app/a11y_keys_tests.rs` drives the keyboard
as a Linux and a Mac machine send it. A new screen belongs in the walk.

## Still to try with a real screen reader and person

- Orca, NVDA, Narrator and VoiceOver: whether the sentences are too long or in a good order, and
  whether announcements interrupt reading.
- Vietnamese speech: whether the reader's voice handles the mixed names, numbers and times.
- Browse (virtual cursor) modes over the message log and chat list, which draw only what is on
  screen: what is scrolled away is not in the tree.
- A whole session by ear: sign in with the QR code, find a chat, read, reply, send a file, call.
- A conversation in a window of its own: announcements come from the main window only.
- A message with several links: only the context menu's actions reach it from the keyboard.
