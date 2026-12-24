# Changelog

## Unreleased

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
- Signing out, also after the session has expired, removes the account's files, the picture cache
  and temporary copies of videos and files. The encryption key store is kept.
- An expired session can be logged out from its prompt.
- Imported history is shown only to the account that imported it.
- Temporary copies of videos and files are private to the running app, not in the shared temporary
  directory.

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
