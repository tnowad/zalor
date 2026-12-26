# Changelog

## 0.1.1-nightly.20261227

### Pictures in Android notifications

- A group's message notification shows each sender's photo and the group's picture (or the
  composite or initials the chat list shows), not the app's icon and a grey letter. A photo that
  is not on the device yet is fetched and added without a second sound.

### Linux tray on old X11 bars (not tried in i3bar or Polybar)

- On an X11 session with no `StatusNotifierItem` host, zalor shows an `XEmbed` tray icon with the
  unread count and a menu of its own, so close-to-tray and `--minimized` work there too
  ([docs/linux.md](docs/linux.md#the-tray)).

### Linux taskbar and start at login

- A notified message marks the window as wanting attention, unless it has the focus.
- The unread badge on the launcher icon is sent again when a dock appears or restarts.
- "Start zalor when I log in" keeps an XDG autostart entry beside the systemd user unit, for
  sessions that never start the unit ([docs/settings.md](docs/settings.md#start-at-login)).

### Linux status bars (Polybar, i3blocks and i3status not tried)

- `zalor bar` shows the running app's unread count in Waybar, Polybar, i3blocks and other
  status bars, follows it live and shows or hides the window on a click ([docs/bars.md](docs/bars.md)).

### Zalo's emoji in every window

- Zalo's emoji no longer turn into zalor's stand-in pictures in a window opened after the first
  one (an Android bubble or chat head, the app reopened after Android closed its screen). A
  download that failed, as on a phone that started without a network, is tried again.

### Reaction animation

- A reaction added to a message on screen now animates, as in Zalo: with a mouse, copies of the
  icon burst out above the react button, as on PC; under a finger, they explode from the message,
  and a tap on the react button shows a count rising with the icon, as on Android. "Reduce
  motion" turns it off. Run `zalor icons extract` again to get PC's own movement.
- The palette's icons grow under the pointer.

### Android input, scanning and large screens (not tried on a real phone)

- GIFs and stickers from the keyboard keep moving, and pictures and files can be pasted.
- Drop onto a chat in the list, drag or share several selected messages, and share a text message.
- Scan a QR code with the camera (Contacts), add a reminder or a message's time to the calendar,
  and have a message read aloud.
- "Send to..." shows small previews of the pictures.
- Desktop windows and large screens: the pointer changes over links and text, Meta+/ lists the
  keyboard shortcuts, a stylus hovers, right-clicks with its button and writes into the
  message box (Android 14), and a foldable half open keeps a call's picture above the fold.
  Now targets Android 16.

### Android chat heads (not tried on a phone)

- Optional chat heads over other apps (Settings, Notifications, off by default): up to three
  chats float as small buttons with their unread count; drag them, drop one on the cross to
  close it, tap to open the chat right there, over the other app, with the keyboard and the file
  pickers; back, a tap beside it or the screen turning off closes it. None with an app passcode or for hidden chats. While
  on, notifications do not open as bubbles.
- A head or bubble shows only what happened to its own files. Picked files that wait for their
  chat are kept for 30 minutes and 512 MB at most.

### Android home screen and Quick Settings (not tried on a device)

- A scrollable chat-list widget and a single-chat widget, which say how old they are. Message
  text in widgets is off until switched on in Settings, Notifications, Home screen.
- A chat's info page can add its widget and its shortcut. New app shortcuts: Search, My Documents,
  Scan QR (opens the scanner).
- Quick Settings tiles: mute message notifications for an hour or until 8:00, and zalor's state.
- With an app passcode, or for a hidden chat, none of these names anything.

### Security

- On Linux without a session bus, zalor goes without the keyring instead of starting a bus
  that stays behind. A bus started earlier and still running is used as before. If your keyring
  sits on a bus zalor does not find, start zalor with `DBUS_SESSION_BUS_ADDRESS` set to it.
- After a restart of the notification service, a new message no longer replaces the notification
  of a ringing call.
- Desktop notification clicks, buttons and replies arrive (GNOME, dunst, KDE), and a silent
  notification service no longer stops the app's notifications and ringing.
- New: "Lock after a time without use" (off, 1 to 60 minutes) in Zalo Lock's settings.
- The Flatpak can use the camera through the system's camera portal (not yet tried with a real
  camera).
- "Lock zalor with the screen" now works in the Flatpak, and says so where zalor cannot see the
  screen lock. The Flatpak also says when it has no camera, no tray or may not start at login.
- Settings > Privacy says that the messages kept on this device are not encrypted. Encrypting
  them is built but not turned on yet.

### Screen readers

- What lies behind a dialog or a picture or video viewer can no longer be read or pressed with a
  screen reader, on the desktop, the web and Android alike.

### Fixed

- Android: after a chat's bubble closed, zalor no longer stops noticing when it goes to the
  background or comes back, and a bubble no longer counts as zalor being in front (not tried
  on a device).
- A picture pasted while a voice message is being recorded, or where only admins write, says why
  it was not added. On the web a waiting picture no longer goes into a chat opened later.
- Messages held while another zalor process has the key store go as soon as it lets go of it,
  not up to half a minute later.
- A message that arrived is no longer shown as failed when the server's answer to sending it
  is lost, also in an encrypted chat.
- With two copies of zalor on one account, deleting a chat, blocking, leaving a group, "stop" or
  a recall in the one that does not send also stops the other's queue.
- A block or a removal from a group that happens while something is on its way through zalor
  (a forward to several chats, a picture or video being prepared) stops it, and a block made on
  another device stops what waits here. While the block list cannot be read after such a change,
  messages to people wait and ask.
- A slow disk no longer holds up the app while something is taken back; a write that fails is
  said and tried again, also for a recall and a cancelled upload.

### Search

- Search finds Vietnamese the way it is typed: without marks finds with marks, exact marks come
  first, both Unicode forms, words left as Telex or VNI keys ("vieetj", "vie65t"), "hanoi" for
  "Hà Nội", and English word endings.
- Filters as chips or typed words, in English or Vietnamese: `from:`, `in:`, `type:`,
  `has:link`, `before:`, `after:`, `on:`, `is:unread`, `mentions:me`, with suggestions; searches
  can be saved.
- Results are grouped by chat, the arrows and Enter choose one, F3 and Shift+F3 go to the next
  and previous, and the results stay for the way back. With nothing found, the screen says what
  was looked for and how far back.
- Searching the history on this device is far faster: a small index beside it, built in the
  background, replaces the old one that held a second copy of synced messages' text.

### Text in photos

- "Copy text" in the photo viewer: choose the recognised words over the picture with the mouse or
  a finger, at any zoom and rotation, or copy all; links, phone numbers and account numbers in
  the text get buttons. Also in the screenshot tool and the document scanner.
- Read on the device by the system's own engine; nothing is sent or downloaded. Linux needs
  Tesseract with Vietnamese, macOS uses Apple's, Windows Tesseract or its own (which loses most
  Vietnamese marks). Not on Android or the web (`docs/ocr.md`). The Flatpak brings its own
  Tesseract with Vietnamese and English (built and tried on GitHub with drawn text, not with real
  photos).
- "Find photos by their text" (Settings > General, off by default): search finds photos by their
  words. Photos already on the device are read, mostly while you are away, with a progress line
  and a pause; nothing is downloaded for it. The words are kept on this device (sealed when the
  account has a key), go with the message and with sign-out, and are never taken from
  disappearing messages or chats with block sharing.

### Android, more like an Android app (not tried on a real phone)

- zalor connects again by itself after Android ends it, and, if "Start after restart" is turned
  on, after a reboot. Not after "Disconnect", Quit or a takeover. A notification's Reply, "Mark
  as read", "Like" and "Mute 1 hour" work when zalor is not running, or say they were not done.
- Message notifications: "Like" (one-to-one) or "Mute 1 hour" (groups) beside Reply and "Mark
  as read", all four on a watch; "Sound and priority" in a chat's info; channels for reactions
  and reminders; reply and "mark as read" in Android Auto (switch in Settings > Notifications,
  never with an app lock); progress with Cancel for files while zalor is in the background; a
  photo's small picture in its notification (none for a disappearing photo, a hidden chat or
  with an app lock). A backup or restore that runs while zalor is in the background shows in the
  same progress notification.
- A person can be added to the phone's contacts, a phone contact can be put into a message, and
  a call shortcut can be pinned to the home screen. No contacts permission.
- Downloaded files can be offered to the system's file picker (Settings > Privacy, off by
  default).
