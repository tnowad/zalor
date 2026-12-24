# Changelog

## Unreleased

### Reliability
- A message is no longer lost when zalor stops right after receiving it: the server is told a
  message has arrived only once it is in the chat cache on disk, and sends it again otherwise.
  Repeats change nothing: no second message, notification, unread count or reaction, and an
  encrypted message stays readable.
- A flood of events or a slow disk no longer grows memory without limit: zalor stops reading from
  the server until it has caught up. If messages cannot be saved (disk full or read-only), zalor
  says so.
- A long backlog arrives in one go instead of stopping after 20 pages until the next reconnect.
- A recall that arrives before its message is applied, an expired disappearing message no longer
  comes back, and an old group call invitation no longer rings.
- `zalor tail` and `zalor sync` no longer mark what they receive as received for the app; `tail`
  may show earlier messages again.
- Signing in to another account without signing out no longer overwrites that account's cached
  chats.

### Changed
- The chat cache is a folder per account with one file per conversation, and only what changed is
  written: one new message writes about 17 KiB on a heavy account, not 18 MiB every two seconds
  while messages arrive. The single file of earlier versions is moved on the first start
  ([docs/chat-cache.md](docs/chat-cache.md)).
- Android: the chat cache is saved as soon as the app is paused.
- Deleting, pinning, archiving, reading and marking a chat unread are saved without waiting for
  the server's answer.
- The text of a disappeared, recalled or deleted message is also removed from the set-aside
  copies of the chat cache.
- Going back to an earlier version and upgrading again keeps the stars and 1-1 messages that only
  the chat cache folder has.

### Fixed
- A sign-in that could not be used no longer deletes the account's chats on this computer or
  phone. A locked keyring, a session file that cannot be read, or a session Zalo refuses or that is
  missing now shows the sign-in screen with the reason, and the chats come back on signing in to the
  same account. Only signing out removes them.
- Switching back to an account used earlier keeps its cached chats instead of starting over them.
- A chat cache that cannot be read is kept aside instead of being written over or deleted.
- Chats of an account signed out with `zalor logout` are not shown at the next start.
- Android: the end-to-end key stores of accounts that are not signed in are sealed at start-up too,
  and plain leftovers of interrupted saves of key files are removed.
- Android: a sealed key file that cannot be opened for the moment is not counted as nobody's:
  signing out leaves another account's sync key.
- Android: Settings, the encrypted-chat notice and the sync error say "protected by this phone"
  instead of naming a system keyring.

### Security
- Hidden chats no longer show at startup before the server says which they are: they are kept with
  the chat cache, and without them no chat is shown until the answer comes. They are also left out
  of starred messages, recent searches, search results, to-do lists, unread badges and more
  pickers.
- Opening a hidden chat from Contacts, a link or a notification asks for the hidden-chat PIN.
- If the hidden chats cannot be read, "Show chats anyway" shows the chats for that session.
- "Mark as read" and "Reply" on a notification do nothing while zalor is locked.
- `zalor chats` warns when it cannot read which chats are hidden.
- Accepting a call from its notification while zalor is locked answers only after unlocking.
- A reply typed on a desktop notification while zalor is locked now says that it was not sent.
- Android: a voice recording releases the microphone as soon as the app goes to the background.
- Locking zalor while its window is in the tray pauses a voice preview that is playing.
- Signing out, also after the session has expired, removes the account's files, the picture cache
  and temporary copies of videos and files. The encryption key store is kept.
- An expired session can be logged out from its prompt.
- Imported history is shown only to the account that imported it.
- Temporary copies of videos and files are private to the running app, not in the shared temporary
  directory.

### Accounts sharing a computer
- Saved bank accounts belong to the account that saved them. Those saved by an earlier version,
  with the quick contacts, muted callers and mute exceptions, are set aside; the signed-in account
  is asked once whether they are its own, seeing only the bank and last digits. Settings > Data &
  storage can take them back or delete them.
- Export holds the signed-in account's data only. Restore takes only that account's part of a
  backup, also of one made by an earlier version, and says what it left out.
- Mutes, muted callers, mute exceptions, quick contacts and the chats allowed to be translated
  are kept per account. One account's mutes are no longer shown to, or written to the server for,
  another account. With one account on the computer the muted chats move to it. Translation asks
  again in each chat.
- The sign-in QR code carries a stored trusted-device link only when its account is the one
  signing in again. After signing out, the next QR code links the device anew.
- Signing in with another account in a running zalor starts with fresh views: unsent text in the
  composer, recently used emoji, searches and open forms no longer carry over.
