# Testing zalor on a real phone

The one page to follow. zalor's Android app has not yet run on any phone or emulator, so expect
things to fail, and write down what you see. The longer lists stay where they are:
[device-checks.md](device-checks.md) (every check, by number),
[android-build.md](../android-build.md) (how each part works and how it is built) and
[android-media.md](../android-media.md) (calls, sound and camera).

You need: a computer (Linux or macOS; on Windows use WSL2 to build), an Android phone (Android 8
or later, 64-bit ARM), a USB cable.

## 1. Build and install

### Install once

1. `git`, [rustup](https://rustup.rs) (Rust 1.95 or later: `rustup update stable`), a C compiler
   (Ubuntu: `sudo apt install build-essential unzip`; macOS: `xcode-select --install`).
2. A JDK, version 17 or later (CI uses 21).
3. [Gradle](https://gradle.org/releases/) 9.x (CI uses 9.9.4): unzip it and put its `bin` on your
   `PATH`.
4. The Android SDK. Download "Command line tools only" from
   <https://developer.android.com/studio#command-line-tools-only> and unzip it so that
   `sdkmanager` ends up at `~/android-sdk/cmdline-tools/latest/bin/sdkmanager` (the zip holds a
   `cmdline-tools` folder: rename it to `latest`). Then:

   ```sh
   export ANDROID_HOME="$HOME/android-sdk"
   "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" \
       "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;28.2.13676358"
   export PATH="$PATH:$ANDROID_HOME/platform-tools"    # for adb
   ```

   It asks you to accept Google's licences. Android Studio's SDK Manager installs the same
   packages if you prefer it (tick "Show Package Details" for the exact versions).
5. The two Rust pieces:

   ```sh
   cargo install --locked cargo-ndk@4.1.2
   rustup target add aarch64-linux-android
   ```

### Get the code

```sh
git clone https://github.com/tnowad/zalor
cd zalor            # this is main
```

Some things tested below (chat heads, chat windows) may not be on `main` yet. If a menu or a
switch is missing, note the output of `git log -1 --oneline` with the test number.

### Prepare the phone

1. Settings, About phone, tap "Build number" seven times. Then Settings, Developer options, turn
   on **USB debugging**.
2. Plug in the cable, accept the question on the phone. `adb devices` must list it as `device`.
3. `adb shell getprop ro.product.cpu.abi` should say `arm64-v8a`.

(With WSL2, build inside WSL and install with `adb` from Windows.)

### Demo first (no account, nothing sent to Zalo)

```sh
export ANDROID_HOME="$HOME/android-sdk"
DEMO=1 apps/zalor-android/build-apk.sh
adb install -r apps/zalor-android/android/app/build/outputs/apk/debug/app-debug.apk
```

The first build takes a long time. The demo shows a login code and signs itself in after a few
seconds. It has made-up chats, a group that writes a new message about every 40 seconds (handy
for notification tests), replies in one-to-one chats, and **no calls**.

### Then live

Before you do:

- Use a **second Zalo account**, not your main one. This is an unofficial client.
- **Close every other zalor, Zalo Web and Zalo PC** signed in to that account. Zalo allows one
  realtime connection per account: the newest one takes over and the others disconnect.
- Have a second person or account who can message and call you.

```sh
adb uninstall io.github.tnowad.zalor        # removes the demo and its data
apps/zalor-android/build-apk.sh
adb install -r apps/zalor-android/android/app/build/outputs/apk/debug/app-debug.apk
```

Sign in by scanning the code with the official Zalo app of the test account on another phone.
If that app is on this same phone, try "Save QR to gallery" and pick the picture in Zalo's
scanner; whether Zalo accepts that is not known.

To update later, `git pull`, build, `adb install -r`. A build from another computer is signed
with another key and needs the uninstall first (which also signs you out).

## 2. Tests, most important first

Note each as **ok**, **wrong** (what you saw) or **skipped**. "Report" and "log" in the last
column are described in part 3. "Settings" means zalor's own unless it
says Android.

Allow notifications when zalor asks. Once, before starting: Settings, Help, **Check this
device** (about three minutes, works in the demo).

### A. These decide whether a nightly is worth publishing

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 1 | Demo or live, signed in: swipe zalor away from the recent apps. Wait for messages (demo: 40 s; live: have someone write). Then live: have someone call | The ongoing zalor notification stays; messages notify and the call rings | Report, log, how long it lasted |
| 2 | Live: lock the phone, have someone call. Answer. Repeat with a video call | The call screen shows over the lock; both hear each other. The camera starts only once zalor is open | Log, a note of what was heard and seen |
| 3 | Open and swipe away zalor 10 times, quickly. Then turn on Developer options "Don't keep activities", leave and return 10 times, turn it off | No crash, black window or "not responding"; the chat list is back at once | Log |
| 4 | Live: charge, note the battery, leave zalor in the background overnight, have someone write during the night | Messages arrived by morning. Note zalor's percentage in Android's battery screen | The percentage, hours, and the Settings, Notifications page's battery lines; report |
| 5 | Open a chat, type Vietnamese with your keyboard (Telex or VNI), swipe-type a word, rotate the phone, use Back step by step out of a picture and the chat | Text is right, the box stays above the keyboard, the draft stays, the last Back leaves zalor running | Report, keyboard name, what was typed (made-up words) |
| 6 | With the phone locked, get a message. Use Reply, then Mark as read, on the notification | Listed on the lock screen; the buttons ask to unlock (Android 12+); each does what it says | Log |
| 7 | Settings, Privacy: set a passcode. Hide a chat that has a notification showing. Get a new message | The hidden chat's notifications go; with a passcode, notifications show no words | Which text showed where (not the text itself) |

### B. Bubbles and chat heads

Chat heads are **off by default** (Settings, Notifications, "Chat heads over other apps"). While
they are on, there are no bubbles. Bubbles need Android 11+ and may need allowing in Android
Settings, Apps, zalor, Notifications, Bubbles.

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 8 | Chat heads off: get a message, press the bubble icon on the notification. Read, type, send, open a picture | The whole chat works in the bubble, over other apps | Report, log. If it only shows a few lines, say so; try "Simple chat bubbles" in Settings, Notifications |
| 9 | Turn chat heads on and follow the permission steps (for Android's "restricted setting", install from the APK file copied to the phone). On a chat's info panel, "Float as chat head", go home, have it write | A head with a count; tapping it opens the chat over the other app | Report, log, whether "restricted setting" appeared |
| 10 | In an open head: type with the keyboard up, attach a photo, press Back, press Home, lock and unlock | The box stays above the keyboard; the picker opens and the upload continues; Back and lock close to the small head. With gesture navigation, Home may leave it open: note it | Log |
| 11 | With heads showing: set a passcode, then remove it; hide a floated chat; get a call with another app open | Heads go each time; none over the call or lock screen | What stayed, log |

### C. Calls (live only)

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 12 | During a video call go to the home screen, then use speaker, mute and a headset if you have one | Small window with mute, camera and hang up; sound keeps working and follows the headset | Headset model, log |
| 13 | Get a call while unlocked in another app; decline one; miss one and press "Call back"; refuse the microphone once | Each does what it says; without the microphone you can listen and a message says why | Log |
| 14 | Turn on "Use system call handling" (**off by default**, Settings, Notifications). Answer with a headset button; get a normal phone call meanwhile | The button answers; the Zalo call is held and comes back | Phone and headset model, log |

### D. Sound and video

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 15 | Record a voice message and play it (demo works) | Permission asked once; the recording is not silent | Log (it has one `voice recording` line of numbers) |
| 16 | Play a long voice message, go home, use the media controls, pull out headphones. Repeat in a bubble or head | Keeps playing with controls that name nobody; pauses when headphones come out, never on the loudspeaker | Log |
| 17 | Play a video and go home ("Keep video playing when I leave" is **on** by default, Settings, General) | A small window with working buttons; closing it stops the sound | Log |

### E. Widgets and tiles

Settings, Notifications, "Home screen". Message text in widgets is **off by default**.

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 18 | Add the chat list widget, one chat widget and both Quick Settings tiles; mute with the tile, swipe zalor away, have someone write | Widgets show chats without message words; no notification while muted | Launcher name, log |

### F. Sharing and files

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 19 | From a gallery and a browser, share a picture, a link and selected text to zalor | zalor asks which chat and sends only after you press Send | Source app, file type, log |
| 20 | Attach a large file and leave zalor; then save a received picture and open a received file | Upload finishes with one progress notification; the picture is in the gallery | Size and type (not the name), log |
| 21 | Turn on "Show downloads in the file picker" (**off by default**, Settings, Privacy), then attach a file from another app | Downloaded files are listed; none from hidden chats | Log |

### G. Contacts and access

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 22 | On a profile: "Add to phone contacts", "Add call shortcut to home screen", tap the shortcut; "Send contact" from phone contacts | The system's editor opens filled in; the shortcut asks before calling | Log |
| 23 | Turn TalkBack on (hold both volume keys): swipe through the list and a chat, double-tap to open | Every row is read once; the frame is around what is read | Android version, what was skipped or misplaced |

### H. Tablet or unfolded foldable only

| # | Do | Should happen | If wrong, send |
|---|---|---|---|
| 24 | A chat's menu, "Open in new window"; open two, resize them, close zalor's own window | Each chat works beside the app; windows stay after the app's window closes | Device, Android version, log |
| 25 | With a chat window open, play a voice message in zalor's own window, then close the chat window | It keeps playing | Device, Android version, log |
| 26 | Turn "Keep receiving messages in the background" off (Settings, Notifications), play a long voice message, go home, pause it from the media controls, wait two or three minutes, play | It resumes where it was paused. Turn the switch on again afterwards | How long you waited, log |
| 27 | Split screen, drag the divider; fold and unfold; drag a picture onto zalor from a gallery | One or two panes by width, nothing cut off, the draft stays | Report |
| 28 | With a keyboard and mouse: hover, right-click, Ctrl+K, Enter | Menus and shortcuts work as on a desktop | Report |

The finer points of each area (stylus, desktop mode, every head and bubble case) are in
[device-checks.md](device-checks.md).

## 3. What to send back, without leaking anything

Always: phone model, Android version, demo or live, `git log -1 --oneline`, and notes by test
number.

**Report** (best first): in zalor, Settings, Help, **Save report**. One text file lands in
Downloads. It holds no message text, names, phone numbers or file names, apart from what you type
in your own notes. Open and read it before sending. zalor never sends it itself.

**Log**: plug in the cable, clear, make the problem happen, then save only zalor's lines:

```sh
adb logcat -c
# ... do the thing on the phone ...
adb logcat -d -s zalor zalor-bubble zalor-heads zalor-surface zalor-permissions > zalor-log.txt
```

After a crash, also:

```sh
adb logcat -d -b crash > zalor-crash.txt
```

Read both files before you send them; the crash one can hold other apps' lines.

**Never send**: the whole `adb logcat`, an `adb bugreport` (both hold other apps' data and
notifications), anything from zalor's private folder, a login code picture, or screenshots and
recordings of real chats. If a picture is needed, use the demo or cover names and words. If you
see something that looks like a password, token or message text in a file, delete that line and
say that you found it: that is itself a bug.

## 4. Known gaps (no need to report)

- No push: messages arrive only while zalor's process is running. With "Start after restart" off
  (the default) open zalor after a restart of the phone. If the system ends it, it starts again by
  itself where Android allows; a maker's battery saver may not, then open zalor. What to check
  there is in ../android-build.md, "Starting with no window".
- Signing in as this client may end the same account's desktop or web session.
- No screen sharing, and "Send folder" does nothing.
- A bubble takes no pictures or files from the keyboard, the clipboard or a drag.
- A video does not play in the background once its small window is gone.
- TalkBack: swiping past the last row may not scroll; use two fingers.
- A chat head may stay open on the Home gesture.
- The demo has no calls.
- A voice message played in a bubble, chat head or chat window has no media controls, and pauses
  when that view leaves the screen.
