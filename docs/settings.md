# Settings and app features

What the Settings dialog (rail gear, `Ctrl+,`) holds, where each preference is stored, and what is
and is not supported. The pages follow the official Zalo PC Settings: General settings,
Notification settings, Hotkeys, and Export & sync.

App preferences live in `settings.json` in the config directory (`~/.config/zalor` on Linux;
`ZALOR_CONFIG_DIR` overrides it). Unknown fields are ignored and missing ones take their default,
so the file survives upgrades and downgrades. Code: `apps/zalor/src/settings/` (storage),
`crates/zalor-ui/src/settings/settings_ui.rs` (pages), `crates/zalor-ui/src/settings/app_prefs.rs` (the types the
dialog edits). The preferences that are one account's (mutes, mute exceptions, muted callers,
quick contacts, translation consent) live in `accounts/<uid>.json` beside it; see
[Accounts sharing a computer](#accounts-sharing-a-computer).

## General

| Setting | Key in `settings.json` | Notes |
|---|---|---|
| Language | `language` (`""`, `"en"`, `"vi"`) | Empty follows the system locale. Applies live. |
| Theme | `theme` (`system`, `light`, `dark`) | Applied before the first frame. `system` (the default for new installs) follows the OS and its changes: on Linux the colour scheme and accent colour come from the xdg-desktop-portal Settings interface (`org.freedesktop.appearance` `color-scheme`, `accent-color`) and follow the `SettingChanged` signal live (`apps/zalor/src/system/mod.rs`); the accent recolours links and text selection. Without a portal the windowing system's own report is used. |
| Zoom | `ui_zoom_percent` | Also `Ctrl +`, `Ctrl -`, `Ctrl 0`. |
| Start zalor when I log in | `autostart` | See Start at login. |
| Lock zalor with the screen | `lock_with_screen` (default on) | Linux only. When the desktop locks the screen (logind or elogind, or the screen saver service), the app lock engages, if a passcode is set. Where neither is there the switch is off and says so. See [linux.md](linux.md). |
| Lock after a time without use | `lock_after_idle` (minutes, default 0: off) | Every system. 1, 5, 15, 30 or 60 minutes without a key, pointer or touch in any zalor window, sleep included; needs a passcode. A call or playing video counts as use. A restored backup never makes it later. |
| Start minimised to the tray | `start_minimized` | Only with start at login; needs a tray icon. |
| (desktop action only) | `muted_until_ms` | "Mute notifications for 1 hour" from the launcher's right-click menu (`zalor-desktop --toggle-mute`); see `launch.md`. |
| Close to the tray | `close_to_tray` | |
| Keep my sign-in in the system password store | `store_in_keyring` (default on) | See Login storage. |
| Show in desktop search | `desktop_search` | On (default), Linux only. Contacts and conversations answer KDE KRunner and GNOME Shell searches. See Desktop search. |
| Show last messages in desktop search | `desktop_search_previews` | Off (default), Linux only. Any program in the session can ask the search. |

## Damaged files

`settings.json`, `accounts/<uid>.json` and Android's `notify.json` are read value by value
(`crates/zalor-ui/src/platform/stored.rs`): one that cannot be read takes its default, the rest stay. A
file that was not read in full is moved aside to `<name>.bad` before anything is written over it
(to `<name>.bad2` while there is a `.bad`).

The app lock is kept in `app_lock.json` beside them, with a copy in the settings file. If its
own file is damaged the copy is used. Damaged settings still count where the lock itself can be
read in full, so that a file that says there is no passcode does not lock zalor. If neither can
say, zalor stays locked: the lock screen says the file is damaged, and "Log out" is the way
out. A passcode that an older copy (`.tmp`, `.bad`, `.bad2`) still holds opens its own account.

Wrong passcodes are counted in `app_lock_tries.json` there, so that restarting zalor gives no
new tries. The wait after six of them (3 minutes, longer each time, at most 30) runs only while
zalor runs, whatever the system time says.

## Data & storage

Settings > Data & storage holds the "Files" preferences and the data management page; details,
with what Zalo PC does, in [re/storage-management.md](re/storage-management.md).

| Setting | Key in `settings.json` | Notes |
|---|---|---|
| Save file in folder | `files.save_dir` | Empty is the system downloads folder. Applies to the next save. |
| Auto-download | `files.auto_download` (default on) | Files and voice messages of at most 30 MB that arrive live are fetched ahead; `.zip` never. |
| Message history: keep at most | `files.history_max_mb` (default 0, everything) | [history.md](history.md) |
| Message history: keep messages for | `files.history_max_days` (default 0, everything) | |
| Allowed extensions | `files.trusted_extensions` | Extensions that open without the "open this file?" question, added by its "Always open" box. |

The page also measures zalor's data (media messages, saved files, cache, system data, other
accounts), clears the cache, deletes the downloaded media of chosen conversations and removes other
accounts' data. None of it is stored in `settings.json`.