- "Remove other accounts' data" also removes their saved bank accounts, preferences, imported and
  synced history and recent searches, and says so.
- Restoring a backup no longer takes a chat cache or imported history that is named for the
  signed-in account but holds another's.

## 0.1.1-nightly.20261224.1

Android and touch screens have not been tried on a real phone, and most of this has not been
tried against live Zalo. No Android APK is attached: there is no release signing key yet.

### Phone, tablet and desktop sizes
- Narrow and short windows are usable throughout: chat list, conversation, composer, contacts,
  groups, polls and reminders, settings, sign-in, search, My Documents and calls.
- On phones, dialogs open as full-screen sheets, conversation details are a page with a back
  button, and buttons that do not fit move into "More" menus.

### Touch screens
- Scroll lists, dialogs and messages with a finger; buttons and rows grow to finger size once you
  touch the screen, and stay as before with a mouse.
- Messages: swipe towards the middle to reply, long-press for the menu, "Select text" to copy part
  of a message.
- Pictures and videos: pinch or double-tap to zoom, swipe between pictures, swipe down to close,
  double-tap a video to seek.

### One shared look
- Switches, checkboxes, radio buttons, dropdowns, text fields, buttons, list rows and empty states
  now look and behave the same on every screen.
- Better keyboard use: visible focus, Tab stops and accessible names on more controls.

### Android
- The app now signs in to your real account instead of showing made-up data. Signing in is likely
  to end your desktop or web session.
- Vietnamese typing (Telex, VNI), autocorrect and swipe typing, with a fitting keyboard for
  search, phone numbers, dates and codes.
- Background delivery (can be turned off in Settings) and notifications with reply, mark as read,
  and accept or decline for calls.
- Pick, save, open and share files, receive shares from other apps, copy and paste pictures.
- Voice messages, call audio and the front or back camera. No screen sharing in calls.

### Web build on phones
- Fits phone screens and safe areas without page zoom or pull-to-refresh; the browser's Back goes
  one level at a time. The web build is still a demo with made-up data.

### App lock
- A call can be ended, and a camera or screen being shared can be turned off, from the lock screen.
- Keyboard and Back on the lock screen no longer act on what is behind it, and it scrolls in small
  windows.

### Downloads
- A file gets its name only once it is complete, two files of the same name no longer overwrite or
  open each other, and expiry or clean-up deletes only its own file.
- Opening or playing a file that is still downloading waits for it instead of fetching a copy.
- Windows device names (such as `CON`) are no longer used as file names.
- Playback pauses when the sound device goes away.

### Code
- The large source files were split into feature folders, with no intended change in behaviour.

### Known issues
- On the desktop, "Accept" on a call notification answers the call while the app is locked.
- A hidden chat can appear for a moment at startup.
- Leaving a chat while recording a voice message can leave the microphone recording in the
  background until you return to the chat or the recording is dropped. Send or discard the
  recording before leaving. (Older than this release; a fix is in review.)

## 0.1.1-nightly.20261224

Most of this has not been tried against live Zalo yet.

### Features from Zalo Android and Zalo PC
- Photo editor, HD photos, favourite stickers and the sticker store, voice preview.
- Chat list and search: mentions filter, search history, undo delete, quick contacts.
- Groups: reminder repeats and calendar, group board, admin delete, bulk select, link QR.
- Calls: ringtones, joining an ongoing group call, hold, speaker view.
- Official Accounts, profiles, QR reading, block sharing, My Documents.

### Security
- Risky received files ask before opening, and links are limited to safe schemes.
- Hidden chats no longer show in notifications, pickers or media controls.
- Encrypted groups no longer send content in the clear.

### Logs keep your messages out
- Debug logs, error texts and panic messages no longer carry message text (end-to-end chats
  included), names, phone numbers, tokens, cookies, keys, passwords or the hidden-chat PIN's hash.
  Libraries that log payloads or cookies stay at warnings unless `RUST_LOG` names them.

### Zalo's own icons (optional)
- `zalor icons extract <Zalo PC install or bundle>` copies the icons of your own Zalo client into
  zalor's data directory; the app then draws them (rail, chat list, composer, message actions,
  viewers, file types) and keeps Phosphor for the rest. zalor ships none of Zalo's artwork.

### Data and storage
- Settings > Data & storage: how much space zalor uses (media messages, saved files, cache, system
  data, other accounts), Clear cache, Review and clean up (delete the downloaded photos, videos,
  files and voice messages of chosen conversations; messages stay) and Remove other accounts' data,
  as in Zalo PC's resource management. See `docs/re/storage-management.md`.