- zalor stays connected after it is swiped away, while background delivery is on. The ongoing
  notification has "Disconnect", which stops it until zalor is opened again.
- A running call goes on when Android destroys zalor's window; its camera is shut until zalor
  is open again.
- Incoming calls take the screen, also over the lock screen, with Answer, Decline, Message and,
  for video, answering without the camera. Answering needs no unlock and shows no chats.
- A running call has a notification with a timer, mute, loudspeaker and hang up.
- With a headset, a call has an output menu in place of the loudspeaker button.
- "Use system call handling" (off by default): headset and car buttons answer and hang up, and a
  phone call holds the Zalo call.
- A missed call offers "Call back" and "Message".
- Picture in picture opens by itself on leaving a call, and not at all while the app is locked
  or for a hidden chat.
- All text follows font sizes up to 200 %. Per-app language, themed icon, "Send with zalor"
  on selected text in other apps, headset buttons for a playing voice message.
- A playing video goes on in a small window over other apps when you leave, or at the player's
  picture-in-picture button, with rewind, play or pause, forward and close. Settings > General
  has "Keep video playing when I leave". It never does for a hidden chat or a disappearing
  message, closes when the app locks or the message is recalled, and gives way to a call.
- A voice message goes on when you leave zalor and on the lock screen, under media controls
  (play, pause, seek, speed up to 2x, next, stop) that name no chat or person and go away by
  themselves. With "play voice messages in turn" on, the next one not yet played follows. It
  holds the audio focus, pauses for calls and unplugged headphones, goes on after a passing
  interruption, and plays in the earpiece when held to the ear.
- An unfolded phone or small tablet shows the chat list beside the conversation, and the two
  meet at the hinge where the phone says where it is.
- A screen reader walking past the end of a list scrolls it on.
- A mouse drags a picture, a downloaded file or selected text to another app; selected text
  offers Android's Translate and Define.
- Starred messages, search results and dialog rows grow with large text instead of
  overlapping.

### Writing

- Writing, all on this device: spelling marks for English (the system's Hunspell dictionary,
  Linux and macOS) and impossible Vietnamese syllables, with suggestions on right click or long
  press, a personal dictionary and a per-chat off switch. Emoji offered for the typed word.
- Own quick messages with folders, search, `{date}`, `{time}`, `{clipboard}`, export and import
  (Ctrl+; opens them).
- Send later: the message waits on this device and goes only while zalor runs; a missed one is
  not sent until you say so.
- A large editor with formatting, preview, undo and earlier versions. Typed lists continue on a
  new line; pasted text is tidied.
- A question before mentioning everybody in a large group.

### Agenda

- To-do has an "Agenda": today, seven days or a month of tasks, your own reminders, the chats'
  reminders and poll ends seen on this device, snoozed chats and messages and birthdays, with
  filters, jump to the message, done, postpone and edit with Undo.
- The Vietnamese lunar date beside every day, with the usual holidays, and reminders that repeat
  every lunar month or year. Your own reminders stay on this device and go at sign-out.
- A quick entry field that understands "mai 3h chiều" or "tomorrow 5pm"; a message that names a
  time offers a reminder, never on its own.
- Reminders wait out the quiet hours, are said once after a restart or sleep (several missed
  ones together) and keep their clock time in another time zone.
- The end of a poll is told too.
- Android: with zalor closed, the system's alarms still remind, without saying of what; they
  are set again after a restart of the phone and removed at sign-out. On a computer zalor has
  to be running, and the agenda says so.
- Import and export as .ics files; nothing is sent anywhere.
- Android: with zalor closed, the system's alarms still remind, without saying of what; they
  are set again after a restart of the phone, a change of its clock or time zone (a repeat
  keeps its time of day, a one-off its moment), and removed at sign-out. On a computer zalor
  has to be running, and the agenda says so.
- Reminders and polls seen in a group you are no longer in go when zalor next reads the group
  list.

### Words and first steps

- Texts in both languages were gone through: one word for one thing
  ([docs/glossary.md](docs/glossary.md)), shorter and plainer lines, no technical words; a test
  keeps them out.
- Settings > Help > "What can zalor do?" lists the features, searched in either language, and
  opens them.
- A tip over the chat list and one over the messages, each shown once. An empty chat list now says
  when the chats are still loading or there is no connection.
- The warning before the first sign-in is shorter and plainer.
- The export's date fields take DD/MM/YYYY as well as YYYY-MM-DD and say what they understood.
- The new search, gallery, agenda, writing and text-in-photos texts follow the same
  words, and counts of one read right.
- File sizes and month names follow the language ("3,19 MB" in Vietnamese, "December 2026").
- The guide has pages for contacts, to-dos and extras, and for finding your way; a test checks
  every path to a setting that it gives.

### Calls on a weak network (tested on a made-up network, never on a live call)

- Sound first: when the network cannot carry both, your video pauses with a note and comes back
  by itself.
- A group call that stops receiving anything says it is reconnecting and, after 90 seconds, asks
  whether to leave. A group call lost while others are in it can be rejoined.
- Headphones that go away no longer hand the call to a loudspeaker unasked (Linux: with
  PulseAudio or PipeWire; plain ALSA cannot tell, and the call says so). A camera that stops is
  turned off and said.
- Nothing is decoded while nobody can see the call (app locked, hidden or minimized).
- **Show details** in **Sound and notes** shows loss, delay and the size of your video.
- Headphones that go away no longer hand the call to a loudspeaker unasked (Linux: with
  PulseAudio, PipeWire or a sound card that reports its jack; where none does, the call says so). A camera that stops is
  turned off and said.
- **Show details** in **Sound and notes** shows loss, delay and the size of your video (also in
  group calls).