## Privacy page

Settings > Privacy, top to bottom: an overview (app lock, encrypted chats, backups, how what is
kept here is protected), where to see other signed-in devices (on the phone: no call for it is
known to PC or web), Zalo's own privacy settings, account security, what leaves this device, and
the data on this device.

"What leaves this device" is `crates/zalor-ui/src/settings/outside.rs`. Its tests fail when the
code gains an address that no entry covers, or a new file that opens connections: add what it
sends there, in both languages.

A setting `setting/me` leaves out is shown as "Not known", not as off: the PC client reads it as
0, but nothing shows what the server does with it.

Delete "Message history" removes the copies synced from the phone (`history/<uid>/`,
`imported-history/<uid>.json`), the search index made from them and the chat cache's set-aside
messages, then the long history (`messages/<uid>/`) as a history limit would: removed ids stay
remembered and nothing that old is stored again. The chat cache's newest messages, stars and
collections stay. A later phone sync stores its copy again.

Delete "Files from chats" removes only indexed downloads inside `media/<uid>/ZaloDownloads` that
are still what was downloaded. A file that cannot be removed now stays in the index.

## Login storage

The session secrets (`zpw_enk`, the cookies including `zpw_sek`, the refresh token) are one
keyring item per account: Secret Service (GNOME Keyring, KWallet, KeePassXC) through the
`keyring` crate, service `zalor`, account `session:<uid>` (stored as the item's `service` and
`username` attributes). `session.json` keeps only the non-secret fields (uid, device id, hosts,
timestamps) and a `secrets_in` marker, `keyring` or `file`. Code: `crates/zalo-client/src/session.rs`.

- A keyring write counts only when it reads back identical. Otherwise (no Secret Service, locked
  keyring, refused write) the whole session goes to `session.json`, mode 0600 in a 0700 folder.
- At startup `SplitSessionStore::migrate` moves secrets still in the file into the keyring: write,
  read back, compare, and only then rewrite the file without secrets (atomic rename). An
  interrupted run leaves either the old file (secrets intact) or the new one; the next start
  finishes it. A leftover `session.json.tmp` is deleted afterwards. A file with no secrets in it is
  never migrated.
- Turning the setting off moves the secrets back into the file first and deletes the keyring item
  only after the file holds them again.
- Logout (and signing in as another account) deletes the keyring item. If the keyring refuses the
  delete the logout still completes and a warning is logged.
- The status line under the switch shows where the login is: keyring, private file, or private file
  because the keyring is unavailable. `zalor` (CLI) always follows the default (keyring when
  available); it does not read this setting.
- The E2EE key store's wrapping key (`e2ee:<uid>`) is separate and always uses the keyring when
  there is one.
- Backups never contain the session or any keyring item (`apps/zalor/src/backup/`). After a
  restore on a new machine you sign in again.
- An archive can come from anyone, so a restore takes only the settings listed in
  `restored_settings` (`apps/zalor/src/backup/scope.rs`) over this machine's: looks and habits.
  It keeps the autostart switches, `store_in_keyring`, the save folder, trusted file types, the
  window's place, running mutes and do-not-disturb timers, the account's chat mutes and its
  consent to translate. It can turn message previews and desktop search off but not on, and
  screen-lock locking on but not off. A background picture is a path on the machine that made
  the archive: it is never taken, and one chosen here stays.
- Export and restore are for the signed-in account (`apps/zalor/src/backup/scope.rs`): its chat
  cache, drafts and imported history, and `settings.json` without other accounts' app-lock
  hashes and sync notes. A restore takes the same from an archive, also from one of an earlier
  version that holds every account, writes no other account's file, keeps a passcode set on this
  computer, sets imported messages that name no account aside, and says what it left out.
- Messages waiting to be sent (`outbox/`) are in no backup, and a restore writes nothing there:
  an old queue is never sent again.

## Signing out

"Log out" (also the one on the app lock screen, and after the session has expired) removes what the
account left on this computer. An expired session on its own removes nothing; neither does "Log in"
on its prompt. `crates/zalor-backend/src/real/files/sign_out.rs` does the work.

