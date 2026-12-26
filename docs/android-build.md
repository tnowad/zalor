# Building zalor for Android: spike results

Spike on branch `spike/android-build` (from `main` at `8a0e9b5`), target `aarch64-linux-android`,
rustc 1.100.1. No Android SDK or NDK was installed, no licence was accepted, nothing was run on a
device or emulator, and no Zalo server was contacted.

## 1. Summary

- **The Rust code is close to type-checking as is.** With three small gates (§3), every crate
  except the web one passes `cargo check` for Android, including `apps/zalor`, the winit and egui
  forks and `wgpu`.
- **Nothing has been compiled to native code or linked.** `ring` and `openh264` need the NDK's C
  and C++ compiler. Getting an APK needs the NDK, the Android SDK and a JDK, so someone has to
  accept Google's SDK licences. That is the next step and it was not taken here.
- **A passing check is not a working app.** Text input, login, session storage, data paths,
  background delivery and most device integrations are missing or silently inert (§4).

## 2. Crate by crate

"Stub" means the check only passes when `ring`/`openh264` are given a stand-in C compiler that
writes empty object files (§7). It proves the Rust type-checks, not that the C code builds.

| Crate | Plain `cargo check` | With stub | Why it needed help |
|---|---|---|---|
| `zalo-proto`, `zalo-backup`, `zalo-call`, `zalo-sync`, `zalo-e2ee`, `zalor-model`, `zalor-audio` | passes | | |
| `zalo-realtime`, `zalo-client`, `zalor-cli` | fails | passes | `ring` needs `aarch64-linux-android-clang` |
| `zalo-call-media`, `zalor-video` | fails | passes | `openh264-sys2` needs `clang++` (C++ and NEON assembly) |
| `zalor-ui`, `zalor-fake` | fails | passes after gating | `rfd` and `arboard` have no Android code; `android-activity` needs a backend feature |
| `apps/zalor` | fails | passes after gating | the above, and one Linux-only import in `service.rs` |
| `apps/zalor-web` | not checked | | wasm only |

`apps/zalor` also passes with `zalor-ui/android-game-activity` and with its default features
(`call-audio`, `call-camera`, `screen-share`).

How the crates in question behave on Android:

| Dependency | Compiles | At run time on Android |
|---|---|---|
| `keyring` 3 | yes | **Falls back to its in-memory mock store: the session is lost on every restart.** |
| `cpal` 0.18 | yes | AAudio backend (API 26+). Needs the `RECORD_AUDIO` runtime permission. |
| `openh264` | Rust side only | Unverified: needs the NDK build and `libc++` at link time. |
| `nokhwa` 0.10 | yes | No Android backend: no camera. |
| `xcap` 0.9 | yes | Android stub: no monitors, `NotSupported`. No screenshots or screen share. |
| `rfd` 0.18 | no | No Android backend. Gated out of `zalor-ui`. |
| `arboard` 3.7 | no | No Android backend. Gated out; `egui-winit` already leaves it out. |
| `notify-rust` 4.18 | yes | Speaks D-Bus, which Android does not offer to apps: no notifications. |
| `tray-icon`, `ksni`, `ashpd` | not in the tree | Already target-gated. |
| `interprocess` | yes | Not needed: Android manages the single instance. |
| `directories` 6 | yes | Derives paths from `HOME`, which is not the app's private directory. |
| `winit` fork | yes, with a backend feature | No IME events (§4). `InsetsChanged` is a `TODO`. |
| `egui`/`eframe` fork | yes | `accesskit` only with `game-activity`; clipboard is in-app only. |

## 3. What this branch changes

Desktop dependency features are unchanged. `Cargo.lock` gains one edge for `android-activity`.

- `zalor-ui`: `rfd`, `arboard` and `xcap` are not dependencies on Android. Their call sites use
  the no-op fallbacks the web build has (the save dialog got its own).
- `zalor-ui`: features `android-native-activity` and `android-game-activity`, so the app crate
  chooses the activity backend.
- `apps/zalor/src/service.rs`: abstract sockets come from `std::os::android` on Android.

An Android check of `zalor-ui` or above needs one of the two features, for example
`cargo check -p zalor-ui --features android-native-activity --target aarch64-linux-android`.
It reports unused-code warnings for what the gates leave behind. CI type-checks `zalor-android`
for `aarch64-linux-android` (the `android check` job) with the runner's NDK.

Desktop verification: `cargo test --workspace --all-targets` passes (2288 passed, 6 ignored).
`main` already fails `clippy -D warnings` on an unused import in `apps/zalor/src/launch.rs`; with
`-A unused-imports` the workspace clippy passes. The wasm clippy, `--no-default-features` clippy
and `-D warnings` rustdoc also fail identically with and without this branch.

## 4. Blockers

In the order they would bite.

1. **Toolchain.** NDK, SDK platform and build tools, JDK. Needs a licence acceptance.
2. **No `android_main`.** `apps/zalor` is a desktop binary. Android loads a `cdylib` whose entry
   point receives an `AndroidApp`, which `eframe::NativeOptions::android_app` requires.
3. **The live backend is locked inside that binary.** `apps/zalor/src/real/` (about 33,000 lines)
   uses `zalor_ui` only for event sinks and i18n, but it also calls desktop modules in the same
   crate (`service`, `session`, `video`, `call_media`, `backup`, `network`). A second app cannot
   use it until it is a library.
