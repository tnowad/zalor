# First run on a real phone

zalor's Android app has never run on a phone or an emulator. These checks are short; do them in
order and stop at the first that fails badly. Use an account and chats you can show trouble with,
and read "Sending back a report" before you send anything.

For each: do the step, compare with "expect", note **ok**, **wrong** (what you saw) or
**skipped**.

## Start

| # | Do | Expect |
|---|---|---|
| 1 | Install the APK, open zalor | The sign-in screen, under the status bar and above the navigation bar, nothing cut off by a camera hole. |
| 2 | Sign in, open a chat, tap the message box | The keyboard opens; the box stays above it. |
| 3 | Type Vietnamese with your keyboard (Telex or VNI), swipe-type a word | Marks come out right; no doubled or lost letters. |
| 4 | Turn the phone sideways and back | Nothing is cut off; the draft stays. |
| 5 | Switch the phone between light and dark | zalor follows (theme "System"); the status bar icons stay readable. |

## Back

| # | Do | Expect |
|---|---|---|
| 6 | In a chat, open a picture, then use Back three times | Picture closes, chat closes, then zalor leaves the screen. It is still in the recent apps. |
| 7 | With background delivery on, share a picture to zalor from another app (close zalor first), send or cancel, use Back to the chat list, then Back again; have someone message you | zalor leaves the screen but stays in the recent apps, and the message still notifies. Do the same starting from a notification and from a zalo link. |
| 8 | In a chat, swipe Back | The chat closes, not the app. |

If a stylus or a sensor on your phone makes ordinary touches behave like a mouse (things highlight under the finger, a long press does nothing), say so in your report.

## TalkBack

Turn TalkBack on (hold both volume keys). Turn it off again afterwards.

| # | Do | Expect |
|---|---|---|
| 9 | Open zalor, swipe right repeatedly | Each control, chat row and message is read once, top to bottom, with a frame around the right thing. |
| 10 | Touch parts of the screen | What is under the finger is read and framed exactly there. A frame shifted up or down is **wrong**: say by how much. |
| 11 | Double-tap a chat | It opens. |
| 12 | Double-tap and hold a message | Its menu opens. |
| 13 | Double-tap the message box, type, swipe up/down to read by character or word | The keyboard opens; the text is read by the chosen unit. |
| 14 | Swipe with two fingers in the chat list | The list scrolls. |
| 15 | Have someone write to you while the chat is open | The message is read out. |
| 16 | Set an app lock, lock zalor, swipe around | Only the lock screen is read: no names, no message words. |
| 17 | Hide a chat, swipe through the list and search | The hidden chat is never read. |
| 18 | Open the passcode or password box and type | Bullets are read, never the characters. |

Known limit: swiping past the last row on screen does not scroll the list by itself; scroll with
two fingers.

## Mouse, keyboard, large screens (skip without them)

| # | Do | Expect |
|---|---|---|
| 19 | Connect a mouse; move over chat rows | Rows highlight under the pointer. |
| 20 | Right-click a message; turn the wheel | The message menu; the chat scrolls. |
| 21 | Touch the screen with the mouse still connected | Taps, long presses and swipes work as before. |
| 22 | Disconnect the mouse | Touch works as before. |
| 23 | Hardware keyboard: Ctrl+K, Tab, Enter, Escape | Search opens; the focus ring moves; Enter sends; Escape closes. |
| 24 | Split screen with a gallery app, drag a picture onto zalor | zalor offers to send it to the open chat. |
| 25 | Resize the window (freeform or split) from narrow to wide | One pane below about 720 dp wide, list and chat side by side above. |

## System integration

| # | Do | Expect |
|---|---|---|
| 26 | Android settings, zalor, Language (Android 13) | English and Vietnamese are offered; the app follows. |
| 27 | Turn on themed icons (Android 13) | The launcher icon takes the theme's colour. |
| 28 | Set font size and display size to the largest | Messages are clearly larger; buttons still fit. |
| 29 | Select text in a browser, choose "Send with zalor" | zalor asks which chat. |
| 30 | Play a voice message with a Bluetooth headset, press its button | It pauses and resumes. No name or chat appears in the system's media controls. |
| 31 | Start a video call, go to the home screen | The call stays in a small window. |

## Battery

| # | Do | Expect |
|---|---|---|
| 32 | Settings, Notifications, scroll below "background delivery" | What runs is listed, with the battery and data saver state matching the phone's. |
| 33 | Leave zalor in the background overnight, then check Android's battery use | Note the percentage. Messages sent to you meanwhile arrive by the morning. |

## Voice messages in the background

| # | Do | Expect |
|---|----|--------|
| 40 | Play a long voice message and go to the home screen | It keeps playing; a media notification with pause and stop appears, naming no person or chat. |
| 41 | Pause from the notification, wait, play again; drag the seek bar | All work, on the lock screen too. |
| 42 | Let it finish | The notification goes away by itself. Opening zalor starts no other message. |
| 43 | Pause it and leave it 10 minutes | The notification goes away. |
| 44 | While it plays in the background, pull out headphones; start music in another app | It pauses each time. |
| 45 | While it plays in the background, have someone call you | The message pauses and its notification goes; the call rings as usual. |