| Removed | Kept |
|---|---|
| The login (session and its keyring item) | The end-to-end encryption key store (`<data>/e2ee/<uid>.json`) and its keyring key `e2ee:<uid>` |
| The account's chat list and messages, synced history, search index, drafts, to-dos, recent searches, sticker list, settings cache | Files you saved ("Save to Downloads", "Save as"), and history you imported from a backup (`imported-history/<uid>.json`): only that account is shown it ("Imported history" below) |
| Files opened or downloaded ahead (`<data>/media/<uid>/ZaloDownloads/`) | App settings (`settings.json`, `attachments.json`, call devices). Saved bank accounts (`attachments/<uid>.json`), which exist nowhere else: only that account is shown them |
| Queue cursors; the sync key (`sync2.json`) when it is this account's | Other accounts' files; the device identity and trusted-device links (`device.json`, `trust.json`) |
| The whole picture and avatar cache and the "not found" list, **other accounts' pictures included**: files are named by URL, not by account; they are downloaded again when needed | Zalo's emoji sheet |
| Videos for the in-app player and other passing copies (`<cache>/tmp/<process>`), calendar files of reminders, on Android `cacheDir/shared` | |

The window shows signed out at once; the files are removed after that. The account is noted in
`signed-out/<uid>` until all of them are gone, so a file that cannot be removed (Windows, while
another program has it open), or closing the app half way, leaves the rest to the next start.
Links are not followed: if a folder of zalor's data is a link to elsewhere, what is behind it
stays. A folder chosen for saved files is left even if it is inside one of zalor's.

Passing copies are kept in zalor's cache directory, in a folder of the running copy's own (0700 on
Linux and macOS), not in the shared temporary directory. When the app starts, folders of copies
that are no longer running are removed, as are files older than a day in the `<tmp>/zalor` of
earlier versions (only if it is yours and not a link) and calendar files older than ten minutes.

With several accounts remembered ([accounts.md](accounts.md)), signing out removes that
account's files only and keeps the others' logins.

`zalor logout` (CLI) removes the login, this account's queue cursors, sync key and synced history,
and notes the account in `signed-out/`: the desktop app removes the rest the next time it starts. It says what stays until then;
`logout --remove` deletes the account's files at once ([accounts.md](accounts.md)).

## Accounts sharing a computer

What earlier versions kept for every account together is moved at the first start of a newer
one, before anything is removed. One account leaving the only trace here does not show the data is
its: an account that signed out of an earlier version may have left none. So:

- The muted chats go to the only account known here, so that they stay quiet. A wrong guess shows
  nothing: Zalo keeps each account's own mute list, which replaces them when it is read. With
  several accounts, or none known, they are set aside.
- Saved bank accounts, quick contacts, muted callers and mute exceptions are set aside. The
  signed-in account is asked once, in one question, whether they are its own ("These are mine" /
  "Not mine"), with the bank name and the last digits only. Closing the question answers nothing
  and it is asked again at the next start. "Not mine" keeps them hidden; another account that signs
  in is asked too.
- Translation consent is set aside and never taken: zalor asks again for each chat.

Settings > Data & storage shows what is set aside ("Data without an owner"), imported messages
included, and can take it back ("These are mine") or delete it, each after a confirmation.

Which accounts have been here is noted in `accounts.json` in the data directory, which sign-out
keeps, and read from the traces accounts left (per-account files, the stored session,
trusted-device links, the sync key, queue cursors). A list that cannot be read counts as an
unknown account.

The new files are written before the old ones are changed, so a move cut short, or stopped by a
full or read-only disk or a damaged file, is tried again at the next start. An earlier version run
again does not touch the new files; what it stores for every account together is moved by the same
rules at the next start of a newer one.

"Remove other accounts' data" removes their chats and synced history, drafts, to-dos, recent
searches, downloads, imported history, saved bank accounts and preferences. Their login, keys and
app passcode stay. The signed-in account is not touched.

Trusted-device links (`trust.json`) carry their account's id and are not moved. The newest one
is used for a QR code only when that account is known to be signing in again (its session
expired); after a sign-out the next QR code links anew, so that whoever scans it is not offered
another account's link.