4. **Typing Vietnamese.** winit on Android only shows and hides the soft keyboard. It emits no
   `Ime` events and ignores text-input events, so composing text (Telex, VNI, autocorrect,
   swipe typing) should not work. The fork's Vietnamese IME patches are for desktop. This is read
   from the source, not tried on a device.
5. **Login on a single phone.** QR login needs the official Zalo app to scan a code, which is
   awkward when both are on the same screen. Options: the phone-and-password login in
   `zalo-client` (never seen on the wire, see `docs/re/api-verification.md`), or saving the QR
   picture and scanning it from the gallery (not known to be allowed). The native Android
   protocol (`~/zalo-android/docs/re/`) is a different, mostly unimplemented protocol.
6. **One web/PC session.** zalor on a phone would log in as a web/PC client. Expect it to take
   over the user's desktop zalor or Zalo Web session (`cmd 3000`), and the reverse.
7. **Background messages.** A third-party client cannot receive Zalo's push messages. Delivery
   while the app is closed means a foreground service holding the websocket, with the battery
   cost and Android's limits on service types (check the current rules for `dataSync`).
8. **Storage.** Sessions go to the mock keyring, data paths are wrong, and `std::env::temp_dir()`
   is not a place an app can count on writing to. All three need explicit app-private paths
   passed in from `android_main`.

## 5. App shape

Two options over the same Rust core:

| | egui (`zalor-ui`) on Android | Native UI (Kotlin/Compose) over the core |
|---|---|---|
| Reuse | about 73,000 lines of UI, including a single-pane layout below 720 pt | protocol, model and backend only; the UI is written again (UniFFI or JNI bridge) |
| Text input, IME | the main risk; needs work in the winit fork or a native input overlay | free |
| Scrolling, selection, touch gestures | hand-tuned; the UI is built around hover and right-click | free |
| Notifications, share sheet, pickers, permissions | JNI glue | free |
| Feature parity with desktop | by construction | permanent second implementation |

**Recommendation: start with egui, inside a thin Gradle/Kotlin shell using `GameActivity`, and
decide on the text-input spike before investing further.** The reuse is very large and the
single-pane layout exists. `GameActivity` is what offers `GameTextInput` and `accesskit`, and a
Gradle project is needed anyway for the service, permissions and file pickers. winit does not
surface `GameTextInput` today, so that is the fork work to size first.

If Vietnamese typing cannot be made good in a reasonable spike, switch to Compose. Keep that door
open by making the extracted backend depend on neither `egui` nor `zalor-ui`.

## 6. Work items

Sizes are relative: **S** one file or module, **M** one subsystem, **L** several subsystems or a
new platform layer. None is estimated in days.

| # | Item | Size | Needed for |
|---|---|---|---|
| 1 | Install NDK/SDK/JDK; build with `cargo-ndk` + Gradle; link `ring`, `openh264`, `libc++` | S | M1 |
| 2 | `apps/zalor-android`: `cdylib`, `android_main`, Gradle shell; Android-only deps behind `cfg`, as `zalor-web` does for wasm | M | M1 |
| 3 | Text-input spike: Telex and VNI with Gboard and Laban Key | M (L if winit needs `GameTextInput` support) | M1 |
| 4 | Insets and keyboard height, back button, density, lifecycle (surface lost on pause) | M | M1 |
| 5 | Extract `real/` into a `zalor-backend` library with a platform trait for paths, files, notifications | L | M2 |
| 6 | App-private data, cache and temp paths; session in the sandbox or Android Keystore | M | M2 |
| 7 | Settle login and session takeover (§4, 5 and 6) | M | M2 |
| 8 | Touch: long-press for every right-click menu, no hover-only controls, hit sizes | L | M2 |
| 9 | Foreground service and notifications (channels, reply, badges) | L | M3 |
| 10 | Pickers and saving (Storage Access Framework), share sheet, open-with via `FileProvider`, clipboard | M | M3 |
| 11 | Voice messages and call audio: permissions, audio focus, routing, echo | M | M3 |
| 12 | Camera (CameraX) and screen share (MediaProjection); consider MediaCodec for H.264 | L | M4 |
| 13 | Gate off desktop-only settings (tray, autostart, MPRIS, shortcuts, window options) | M | M3 |
| 14 | CI job: Android check and build; APK signing and distribution | S | M1 (check), M3 |

Distribution also needs a decision: an unofficial client that shows Zalo's name or art is likely
to be refused by the Play Store. The desktop app's extracted-icon path is a data-directory read,
so an Android build shows the built-in fallbacks unless that is solved.

## 7. Reproducing the check

```sh
rustup target add aarch64-linux-android
cargo check -p zalor-model --target aarch64-linux-android     # no NDK needed
```

For the crates that need a C compiler, and only for `cargo check`, this stand-in was used. Its
output cannot be linked, so give it its own target directory.

```sh
cat > /tmp/stub-cc <<'EOF'
#!/bin/sh
o=
while [ $# -gt 0 ]; do
  case "$1" in -o) o=$2; shift ;; -Fo*) o=${1#-Fo} ;; -E) echo clang ;; esac
  shift
done
[ -n "$o" ] && : > "$o"
exit 0
EOF
chmod +x /tmp/stub-cc
CC_aarch64_linux_android=/tmp/stub-cc CXX_aarch64_linux_android=/tmp/stub-cc \
AR_aarch64_linux_android=ar RUSTC_WRAPPER= CARGO_TARGET_DIR=target/android-stub \
  cargo check -p zalor --features zalor-ui/android-native-activity --target aarch64-linux-android
```