- Big group calls show as many people as fit, without jumping around: somebody hidden who speaks
  comes into view, you can keep a person on screen, and a tile says how many more there are.
  Only the pictures on screen are fetched and decoded. On a poor link your video pauses and only
  the speaker's picture is taken.

### Gallery

- A Gallery section lists the photos, videos, files, links and voice messages of every chat that
  are on this device, by month, with filters by kind, chat, sender and date, a date scrubber and
  four picture sizes (buttons, pinch, Ctrl+wheel).
- Select several (Shift-click, drag, or press and hold and drag) to save, forward, delete for
  you, or remove the downloaded files; deletions can be undone for five seconds.
- "On this day" shows photos from the same date in earlier years. It can be switched off, chats
  and people can be left out, and a daily notification is off unless switched on (desktop only).
- "Find similar pictures" compares downloaded pictures and removes only what you confirm.
- On the narrowest screens Cloud storage moves from the bottom bar into the gallery.
- Deleting and forwarding say beforehand which messages are only in this device's history and
  cannot be done from the gallery until their chat has been opened.
- Forwarding and saving wait until it is known which chats block sharing.
- Removing look-alike pictures can be undone, and always leaves a readable copy.
- The daily notification keeps to do-not-disturb, busy mode, muted chats and daytime hours.
- The list is made in the background, so a very long gallery does not stall the window.
- Downloads that could not be removed from the device are reported, and quitting finishes a
  removal that is still waiting.

### Speed with large accounts

- Messages arriving with thousands of chats are applied about 100 times faster: only the chat
  that moved is moved in the list.
- With disappearing messages on, only chats that changed are looked through for the next one due.
- Filtering the chat list by label, the birthday reminder and the Android home widget do less
  work with many chats and friends. Android keeps less picture memory.

### Move to another device

- Move to another device: Settings, Sync & backup copies chats, settings and downloaded files to
  a phone or another computer of the same account straight over the local network, with a QR
  code and a number to compare. No cloud. On Android the document scanner can now use the camera.
- Without a common network: "Save a backup file" and "Open a backup file" on the same card, on
  a phone too.
- The app lock no longer goes into backups. Restoring a backup of a device that had one asks you
  to set a new lock before the chats show.

### Organising chats (on this device only; Zalo does not see any of it)

- Every menu and section of the main window is checked too. On the narrowest phones the account
  button no longer lies over Messages, and screen readers name the poll's due date.
- A reaction without an emoji of its own is drawn as a picture also before Zalo's pictures are
  loaded, not as its letters; one zalor does not know yet shows as a plain face.

### Consistency

- A reaction without an emoji of its own is drawn as a picture also before Zalo's pictures are
  loaded, not as its letters.

### Sending

- Files, photos and folders chosen in the system's file dialog are asked about before they are
  sent, and a picture taken of the other side of a call waits in the message box.
- A sticker, GIF, like or reaction no longer goes twice for a double click, or from a tap that
  only stopped a gliding list.
- Escape over a dialog closes the picture or video viewer, not the dialog under it; a file dropped
  on a window of its own is taken while the main window shows a viewer.
- On Windows, files copied in Explorer can be pasted into a chat (asked about first).

### Android on a small phone (not tried on a real phone)

- A library a fifth smaller, with nothing taken out.
- With little memory (under about 3.5 GB) picture, animation and voice caches are smaller.
- Nothing is redrawn while nothing happens, on Android 8 to 10 too; without a network zalor
  retries far less often; a battery or data saver keeps GIFs and stickers still.
- After Android ended zalor in the background you come back to the same chat and place, with
  what you had typed. Something shared to zalor is not shared again from the recent apps.
- The diagnostics page shows how long the start took and how often the app was woken.
- A finger can drag selected text by its handle, and a picture after resting on it.
- A chat counts as read only while it can be seen: not behind the app lock (also one that falls due with nobody there), under a viewer or a full-screen page, or while zalor is not in front. Before, the sender could be shown "seen".
- A network that comes back is taken up at once, also within seconds of losing it.

### A whole day open

- Saving after a new message no longer compares every contact's profile: with a very large
  account it holds up the window for a few milliseconds instead of about fifty.
- Coming back after a long time offline, the names of senders who arrive without one are asked
  for together instead of one request each.
- Much less wakes up while nothing happens: the start page's pictures turn only while zalor is
  the window in front, and the media keys, Do Not Disturb and power saving are followed only
  when there is something to follow them for.
- With more animations on screen than fit in memory, the ones furthest from the middle stand
  still and move again when you scroll to them; before, some stopped for good.
- Chats that have not been opened for half an hour keep only their newest messages in memory;
  the older ones are read again from this device when you open or scroll up in them. Only what
  is known to be saved is let go, search and the call history still find it, and where no
  history is saved nothing is let go.
- The automatic backup is told when you sign in or out instead of asking every five seconds.
- Search results go on as you scroll to their end, and a line says how many there are.

### Check this device

- Settings, Help, Diagnostics, "Check this device": about three minutes of steps that try sound,
  microphone, notifications, reminders, keyboard, back, pickers, camera, sharing, fingerprint,
  drag, key storage and drawing speed on a phone (four of them on a computer), without an
  account and without contacting Zalo, and give a report to copy or save.

### Backups

- Each automatic backup is read back, and Settings says when the last one was checked and how
  many messages it holds.
- "Look into this backup" shows its chats, dates and counts before anything changes, and brings
  back only the chats you tick.
- Old backups are thinned out (daily for a week, weekly for a month, then monthly), never the
  last checked one, and none before you say so. This replaces "Backups to keep".
- No room, a folder that is not there and a missing password are said, with what to do.

### Old phones and computers

- zalor starts sooner: the fonts are unpacked while the saved chats are read, and reading them
  is about a fifth less work.
- On a computer with under 3 GB of memory, without a graphics card, or with `--safe-mode`,
  zalor draws less: no shadows or animations, stickers and GIFs keep still, and text is not
  hinted, which makes new text several times faster to draw. Android phones do not hint text
  either.

### Dates, times and numbers

- One date and time field for to-dos, reminders, planned messages, snoozing, polls, search, the
  export and "go to date": type "tomorrow 9am", "mai 9h", "thứ hai tuần sau" or "25/12 14:30",
  pick on the calendar, or take a quick choice. It says what it understood.
- In Vietnamese, sizes and percentages are written with a decimal comma everywhere.

### Typing Vietnamese

- Letters typed just before Enter, an arrow or a shortcut are no longer left behind when they
  arrive together, as with a fast typist or some input methods.
- Enter while a word is still being composed finishes the word: it no longer sends or adds a line.
- Names, keywords and the spelling check treat both Unicode forms alike, and files are sent with
  their names composed (NFC).

### Touch

- Two fingers never press a button, a chat row swipes left to its menu, folders are sorted by dragging, the chat list's edge and every slider are finger sized, long press is as quick on touchscreen laptops and in the browser as on a phone, and "Lock now" and "Select all" no longer need a keyboard.

### Large text on small phones

