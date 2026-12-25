# Checks to do with a real account

Nothing on this page has been tried against Zalo's servers. The tests run on a made-up account,
so only you can do these. Use an account you can afford to have trouble with, and send harmless
text.

The same checks, shorter, are a guided page in the app under Settings, Help, Diagnostics, "Live
checks": the ten below first and in this order, then finer ones. Each step is marked Pass, Fail or
Skip with a note, and the results go into the diagnostics report. zalor does nothing by itself
there. Keep the two in step when you change one (`crates/zalor-ui/src/diagnostics/live.rs`).

## Start here: ten checks

In this order: the first three only read, the next ones send to yourself, and the last one
changes the account. Use a second account of your own as "the other side", with harmless text.
Stop at the first one that goes wrong in a way you do not like.

**What to report**, for each: pass or fail, what you saw in your own words, and for a failure the
number after "Zalo error" or "HTTP", and the line of the log that has it. No names, ids, phone
numbers, message text, links or screenshots of chats. zalor's diagnostics report (Settings,
Help) is made to be shared and holds none of these; read it before you send it.

| # | Do | Should happen | Report | Settles |
|---|---|---|---|---|
| 1 | Sign in by QR. Look at the chat list and open a group. | Names, pictures, groups and the hidden chats as on the phone. | Anything missing or unnamed; whether you have more than 100 groups. | sign-in, the lists, group batches |
| 2 | Keep the log on (below) and, on the phone, have one chat with a disappearing time. | No "cannot read the disappearing-message times" line; zalor shows the time. | That line, if there. | `autodelete/getConvers`, which every send waits for |
| 3 | Only look: scroll up in a group, open the sticker and GIF pickers, the contacts tab, the block list, a group's board, Settings, Privacy. | Each fills as on the phone, or says it could not load. | Which screens stayed empty or failed. | most of the read requests |
| 4 | Send a short text to the other account, then to a group of only your own accounts. | It appears once on the other side and on your phone; the row stops saying "Sending". | Error number; "unconfirmed" or a double message. | 1-1 send, the websocket echo |
| 5 | Type in zalor; let the other side write to you; open the chat. | The other side sees typing and "seen"; your phone marks the chat read. | Which of the three did not happen. | typing, `seenv2`, `deliveredv2` |
| 6 | Send one small photo, a small text file, a short video, a sticker, a GIF and a voice message. | Each opens on the other side. | Which failed, at which point (upload or send), with the error number. | the upload chain; voice is the least certain |
| 7 | React to a text and to a photo, reply to each, mention yourself in the group, recall one message, delete another for yourself. | The other side and the phone show the same. | Which did not arrive or looked different. | reactions, quotes, mentions, recall |
| 8 | Pin, mute, mark unread and hide a chat with the other account, check the phone, then undo all four. | The phone follows both ways. | Which did not follow. | chat list changes |
| 9 | Call the other account, answer, mute, hang up; then let it call you. | Ringing and sound both ways. | How far it got and the reason shown. | call signalling and media |
| 10 | Set up encrypted chats (below; it signs out the official Zalo PC) and run "Encrypted chats" and "Turning encryption off" below. | No "Not encrypted" mark; nothing leaves unencrypted. | The `e2ee:` log lines from the table below. | encryption |

The sections after this one have the finer checks.

## Before you start

Encrypted chats work only on a device that has registered its own keys. That changes the
account: quit the official Zalo PC first (zalor takes its device slot). Start zalor with a log:

```
RUST_LOG=info,zalor=debug,zalo_e2ee=debug zalor 2> zalor.log
```

Then Settings > Privacy > "Set up encrypted chats" (or the button in an encrypted chat's
notice), with Zalo open on the phone. To undo, start the official Zalo PC again. More detail
is in `docs/re/e2ee.md`, section 12. The log holds no message text and no keys.

The Android app can set up the same way (its keys are sealed by the Android Keystore). Do the
checks below on the desktop first.

## Setting up: what to look at

- [ ] Before confirming, Settings says the device is not set up.
- [ ] After "Set up": the wait for the phone, then "Your phone answered". Note how long it took,
      and whether the phone showed anything.
- [ ] Settings says since when, and lists the phone among the other devices.
- [ ] With the phone offline: the wait stays, also after restarting zalor, and finishes once the
      phone is back (or after "Ask again").
- [ ] Start the official Zalo PC: after reconnecting, zalor says another Zalo PC replaced the
      keys. Does Zalo PC read new encrypted messages again?