## 8. First milestone (M1)

**An APK that installs on an arm64 phone and runs zalor with the fake backend (no Zalo traffic):
the chat list and a conversation in the single-pane layout, scrolling by touch, back button
working, composer visible above the keyboard, and a written verdict on Vietnamese typing.**

Items 1 to 4 and the check half of 14. It needs no account and no backend refactor, and it
answers the question that decides the app shape. It does require the SDK/NDK licence acceptance.

## 9. Building the APK

`apps/zalor-android` is a `cdylib` with `android_main` that runs `zalor-ui` inside
`android.app.NativeActivity` (no Java or Kotlin) on the live backend, the `zalor-backend` crate
the desktop app also runs. NativeActivity was chosen over GameActivity (§5) because it needs no
code of its own and winit reads no `GameTextInput` yet. The §1 to §4 text describes the tree
before this.

Needs a JDK 17 or newer, Gradle 9.x, the Android SDK with `platforms;android-36`,
`build-tools;36.0.0` and `ndk;28.2.13676358`, `cargo install cargo-ndk`, and
`rustup target add aarch64-linux-android` (and `x86_64-linux-android` for that ABI).

```sh
ANDROID_HOME=~/android-sdk apps/zalor-android/build-apk.sh             # arm64-v8a
ANDROID_HOME=~/android-sdk apps/zalor-android/build-apk.sh x86_64
adb install -r apps/zalor-android/android/app/build/outputs/apk/debug/app-debug.apk
adb logcat -s zalor
DEMO=1 ANDROID_HOME=~/android-sdk apps/zalor-android/build-apk.sh  # fake backend, no account
```

The APK is signed with the local debug key, so an install over one built on another machine fails
until the old one is removed (which also removes the login). Its permissions are `INTERNET`,
`ACCESS_NETWORK_STATE`, the foreground service ones, `USE_BIOMETRIC` and `POST_NOTIFICATIONS` (asked once, after
signing in) and those for calls and recording (`android-media.md`).
`versionCode` is the commit time of `HEAD` in minutes since 1970, so a build of a newer commit
(a nightly, or the release after it) always installs over an older one. Building an older commit
gives a lower code, which Android refuses to install over a newer one.

### Release APKs

The release workflow (`.github/workflows/release.yml`, job `android`) builds one APK per ABI,
`zalor-<ver>-android-arm64-v8a.apk` and `...-x86_64.apk`, with `RELEASE=1`, signs them with
`apksigner` and attaches them to the draft release. Without the signing secrets it builds
debug-signed APKs, keeps them on the run as `debug-signed-android`, and publishes no APK. A failed
Android job does not hold back the desktop release.

The key is the app's identity: an update must be signed with the same one, or users have to
uninstall (and log in again). The maintainer makes it once and keeps a backup outside GitHub:

```sh
keytool -genkeypair -v -keystore zalor-release.keystore -storetype PKCS12 \
    -alias zalor -keyalg RSA -keysize 4096 -validity 10000
base64 -w0 zalor-release.keystore | gh secret set ANDROID_KEYSTORE_BASE64
gh secret set ANDROID_KEYSTORE_PASSWORD        # prompts for the value
gh secret set ANDROID_KEY_PASSWORD             # PKCS12: the same as the keystore password
gh secret set ANDROID_KEY_ALIAS --body zalor
```