## TalkBack in lists

| # | Do | Expect |
|---|----|--------|
| 46 | With TalkBack, swipe right past the last chat on screen, and past the last message | The list scrolls and reading goes on with the next row. |

## Out to other apps

| # | Do | Expect |
|---|----|--------|
| 47 | Long press a message, "Select text", select some words (Android 10 or later, with a translator installed) | Translate and Define appear; each opens the other app with just those words. Nothing opens without a press. |
| 48 | With a mouse, in split screen: open a picture and drag it into another app; drag a downloaded file's card; drag the "Drag out" button after selecting text | The other app receives it. Dropping back onto zalor does nothing. |

## Foldables

| # | Do | Expect |
|---|----|--------|
| 49 | Unfold the phone with zalor open | The chat list and the conversation side by side. If the screen has a vertical hinge or fold that the phone reports, they meet at it. |
| 50 | Fold it again; turn it; use split screen | Back to one pane where narrow; no crash. |

## Desktop windows, mouse, keyboard, stylus

| # | Do | Expect |
|---|---|---|
| D1 | Split screen with another app; drag the divider through its positions | One or two panes by width, nothing cut off, the draft stays, no restart. |
| D2 | Desktop mode or a freeform window: open zalor, resize it from large to smallest | Opens about 960 x 720; stops at a phone's size; the caption buttons cover nothing and stay readable in light and dark. |
| D3 | With a mouse, point at a link, the message box, the edge between list and chat | Hand, text bar, resize arrows. |
| D4 | Right-click a message and a chat; wheel and two-finger scroll; Ctrl+wheel | The menus open; scrolling follows; the app zooms. |
| D5 | With a hardware keyboard press Meta+/ | The system lists zalor's shortcuts by group, with no "new window" or screenshot entry. |
| D6 | Ctrl+K, Ctrl+Tab, Ctrl+/, Enter and Shift+Enter in the message box | Palette, next chat, the list, send, new line. |
| D7 | Stylus, no mouse attached: tap, drag a list, hover over a link, tap a message with the barrel button held, rest the palm while tapping | As a finger; the hover effect shows; the message's menu opens; the palm clicks nothing. |
| D7b | Android 14+, Gboard: tap the message box, then write on it with the stylus; do the same in a password field | The handwriting turns into text in the box; a tap still places the cursor; nothing in the password field. |
| D8 | Move the window to an external screen and back | Text and controls keep a readable size. |
| D9 | On a foldable, hold it half open with the fold across during a video call | Pictures above the fold, buttons below; flat again, the usual layout. |

## Notifications, calls, running on, home screen (not tried on a phone)

Nobody has tried any of these on a phone yet.

| # | Do | Expect |
|---|---|---|
| N1 | Lock the phone, have someone message you; unlock-protected phone, Android 12 or later, press a button on it | The notification is listed on the lock screen; the button asks to unlock. |
| N2 | Use Reply, Mark as read, Like (one-to-one) and Mute 1 hour (group) | Each does what it says. |
| N3 | Get a photo while zalor is in the background; repeat with a disappearing photo, a hidden chat and an app lock | The words come first, the small picture follows without a second sound; none in the other three. |
| N4 | Hide a chat that has a message and a missed call notification; set a passcode with some showing | Both of that chat's go; with the passcode all chat ones go. |
| N5 | Send a large file, leave zalor; let an automatic backup run in the background | One progress notification; Cancel only for files. |
| N6 | Swipe zalor away from recents, have someone message and call you; then press "Disconnect" | Both arrive; after "Disconnect" nothing does until zalor is opened. |
| N7 | With "Don't keep activities" on, leave zalor during a voice message and during a call | Both go on, with their buttons. |
| N8 | Get a call with the phone locked; answer; a video call too | The call screen shows over the lock; sound works; the camera only once zalor is open. |
| N9 | Turn on "Use system call handling" (off by default), answer with a headset button, get a phone call meanwhile | The button answers; the Zalo call is held. |
| N10 | Have a message read aloud during a voice message, then during a call | The voice message pauses and goes on; nothing is read during a call. |
| N11 | Add both widgets and both Quick Settings tiles; mute with the tile and have someone message you | No message text in widgets unless switched on; no notification while muted, also with zalor closed. |
| N12 | Long press the zalor icon, "Scan QR" | The camera opens to scan; with an app lock, only after unlocking. |
| N13 | Play a voice message and a video in a chat bubble (and a chat head) with headphones on, then pull them out | It pauses; nothing comes out of the loudspeaker. |

## Chat heads (not tried on a phone)

Settings, Notifications, "Chat heads over other apps". Use an install from the APK file, not
`adb install`, for H1. Without an app passcode unless said otherwise.