- With Android's large font settings (up to 200%) on a narrow phone, chat rows, tabs, headers,
  badges and date markers grow with the words instead of running into each other; dialogs keep
  their buttons in view, menus take a second line, and nested lists scroll with their page.
  Names come first: the time in the chat list, the picture in a chat's header and the pinned
  messages above an open keyboard make room where they must.

### Added

- Several accounts: "Add account" in the account dialog keeps the current one; switch without
  restarting, and remove accounts from the device. Only the active account receives messages and
  notifications. The app lock covers all of them. CLI: `zalor accounts`, `--account <uid>`,
  `zalor login --add` ([docs/accounts.md](docs/accounts.md)). Before the second account is added
  the app and the CLI say once that Zalo sees the same device id for all of them. `zalor logout`
  says what stays; `logout --remove` deletes it. `login --add` asks first (`--yes` for a script).

## 0.1.1-nightly.20261225.2

### Privacy

- With notification previews off, a snoozed message's notification no longer shows its words.
- One privacy page (Settings > Privacy): app lock, encrypted chats, backups and what is stored
  here at the top; where to sign out other devices; everything zalor sends and to whom; the
  data on this device by kind, with a delete for each; and what signing out removes and keeps.
  A setting Zalo does not report is shown as "Not known" rather than off.
- Privacy settings on Zalo now change one at a time, and a failed read offers "Retry" instead of
  asking again and again (the block list too).
- Signing out keeps imported messages, and the dialog says so, with "Also delete imported
  messages" (off by default).
- On a phone the privacy page shows its overview and then sections that open when pressed. The
  cache is deleted there too; Data & storage links to it.
- Pictures that a message links to on other sites are no longer fetched just by showing the chat,
  which told that site your IP address: a tile names the site and loads the picture when you press
  it. A setting loads them without asking. Pictures from Zalo's own hosts load as before.
- A received picture too large to decode shows its small version and size in the viewer, where it
  can still be saved.
- Damaged or hostile audio, video, backup files and messages are refused or cut short instead of
  closing zalor, hanging it or using up memory.
- What zalor downloads without being asked stays on Zalo's hosts through every redirect, and a
  download from Zalo that fails says so and can be tried again. A web card shows at most 16
  different pictures.
- Direction characters are removed from window titles and notifications, so a name cannot
  reorder the words around it, and a very long joined emoji no longer slows the chat down.
- Damaged history files and ids at the edge of their range are read without crashing.
- On Android, a picture you pick may have up to 110 megapixels (200 elsewhere).

### Pasting

- Pasting a picture no longer sends it: it waits in the message box until Send or Enter. Nothing
  pasted or dropped reaches a chat while a dialog, menu, viewer or another field is in front.

### Calls (tested on a made-up network, never on a live call)

- Sound holds up better on a poor network: the buffer adapts to jitter and late packets, the
  encoder follows the loss, and a call now survives 90 seconds without audio.
- **Sound and notes** during a call: volume per person, mute everyone for me, push to talk, what
  the connection is doing and what to do, and notes kept on this device and shown in the call
  history.
- A warning when you talk while muted; who is speaking is shown.
- Changing the microphone or speaker no longer leaves a gap; a pulled-out headset is picked up
  faster.
- Your own picture is mirrored; group video asks for sizes that fit the tiles; a slow computer
  sends smaller, fewer pictures.
- A shared screen turns black while a password field, hidden chats or the app lock are on screen.
- Group calls say why someone did not join (busy, declined, no answer, unreachable, unsupported,
  blocked, lost connection) on their tile, with "Ring again" (a few times at most), and in the
  conversation when nobody joined. The server codes are read from the Android app and are
  unverified.
- A call can stay in sight: "Small window" on the desktop opens a window kept on top (where the
  system allows it), and Android goes to picture in picture when you leave the app, both with
  mute, camera and hang up.
- Settings > Calls checks the microphone (level meter), the speaker (test sound) and the camera
  before a call. A call keeps going when a sound device breaks or is changed, gets a new socket
  when the network changes, and shows a poor connection over the video too.
- In a community that hides its member list, a member can now call the owner and deputies (and
  only them).
- In a noisy place a call offers "turn up the volume".
- Call history: all, missed or one chat's calls, with call back, from the Tools menu or
  Settings > Calls.

### Catch up

- A "Catch up" page (the lightning button above the chat list, Ctrl+Shift+A or the command
  palette) lists what is new in order of
  importance, each line saying why: mentions and replies to you, questions, missed calls, tasks
  and reminders due, polls not voted in, then pinned and frequent chats and busy groups with
  counts. Mark one or all as read, with Undo. Senders are not told unless you turn that on.
- "Waiting for my answer" and "Waiting for them", with dismiss (which can be undone) and snooze.
- A chat opened after many or old unread messages has a "Since you were away" bar with jumps to
  the first unread, mentions, replies, polls and files, and a summary of who wrote what links.
- An optional daily summary notification, off by default, with counts only.
- Forward and new group offer the chats you write to most first; counted on this device only,
  and can be cleared or switched off.
- It is all worked out on the device by plain rules (a question is told by how it ends), from
  the messages loaded here; nothing new is sent anywhere.

### Consistency

- Dialogs: Enter presses the main button from the fields that finish a form (never one that
  deletes), and a dialog opened to fill a field starts in it. The nickname and hidden-chat PIN
  dialogs have the usual button row.
- The chat list's row menu has icons; unfriend and report are in the error colour like delete.
- Error messages say what failed and what to do; errors and remarks look alike everywhere.
- Button labels are centred. The to-do month view fits a phone with large text.

### Android, more like an Android app (not tried on a real phone)

- TalkBack reads and works the app: explore by touch, swiping through, double tap, long press
  for menus, text fields, and new messages read out. Nothing of hidden chats or a locked app.
- A mouse highlights, right-clicks and scrolls.
- The window reaches the screen's edges (Android 11 and later); Back from the chat list
  keeps messages arriving, however zalor was opened.
- Message text follows font sizes up to 200 %. Per-app language, themed icon, "Send with zalor"
  on selected text in other apps, headset buttons for a playing voice message.
- Settings, Notifications says what runs in the background and what the phone is sparing. The
  app no longer redraws four times a second while idle (Android 11 and later).
- Every menu is made of the same entries: an icon each, removals in the error colour.
- Every dialog and sheet is now drawn and measured by a test; fixed what it found: the Snooze
  button under the fold on a phone held sideways, and narrow tabs, "All" filters and the
  call-problem button that were too small for a finger.

### Requests to Zalo, compared with Zalo PC

- Receipts after a long absence go 50 messages at a time with a short pause, and group and
  profile details are asked for 100 at a time, as Zalo PC does, instead of all at once.
- Voice messages, group replies and group mentions are sent with the fields Zalo PC sends.
- `docs/re/wire-audit.md` lists every request; `docs/live-checks.md` starts with ten checks.

### Web demo

- Starts faster: the module is 43% smaller and the colour emoji load after the first picture.
- Installable, starts offline and updates itself; shared text, opened pictures and an unread
  badge where the browser supports them.
- Paste or drop a picture into the message box; screen readers can read and use the app; the
  browser's contrast, reduced motion and language are followed, and Settings changes now apply.