Handled in `crates/zalor-ui/src/platform/android.rs`: the status bar, navigation bar and keyboard insets
(read from the content rect, polled because winit does not report changes), the Back key, and a
0.5 s long-press as right-click (egui's long touch).

### Size

Nearly all of the APK is `libzalor_android.so`; fonts, emoji and strings are compressed inside
it, and `res/` is about 100 kB. Measured for arm64 (stripped; "in the APK" is deflated):

| | library | in the APK |
|---|---|---|
| thin LTO, 16 codegen units | 53.2 MB | 23.7 MB |
| fat LTO, 1 codegen unit, packed relocations, identical code folded | 42.0 MB | 21.8 MB |

`build.rs` of the app always packs the relocations and folds identical code;
`build-apk.sh` turns on fat LTO for `RELEASE=1` only, as it makes the build three times as long.

### Text input

winit still reports no IME events (§4 item 4), so the activity is now `ZalorActivity`, a
`NativeActivity` subclass with one invisible view (`ImeView`) that the keyboard types into. No
winit or egui change, no GameActivity, no androidx.

The keyboard stays down at launch: `ZalorActivity.onCreate` sets `stateHidden|adjustResize` on the
window after `super.onCreate`, because `NativeActivity` sets a mode with no state there and so
replaces the manifest's `windowSoftInputMode`.

- `ImeView` holds a real `Editable` copy of the focused field, so composing (Telex, VNI),
  autocorrect and swipe typing have what they need. After each change it sends the whole text and
  selection over JNI.
- `crates/zalor-ui/src/platform/ime_bridge.rs` applies the difference to the `TextEdit`, and pushes the
  app's own changes (text sent, suggestion accepted, cursor tapped) back to the keyboard. It is
  tested on the desktop against a real `TextEdit` (`platform/ime_bridge_tests.rs`).
- The composing underline is not drawn in the field; the text itself appears as it is typed.
- A field says what it takes with `keyboard::set` (`crates/zalor-ui/src/platform/keyboard.rs`), which
  picks the keyboard (search, phone, number, date, time, code); passwords are never learned. In
  the message composer the soft keyboard's Return starts a new line and only the send button
  sends; elsewhere it is the Enter key. A hardware keyboard's Enter reaches egui through winit,
  so it still sends, unless the soft keyboard takes the key and types it itself.

### Files, sharing and clipboard

The screens ask `zalor_ui::platform::Platform` (set by `apps/zalor-android/src/platform.rs`,
done by `FileActions.java`). No storage permission is used.

- Attach: the system photo picker (Android 13; the document picker before), and the document
  picker for files. Picks and shares are copied into `cacheDir/shared/in` (1 GiB a file, 2 GiB and
  50 files a time; a batch over the total is refused whole), which is emptied when the app starts. A copy also goes when its upload ends or the
  share picker is cancelled.
- "Save to Downloads" and "Save to gallery" add to MediaStore (`Download/zalor`,
  `Pictures/zalor`, `Movies/zalor`; Android 10, a save dialog before); "Save as" asks where.
- Open and share go through an `androidx.core` `FileProvider` that exposes only
  `cacheDir/shared/out` (copies, deleted after a day). Signing out empties `cacheDir/shared`.
- Other apps can share text and files to zalor, which asks which chats get them. Only `content:`
  URIs of other apps are read. What is shared while nobody is signed in waits five minutes, and
  signing out drops it.
- Settings, Data & storage, runs the desktop's jobs (`zalor-backend`, `storage.rs`): usage,
  clearing the cache and downloads, and removing other accounts' data.
- Copy goes to the system clipboard, marked sensitive. Paste (the keyboard's button or a hardware
  Ctrl+V) takes text, and pictures and files: one still picture becomes a chip in the composer,
  anything else is asked about before it is sent. A picture zalor itself copied is read from its
  own file, until the app's process ends.
- Pictures, GIFs and stickers from the keyboard go the same way (`platform/inserted.rs`). A GIF
  up to 3 MB goes as a GIF, an animated WebP is made into one (up to 640 px and 150 frames), and
  other moving or oversized pictures go unchanged as files. What waits longer than ten seconds for
  its chat is dropped.
- Something dragged over a row of the chat list lights it up, and dropping there ticks that chat
  in the "Send to..." dialog; elsewhere it is the chat in view. The user still presses Send.
  Selected messages can be dragged out or shared together (only attachments already downloaded).
  Nothing is offered where sharing is blocked.
- A message's menu and the picture viewer say "Share" where the desktop says "Show in folder", and
  a text message's menu has "Share" too.
- "Add to calendar", on a reminder and on a message that names a time to come, opens the calendar
  app's new event filled in (`ACTION_INSERT`, no permission).
- "Read aloud" uses the phone's text-to-speech (`Speaker.java`), only when asked. It stops at the
  app lock, when zalor leaves the screen, when a hidden chat it reads from is left and at a change
  of account.
- Contacts, the find page: "Scan QR code" reads a code with the back camera (permission at first
  use, a light button where there is one). Nothing is opened by itself.
- `OnReceiveContent` (API 31) is not registered: the keyboard, the clipboard and drops have one
  path of our own, and `ImeView` is not an editor the system inserts into otherwise.

What the app does for the phone:

- **Files.** `android_main` points `HOME`, the XDG directories and `TMPDIR` into the app's
  private directory. Backups and device transfer are off.
- **Secrets.** The `keyring` crate is left out on Android, where its only store forgets
  everything. Instead `zalo_client::seal` seals them with an AES-256-GCM key that stays in the
  Android Keystore (`Vault.java`; no user authentication, so a locked phone can still read them):
  the session secrets and the E2EE store's key in `sealed/` (the places the desktop keyring
  holds), and `trust.json` and `sync2.json` in place. Chats and drafts are not sealed. Plain files
  from earlier builds are sealed when first read, each replaced only by a copy that was opened
  again and compared. The E2EE stores of every account on the phone are sealed at start-up, not
  only that of the account signing in.
  - A lost or unusable key: the file is renamed to `*.unreadable` (the first and the latest are
    kept), and the app asks for a new sign-in. A lost E2EE key starts an empty key store beside
    the old one.
  - A Keystore that fails for the moment: what is sealed stays as it is, and the sign-in screen
    says to restart zalor or the phone, or to sign in again. A save meanwhile falls back to a
    plain file in the app's private directory (losing the login or the keys would be worse),
    sealed at the next start.
  - Neither deletes anything of an account: the chats come back on signing in to it again. Only
    signing out removes them.
- **Login.** "Save QR to gallery" under the login code writes it to `Pictures/zalor`
  (Android 10 or later), to be picked from the photos in the official app's scanner. Whether
  that app accepts a login code from a picture is not known. The code expires; the pictures stay
  until you delete them.
- **TLS.** reqwest and the websocket use the bundled `webpki-roots`, not the system store.
- **Logs.** `adb logcat -s zalor`: info and above, the payload-logging libraries capped, panic
  messages scrubbed by `zalo-redact`.

Not tried on a device or emulator: none of the above has run. Also open:

- Logging in may end the account's desktop or web session (§4 item 6).
- Calls, the camera and voice recording are described in `android-media.md`; screen sharing is
  not built.