| Data | Now | Taken at |
|---|---|---|
| Saved bank accounts | `attachments/<uid>.json` (0600); set aside in `attachments/unowned-data.json`. "HD photos" and "capture without zalor" stay in `attachments.json`, for the device | The one question; Settings > Data & storage |
| Mutes, mute exceptions, muted callers, quick contacts, translation consent | `accounts/<uid>.json` (0600) in the config directory (Android: the app's files); set aside in `accounts/unowned-data.json` | The one question and Settings > Data & storage: quick contacts, muted callers and mute exceptions only |

Set-aside mutes are never taken: a mute is written to the account's server settings, which keep
each account's own list. Nothing of these is shown or sent while nobody is signed in.

What the window holds only in memory (unsent text and pictures in the composer, recently used
emoji, searches, open forms) is dropped when another account signs in.

Kept for the whole computer: the appearance, language, notification, chat, call-device and file
preferences, the download folder, the window's placement, the device identity and the two
attachment switches.

## Notifications

| Setting | Key | Notes |
|---|---|---|
| Notify new messages | `notifications` | Master switch; also in the tray menu. |
| Play a sound | `notify_sound` | A short chime zalor generates itself (`apps/zalor/src/notify/sound.rs`), played with `pw-play`, `paplay`, `aplay` or `play` (Linux), `afplay` (macOS) or PowerShell (Windows). No player, no sound. |
| Show message previews | `show_preview` | Off: the notification names who wrote, not what. |
| Notify for mentions in muted groups | `notify_muted_mentions` | On (default): a muted group still notifies when a message mentions you or @All, as the official client does (`isGroupMentionMeMuted` / `isGroupMentionAllMuted` in the muted branch of `_notifyNewMessage`). Do-not-disturb still wins. |
| Incoming call notifications | `notify_calls` | Calls ring even in do-not-disturb hours. |
| Do not disturb | `dnd` (`enabled`, `start_minute`, `end_minute`) | Minutes after local midnight; a range may cross midnight (22:00 to 07:00). |
| Follow system Do Not Disturb | `follow_system_dnd` | On (default): no message notifications while the desktop's own Do Not Disturb is on, checked every 5 s (`apps/zalor/src/system/mod.rs`): GNOME `show-banners` off (through the portal), KDE `org.freedesktop.Notifications` `Inhibited`, and for mako `makoctl mode` listing `do-not-disturb`. Calls still ring. |
| Timed do not disturb | `dnd_until_ms` (0 is off) | Set from the tray's "Do not disturb" submenu (1 hour, until 08:00 tomorrow morning, off) and "Mute all notifications" (until switched off). Messages only; calls ring. |
| Muted conversations | `mutes` (conversation id to end time, ms), `mutes_synced`, in `accounts/<uid>.json` | See Muting. |
| Sync suggestion | `sync_suggest`, `sync_handled` | On (default): "Sync recent messages" shows until this computer has synced from the phone for the account or the suggestion was closed (`sync_handled`, account ids). |

The decision for one message is `notify::should_notify` (switch on and the user is not looking at
that conversation: window shown, focused and the conversation open) and `notify::notice_allowed`
(conversation not muted or the message mentions you, not in do-not-disturb hours); the notifier
thread reads the settings for every message, so a change applies at once. Muted conversations are
also left out of the unread count on the tray badge and the launcher badge, unless the conversation
holds an unread mention.

A message that is recalled, deleted or disappears leaves what was shown of it: the model thread
keeps the time of the next disappearing message, so this needs no window. On the desktop the
conversation's notification closes if it shows that message (Linux; macOS and Windows cannot close
one), and one still held back is not shown.

The tray menu lists the five most recently active unread conversations with their counts (same
rule); clicking one opens it. The tray also has the do-not-disturb submenu and "Mute all" switch.
Windows and macOS trays keep the older menu without these.

### Sounds, quiet and the lock

- Each kind of notification has its own sound (Chime, Knock or Off): direct messages, groups,
  mentions, reactions, and reminders with birthdays (`desktop.sounds`). "Play a sound" still
  switches all of them off. On Windows and macOS the sound belongs to the notification, so Focus
  and Do Not Disturb silence both; there Chime and Knock are two of the system's sounds.
- When the app lock engages, message notifications already on screen are withdrawn (Linux only;
  Windows and macOS offer no way to take one back through the library used, and Settings says so),
  and a ringing call names nobody: one already on screen is replaced (Linux).
- Reply, "Mark as read", replacing per chat and withdrawing need a freedesktop notification
  server. Windows and macOS show one notification per batch, without actions.
- macOS shows the unread count on the Dock icon; Windows in the window title; Linux on the
  launcher icon. The tray icon carries the count (1 to 9, "9+") on all three.

### Linux desktop integration

On a freedesktop notification server a notification shows "Sender (Group)" and the text (or "New
message" with previews off), the group's or sender's avatar from the picture cache, the app icon
and the `im.received` category. A new message replaces the conversation's notification (its id,
and the `x-canonical-private-synchronous` key). Buttons and fields appear only where the server
advertises them (`GetCapabilities`): "Open" (click), "Mark as read" (`actions`), an inline reply
field (`inline-reply`, KDE Plasma) whose text is sent through the normal send path, and the
server's own sound (`sound`; otherwise zalor plays its chime). The body is escaped when the server
renders markup. A conversation read in zalor or on another device closes its notification, and the
launcher icon shows the unread count through `com.canonical.Unity.LauncherEntry` (KDE Plasma, Dash
to Dock). The count is sent when it changes, and again when a launcher takes the name
`com.canonical.Unity`, so one started or restarted later shows it too.