- [ ] What did contacts see, if anything, when this device was set up?
- [ ] Sign in to Zalo PC again afterwards: do encrypted chats work there, as the confirmation
      says they should?
- [ ] Close zalor right after confirming (before "Your phone answered") and start it again: it
      asks the phone once by itself.

## First: the disappearing-message times

Every send asks for these, and the call (`autodelete/getConvers`) has never been answered to
zalor by the real server (`docs/re/vanish.md` §6). Before anything else:

- [ ] Start zalor with the log on: no "cannot read the disappearing-message times" line.
- [ ] A chat with a time set on the phone shows it in zalor, and a message sent from zalor
      disappears on the phone.
- [ ] An ordinary chat gets no "could not be checked" line, and its first message after start
      goes without a delay.
- [ ] With no chat using a time: does the answer still read (an empty `convers` list)?

## Encrypted chats: nothing may be marked

A message marked "Not encrypted" (Vietnamese: "Không mã hóa") means zalor believes it came in
the clear. In the checks below everything is encrypted, so any mark is a mistake on our side.
The mark shows beside the message's time, above a reply that quotes it, in search results and
in notifications.

Send each of these **from the phone**, then **from another account**, into an encrypted 1-1 chat,
and then the same into an encrypted group:

- [ ] text
- [ ] photo
- [ ] file
- [ ] voice message
- [ ] video
- [ ] sticker

Then:

- [ ] Send the same six from **Zalo Web** (chat.zalo.me), in the 1-1 chat and in the group.
- [ ] Each one is readable in zalor, and pictures, files and videos open.
- [ ] No "Not encrypted" mark anywhere.

Also send something from zalor to each chat and check that the other phone and your own phone
can read it.

## Turning encryption off and on

- [ ] On the phone, turn encryption off for the 1-1 chat. zalor should say "End-to-end encryption
      was turned off for this chat." under the chat's header.
