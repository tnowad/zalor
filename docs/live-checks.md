# Checks to do with a real account

Nothing on this page has been tried against Zalo's servers. The tests run on a made-up account,
so only you can do these. Use an account you can afford to have trouble with, and send harmless
text.

The same checks, shorter, are a guided page in the app under Settings, Help, Diagnostics, "Live
checks". Each step is marked Pass, Fail or Skip with a note, and the results go into the
diagnostics report. zalor does nothing by itself there. Keep the two in step when you change one
(`crates/zalor-ui/src/diagnostics/live.rs`).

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

## Separate windows, calls and Media Box

- [ ] Desktop: right-click a chat, "Open in a new window", and have a message sent to it. It
      arrives there and is marked read (on the phone too) only while that window has the focus.
      Locking zalor closes the window.
- [ ] During a call, press "Small window" (on Android, leave the app) and go to another
      program. The call stays in a small window, and mute, camera and hang up work there.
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
- Typing Vietnamese with Telex and VNI through IBus and through Fcitx: the message box, the
  search and the @ and / lists take the composed text; Tab, Enter and Escape do not cut a word
  that is still being composed, and Escape closes nothing while composing.