| # | Do | Expect |
|---|---|---|
| H1 | Turn the switch on, follow the steps shown until the permission is allowed (Android 15+: note whether "restricted setting" appeared) | The red note goes; no other question is asked. With the switch off, nothing about the permission is shown. |
| H2 | On a chat's info panel tap "Float as chat head", then go to the home screen | A head with the chat's picture or first letter at the right edge. None while zalor is in front. |
| H3 | Have that chat message you; float three more chats | The count appears; three heads at most, the oldest gone; a muted chat shows no count. |
| H4 | Drag the column around and let go; fling it sideways; turn the phone; fold and unfold | It follows, snaps to an edge and keeps its edge and height; nothing ends up off screen. |
| H5 | Drag one head onto the cross | Only that chat's head goes. |
| H6 | Over another app, tap a head | The chat opens under the row of heads, over that app; its unread count goes. zalor's own window does not come forward. The button beside the name opens the chat in zalor. |
| H7 | With TalkBack: focus a head, open its actions | It reads the name and count; open, remove and move to the other side work. |
| H8 | Turn on "A head for new direct messages"; get a direct and a group message | Only the direct chat gets a head. |
| H9 | With the switch on and a notification showing as a bubble before it | The bubble goes, the notification stays; new messages make no bubble. Off again: the next message can bubble. |
| H10 | With heads showing: hide a floated chat; set a passcode; sign out or switch account; press "Disconnect" | The hidden one's head goes; then all heads go each time, and none come back by themselves. |
| H11 | Get a call with the phone locked, and one while another app is open | No head over the call screen or the lock screen. |
| H12 | Take the permission away in system settings while heads show | They go, and the switch in zalor turns off. |
| H13 | In an opened head, type and send, with the keyboard up; turn the phone; fold and unfold | The box stays above the keyboard; on a low screen the heads and name make way. The draft is kept. |
| H14 | With a head open: press Back; tap beside the chat; go Home by button and by gesture; press the power button, then unlock | Each closes it, leaving the small heads. With gesture navigation the Home gesture may leave it open: Android tells an overlay window nothing reliable about it; note what your phone does. With "Close an opened chat head when the screen turns off" off, it is still open after unlocking. |
| H15 | While a head is closed, use the app under it next to the head | Touches beside the head reach that app. |
| H16 | From an opened head, attach a photo, then a file; cancel a third picker | The picker opens without zalor's window; on return the chat is open with the upload going. After cancel, the chat is as before. |
| H17 | From an opened head, save a picture, open a file, share one, tap a link | Each works. After another app opens, the head is closed, not over it. |
| H18 | With a head open, have that chat and another message you; then close it and have it message you again | Only the open chat is read, and only while it is in front. |
| H19 | With a head open: get a call | The head's chat makes way for the call screen and returns after it. |
| H20 | With a head open: hide that chat on another device, set a passcode, switch account, or take the permission away | The chat closes at once. |
| H21 | In an opened head: tap the microphone; open the emoji panel and press Back; play a voice message and a video, then close the head | The head closes and zalor opens on that chat to record. Back closes the panel first, then the head. Sound stops with the head. |
| H22 | Float two or three chats, leave zalor | Each head shows, one under another. |
| H23 | Open a head, Attach, press Home on the picker; then tap a head | The small heads stay over the picker and the home screen; the tap gives up the picker and opens the chat. Later heads open as usual. |
| H24 | From an opened head attach a large file and close the head (or turn the screen off) while it is still copying; open the same head again. Then do it again and hide the chat or switch account before reopening | First: the question to send it appears in that chat. Second: nothing is sent and a message says the files were not attached, naming no chat. |
| H25 | Heads for new direct messages on, three heads, the oldest open; have a fourth chat write | The open chat stays; another head goes. |
| H26 | With a screen-filter or floating-button app over an opened head, tap the panel; then tap call in the head | Touches on a covered spot do nothing. Calling opens zalor, which asks first. |
| H27 | In an opened head and in a bubble, save a picture, then open a file no app can open | Each result is said at the top of that chat, both staying until dismissed. |
| H28 | Android 12+, a floating-button app running: call from a head | zalor opens and asks; while it asks, windows of other apps are gone. |

## Sending back a report

1. In zalor: Settings, Help, **Save report**. It lands in Downloads. It is one
   text file; open and read it before you send it. It holds no message text, names, phone numbers
   or file names, apart from what you type in your own notes. zalor never sends it itself.
2. Add the phone model, the Android version, and your notes by check number ("10: wrong, frame a
   finger's width too low").
3. Do **not** send screenshots or screen recordings of real chats. If a picture is needed, use a
   chat with yourself holding made-up text, or cover names and words first.
4. Do not send `adb logcat` output unread: it holds other apps' lines.
   `adb logcat -s zalor zalor-bubble zalor-heads zalor-surface zalor-permissions` keeps only
   zalor's, which hold no message text.