- A strict content security policy; browser zoom is no longer blocked.

### Security

- Only a short list of harmless kinds of file opens without asking. Everything else, a file
  without an extension included, asks first and shows its name, ending and sender.
- Desktop search shows names only; last messages are a setting that is off.
- App lock: wrong tries are remembered across restarts, and the wait is at most 30 minutes.
- Release builds check integer overflow in the code that reads data from outside.
- Files received from others are marked as from the internet on Windows and macOS.
- Video of more than about 9.4 million pixels, or that asks the decoder to keep too much, is
  refused. Wide shared screens (up to 8192 pixels wide) still show.
- `zalor` can ask for the export password and backup key, or read them from a file or standard
  input, and warns when they are given on the command line.
- The export dialog shows how strong a zip password is and what a zip does not hide.
- The share dialog names the chat it ticked and, when the system says, the sharing app.
- A notification's buttons and clicks count only when they come from the notification server.
- `zalor export --download`, `zalor backup decrypt`, the saved login code and reminder files are
  readable by you only.
- A hostile backup database or an oversized archive is refused instead of filling the memory.
- A share from another Android app that arrives while you are choosing no longer ticks a chat.
- docs/security.md says what zalor protects and what it does not.

### Accessibility

- Screen readers (desktop): every control is named; chat rows and messages read as a sentence;
  new messages of the open chat are read out, without flooding and never for hidden, muted or
  covered chats. While a picture, a video or a full-window page is open, what is under it is
  not handed to screen readers.
- Keyboard: a focus ring, Shift+F10 or the menu key for context menus, arrows that scroll long
  lists, dialogs and viewers that keep and give back the keyboard, Escape closing one thing at a
  time, and Tab leaving the message box (it no longer types a tab character there; in a list or
  with the format bar it still indents).
- An off switch is easier to see; the member count stays readable in narrow windows.

### Places

- A received place is a card with its name, address and coordinates, and a dialog that copies
  them or opens a map when pressed (the phone's map app on Android; OpenStreetMap or Google Maps
  elsewhere). No map picture is fetched from anyone but Zalo.
- A live location says who shares it and, once stopped, when; it changes in place.
- A chat's places are listed in its info panel and found by search, name or address.
- Notifications say that a location was sent, never where.

### Stickers and GIFs

- Make a sticker from a picture: crop, remove a background by colour or by hand, add a white
  outline. It is kept on this device per account, is in the backup, and is sent as a picture.
  A picture can also be dropped or pasted on the maker, or taken from a chat's picture (not in
  chats that are or may be encrypted, block sharing, or for disappearing messages).
- Hide sticker sets on this device.
- The sticker search also finds stickers already loaded, with or without Vietnamese marks. In
  an encrypted chat, typed words go to Zalo only on Enter or "Search Zalo".
- GIF favourites and recently sent GIFs, a note that a GIF search goes to Zalo, and a button to
  pause animations (follows "reduce motion" until pressed).
- Favourite stickers are no longer lost by "clear cache".
- Sticker animations are not restarted after the window was idle, and are not redrawn while the
  window is hidden.

### Organising chats (on this device only; Zalo does not see any of it)

- Filters over the list: unread, mentions, groups, people, "their message is last" and waiting
  to be sent, combined with each other and a label (Ctrl+Shift+L; Ctrl+Shift+M for unread).
- Folders with a name, an icon and rules (labels, people or groups, chosen chats), as tabs or,
  in a wide column, a side list; in your order, with unread counts. Focused, Other and, if you
  like, the Media Box are entries of the same list.
- Archive a chat: it leaves the list and its counts, and by default comes back with a new
  message. Archived chats are under "…" and at the end of the list, and search finds them.
  Archived and snoozed chats are in no unread count: tabs, tray, window title, widget, badge.
- Snooze a chat or a message until tonight, tomorrow morning, next week or a time of your own;
  it comes back to the top with a notification, also when the chat is muted. A new message
  does not end a snooze early. zalor has to be running (on Android, in front).
- Select several chats to mark read, mute, label, file, archive or move them, with "Undo".
  A bulk "mark as read" is sent only once "Undo" is gone.

### Fixed

- The app no longer freezes for good when a picture finishes loading at the moment the keyboard
  focus is being drawn.
- With push to talk, a Space that closed a dialog or pressed a button no longer opens the
  microphone while it is held on: release it and press again to talk.
- With push to talk on, holding Space over a dialog, menu or viewer no longer opens the
  microphone. Ctrl+Tab, Ctrl+1 to 9 and the other global keys no longer act behind a dialog or a
  viewer, and the keys of the picture and video viewers no longer act under a dialog.
- Flatpak: two permissions nothing needed are gone. It may now write to your Downloads folder, so
  that "Save to Downloads" keeps the file; before, the file was thrown away when zalor quit.
- A message taken back (deleted, cancelled, its chat deleted or blocked, "Stop") is shown as
  gone only once the disk says so, and reads "Deleting…" until then. If it cannot be written, you
  are told and the message stays, unsent. Quitting waits for it, and after an end that left it in
  doubt the next start holds what waits and asks, instead of sending.
- Blocking a person, leaving a group, deleting a chat or signing out while several files are
  being sent no longer lets the next file start uploading.
- With the computer's clock set back, new messages no longer take the id of one still in the
  queue (which was then dropped without a word).
- A long menu is no longer cut off in a window that has room for it, and a chat's menu is
  grouped.
- "Mark as read" that still shows Undo is sent when the app quits, and Enter confirms the snooze
  date and time and a folder's name.
- Blocking somebody or leaving a group stops the files being uploaded there, and says when a
  message on its way may still arrive. A cancelled upload no longer stays shown as being sent,
  and a cancel is remembered after a restart.
- When the session expires, what certainly never left goes by itself after you log in again.
  Signed out, "Delete" on a waiting message says that nothing was changed.
- Taking out a message whose sending is unconfirmed says that it may have arrived.
- The caption of a forwarded picture or video is not sent once you stopped it, and no longer
  stays "sending" when the queue cannot be written.

### Signing out leaves nothing behind

- A chat export or backup under way stops at the sign-out itself, and one at its end writes no
  file.
- `zalor logout` while the app runs signs the app out too.
- What quitting left in a backup folder or in the queue of attachments is removed at the next
  start.
- After a sign-out, nothing still running can send a request, leave a notification on screen,
  attach a picked file or restore history into the next sign-in.
- A sign-in holds even when the note of an earlier sign-out cannot be removed, and says so.
- A sign-out stops the copy of a large photo or video part way, and "Log in again" does not wait
  for it. What one account was attaching is kept when another signs in.

### End-to-end encrypted chats

- Settings > Privacy > "Set up encrypted chats" registers this device's keys, after saying what
  that does; the same button is in the notice of an encrypted chat that cannot be read, and of
  one whose keys another Zalo PC replaced. It shows the wait for your phone and why it failed,
  and picks up where it was after a restart. Android can now set up too. Experimental: never
  tried against Zalo.
- Settings shows since when this device is set up and which other devices Zalo listed. Another
  Zalo PC's replacing the keys is remembered after a restart.