A message that is notified (after mutes, do not disturb and the rest) also marks the window as
wanting attention, unless it has the focus: the X11 urgency hint, or `xdg-activation` on Wayland.
Sway and i3 light up the workspace, task bars the entry. It is cleared when the window gets the
focus. A window closed to the tray has nothing to mark, and calls do not mark it. What the
compositor does with the request is its own choice: sway marks the window urgent (its
`focus_on_window_activation` default), GNOME Shell says the window is ready.

Code: `apps/zalor/src/notify/`, `apps/zalor/src/notify/dbus.rs`.

### Muting a conversation

Right-click a conversation in the chat list, Mute: 1 hour, 4 hours, until 8:00 AM, or until
turned on (the official menu's four choices), in the one row menu with pin, labels and the rest
(docs/re/chat-list-actions.md §1). The info panel's Mute button offers the same choices. A muted
row gets the grey badge and a bell-slash; Settings lists the muted conversations with a "Turn
notifications on" button.

Calls: a muted group's group calls raise no notification (`notify::call_allowed`); a 1-1 call
still rings in a muted chat. "Incoming call notifications" covers 1-1 and group calls.

Mutes are mirrored on the account's server list, as the official client does (found in the PC
bundle, `compact-app-pc.*.js`; details in docs/re/chat-list-actions.md §10):

- `GET {profile domain}/api/social/profile/getmute` with `{imei}` returns the muted list; zalor reads
  it after the chat list loads and applies it.
- `POST {profile domain}/api/social/profile/setmute` with the encrypted params
  `{toid, duration, action, startTime, muteType, imei}`: `toid` is the user or group id, `duration`
  seconds (-1 for "until turned on"), `muteType` 1 for a user and 2 for a group, `startTime` Unix
  seconds, `action` 1 to mute and 3 to unmute. zalor sends it when a mute is made or taken off.
- A `mute` control from another device changes the list at once.