- "Save file in folder", auto-download of files and voice messages under 30 MB (on by default), and
  the "open this file?" question for unusual extensions with "Always open files that have
  extension".

### Linux and service managers
- Works with any init system: systemd, `OpenRC`, runit, s6 and dinit (see `docs/linux.md`).
- SIGTERM, SIGINT and SIGHUP (logout, `systemctl stop`, `sv down`, Ctrl+C) quit like the tray's
  Quit, so the chats and settings are saved; a second signal exits at once.
- Start at login uses a systemd user unit (`zalor.service`, `Type=notify`, watchdog, restart on
  crash) where the graphical session is a systemd target, and the XDG autostart entry elsewhere.
  An AppImage's entry now names the `.AppImage` file rather than its temporary mount.
- Readiness for service managers: `sd_notify` (`READY`, `STATUS` with the connection state,
  `STOPPING`, `WATCHDOG`), and `--ready-fd N` / `ZALOR_READY_FD` for s6 and dinit.
- Logs carry syslog priorities when stderr is the journal, so `journalctl -p warning` works.
- After a suspend (logind or elogind `PrepareForSleep`) or when the network comes back (the
  network portal, or `NetworkManager`), the connection reconnects at once.
- A shutdown waits (logind delay inhibitor) for zalor to save and quit.
- New setting "Lock zalor with the screen": the app lock engages when the desktop locks.

## 0.1.1-nightly.20261207

- Colour emoji: Noto Color Emoji COLRv1 is bundled and UI-text emoji render in colour.
- Window placement is saved and restored across restarts.
- Crash start guard: a start that never reaches its window runs the next one in safe mode
  (`--safe-mode` or `ZALOR_SAFE_MODE=1`), preferring a software GPU and ignoring the saved
  placement.
- Start at login inside Flatpak uses the freedesktop Background portal (Snap reports it as
  unsupported).
- Debian (`.deb`) and Fedora/RHEL (`.rpm`) packages in the release, built with cargo-deb and
  cargo-generate-rpm.

### Performance and memory
- Message windows are capped at 500 messages each; older history is re-fetched on demand instead
  of accumulating in RAM.
- The picture/texture cache is bounded by 64 MiB (not just an entry count), with smaller
  per-image caps for inline photos and the image viewer.
- The Zalo emoji sheet no longer keeps a redundant full-resolution copy after it is uploaded
  (~34 MB less idle memory).
- Photo uploads decode and resize in two steps with streaming alpha flattening, cutting peak
  memory by roughly 40% for large photos.
- Noto Color Emoji and Phosphor are Brotli-compressed in the executable (~2.8 MB smaller) and
  decoded once at startup.
- Release builds use thin LTO and 16 codegen units so they parallelise across cores.

## 0.1.0 - 2026-12-07

First release. Unofficial and not affiliated with Zalo or VNG. The desktop app has not been
tested live at length: use a throwaway Zalo account.

### Messaging
- Chat list with unread markers, mute, labels, filters, row menu and global search with jump.
- Every message type is rendered: text, photos, videos, files, stickers, cards, links, polls,
  notices and quotes.
- Send text, replies, mentions and styled text; reactions, recall, forward, delete for me.
- Typing and online presence, delivered and read receipts, realtime sync with reconnect.
- Local chat cache restored before the first frame; history copied from the phone (sync).

### Media
- Send photos, files, contact and bank cards; download files; play video messages in the app.
- Zalo emoji sprites, avatars drawn as the official client does, light and dark themes.

### Calls
- 1-1 and group voice and video calls (Opus audio, OpenH264 video), camera preview and
  screen sharing, adaptive video quality.

### End-to-end encryption
- Signal-protocol E2EE chats (1-1 and group): text, photos, files, stickers and replies,
  prekey refill and renewal, keys kept in the system keyring.

### Groups
- Create groups; roles, settings, invite link, join requests, leave and disband, with the UI
  gated on admin rights; polls, reminders, notes and pinned messages.

### Contacts
- Find by phone, friend requests, blocking, birthdays, nicknames, chats with non-contacts.

### Settings
- English and Vietnamese, themes, notifications, start at login, keyboard shortcuts,
  collapsible sidebar, zoom, backup and restore of settings, hidden-chat PIN.

### CLI
- `zalor` command: QR login, whoami, chats, friends, groups, history, sync, tail, send,
  typing, read, react, recall, and Zalo PC backup decryption.

### Packaging
- Arch package (PKGBUILD), AppImage, Flatpak, Linux tarball, Windows and macOS recipes.