- The confirmation says how to get encrypted chats back to Zalo PC (never tried live). If zalor
  closes before your phone was asked, it asks once by itself at the next start.
- A second zalor process no longer writes an older copy of the encryption keys over a newer one.
  While it holds them, a chat it may have just encrypted gets nothing unencrypted, and other
  chats send as usual. A message that has to wait goes by itself once the keys are free.
- A group seen encrypted is remembered also on a device that is not set up.
- Encrypted groups now take photos, files, videos, voice messages, GIFs, forwarded links with their
  card and contact cards; encrypted 1-1 chats take voice messages, GIFs, contact cards,
  forwarded links with their card and videos as video messages. Bank cards are still refused. None of this has been checked
  against Zalo yet.
- Photos get their own encrypted thumbnail; large files are encrypted and saved without being
  loaded into memory.
- Messages can be forwarded into encrypted chats, your own encrypted messages too.
- The names of photos, files, videos and recordings of encrypted chats are no longer readable by
  Zalo's upload server.
- A message that could not be read fills in when the sender's key arrives.
- A failed photo, file, video, voice message or contact card can be sent again.
- Forwarding text or a card out of an encrypted chat, saving it to My Documents and pinning a
  message now ask first: the copy won't be encrypted.
- Encrypted messages carry the chat's disappearing time (not checked against Zalo).
- A forwarded caption that fails is retried on its own, without sending the photo or video again, also
  after a restart.
- Saving a file of an encrypted chat no longer leaves a partly decrypted hidden file in your
  folder after a crash: it is removed at the next start.
- Nothing you type in an encrypted chat leaves your computer before you send it: no preview is
  looked up for a typed link, stickers are suggested only from what is already here, and the
  sticker and GIF search panels say that a search goes to Zalo. The same holds while it is not
  yet known whether a chat is encrypted.
- "Voice to text" is offered only in chats known not to be encrypted: the recording would go to
  Zalo, and failed there anyway.

### Writing and sending

- Messages, replies, stickers, photos and files written while offline, or while the connection
  drops, are kept on disk per account and sent in order when it returns, also after a restart.
  Each can be sent again, edited or deleted. A message whose answer was lost is never repeated on
  its own: zalor asks. After an hour of waiting it asks before sending, and a backlog goes out
  one message at a time, which stops at any refusal of the server or when you pause it. What
  waits for a chat you left, deleted or blocked, or replies to a recalled message, waits for you.
  A message already on its way cannot be edited, so it is not sent twice. Unsent messages of a
  chat you left or deleted are reached from the chat list.
- A line over the input says offline, connecting, waiting for the phone or "Sending 3 of 12".
- Signing out asks first when messages wait to be sent. Another account never sends them.
- Android: a notification says how many messages were not sent (no names, no text) when that
  happens while the app is away. Waiting messages are in no backup.
- Android: the chosen zoom is kept after a restart.
- Drafts now keep pasted pictures and formatting across restarts.
- Emoji search in Vietnamese and English, with or without accents, `:name` completion,
  favourite emoji, and recent emoji kept between runs.
- Quick messages take `{name}` and `{me}`. Files pasted with the keyboard or dropped on the window
  are listed before they are sent. Pasted pictures show a preview. Formatting buttons appear over a selection, and
  Ctrl+Shift+X strikes through.
- Taking a message back while it is on its way: deleting it, cancelling an upload, deleting its
  chat, holding the queue or signing out no longer shows it as gone or lets it go out later by
  itself. A message stays in view until it is really removed; one already being sent is said
  so. Cancelling a file that had not started in a batch now stops it.

### Message history on this device

- Messages stay on the computer after they leave the chat cache: scroll up in a 1-1 chat,
  search, and jump to old messages. Recalled, deleted and disappeared messages leave it too.
- Settings, Data & storage: how much of it to keep (by size and by age), and its size
  ([docs/history.md](docs/history.md)).
- The search inside a chat covers all of it that is stored, pinned messages older than what is
  loaded are jumped to, and "Go to date" (beside the search filters) scrolls to a day.
- Groups: where messages may be missing, "Load missing messages" fetches them from the server,
  or says that the server has none.
- Choosing a smaller history limit first says what it will remove.
- Backups can include the message history ("Include message history" when exporting).

### Export

- Recalled and deleted-for-me messages are also taken out of the history synced from the
  phone, so they do not come back after a restart or in an export.
- "Export chat" in a chat's details and in Settings, Data & storage, on desktop and Android:
  one chat or several as a web page that works offline and prints, plain text and JSON, into a
  folder or a zip file that can have a password (AES-256). A date range, with or without
  photos, videos, voice messages and files, initials instead of names, and an option to
  download the missing files first ([docs/export.md](docs/export.md)).
- CLI: `zalor export` and `zalor search`; `zalor chats` and `zalor history` have filters and
  versioned `--json`; man pages and shell completions are made at build time; exit codes are
  documented in `zalor --help`.
- CLI: `chats` and `history` now read what is on this device and connect only with `--online`.
  `chats --json` and `history --json` print zalor's own documented shape, no longer the
  server's answer.

### Desktop and Android

- A sound per kind of notification; the unread count on the tray icon, the macOS Dock and the
  window title; the app lock takes notifications off the screen (Linux).
- Global shortcuts to show zalor and to mute in a call (Settings > General, off by default).
- Check for updates (Settings > About), by hand or daily; nothing is downloaded or installed.
- The window comes back on a screen after one was removed.
- A phone number or username from a `zalo:` link is sent to Zalo only after you confirm it.
- Windows installer: `zalo:` links, "Send to > zalor", and a cleaner uninstall. Linux packages:
  man pages and shell completions.
- Automatic backups (Settings, Sync & backup): on a schedule, to a folder you choose, encrypted
  with your passphrase, read back to check, with the number kept, "Test restore" and "Restore",
  which use the newest backup that is whole. They can include the message history (off unless
  you turn it on, with its size shown). The key is kept in the keyring or Android's Keystore.
  Android can wait for unmetered Wi-Fi or the charger.
- Android: unlock the app lock with a fingerprint or face; hide the screen from screenshots and
  recent apps while app lock is on; keep message notifications off the lock screen.
- Android: notification channels per kind, pictures and bubbles; recent chats as app shortcuts and
  share targets; an unread widget; Zalo links open in the app (one that would look
  someone up asks first, on the desktop too); hardware keyboard shortcuts and drag
  and drop from other apps.
- Command palette (Ctrl/Cmd+K): jump to chats, people, settings and actions, with or without
  Vietnamese accents, recent first. Hidden chats are never listed.
- Desktop: a conversation can have a window of its own (the chat's right-click menu, the palette
  or Ctrl/Cmd+Shift+O). Locking the app, signing out or hiding the chat closes it.