- [ ] Before pressing anything, send a text from zalor. It must fail ("Encryption was turned off.
      Confirm it in the chat, then send again.") and must not arrive on the phone.
- [ ] Press "Send without encryption", retry the message: now it goes.
- [ ] Turn encryption on again from the phone. The notice goes away, and a text from zalor
      arrives encrypted.

## Restart, history and phone sync

- [ ] Restart zalor. The encrypted chats still show the lock, old messages are readable, and
      nothing gained a mark.
- [ ] Scroll up to load older history. No mark, and nothing unreadable that was readable before.
- [ ] Run "sync messages from the phone" twice. Both finish, nothing is duplicated, no mark.

## Notices about keys

- [ ] After a reinstall of Zalo on the contact's phone, or a new device, the chat says once that
      the security key changed or that there is a new device. "Dismiss" closes it for good, and
      messages keep working.

## Where zalor says text leaves the encryption

In an encrypted chat, each of these should show one line saying the text is not encrypted:
creating a task or a reminder from a message, pinning a text, reporting a person with a
message, typing a link (the preview), forwarding to a chat without encryption, and saving to My
Documents. Check that what Zalo then keeps matches what the line says.

## Log lines that matter

Search the log for `e2ee:`.

| Line | Meaning |
|---|---|
| `no encryption marker in an encrypted chat (cmd …, type …, marked …)` | A message came without its marker. With `marked true` you saw a mark. With `marked false` it was old history, which is not judged. After the checks above, neither should come from the things you sent. |
| `nothing encrypted in an encrypted … message` | A message came the encrypted way but its content was not encrypted. It is marked. |
| `an encrypted message of type … is not checked for a mark` | A kind zalor does not judge. Note the type. |
| `message(s) without an encryption marker in an encrypted group's history` | Note the number: it tells us whether group history keeps the marker. |
| `cannot decrypt a message` | It shows as unreadable. Note the type and the reason. |
| `a device changed its keys` | The key notice. It should follow a real change only. |
| `a chat is no longer encrypted; sends wait for the user` | Encryption was turned off. |
| `the list omits … encrypted chat(s); they stay encrypted` | Harmless, but tell us if a chat is shown as encrypted when the phone says it is not. |
| `the phone's sync key differs from the last sync` | Note whether this appears on the second phone sync. |

## Downloads

Downloads now refuse addresses on your own computer and network. Real Zalo downloads must still
work:

- [ ] Open a picture, a file and a video you received (also an older one, and one in a group).
- [ ] Avatars and stickers load.
- [ ] The same behind a **VPN**.
- [ ] The same behind a **proxy** (`HTTPS_PROXY=…`), if you use one.
- [ ] The same on Android, on mobile data and on Wi-Fi.

If something does not load, note the reason from the log ("a local address" means the guard
refused it).
- [ ] Do Zalo's picture, voice and video addresses ever redirect to a site that is not Zalo's?
      zalor then shows the site and waits for a press; note the host if it happens.
- [ ] A `.pdf` link without a title of its own: compare the name shown with Zalo PC's.

## Move to another device (a computer and a phone, ten minutes)

Needs: one account signed in on both, both on the same home Wi-Fi, and the build under test.
Nothing here writes to Zalo. Report pass or fail per step and the text on screen.

1. Computer: set an app lock. In one chat leave an unsent draft "move test"; save one received
   file. Open Settings, Sync & backup, "Move to another device".
2. Computer: "Send from this device", "Chats, settings and downloaded files", "Show code". A QR
   code, a typed code, a size and a time show. A firewall question: allow on the private network.
3. Phone: same page, "Receive on this device", "Scan"; allow the camera; point at the code.
4. Both show six digits. They match: press "Yes, send" on the computer.
5. While it runs, swipe zalor away on the phone. Within 3 minutes open it again; on the computer
   press "Show a new code"; scan, compare, "Yes, send". The progress starts where it was, not
   at zero.
6. Phone: nothing has changed yet. Press "Add to this device" (leave the settings switch off).
   The draft is there, the file is in Downloads, old messages open without a network.
7. Computer: "Save a backup file", password, save. Send that file to the phone by cable.
8. Phone: "Open a backup file", choose it, type a wrong password (it says so), then the right
   one. It asks "This backup came from a zalor with an app lock. Set a new one?" if the phone has
   no lock. "Add to this device" adds nothing twice.
9. Phone to computer: "Save a backup file" on the phone; the system asks where to keep it.
10. Turn Wi-Fi off on the phone and use mobile data with the computer on its hotspot: the phone
    warns before connecting.

## Android

On a real phone, with a build that already holds a signed-in account from before this round
(install over it, do not remove it first).

- [ ] After the update you are still signed in, chats are there, and the phone's sync still
      works (the old plain files are sealed on first use).
- [ ] Restart the phone, open zalor before and after unlocking: still signed in.
- [ ] With background delivery on and the phone locked for a while, new messages still arrive.
- [ ] Sign out and in again: it works, and "Settings, Data & storage" can remove another
      account's data without touching the current one.
- [ ] If the sign-in screen ever says the saved sign-in could not be used, the chats must come
      back after signing in to the same account.
- [ ] App lock: set a passcode, restart, and it asks for it.
- [ ] Change the phone's font size, dark mode and language while zalor is open: it follows
      (dark mode and language only while zalor's setting is "System"), and a running call is
      not cut.

## Check this device

Settings, Help, Diagnostics, "Check this device" runs these on a phone without an account.
Where a step failed, send the report it gives and look here.

### Start time

The first frame should come within a few seconds. If it does not, note which phone, and whether the account has many chats; the diagnostics page lists the other start marks.

### Drawing speed

At least 30 frames a second. Fewer: note the phone, and whether battery saver was on.

### Key storage

The Android Keystore must seal and open. If not, the saved sign-in cannot be kept: see `Vault.java`.

### Sound and microphone

A level of 0% with the permission given means the input stream is silent (`crates/zalor-audio/src/cpal_in.rs`).

### Voice message in the background

The tone goes on and the notification's buttons work (`VoiceControls.java`, `PlaybackService.java`).

### Bluetooth headset

Sound moves to the headset. Also switch it off during a voice message: it goes on from the speaker.

### Notification with buttons and reply

Both arrive (`DeviceCheck.java`; real messages use `Notify.java`).

### Reminder with the app closed

It comes within a few minutes (inexact alarm). Note phones whose makers stop closed apps.

### Keyboard and edges

Nothing is hidden by the keyboard or the system's bars (`SystemUi.java`, `ImeView.java`).

### Back gesture

Back closes one layer at a time and never leaves zalor from inside a chat.

### File and photo picker

The picker opens and the file comes back (`FileActions.java`).

### Camera

Pictures arrive (`CameraFeed.java`); then try a video call with a second account.

### Sharing to zalor

zalor is in the share sheet and takes text and files from other apps.

### Fingerprint

The system's prompt appears and accepts an enrolled finger (`DeviceCheck.java`; the app lock uses `Guard.java`).

### Drag

The dot follows the finger.

## Separate windows, calls and Media Box

- [ ] Desktop: right-click a chat, "Open in a new window", and have a message sent to it. It
      arrives there and is marked read (on the phone too) only while that window has the focus.
      Locking zalor closes the window.
- [ ] During a call, press "Small window" (on Android, leave the app) and go to another
      program. The call stays in a small window, and mute, camera and hang up work there.
- [ ] Weak network and devices, in a video call with the other account (watch both ends):
  1. Turn Wi-Fi off for 1 s, then 5 s, then 20 s. From about 4 s the screen says it is
     reconnecting; sound returns within a few seconds of the network. Note whether it does:
     whether the real relay takes the call back after a break is unverified.
  2. Start on Wi-Fi and move to mobile data (or a phone hotspot) without hanging up. The
     relay has to accept our new address; unverified. If sound does not return, after 90 s the
     app must say the call ended and offer "Call again". Log lines: "network changed".
  3. Limit the upload to about 100 kb/s (`tc` or a throttling router). Our video pauses with a
     note, the other side still hears us clearly; remove the limit and video returns once, without
     flapping.
  4. Pull out a wired headset, and switch a Bluetooth one off (desktop and Android). Desktop:
     nothing plays until "Play sound", within about a second (note any sound heard on the
     loudspeaker before). Phone: the call moves to the earpiece and says so. Tablet: nothing
     plays until "Play sound". Then, without a headset, choose another loudspeaker in the system:
     the sound follows. On Linux this needs `pactl` or `pw-dump`; with neither, "Sound and
     notes" must say that zalor cannot tell. Note what `pactl list sinks` shows as the active
     port for your jack if it is not noticed. Repeat with "Default", the sound server and the
     built-in card picked in Settings > Calls, and once without a sound server (`amixer -c 0
     contents` must show a "Headphone Jack"). Up to about a second may reach the loudspeaker
     before the hold.
  5. Unplug the camera: the camera button shows off and the screen says it stopped.
  6. Group call with a third account: block the media (not the whole network) on one machine;
     it says reconnecting, and after 90 s asks whether to leave. It never ends by itself.
  7. Group call with everybody muted for 3 minutes: note whether "Nothing has arrived" appears
     (whether muted members' phones send packets is unknown).
  8. Group call: switch one machine to another network. If it loses the call, the bar offers
     "Rejoin call"; whether the server takes us back is unverified.
  9. While our video is paused (step 3), the other side shows us as camera off, not a still
     picture, and shows the picture again after. Video returns only if their app sends
     transport-cc feedback for audio packets: note whether it returns.
  10. Group call with more people than fit (a small window): only those shown have moving
     pictures; "more" > a name brings that one in with a picture within a few seconds. Note from
     the SFU's traffic whether the pictures of those left out stop arriving.
- [ ] With a chat from an Official Account in the list, open "Media Box". Turn it off in
      Settings, General, and on again: the chats go back into the list and are folded again.

## Nothing is lost when zalor dies

Zalo keeps what zalor has not acknowledged, behind the position (`lastId`) zalor last saved.
These two checks show that it really does.

- [ ] Send several messages to the account, one after another, from the phone or another
      account, to a one-to-one chat and a group. Within two seconds of the last one, kill zalor
      hard (desktop: `pkill -9 zalor`; Android: force stop). Start it again: every message is
      there, once each.
- [ ] Leave zalor closed for a few hours while messages keep coming, then start it: they all
      arrive, in order, once each, without a flood of old notifications.

After a long time offline, "every message" has a limit: zalor caches only the newest 68
messages of a chat (`docs/re/delivery.md`). Older ones of a long burst are not kept on this
computer: for a group they are on the server, for a one-to-one chat on the phone (sync messages
from the phone).

## A message that could not be shown

Not something to provoke. If a chat says "This message can't be shown", zalor says that a
message couldn't be shown, or the log says
`a message could not be applied and was set aside`, tell us. The message is kept in
`chat-cache/<account>/set-aside/` in zalor's data folder. That file holds its text: send it only
if you are happy to.

## Screen readers and input methods

Only the accessibility tree and the key events are tested without a desktop; these need one.

- A real screen reader (Orca on Linux, Narrator or NVDA on Windows, VoiceOver on macOS, TalkBack
  on Android): a new message is announced by its chat's name, and read out in the open chat;
  scrolled up, only "New message below" is said; nothing is said behind the app lock or of a
  hidden chat; dialogs, menus and the lists of folders, archive, snoozed and places are walked.

## Typing Vietnamese

Run the lines below on each system you have, once with Telex and once with VNI, in a chat with
yourself. Report the system, the input method and its mode, and the line that failed.

1. Type `Tiếng Việt được viết như thế này nhé` quickly. Every letter and mark is there, once.
2. Click into the middle of a word and correct its mark. Select a word and type another.
3. With a word still underlined (or just typed), press Enter. The word is finished; it is not
   sent half, and no line is added. The next Enter sends it whole.
4. Type a word and press Enter at once, many times in a row. Nothing is left behind in the box.
5. Shift+Enter between words; then Ctrl+Z and Ctrl+Y. No letters jump or double.
6. In a group type `@` and part of a name with marks, then pick with Enter. Type `:cuoi`.
7. Switch to another chat in the middle of a word, and back. Nothing of the word went along.
8. Type half a word, quit zalor, start it: the draft has what was on screen.
9. The same letters in the chat search, the global search and a dialog's field.

| System | Set up | Also try |
|---|---|---|
| Linux X11 | ibus-unikey or ibus-bamboo; then fcitx5-unikey | bamboo's modes with and without underline |
| Linux Wayland | GNOME with ibus; KDE with fcitx5 | a compositor without `text-input-v3`: say what types |
| Flatpak | the same, from the installed Flatpak | |
| Windows | UniKey, then EVKey, then the built-in Vietnamese Telex keyboard | type as fast as you can |
| macOS | the built-in Vietnamese input | |
| Android | Gboard, then Laban Key | swipe typing, autocorrect, delete a whole word |
| Browser | Chrome and Firefox with the system's method | Chrome on Android |

## Flatpak permissions

Build and install it (docs/packaging.md, "Flatpak"). Before updating an installed one, note that
you are signed in, and one chat and one setting. No step needs a second person except the call.

1. **Nothing lost.** Install the new build over the old one and start it. You are still signed in,
   with no new QR code, and the chat and the setting are as before.
2. **Permissions.** `flatpak info --show-permissions io.github.tnowad.Zalor` lists only what the
   table in docs/packaging.md has.
3. **Downloads.** Save a received file with "Save to Downloads". Quit zalor fully (tray too), then
   find the file in your Downloads folder with the file manager. Repeat on a system whose folder
   has another name (a Vietnamese or French desktop): the file is in that folder. If zalor says it
   cannot save, note the output of
   `flatpak run --command=cat io.github.tnowad.Zalor ~/.var/app/io.github.tnowad.Zalor/config/user-dirs.dirs`.
4. **Pick and export.** Attach a file from a folder other than Downloads, export a chat into a
   folder you pick, and make a backup. Each works through the file chooser.
5. **Keyring.** Quit, start again: still signed in.
6. **Tray, notifications, players.** The tray icon shows and its menu works. A message gives a
   notification whose click opens the chat. Play music, start a voice message: the music pauses
   and resumes. zalor shows in the desktop's media controls.
7. **Screen sharing.** In a call, share the screen: the system's chooser appears and the other
   side sees the picture.
8. **Lock with the screen.** With a passcode set and the setting on, lock the screen (GNOME, then
   KDE): zalor is locked when you return. On a desktop without a screen saver service the setting
   is off and says why.
9. **What says it cannot.** On GNOME
   without the tray extension, Settings says closing quits. Turn "Start at login" on and refuse the
   system's question: Settings says it was not allowed.
10. **Camera through the portal** (never tried with a real camera). In the Flatpak: start zalor and
    a voice call, no camera question appears. Switch the camera on: the system asks; answer no,
    the call goes on and says zalor may not use the camera. Allow it in the system's settings,
    switch on again: your picture shows and the other side sees it. Switch off: the camera's
    light goes out at once. Repeat with a camera that only gives MJPEG, then the document scanner,
    then pick a second camera in Settings > Calls (listed after the first use). On a desktop
    without the camera portal the call says there is no camera. Outside the Flatpak with a camera
    under `/dev/video*`, the system must not ask anything. A video call that rings here must not
    ask either; the question comes on "Answer".