The first server list read after this was added is merged with the local mutes, and the local ones
the server lacks are pushed once (`mutes_synced` in the account's file records it); from then on the server's
list replaces the local one at each sign-in.

## Language

`crates/zalor-ui/src/i18n.rs`. The strings are `key = value` lines in
`crates/zalor-ui/assets/lang/en.txt` and `vi.txt` (our own text; the official `lang-*.js` files were
only a reference for wording). `t("key")` returns the text for the current language, falling back to
English, then to the key. `tf("key", &[("name", value)])` fills `{name}` placeholders. The language
is process-wide, so the window, the tray and the notifier thread switch together.

Tests: both files have the same keys, no empty values, the same placeholders per key, and every
`t("...")` or `tf("...")` literal in `crates/zalor-ui/src` and `apps/zalor/src` is in `en.txt`.

To add a language: add a variant to `Lang` and its file, list it in `Lang::ALL`.

Not translated: text that comes from the model or the server, such as the sync progress line,
call history lines ("Outgoing call · 1:05"), notices of the group-event kind, and a few error
details from the OS. The preview labels in the chat list are, by matching the model's English
markers.

## Calls and media

| Setting | Key | Notes |
|---|---|---|
| Pause media during calls | `pause_media_in_calls` (default on) | When a call connects, other media players that are playing are paused, and zalor's own playing voice message or video too; afterwards the players zalor paused (and only those still paused) are resumed. |

### Desktop media integration (Linux)

- **Media keys and now-playing (MPRIS).** `apps/zalor/src/media/mpris.rs`. While a voice message or a
  video plays, or a call is connected, zalor owns `org.mpris.MediaPlayer2.zalor`
  (`org.mpris.MediaPlayer2.io.github.tnowad.Zalor` in Flatpak) with title, sender and length, and
  the headset and media keys, `playerctl` and the shell's media widget control it. With nothing
  playing the name is released, so zalor never takes the keys of another player. The UI side is
  `crates/zalor-ui/src/shell/media_session.rs`; the two meet in `zalor_model::media_hub`.

  | On | Play | Pause | Play/Pause | Stop | Seek |
  |---|---|---|---|---|---|
  | Connected call | unmute | mute | toggle mute | **hang up** | no |
  | Video player | play | pause | toggle | close the player | yes |
  | Voice message | play | pause | toggle | stop, back to the start | yes |

  A connected call takes the keys over from a video or voice message. The Play/Pause key is a mute
  button during a call and never hangs up; only Stop does, and few keyboards have one.
- **No sleep, no screen saver.** `apps/zalor/src/media/inhibit.rs`. A call (from the moment its audio
  starts) and a playing video hold an xdg-desktop-portal `Inhibit` request (idle and suspend),
  falling back to `org.freedesktop.ScreenSaver.Inhibit`. The request lives in an RAII guard: it
  is released when the call's audio is dropped (hang-up, failure, sign-out, panic unwinding) or
  when the video pauses or ends. A video the UI stops reporting about (a hung window) is let go
  after 5 s. If the process dies, the session bus drops the request with the connection.
- **Call audio and PipeWire.** Call audio goes through cpal's ALSA host, which the host routes to
  PipeWire (`pipewire-alsa`) or PulseAudio. The stream is not tagged `media.role=Communication`
  (ALSA's PCM API has no way to set it per stream, and cpal 0.18 offers no property hook on its
  PipeWire and PulseAudio hosts), so the desktop's role-based ducking and echo-cancel routing do
  not see a call; zalor runs its own echo cancellation and noise suppression instead
  (`docs/re/calls.md` §9).
- **Screen share and camera.** Group and 1-1 calls already carry video and screen sharing
  (`docs/re/calls.md` §9.8). A screen or window is captured with `xcap`, which on Wayland uses the
  ScreenCast portal and a PipeWire stream (the portal asks which screen); the camera is read
  directly from V4L2 (`nokhwa`), not through the Camera portal, so a Flatpak build needs
  `--device=all` for a camera until that changes.

## Start at login

`apps/zalor/src/startup/autostart.rs`. On Linux, when a systemd user manager runs and
`graphical-session.target` is active (GNOME, KDE Plasma and other sessions started through
systemd), it writes and enables the user unit `$XDG_CONFIG_HOME/systemd/user/zalor.service`
(`Type=notify`, restarted on a crash or a hang, stopped with the session; see
[linux.md](linux.md)). Otherwise (`OpenRC`, runit, s6, dinit, window-manager sessions without that
target, or `systemctl` failing) it writes `$XDG_CONFIG_HOME/autostart/io.github.tnowad.Zalor.desktop`.

With the unit, the XDG entry is written too, for a later login into a session that never starts the
target (the same account using Plasma one day and bare sway the next). It does not start zalor
twice: it has `X-systemd-skip=true`, so systemd's autostart generator leaves it alone, and it runs
`zalor-desktop --autostart`, which exits at once if the unit is enabled and the target is up.
A `zalor.service` the user wrote is never touched. A bare window manager reads the XDG entry only
if its configuration says so: see [linux.md](linux.md#sway-i3-and-other-bare-window-managers).
From an AppImage the entry names the `.AppImage` file (`$APPIMAGE`), not its temporary mount;
macOS writes the LaunchAgent `~/Library/LaunchAgents/io.github.tnowad.Zalor.plist`; Windows sets
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\zalor` with `reg.exe`. Start minimised adds
`--minimized`, which closes the window to the tray as soon as the tray is up (never without a tray).
On the host the entry is rewritten at each start so it follows the program if it moves.

Inside a sandbox that entry is private to the sandbox and never read by the host, so the mechanism
changes:

- Flatpak uses the freedesktop Background portal (`org.freedesktop.portal.Background`, through the
  `ashpd` crate). The first time the switch is turned on the desktop asks the user for permission;
  the request is made on a thread so the window does not block. If the user declines, the switch is
  turned back off. The entry is not rewritten at startup (that would ask for permission on every
  launch).
- Snap does not support start at login: the confinement has no equivalent portal, so the switch is
  reported as unsupported and turned back off.

`packaging/flatpak/cargo-sources.json` is not committed; the release flow regenerates it whenever
`Cargo.lock` changes.

## Global shortcuts

Settings > General, off by default (`desktop.global_shortcuts`): show zalor, and mute or unmute the
running call, while another application has the keyboard (`apps/zalor/src/global_keys/`).
While zalor is locked the key still mutes, but does not unmute: unlock first.

- Linux: the GlobalShortcuts portal. The desktop asks you and chooses the keys (zalor suggests
  Ctrl+Alt+Z and Ctrl+Alt+M). Without the portal the card says that it is unavailable.
- Windows: Ctrl+Alt+Z and Ctrl+Alt+M. macOS: Cmd+Option+Z and Cmd+Option+M. A combination that
  another program holds is skipped (Windows; macOS may give it to both). On keyboard layouts
  where AltGr is Ctrl+Alt, zalor takes AltGr+Z and AltGr+M while this is on.

## Check for updates

Settings > About (Help). The button asks GitHub for the project's public releases and compares
versions; pre-releases count only when you run one. A final release asks only for the latest
final release, a pre-release for the newest 30. The page offered is the project's own, built from
the release's tag. "Check automatically" (`desktop.check_updates`,
off by default) does the same 30 seconds after start and then daily, and shows one notification per
new version. The request carries `User-Agent: zalor` and nothing about you or your computer.
Nothing is downloaded or installed; "Open the release page" opens the browser. Code:
`apps/zalor/src/update/`.

## Keyboard shortcuts

`crates/zalor-ui/src/app/shortcuts.rs` is the one list. `Ctrl+/` shows it; the Shortcuts page prints it.
A test fails if two shortcuts that can be active together share a key. `Ctrl` is `Cmd` on macOS.

| Keys | Action |
|---|---|
| `Ctrl+F` | Search conversations |
| `Ctrl+N` | Create a group |
| `Ctrl+Tab`, `Ctrl+PageDown` / `Ctrl+Shift+Tab`, `Ctrl+PageUp` | Next / previous conversation |
| `Ctrl+1` to `Ctrl+9` | Go to conversation 1 to 9 of the list |
| `Ctrl+Shift+B` | Show or hide the sidebar (`Ctrl+B` stays bold in the message box) |
| `Ctrl+,` | Settings |
| `Ctrl+/` | This list |
| `Ctrl +`, `Ctrl -`, `Ctrl 0` | Zoom |
| `Esc` | Close a dialog or the picture viewer |
| `Enter` / `Shift+Enter` | In a conversation's search box: older / newer match (the official client has no key that opens it; the header button does) |
| `Ctrl+B`, `Ctrl+I`, `Ctrl+U`, `Ctrl+Z`, `Ctrl+Shift+Z` / `Ctrl+Y`, `Enter`, `Shift+Enter` | Message box |
| `Ctrl+Alt+S`, `Ctrl+Alt+A` | Screenshot, screenshot with zalor hidden |

The official client has no sidebar shortcut and no conversation switching keys that its language
files name; the global ones follow other chat clients. `Ctrl+Tab` may be taken by the window manager
or by egui's focus handling on some setups, which is why `Ctrl+PageDown` is bound too.

## Backup and restore

### Automatic backup

Settings, Sync & backup, "Automatic backup" (`crates/zalor-backend/src/backup/auto.rs`), desktop
and Android. Choose a folder (Android: the system's folder picker, no storage permission), set a
passphrase of at least 8 characters, and turn it on: daily, weekly or every 30 days. Android can wait for unmetered Wi-Fi and for the charger; Linux for mains power.

- The file is the archive described below, sealed, named `zalor-auto-<tag>-<time>.zalorbak`
  (`<tag>` is from a hash of the account id). The desktop's "Restore" opens it too.
- The message history is left out unless "Include message history" is on; the card shows about
  how much it adds. As in the manual export only the newest 128 MB of messages go in, and the card
  says when that cut some off. "Restore" adds what is there to the history on the device.
- The passphrase is not kept. The key derived from it is, in the system's secret store: the
  keyring the login uses on the desktop (none while "Keep my sign-in in the system password store" is off), a file
  sealed with the Android Keystore on a phone. `<data>/auto-backup/<uid>.json` holds only the salt
  and the schedule. With no secret store, or a key that can no longer be read, the key stays in
  memory only and the passphrase is asked for again at the next backup (with one notification).
  Builds that wrote the key into that file have it moved out at the next start. Sign-out removes
  the file and the stored key.
- A backup is written as `….zalorbak.part`, read back and opened, and then renamed. Where an
  Android folder cannot rename, an empty `….part.ok` beside it marks it as whole instead. An
  interrupted one never counts as a backup, and goes after a day. One that reads back different is
  removed. Every part is also read as a restore would read it, and the card says when the last
  backup was checked and how many messages it holds (hidden chats' apart).
- Thinning keeps the newest of each day for a week, of each week up to 31 days, then of each
  month (UTC), and always the last checked one. Nothing is removed until the user says so on the
  card; the choice can be changed there. Only this account's automatic backups are deleted.
- No room (desktop: the system's error; Android: `ENOSPC` or `EDQUOT` from the provider), a folder
  that cannot be reached and a passphrase that cannot be read each have their own words.
- "Restore" and "Look into this backup" use the newest backup that reads, opens and holds what it should,
  passing over up to four that do not, and say which one was used.
- "Restore" adds back the chat cache and drafts of the signed-in account and keeps what is newer
  here: a chat that has a draft now keeps it.
- "Look into this backup" changes nothing: it lists the chats with dates and counts, never a hidden
  one (none while it is not known which are hidden). "Restore chosen chats" adds the rows,
  messages, stars and drafts of the ticked ones; settings, stickers, collections and folders stay
  out.
- It runs while zalor runs (on Android, while its process does, which background delivery keeps
  alive). A missed backup is made at the next start. A failure is notified once, then retried
  hourly.

Settings, Sync & backup. Jobs run on a thread of their own; the page shows the step, a progress bar
and the result, and its buttons are off while one runs.

### Import a Zalo PC backup

Choose the backup file (the `ZDB4.0` file Zalo PC wrote) and type the key Zalo PC asked for (the
password you set for the backup). zalor decrypts it with `zalo-backup` (the same code as
`zalor-cli backup decrypt`), reads the messages from its SQLite databases with a small pure-Rust
reader (`zalo_backup::sqlite`, no C library), and merges them into the signed-in account's
`imported-history/<uid>.json` in the data directory. They show in their conversations at once and
again whenever that account is signed in, and to no other account. Importing the same backup twice
adds nothing.

#### Imported history

Signing out keeps imported history: it is your own import, not a copy of what Zalo holds. It is
visible to the account that imported it only. Earlier versions wrote one `imported-history.json`
with no owner:

- if its messages show the account (somebody other than the other person writes in its 1-1 chats,
  and it is the same account in all of them), it moves to that account's file the next time the
  account is signed in, and is shown to no other;
- otherwise it is not shown. Settings, Sync & backup, then offers "Add to this account" to whoever
  is signed in, and asks before doing it. Left alone, the file stays as it is.

A file is removed only after its messages have been saved in an account's file, and one that cannot
be read is left as it is. Messages that an earlier version already copied into another account's
chat cache stay there until that account signs out.

Supported: text messages, in any database of the backup that has a text column and a conversation or
sender column (`zalo_backup::messages`). Zalo documents no schema; the importer finds the message
table by column names (`idTo`, `uidFrom`, `sendDttm`, `content`, ...), and has been tested only
against a synthetic database with that shape, not against a real Zalo PC backup. Not imported:
pictures, files, stickers, calls, reactions, group member lists, contact names (a conversation
without a known name shows its id until the chat list learns the name). Imported conversations are
direct chats keyed by the id in the backup; a conversation the account already has is kept as it is.

### Export and restore zalor's own data

Export writes one `.zalorbak` file (gzip-compressed JSON) holding the chat cache
(as one `chat-cache/<uid>.json` document), drafts, the imported history, the account's `accounts/<uid>.json` and
`settings.json`. The login session and anything else
in the data directory are never included. Restore reads such a file back after a confirmation,
into the running app: the chat cache and history are merged into the open model, the settings apply
at once, and the files on disk are replaced, except that imported history is added to what is there. This machine's start-at-login switches are kept. The
archive holds your chat cache and message history. Export can take a password (Argon2id key,
AES-256-GCM, `apps/zalor/src/backup/archive.rs`), asked for again on restore and unrecoverable if
forgotten. Without one the file is readable by anyone who has it, so keep it somewhere private.

## Desktop search

`apps/zalor/src/launcher_search.rs`. While zalor runs it owns the session-bus name
`io.github.tnowad.Zalor.SearchProvider` with two objects: `/runner` (KRunner,
`org.kde.krunner1`) and `/io/github/tnowad/Zalor/SearchProvider` (GNOME Shell,
`org.gnome.Shell.SearchProvider2`). The packages install
`packaging/linux/io.github.tnowad.Zalor.runner.desktop` to `/usr/share/krunner/dbusplugins/` and
`io.github.tnowad.Zalor.search-provider.ini` to `/usr/share/gnome-shell/search-providers/`.

- Matching reads only the local caches (conversations and known friends); no network call.
  Case and Vietnamese diacritics are ignored ("gia dinh" finds "Nhóm Gia Đình"). Better matches
  rank first, then the most recent conversation. Conversations hidden behind the PIN are never
  listed.
- A result shows the name, "Group · N members" and the cached avatar, else the app icon. With
  "Show last messages in desktop search" on, the last message is shown too.
- Activating a result shows and focuses the window on that conversation (the same request a
  notification click sends). A friend with no conversation yet opens an empty one.
- With zalor not running there is no owner of the name, so the shells show nothing from it.
- Switching the setting off makes every call answer empty at once; no restart.

## Help and diagnostics

Settings, Help holds the diagnostics page and "What's new". The diagnostics files are in
`diagnostics/` in zalor's data folder, readable by the user only, and are removed at sign-out,
also by `zalor logout` (the list is `zalo_redact::report::ACCOUNT_FILES`):

| File | What |
| --- | --- |
| `log.txt`, `log.old.txt` | The log, at most 256 KiB each. A message built from values is kept only as fixed error words, short codes and salted id codes (`zalo_redact::report`). |
| `detail-until` | When the detailed level turns itself off. |
| `crash.txt` | This run's panics: place and stack names, never the message. A panic caught by `zalo_redact::catching` writes nothing, and a run that ends normally removes the file. |
| `last-crash.txt`, `crash-offer` | What the run before left, or Android's exit reason; the marker is there until the crash is offered. |
| `last-sync`, `zalor-report.txt` | The end of the last sync from the phone; the copy of a report handed to Android's export. |
| `exit-seen` | The newest Android exit record looked at. Stays at sign-out. |
| `live-checks.json` | The results and notes of the live checks. |
| `welcome-seen`, `seen-version` | So the welcome and "What's new" show once. These stay at sign-out. |

A report is made only when asked and leaves the device only if the user shares it.