- Settings > Shortcuts: change the main shortcuts; a key already in use is refused and its owner
  named. macOS has its own defaults for switching chats (Command+Tab is the system's).
- Accessibility: high contrast and reduced motion (also following the desktop), new messages and
  errors announced to screen readers (never the message text), and focus returns to where it was
  when a dialog closes.

### Media

- Shared media is grouped by month, jumps to a day, shows 3 or 4 columns, selects several items
  to save, forward or delete for you, and lists the chat's largest files.
- Document scanner (More menu, or a picture's menu): finds the page's corners, flattens it, in
  colour, grey or black and white, several pages, sent as pictures or one PDF.
- Videos in a chat can play muted by themselves (Settings, General; off by default), but not
  under a dialog or during a call. Only videos already on the device play, unless "Videos too"
  is on under Auto-download.
- Videos and pictures go without their location, device name and times: photos as before, and
  now videos, HEIC, AVIF, JPEG XL, 3GP and GIF; the picture and sound are not touched. Where that
  cannot be done, zalor asks before sending. What is attached with "Attach a file" is not
  changed, except a video that goes as a video message.
- A folder with pictures or videos is asked about before it goes: "Remove location data", on by
  default, cleans them (JPEG, PNG and WebP too) as they are zipped.
- Large videos are cleaned as they are sent, without being held in memory.
- iPhone .mov videos open, play and trim, and are sent as video messages.
- Videos a phone filmed upright play upright, with an upright cover.
- Photo editor: undo and redo back to the start, lines, circles, pixelate and blur, styled text
  and emoji stickers.
- "Edit and send" also takes videos: trim them and choose the cover picture.
- The video player has playback speeds and can shrink into a corner of the window.

### Chat appearance

- Message bubbles are compact, as on Zalo web: less padding, and one sender's messages sit
  close together. Settings > General > Message spacing has "Comfortable" for the roomier look.
- Chat backgrounds: colours, gradients and quiet patterns, or your own picture with a dimming
  slider (desktop), for all chats (Settings > General) or one chat (conversation info). Only
  you see them.
- Six accent colours.
- Long messages fold behind "Show more". The words sent with a link stand above its card, and a
  `.pdf` link without a title of its own shows the file's name. Writing a link asks Zalo for the
  preview and never the linked site.
- A theme change by the other side reads as a line in the chat.

### Groups, contacts and tools

- Media Box: chats with Official Accounts are folded into one line of the chat list, with mark all
  as read, delete all and pin to top. Settings > General turns it off.
- Collections: put messages into named collections, and rename, delete and search them (Starred
  tab > folder button). They are kept on this device only and do not match the phone.
- Product catalogs can be edited, not only read: create, rename, copy and delete catalogs; add,
  edit (with a photo, price and description), copy, move and delete products. Not yet checked
  against Zalo.
- Contacts > Clean up: friends who share a phone number, friends without a message for six
  months, vCard export and import. Notes about a person, kept on this device only. Birthday
  reminders some days ahead and a whole-year birthday view.
- To-do: a month calendar, a due-date filter and local reminders for due tasks, from the board as
  it was last opened on this computer.

### Help and first start

- A user guide in English and Vietnamese ([docs/guide](docs/guide/README.md)), a README for users
  with screenshots drawn by the app from invented chats (`scripts/screenshots.sh`), and a test
  that keeps the words the guide quotes in step with the language files.
- Settings, Help, Diagnostics: self-checks (key protection, writable folders, notifications,
  microphone, camera, background delivery, battery limits) and a report saved as one text file you
  can read before sharing. It holds no message text, names, numbers, ids, addresses or file names
  (your own notes on the live checks are included, with numbers and addresses masked), and zalor
  never sends it.
- A small log is kept on this device, also on Android, private to you and removed at sign-out. A
  detailed level turns itself off after a day.
- After a crash, the next start offers once to show where it happened.
- The checks to do with a real account are a guided page under Diagnostics.
- A welcome before the first sign-in, in Vietnamese or English, with the risks.
- Search in Settings, in Vietnamese or English, with or without accents.
- The start-up and tray settings are no longer shown on Android or the web, where they did
  nothing.
- Android: the checks in Settings > Calls wait for the system's permission question and go on
  when you allow it. A call without the microphone says so, with a way to the system settings,
  does not ask again when the sound devices reopen, and uses the microphone once it is allowed.
- The sign-in screens and the lock are drawn in your accent colour from the start.
- "What's new" after an update.

### Speed

- Far less work per frame with many unread chats; an open search no longer runs again for every
  message that arrives, and looks through a large account a few milliseconds per frame; the first chat opened draws only the emoji it shows; a playing voice
  message redraws 20 times a second instead of every frame.

### Reliability

- Importing a Zalo PC backup with a table longer than zalor reads now says that the rest were left
  out.
- zalor could stop receiving when the chat list and the groups were loaded at the same moment,
  as the nightly 0.1.1-nightly.20261224.2 can.
- The log no longer holds the settings (account id, chosen folders, device names), folder paths
  of the home folder or a call's public and local addresses, and a problem report leaves such a
  settings line of an older log out.
- Locking the app takes the name of who you are calling off the desktop's media controls, and
  media keys or the picture-in-picture button can no longer unmute while it is locked.
- "Remove data" of other accounts takes their unsent messages, those messages' files and the
  pictures of their drafts too.
- A call kept in the corner and a video in the corner no longer cover each other.
- Importing a Zalo PC backup takes no more memory than a third of what is free (at most 4 GiB,
  1 GiB on phones), and says so before unpacking one that needs more.
- The sign-in screen says that zalor is not Zalo's, the risk to the account and that signing in
  can sign out other web or PC sessions; an empty chat list names a next step; the chat title
  has more room on a narrow screen; plainer words in Settings; the two preview switches sit under
  the one that turns them off.
- A message's menu lists "Add to collection" once, and long menus are no longer cut off at 400
  points in a window with room for them.
- A voice message sent on to another site names that site on the card before the press that
  loads it, as pictures and videos do.
- A Zalo address that sends a download on to another site is not followed by itself: it now says
  where it leads and loads when you press. A very long site name is shortened at its front, so
  that the end that says whose it is stays.
- Disappearing messages: a message no longer goes without its chat's time when it is typed right
  after start or a reconnect, right after changing the time, or sent as the note of a forward,
  as a task's message or with `zalor send`. It waits a few seconds for the time; when that cannot
  be read, the last known one is used, you are asked (the answer is kept: "without a limit" for a day at most), or the chat says it could
  not be checked. While it waits it can still be cancelled.
- A recalled, deleted or disappeared message no longer stays in its notification or bubble.
- A group change, recall or reaction that cannot be handled no longer stops the app, and messages
  that cannot be shown are announced once, not again in every session, and not for hidden chats.
- A folder's "Mark all as read" leaves the chats a filter hides alone, as its "Delete all" does.
- After an export the dialog says how many of the missing files are pictures of encrypted chats
  that are here only encrypted.
- The export dialog says why its button is off, leaves pictures and videos out while it cannot
  tell where sharing is blocked, and never copies a still encrypted picture. `zalor chats`
  no longer shows a disappearing message as a chat's preview.
- The poll and note forms of an encrypted chat say that what is typed there is not end-to-end
  encrypted, and collections mark what was added from an encrypted chat.
- Signing in no longer waits for a large chat cache being written to a slow disk, and the line
  over the chats says "Connecting" meanwhile instead of "No internet connection".

## 0.1.1-nightly.20261224.2

This nightly is mostly about not losing messages, keeping each account's data its own and being
honest about encrypted chats.

Limits to know before you rely on it:

- None of this has been tried against live Zalo, and Android and touch screens have not been
  tried on a real phone.
- The Android APK is test-signed (there is no release signing key yet). It does not install over
  the previous nightly's APK: uninstall that first, which erases zalor's data on the phone.
- Only the newest 68 messages of a chat are kept on this computer or phone. After a long time
  offline with a long burst, older ones are only on the server (groups) or on your phone (1-1
  chats). How long the server holds messages for an app that is closed is not known.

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
- A message that makes zalor panic while it is read or applied no longer does so again at every
  start: it is set aside, zalor says that a message couldn't be shown, and the others arrive. A
  message that panics while its row is drawn says so in its place.
- Linux: the tray icon appears when the tray starts after zalor, and the window is never left
  hidden with no tray to bring it back.
- Linux: notifications come back when the notification service starts after zalor.
- Leaving a chat while recording a voice message no longer leaves the microphone on: zalor asks
  before discarding the recording, and where the recording bar goes away otherwise, it stops the
  microphone and keeps the recording in its chat.
- Back closes one thing at a time, also with stacked dialogs, on the call screen and in the chat
  list's search or selection.
- "@All" is shown and sent as "@All".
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
- The reason a saved sign-in or a sync key could not be used is shown whole on small screens
  instead of being cut after three lines.
- A damaged settings file no longer turns the app lock off, and costs only the values that cannot
  be read. The file is kept beside the new one (`.bad`, `.bad2`).
- If the app lock cannot be read at all, zalor stays locked, says why, and offers "Log out".
- A session that takes long to restore still comes up locked.
- Restoring a backup keeps messages imported since it was made, takes only looks and habits from
  its settings (not autostart, the save folder or trusted file types), and cannot turn privacy
  protections off.
- An export fails instead of silently leaving a file out.
- Very long file names are shortened, and a download still running at sign-out writes nothing
  more.
- Android: the sign-in and encryption keys are now sealed with a key kept in the Android
  Keystore.
- Android: Settings > Data & storage shows usage and can clear the cache and downloads and remove
  other accounts' data.
- Android: the app lock and notification settings are kept the same way as on the desktop.
- Android: the app follows the phone's font size, its dark mode while the theme is "System", and
  a change of the phone's language while the language is "System", without a restart.

### End-to-end encrypted chats
- A message that arrives live without encryption in an encrypted chat or group is marked "Not
  encrypted", also in replies that quote it, search results and notifications. Older messages
  loaded from history are not marked.
- If encryption is turned off other than by you, the chat says so and nothing is sent to it until
  you confirm. Encryption changing while a file uploads stops the send.
- A contact the server's list of encrypted chats omits stays encrypted.
- zalor remembers the security key of each device and says once when a key changes or a new
  device appears. Messages are not blocked. Zalo has no security code to compare, so zalor does
  not show one.
- Pinning an encrypted photo, video or file no longer sends its key to the server.
- zalor says when text of an encrypted chat goes into something Zalo keeps unencrypted: tasks,
  reminders, pins, reports, link previews, forwards and My Documents.

### Language
- System lines in a chat, its chat-list preview and notifications are in the app's language,
  also after the language is changed. A Vietnamese user no longer reads "Bạn voted in the poll".
  Lines cached by an earlier version stay as they were written.
- Previews such as "[Image]", "Message recalled" and "Missed call" are translated in
  notifications, starred messages, the notification centre and copies.
- English call lines from the server's chat list ("Missed video call") are translated too, and
  English no longer says "You was added to the group".
- Errors and results in banners, history notices, upload and call failures, poll and group-name
  checks and the desktop's "keeps awake" reasons are in the app's language. The detail after the
  colon still comes from the library or server in English.
- Vietnamese wording is consistent: "file" and "link" (not "tệp" and "liên kết"), one tone-mark
  spelling ("xóa", "hủy"), "phó nhóm" for a group admin, and a few untranslated or wrong strings
  ("Busy", "Không tồn tại" for a missing camera).
- A name, a group name or a server's text can no longer be read as a system line or change one.
  A message that only reads like a marker ("Missed call") is shown as typed in notifications,
  quotes, forwards, the notification centre and starred messages.
- The launcher's chat results and the friend-request banner are translated.
- Android: the notification words "Accept", "Decline", "Not sent" and "Call in progress" follow
  the app's language.

### Security
- A manipulated picture could crash zalor, and again each time its chat was opened. A picture too
  large to show is now a warning tile with its size.
- A message with very many links or mentions could freeze zalor. This also covers very many text
  styles and emoticons.
- The known ways in which a web card could close or freeze zalor are fixed. A very long one is now
  shown shortened.
- Web cards load by themselves only from Zalo. One from elsewhere shows the host's name and loads
  when you press it. Photos, thumbnails and other cards still load from the address the message
  names, which tells that server your IP address.
- These picture, long-message and web card problems affect 0.1.1-nightly.20261224.1 and earlier
  versions with the same code: updating is recommended.
- Linux: only the desktop's notification server can send a reply typed in a notification, and only
  the system's session manager can lock or quit zalor over D-Bus.
- Linux: the folder of the single-instance socket is private to you.
- Downloads are refused from addresses on your own computer or network, cookies are only taken
  from and sent to Zalo's hosts (downloads send them only over https), and oversized or malformed
  responses, files and call video are rejected.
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

### Look and contrast
- Text and buttons are easier to read in both themes: secondary text, links, errors, badges and
  the day label reach 4.5:1 contrast. The light theme's links are a step darker (`#0061ec`), and
  in the dark theme links are lighter while filled buttons use the official `#0068ff`.
- A main button that has keyboard focus now shows it.
- The photo editor and the screenshot tool keep their buttons on screen while the rest scrolls,
  and put the picture beside the tools on a phone held sideways.
- The editor's colour dots stay together, and a long window name in the share picker is cut to
  one line.
- The note on a pinned message that is not loaded, the reactions title, "You" in search results
  and the screen capture's errors are in the app's language.
- The main buttons of dialogs (Create Poll, Log out in Account, Forward, Save and the like) stay
  in view while the form above them scrolls, also on a phone held sideways. A contact's profile has
  Message (or Accept, or Send request) at its foot.
- Forwarding a long message no longer pushes the dialog's buttons off the window.
- A group call's name, view button and sharing line no longer lie over the members' tiles, and
  a long name is cut short.
- In the call bar along the top, a long group name is cut short instead of running under the
  buttons.
- In a short window Settings stays at the foot of the left rail while the rest scrolls, with a
  caret where there is more.
- The jump buttons over a chat stand above the "Sent" mark of your newest message instead of
  covering it.
- Disabled buttons, glyphs, checkboxes and switches are easier to read (at least 3:1 in both
  themes) while still looking disabled.
- In Vietnamese, your own poll notices say "Bạn" instead of "You", and the reason a pasted
  picture cannot be sent is translated too.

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