- No folder picker ("Send folder" does nothing).
- Only the settings notifications need (and theme and language) are saved between runs.
- The `android check` CI job only type-checks `zalor-android`: it does not link it or build the APK.

### Font size, dark mode and language

The manifest keeps the activity when the phone's settings change, so `ZalorActivity` reports
them at start and in `onConfigurationChanged`, and `zalor_ui::platform::system_config` follows
them while the app runs:

- **Font size.** `fontScale` from 0.9 to 1.3 multiplies the zoom, on top of the user's own.
  Above 1 it stops where the window would have less than 320 x 568 points (either way up), so a
  360 dp phone goes to 1.125 and a 320 dp one stays at 1. egui has no text-only scale, so
  buttons and spacing grow with the text.
- **Dark mode**, when the theme setting is "System".
- **Language**, when the language setting is "System": the first of the phone's languages that
  the app has, else English. Notification channels and buttons are renamed too.

### Background delivery and notifications

zalor cannot receive Zalo's push messages, so messages arrive only while the process holds its
own websocket. `DeliveryService` is a foreground service that does nothing but keep the process
there, with a low-importance ongoing notification. It runs while signed in and can be turned off
(Settings, Notifications, "Keep receiving messages in the background").

Service type, at target SDK 36:

- `dataSync` is limited to 6 hours in 24 in the background, then `onTimeout`
  ([timeouts](https://developer.android.com/develop/background-work/services/fgs/timeout)).
- `remoteMessaging` is documented as transferring text messages from one device to another for
  continuity when the user switches devices, which is not what a chat client does.
- `specialUse` covers valid cases no other type does, with no time limit; it needs a
  `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` explanation that Google Play reviews
  ([types](https://developer.android.com/develop/background-work/services/fgs/service-types)).

zalor uses `specialUse`. The service is started only from the foreground (Android 12 refuses
background starts), takes no wake lock. Back on the chat list
moves the app to the background instead of quitting.

#### The process and the activity

The client, the model, the model thread and the notifier are made once in a process and belong to
no activity (`apps/zalor-android/src/runtime.rs`, so there is one realtime connection).
`android_main` runs once for each activity: it attaches a window, and returns when the activity is
destroyed. What happens then (`src/lifecycle.rs`, tested on the build machine):

| The activity goes because | The process |
|---|---|
| Android destroys it to make another later (memory, "Don't keep activities") | goes on |
| It is swiped away, signed in, with background delivery on (the default) | goes on |
| It is swiped away during a call | goes on until the call ends, if it would not otherwise |
| It is swiped away, signed out or with delivery off | ends |
| zalor quits | ends |
| "Disconnect" on the ongoing notification | ends; nothing connects again until zalor is opened |
| Signed out while there is no activity | ends |
| The session is revoked or the connection taken over, with no activity | ends |

Where zalor stayed for something (a call, a chat window, and after one a bubble, a chat head or
playback) and that ends later, it looks again after 10 seconds and ends only if nothing holds it
still. A voice message paused with its media controls up counts as playback for 5 minutes. The
rows above that are the user's own acts are immediate.

In the last case, or with zalor merely out of sight, one notification (`StoppedNotice.java`) says
that zalor has disconnected: Zalo is open elsewhere, or a new sign-in is needed. It names no
account or chat, stays after the process ends, and goes when zalor is opened. Nothing reconnects
by itself after a takeover.

Quitting, "Disconnect" included, hangs up a running call first and waits, for a bounded time, for
the signal to leave. The delivery service is asked for as soon as the last run's account is known,
so that an early swipe finds it.

A new activity finds the model as it is. A passcode locks again. A running call's audio goes on;
its camera is shut until there is an activity. A voice message that played without an activity
goes on until another one is started. Swiping zalor away ends a playing voice message.

It can also start with no activity ("Starting with no window" below). winit needs a patch for all this ("egui and winit" in
[architecture.md](architecture.md)).

To confirm on a phone (none of this has run on one). `adb shell pidof io.github.tnowad.zalor`
tells whether the process is there, and `adb logcat -s zalor` says "zalor Android starting" once
for each process.

1. Signed in, swipe zalor away: the ongoing notification stays and a new message notifies; opening
   again shows the chat list at once, in the same process.
2. "Don't keep activities" on: leave and return 20 times; then swipe away and reopen quickly 20
   times. No crash, no "not responding", no black window, one process.
3. With a passcode, swipe away: a new message's notification has no words; opening asks for it.
4. "Disconnect", once swiped away and once with zalor in front: the window and notification go,
   there is no process, no message notifies for some minutes; opening connects again.
5. Delivery off, swipe away: no process.
6. A video call, "Don't keep activities" on, Home and back: sound goes on both ways throughout,
   the picture returns. Then swipe away during a call: it goes on, and hanging up works.
7. A playing voice message, "Don't keep activities" on, Home: it goes on and its buttons work.
   Back in zalor, another voice message stops the first. Swiping away stops it.
8. After a swipe, tap a message's notification, and a zalo.me link: each opens in zalor.
9. After reopening: attach a file, share one into zalor, save the QR code, lock-screen setting.
10. Swipe away, then sign this device out from another one: the notification and process go.
11. After ten swipes and reopens, `adb shell dumpsys meminfo io.github.tnowad.zalor` lists one
    activity.
12. A scheduled backup runs while zalor is swiped away.
13. "Disconnect" during a call: the other side sees the call end at once.
14. Open and swipe away within a second or two, signed in: the notification is there and stays.
15. Swipe away, then open Zalo Web with the same account: one "zalor has disconnected"
    notification, which stays; nothing reconnects until it is tapped. The same with zalor only in
    the background. Sign this device out instead: it asks to sign in again. Signing out in zalor
    and "Disconnect" post nothing.

### Starting with no window

`DeliveryService` is sticky. When Android starts it again after ending the process, or the phone
boots with "Start after restart" on (off by default), or a notification button is pressed with no process,
the same runtime starts with a `HeadlessHost` context in place of an activity. No `ndk-context`
is initialised and nothing uses cpal until a window exists. The first activity attaches to it.

Whether it may start is in `apps/zalor-android/src/gate.rs`, read from a small file before
anything connects. It refuses after "Disconnect" or Quit, after a takeover or an ended session
(until zalor is opened), with background delivery off, before the first unlock, without a
readable session, and after 3 such starts in 10 minutes. An app lock counts as locked.

Reply, "Mark as read", "Like" and "Mute 1 hour" with no process go through
`HeadlessStart.perform`: the action runs once zalor is connected, within 30 seconds, or the
notification says it was not done. A Quick Settings tile's tap opens zalor, which needs no such
path, and the tiles and widgets draw from what was last written. If Android refuses a restarted
service the foreground, one notification says that zalor is not receiving messages, at most once
a day. Bridges that
follow the model are installed in `runtime.rs` (`install_bridges`), or for `zalor-ui`'s own in
`platform/android_bridges.rs`; never from `launch_android`.

Chat views outside the window work without one too. `runtime.rs` hands them the client
(`host::set_client`) and the stored settings and zoom, `HeadlessStart` reports the font size and
dark mode, chat heads are attached with the notifications, and `HeadlessHost` answers for chat
windows Android brought back. With delivery on such a process stays; with delivery off it ends
as a swiped-away app does, once two looks 10 s apart find no chat window or call. The list of
hidden chats rules as in the window: nothing is named before it is known. A voice message played
in a bubble, head or chat window has no media controls, with a main window or without: it pauses
when that view leaves the screen.

To confirm on a phone:

1. Signed in, swiped away: `adb shell am kill io.github.tnowad.zalor`. The notification returns
   and a message sent to the account notifies.
2. The same with an app lock: the notification of the message shows no words.
3. A call after step 1 rings; Accept opens zalor and the call connects.
4. Open zalor after step 1: the chats are there, one connection (no "Zalo is open elsewhere"),
   and the composer, photos and voice messages work.
5. Press "Disconnect", reboot (setting on): nothing starts. Open zalor, then reboot: it starts
   once the phone is unlocked, not before.
6. Setting off (the default), reboot: nothing starts.
7. After a takeover or signing the device out remotely, reboot: nothing connects.
8. Quit zalor, then reboot: nothing starts.
9. On Android 12, 14 and 15, steps 1 and 5 show no crash in `adb logcat`.
10. After `am kill`, before the notification returns or with the setting off and a reboot: on an
    old message notification, Reply. The message arrives once, or the notification says it was
    not sent. The same for "Mark as read" and "Mute 1 hour"; "Like" may say it was not done if
    the message is not loaded again in time.
11. The same with an app lock, and for a chat hidden since: nothing is sent, and it says so.
12. After "Disconnect", a button of an old notification says it was not done and nothing starts.
13. After a headless start, open zalor: reading a chat clears its notification, a new message of
    the open chat does not notify, and the permission questions still come. Signed out with
    "Start after restart" on, reboot and open zalor: no ongoing notification on the sign-in page.
14. Chat heads on, after `am kill` and the notification back: a new one-to-one message (with
    "heads for direct messages" on) shows a head with the right name; a tap opens the chat over
    the other app, in dark mode if the phone is, and a reply arrives once. No "Zalo is open
    elsewhere".
15. With a bubble open, then with a chat window open (large screen), `am kill`, then tap it:
    that chat opens, in the view or in zalor, once, and one connection.
16. After a headless start, a hidden chat: no head, bubble, window title or notification names
    it. With an app lock: no head, and a chat window only asks for the app.
17. Setting "Start after restart" off, after `am kill` open a chat window from recents: it opens
    its chat or zalor, and closing it ends nothing that should stay.

`Notify.java` posts what `apps/zalor-android/src/notify/` decides (calls: `CallNotify.java`). The rules are
`zalor_ui::notify_rules`, the desktop's too (mutes, mentions, do-not-disturb, previews, hidden
chats, app lock). A change of default network or leaving Doze asks the connection to reconnect
(`Command::NetworkChanged`). Incoming calls ring with a notification and a call screen over the lock screen;
a running call has its own foreground service (`android-media.md`, "The call surfaces").

To confirm on a device: delivery over hours with the screen off (Doze can delay it, and some
vendors kill foreground services anyway), battery use in the background (including that the
suspended UI does not spin), reconnecting on a Wi-Fi to mobile switch, inline reply on the lock
screen, the permission prompt, and Back leaving the app running.

### Screen reader, mouse, edges and Back

- **TalkBack** (`InputLayer.java`, `A11yTree.java`; `zalor_ui`'s `a11y_bridge`). NativeActivity
  hands the window's input queue to native code, and winit there takes every motion event, hover
  included, and knows touches only. So while a screen reader or a mouse is there, an unseen
  window of the app's own lies over the activity. It offers egui's accessibility tree as virtual
  views and turns what is asked of them into egui input. Behind a modal nothing is offered,
  password fields are bullets, and on Android 14 only declared accessibility tools may read it
  (`setAccessibilityDataSensitive`). With neither reader nor mouse there is no such window.
  Android's AccessKit adapter was not used: eframe allows it with `game-activity` only, and it
  would not solve the hover events.
- **Mouse** (`pointer.rs`): the same window forwards hover, the three buttons and the wheel.
- **Edge to edge** (`SystemUi.java`): from Android 11, with the bars', cut-outs' and keyboard's
  insets passed to egui. Before 11 the content rect is read four times a second, as before.
- **Back**: from Android 13 an `OnBackInvokedCallback` is always registered, so every Back,
  the leaving one too, is zalor's: the system would finish an activity started by a share, a
  link or a notification, and the process with it. So there is no predictive preview.
- **Also**: per-app language (`res/xml/locales.xml`), a themed icon, "Send with zalor" for text
  selected elsewhere, message text up to Android's 200 % font size (the rest of the UI zooms as
  far as the window has room, at most 130 %), and pictures given back on `onTrimMemory`.

- **Voice messages in the background** (`VoiceControls.java`, `PlaybackService.java`,
  `voice_controls.rs`): a `mediaPlayback` service of its own, started with the message while the
  app is in front, with a media session that names no chat. Audio focus pauses rather than
  ducks, and it goes on after a passing loss. Next and speed (1x, 1.5x, 2x, same pitch) are in
  the controls; in turn follows the setting. `Earpiece.java` plays it in the earpiece when held
  to the ear with the app open.

`apps/zalor-android/jvm-tests/run.sh` tests the Java that needs no Android (a JDK is enough).
The first run on a phone: [android/device-checks.md](android/device-checks.md).

### App lock, home screen and large screens

- **Biometric unlock** (`Guard.java`, `guard.rs`). A strong biometric only, bound to a Keystore
  key with `setUserAuthenticationRequired` and `setInvalidatedByBiometricEnrollment`: the unlock
  counts when the prompt's cipher opens what was sealed at enrolment. A newly enrolled finger or
  face turns it off. The passcode always works. Android 9 and later; Android 9 only with
  fingerprints. Weak face unlock is not offered.
- **Privacy.** While the account has a passcode, `FLAG_SECURE` (a setting, on by default), no
  names on the widget or in the launcher, no bubbles, and message notifications are
  `VISIBILITY_SECRET`. A hidden chat is never in the widget or the shortcuts, and hiding one takes
  away its notification, bubble and shortcuts; a pinned shortcut, which an app cannot remove,
  loses the name and picture. Signing out or switching accounts does the same for every chat.
- **Notifications** (`Notify.java`, `CallNotify.java`). Channels: messages, groups, mentions,
  other, reactions, reminders, silent, calls, background, backup, file transfers, and one for a
  conversation once "Sound and priority" (chat info) was opened for it. Those carry the chat's
  name, so they are deleted when the chat is hidden, at sign-out, on a change of account and with
  an app lock. Buttons: Reply, "Mark as read", and "Like" (one-to-one) or "Mute 1 hour" (groups);
  a watch gets all four. They ask for the unlock from Android 12. Android Auto is offered reply and "mark as read" unless "Show messages in the car"
  is off or the account has a passcode (a sideloaded app also needs Auto's "Unknown sources"; no
  reply without unlocking). Files on the way while zalor is in the background show one progress
  notification with Cancel, naming no file or chat; a backup or restore shows there too, without a
  size or Cancel. A notification shows as words at once
  and takes its pictures when they have arrived (the fetch and the hosts of the screens, twelve
  at a time, a minute at most, without a second sound): a photo message's thumbnail, through a
  copy under `cache/shared/out/notify` that goes with the notification and at sign-out, the
  chat's picture and each sender's, with initials or a group's composite meanwhile or where
  there is none (`zalor_ui::notify_faces`, `Faces.java`). The conversation's shortcut and bubble
  use the chat's. No thumbnail of a photo that disappears or of a chat with sharing blocked; no
  picture at all of a hidden chat, without message previews or with an app lock. A message that is recalled, deleted or disappears leaves the notification,
  its earlier lines and the bubble; an emptied notification is cancelled. One whose every line
  disappears also carries that time as its system timeout. Android's own notification history
  (Settings) is the system's, and apps cannot edit it. Android 11 conversation shortcuts and bubbles.
- **Bubbles** (`BubbleActivity`, `ZalorSurfaceView`, `zalor_ui::host`): the chat itself, drawn by
  the app's screens on a surface of its own, of the account the notification was for; not with an
  app lock set, nor for a hidden chat. Messages, stickers, pictures, voice messages (playing and
  recording), videos, files, polls and the rest of the composer work in it; picks made there are
  saved. What only the main window draws (calls, a new group, reporting or deleting a chat,
  another chat) opens the app there; a call asks first. A collapsed bubble holds no video player and no
  emoji sheet: a video goes on from its place, paused, and the sheet is loaded again. A bubble's
  video does not go into picture-in-picture, and "Send contact" there offers Zalo friends only.
  A known gap: a bubble takes no pictures or
  files from the keyboard, the clipboard or a drag. The keyboard is not offered picture input,
  nothing accepts a drag, and pasting a picture says to do it in the app. Where the chat cannot be drawn, or with "simple bubbles"
  chosen, a small native view shows the newest lines.
- **Chat windows** (`ChatWindowActivity`, `chat_windows.rs`), on screens 600 dp wide at the
  smallest: "Open in new window" in a chat's menu, or Ctrl+Shift+O, opens the chat beside the app
  in a window that can be resized; several chats can be side by side. A chat with a window has its
  message box there only: opening it in the app brings the window forward. A window is given the account
  and chat ids only. Up to four
  chats have windows at once. Closing the app's own window leaves them, and the process, until the
  last one closes (a passcode locks them then, as with no window at all), and also while a bubble
  is open, there are chat heads or something plays. A chat handed to the app,
  for a call or a sync, stays in it until it is left there. It works with an app lock set and closes when the app locks, on sign-out, an
  account switch or when its chat is hidden; screen protection is the app's, and with a passcode
  set the window is not named in recent apps. Hidden chats are not offered.
  A window that cannot draw its chat starts the app on it, unless a passcode is set or the chat
  is hidden or another account's. The windows are counted from their tasks; one Android keeps
  without an activity is looked for every 15 seconds, so that swiping it away lets zalor end.
  A window that does not appear within 5 seconds gives its place back.
- **Home screen** (`HomeSurfaces.java`, `zalor_ui::home_view`): a chat-list widget
  (`ChatsWidget.java`), a single-chat widget with its picker (`ChatWidget.java`,
  `ChatWidgetConfigure.java`), four recent chats as dynamic shortcuts and direct share targets,
  pinned chat shortcuts (`Shortcuts.java`), and two Quick Settings tiles (`MuteTile.java`,
  `StatusTile.java`). All draw what the app last wrote, so they work without the process and can
  lag; a widget says when it was written and, after half an hour, that it is old. Message text in
  widgets is opt-in, and never of a chat whose messages disappear. The mute tile holds message notifications, not calls or reminders,
  and works without the process. Nothing here starts zalor without its screen.
- **Contacts** (`PhoneContacts.java`, `zalor_ui::shell::phone`): no permission, and nothing is
  written to or read from the phone's contacts except on the system's own screens. A profile has
  "Add to phone contacts" (the system's editor, filled in) and, for a person's chat without a
  passcode, a pinned "call" shortcut (`zalor://call/<chat>`), which asks before it rings. The
  shortcut loses the name under a passcode, for a hidden chat, on sign-out and when another
  account takes over; Android may refuse that from the background, so it is asked again until
  done. "Send
  contact" can take one contact from the system's picker and type it into the message box.
- **File picker** (`ZalorDocuments.java`, `shell/phone/documents.rs`). Off until turned on in
  Settings > Privacy. Downloaded files by date, read only, behind `MANAGE_DOCUMENTS`. Nothing is
  listed under a passcode or signed out; files of hidden chats, chats that block sharing and
  disappearing messages are left out. Turning it off, setting a passcode or signing out revokes
  what was granted. An ended session or a takeover unlists it until signed in again. The list is
  written while the app is drawn (every minute, and on leaving it), and also without a window
  after a recall, a deletion or a cleared chat. It is offered for 24 hours after it was last
  written or, while connected, confirmed: a process that died learns of no removal.
- **Links.** `zalo:` and `zalo.me` links. Android 12 and later give `https` links to an app only
  if the user allows it (Settings, Apps, zalor, "Open by default"). A phone or username link
  asks before it sends it to Zalo, as on the desktop.
- **Hardware keyboard and drag and drop.** winit reports no modifiers on Android, so
  `ImeView.onKeyPreIme` does. Files or text dropped from another app open the send picker with the
  chat whose row they were dropped on chosen, or else the chat in view.
- **Mouse, trackpad and stylus** (`InputLayer.java`). winit drops mouse hover, the wheel and
  the other buttons, so while a mouse or trackpad (or a screen reader) is there they arrive at
  the layer window instead. It also shapes the pointer (hand over a link, bar over text, arrows
  at the column's edge). Through the layer a stylus hovers, its barrel button right-clicks and a
  palm Android cancelled clicks nothing. Without the layer the same comes through winit (patch
  Z2, `desktop_mode::Pen`): hover, a right click with the barrel button, a cancelled palm. A plain
  tip and the eraser act as a finger (zalor erases nothing).
- **Handwriting** (Android 14 and later). A stylus moved over the field being typed in starts the
  system's handwriting (`ImeView.handwrite`), where the keyboard in use has it (Gboard does).
  Focus the field first; not in password fields, and not while the input layer is there.
- **Desktop windows and multi-window.** The activity resizes freely down to 320 x 360 dp and a
  desktop window opens at 960 x 720 dp. It is not recreated for it (`configChanges`), and the
  layout follows the window's width. The caption bar is inside the system bar insets, its
  buttons follow the app's light or dark. The system's shortcut helper (Meta+/) lists the same
  keys as Ctrl+/ (`KeyboardHelp.java`, `desktop_mode.rs`). Enter sends from a hardware keyboard
  unless that setting is off.
- **Foldables** (`Fold.java`). A fold from top to bottom is where the two panes meet. Held half
  open with the fold across, or with a hinge there, a call keeps its pictures above the fold and
  its buttons below.

