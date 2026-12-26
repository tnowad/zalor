# Spikes S1 and S2: a second render surface on Android

Throwaway code on branch `spike/android-surface-host` (from `origin/main` at `8340fb9da`). Not for
merging. Question: can our own `SurfaceView`, drawn by a Rust thread with its own `egui::Context`
and `egui-wgpu` renderer over the same `SharedModel`, show the real conversation pane beside the
live main window, and take touch, keyboard and screen reader input?
(`docs/android/integration-design.md`, "1. Second render surface" and "Spikes".)

## Result so far

| Spike | Verdict | Pass criteria |
| --- | --- | --- |
| S1 | NEEDS PHONE | both scroll without visible stutter; under 150 MB extra memory; 50 create/destroy cycles without a crash |
| S2 | NEEDS PHONE | Vietnamese Telex in Gboard composes correctly in the surface; TalkBack reads and activates a message |

Checked on the build machine only: the APK builds for arm64 (release Rust, Java compiled by
Gradle), it has package `io.github.tnowad.zalor.spike.surface` and the label "zalor spike surface", and the
library exports all 11 native methods `SpikeHostView.java` declares. **Nothing was run on a device
or emulator.** Compiling says nothing about whether it draws, scrolls, types or reads.

Desktop checks: `cargo test -p zalor-ui --lib` (1738 passed, 8 ignored), `cargo test -p zalor-android`
(3 passed), `cargo test -p zalor-backend --test background_jobs` (passed),
`apps/zalor-android/jvm-tests/run.sh` (passed).

## Build and install (clean checkout)

Needs, on Linux or macOS (the script is bash):

- Rust 1.95 or newer (built here with 1.100.1), with `rustup target add aarch64-linux-android`
- `cargo install cargo-ndk --locked` (4.1.2 used)
- a JDK 17 or newer (21 used), `JAVA_HOME` set
- Gradle 9.x (9.9.4 used), on `PATH` or named by `GRADLE`
- Android SDK with `platforms;android-36`, `build-tools;36.0.0`, `ndk;28.2.13676358`:
  `sdkmanager "platforms;android-36" "build-tools;36.0.0" "ndk;28.2.13676358" "platform-tools"`
- `git` and network access: the egui and winit forks come from git (no patch step), the Android
  Gradle plugin 9.5.3 from Google's Maven repository

```sh
git fetch origin
git switch spike/android-surface-host
export ANDROID_HOME=$HOME/Android/Sdk      # wherever your SDK is
apps/zalor-android/build-apk.sh            # arm64-v8a
adb install -r apps/zalor-android/android/app/build/outputs/apk/debug/app-debug.apk
adb logcat -c && adb logcat -s zalor | tee spike-log.txt
```

This branch builds the **fake backend by default** (`default = ["demo"]` in
`apps/zalor-android/Cargo.toml`): no account, no Zalo traffic, `DEMO=1` not needed. It installs
as `io.github.tnowad.zalor.spike.surface`, beside your zalor and beside the runtime spike.

## Steps on the phone

Do not set an app passcode in this test app: the surface ignores it (see below).

Turn on "Show taps" if you want to record a video. For each step, "copy" in the lower window puts
the readout on the clipboard.

1. Open "zalor spike surface". Allow notifications. Wait for the demo chat list.
   Expected: the normal app, plus two small buttons near the top: "surface" and "bubble".
2. Open a chat with some history in the main window, go back to the list, then tap "surface".
   Expected: a window over the lower 55 % with a button row, a readout (refresh, main, host,
   memory) and a conversation drawn by the surface. The app stays visible above.
   Send back: a screenshot. If it is black or missing, the log.
3. Tap "reset". Fling the surface's history up and down for 10 s, then the main window above for
   10 s, then both at once with two fingers.
   Expected: both follow the finger at display rate. `late a/b` stays under about 5 % of `b`, and
   `gap p95` under about 1.5 times the refresh period.
   Send back: the copied readout, and whether you saw stutter (which window, when).
4. Read the memory line. Expected: "extra" under 150 MB. Send back: the line, the phone model and
   Android version.
5. Tap "50 cycles" and wait (about a minute). Expected: "cycles: 50/50 done", no crash, and PSS
   not climbing steadily across the cycles.
   Send back: the final readout, and `grep 'spike: cycles' spike-log.txt`.
6. Telex (S2). Gboard with the Vietnamese Telex layout. Tap the surface's message field and type
   `tieengs Vieetj raats hay, dduwowcj`, then move the cursor into a word and fix a tone.
   Expected: "tiếng Việt rất hay, được", composing as you type, no doubled or lost letters. Send it.
   Also: does the keyboard cover the field? Does the window move or resize sensibly?
   Send back: a screenshot before sending, and what went wrong if anything.
7. TalkBack (S2). Turn TalkBack on, open the surface, swipe through it.
   Expected: messages are read out with sender and text; double tap on a message or a button
   activates it (a picture opens the viewer); double tap on the field brings the keyboard.
   Send back: what it read, what it skipped, whether focus frames sit on the right places.
8. Bubble (Android 11 or newer). Tap "bubble". If none appears, allow bubbles for the app in
   Settings, Apps, Notifications. Repeat steps 3 (surface only), 6 and 7 in the bubble, then
   collapse and expand it three times.
   Expected: the same conversation in a bubble; after expanding it draws again (a new surface, so
   the scroll position starts over).
9. In the surface, tap "next chat" a few times, open the same chat in the main window as is in the
   surface, type in both.
   Send back: `grep 'spike/shared' spike-log.txt` and anything odd (unread badges, notifications
   for the chat you are looking at, a draft that jumps).

Finally send `spike-log.txt`, or at least `grep -i 'spike\|panic\|FATAL' spike-log.txt`.

## What was tried

- `crates/zalor-ui/src/host/`: the render thread (`render.rs`), JNI and registry (`mod.rs`), frame
  figures (`meter.rs`). The pane is `UiApp::host_frame` (`app/popout.rs`), the same body a desktop
  chat window draws.
- `SpikeHostView.java` (surface, touch, keyboard, screen reader), `SpikeHostActivity.java` (the
  lower-half window and readout), `SpikeBubbleActivity.java`, `Spike.java` (buttons, bubble).
- The keyboard reuses `ImeView` and `ime_bridge`; the screen reader reuses `InputLayer` (embedded
  in the view instead of a window of its own), `A11yTree` and `a11y_bridge`. Each needed only a
  replaceable sink in place of its static natives.

## Where one-window assumptions break

Read in the code; the log lines `spike/shared:` show the first three on the device.

| Problem | Where (`crates/zalor-ui/src/`) | Effect | What the design needs |
| --- | --- | --- | --- |
| Every main window pass sets the watched chat to none | `app/popout.rs:261` | the surface's chat stops being "read": no read receipt, it notifies while on screen. The spike sets it again each surface frame, so the two fight | a set of watched chats, one entry per surface |
| Every main window pass replaces `shown_apart` | `app/popout.rs:268` | the surfaced chat's history may be trimmed | the same set |
| Sign-out, lock and account change clear `watched` | `app/mod.rs:971`, `app/actions.rs:41`, `app/actions.rs:91` | fine for those, but they assume it is theirs | clear per owner |
| Making a second `UiApp` clears the process-wide lock flag: `with_surface` builds `AppLock::new(&empty)`, which publishes `false` | `app/mod.rs` `with_surface` (the `lock:` field), `account/app_lock_ui.rs` `AppLock::new` and `publish` | **opening the surface while the app is locked would make `is_locked()` false** for notifications and the model's read state. `with_app_prefs` would publish `true` again over an unlocked main window | the host never constructs an `AppLock` that publishes |
| A second `UiApp` has default `AppPrefs` | `app/mod.rs`, `with_surface`; `host/render.rs` | **no app lock, no passcode, theme "System", no mutes** in the surface. The spike only skips hidden chats when choosing one, not while the hidden list is still unknown (`hidden_withheld`) | the host takes prefs and lock state from the runtime; never draw before it has them |
| Each `UiApp` runs account clean-up on process globals | `app/mod.rs:1204-1227` (`drop_shares`, `forget_handed_out`, `voice::forget`) | done twice, and by whichever draws first | only the main `UiApp`, or the runtime |
| Drawing a chat swaps `State::active` for the frame | `app/popout.rs:292`, `zalor-model/src/state/conversations.rs:255` | works under the lock; anything reading `active` must hold it | keep, or pass the chat explicitly |
| Same chat in both | `app/popout.rs:157` keeps desktop to one place; nothing does here | two composers, two drafts, two scroll positions | "one composer per chat" must be built (`pop_out` logic) |
| Waker woke only the root context | `app/wiring.rs` | the surface would not redraw on new messages. Spike added subscribers | as the design says |
| `FileActions`, pickers and permission prompts belong to `ZalorActivity` | `platform/mod.rs`, `apps/zalor-android/src/platform.rs` | attach, voice recording and save from a bubble go through the main activity, which may be gone | host-owned activity results |
| Keyboard, screen reader, insets, share and paste inboxes are process globals | `platform/android_ime.rs:49`, `android_a11y.rs:29`, `android_window.rs:14`, `mod.rs:256` | pasted pictures and shares go to whichever window draws first | per surface |

## How the spike differs from the design

- One thread, context, wgpu device and `UiApp` **per surface**, destroyed with it. The design has
  one host with a viewport per surface and a 60 s linger. So memory per surface here is an upper
  bound, and the 50 cycles rebuild the whole renderer, which is harsher.
- The "test activity" is a dialog window over the lower half (`FLAG_NOT_TOUCH_MODAL`), so the main
  activity is paused but visible. Whether it keeps drawing and scrolling smoothly while paused is
  one of the things step 3 answers.
- Surface frames log work and lock wait; the main window logs intervals only. Intervals over
  100 ms count as rest, not as slow frames.
- Not wired in the surface: Back closes the whole window, hardware keyboard shortcuts, mouse,
  pasting pictures from the keyboard, font and settings changes from the main window.

## Phase 3 handoff

Read in this code; unconfirmed on a phone. Start from `main`, not from this branch. Do the steps in
order. Step 0 is the first requirement: nothing of a chat may be drawn before the lock, the hidden
list, the mutes and the theme are known to the surface.

**Step 0: what a surface may show, before its first frame.**

- The runtime owns `AppPrefs` and the lock state and hands both to the host. Today the prefs live
  in the notifier's hub (`apps/zalor-android/src/notify.rs`, `app_prefs` / `app_prefs_changed`).
- The host never builds a publishing `AppLock`: split `UiApp::with_surface` so a secondary
  `UiApp` reads the lock and cannot write it.
- Before drawing, and on every frame: locked (`app_lock_ui::is_locked()`) draws nothing of the
  account and closes the surface; a chat that is hidden, or any chat while `hidden_withheld()`, is
  not drawn (the rule of `UiApp::may_pop_out`, without its Android exclusion); no prefs yet draws
  a blank surface.
- Apply theme, accent, zoom, mutes and the chat preferences (`push_chat_prefs`) before the first
  pass; follow later changes.
- Use of a surface counts as use for the idle lock (`idle_lock::listen` hears the main context
  only), or the app locks while the user types in a bubble.
- `FLAG_SECURE` on every surface's window, following the same setting.
- Files: `crates/zalor-ui/src/app/mod.rs`, `account/app_lock_ui.rs`, `account/idle_lock.rs`,
  `app/popout.rs`, new `host/core.rs`, `apps/zalor-android/src/notify.rs` (or the runtime's
  `runtime.rs`).
- Tests (desktop, so the host core must not be `cfg(android)`): first frame with a passcode draws no
  message text; building a secondary `UiApp` leaves `is_locked()` as it was, both ways; a hidden
  chat and a withheld list draw nothing; locking or hiding while shown blanks the next frame; theme
  and mutes of the first frame are the stored ones; input in a surface resets the idle timer.

**Step 1: attention per surface.** Replace `watched: Option<ConvId>` and the whole-list
`set_shown_apart` with one entry per surface (main popouts included): set, clear, and the model
takes the union. The main window's `show_popouts` then only writes its own entries. Files:
`zalor-model/src/state.rs`, `state/conversations.rs`, `state/trim.rs`,
`zalor-ui/src/app/model.rs`, `app/popout.rs`, `app/desktop.rs`, `app/actions.rs`. Tests: two
surfaces and a main pass, both chats stay watched and untrimmed; closing one keeps the other.

**Step 2: one place for account clean-up.** `follow_account` splits into per-window state (run by
every `UiApp`) and process-wide work (`drop_shares`, `forget_handed_out`, `voice::forget`,
`leaving::left`), run once by the runtime; a sign-out or account change closes every surface.
Files: `app/mod.rs`, `app/accounts.rs`, the runtime. Tests: sign-out with a surface open runs each
once and leaves no surface.

**Step 3: one composer per chat.** Reuse the popout hand-over (`Popouts::open`, `hand_back`):
opening a surfaced chat in the main window raises the surface; a recording stays where it started;
closing saves the draft. Files: `app/popout.rs`, `host/core.rs`.

**Step 4: the host itself.** One render thread, one `egui::Context`, `UiApp` and wgpu device; a
viewport and `wgpu::Surface` per Android surface; destroyed 60 s after the last closes. Surface
loss and resize, Back closing panels first, image viewer inside the surface. Files: `host/`,
`apps/zalor-android/src/surface/`, `ZalorSurfaceView.java`, `ImeView.java`, `InputLayer.java`,
`app/wiring.rs`.

**Step 5: file pickers and permission prompts without `ZalorActivity`.** `FileActions`,
`Permissions` and `MediaBridge` are bound to that activity. Give each surface a way to start a
picker or a prompt: from the bubble's own activity, or a small transparent activity for overlays;
results return to the surface that asked. Until then, hide attach, record and save in a surface
rather than let them fail silently. Files: `FileActions.java`, `Permissions.java`,
`apps/zalor-android/src/platform.rs`, `crates/zalor-ui/src/platform/mod.rs` (per-surface
`Platform` and paste inbox).

**Step 6: `BubbleActivity`** hosts the surface; it keeps the current text view as the fallback when
the host cannot start. Files: `BubbleActivity.java`, `Notify.java`.

**Keep:** the `Waker` subscriber list (`app/wiring.rs`); the `Sink` seams in `ImeView.java` and
`InputLayer.java` and the embedded mode; the surface creation from an `ANativeWindow` and the draw
function (`host/render.rs`); the touch translation; `SpikeHostView`'s event and accessibility
forwarding, as the start of `ZalorSurfaceView`.

**Throw away:** `meter.rs` and the frame hook in `platform/android.rs`; `Spike.java`,
`SpikeHostActivity.java`, `SpikeBubbleActivity.java` and their manifest entries; the thread, device
and `UiApp` per surface; `watch()` (step 1 replaces it); `pick()` and "next chat"; `set_host_model`
globals (the runtime owns the model); `default = ["demo"]`, the application id suffix, the label,
the `shortcuts.xml` ids, and the edits to the two guard tests and `docs/background.md`.

## If it fails

The design's fallback is D (native views in `BubbleActivity`). A failure in only one part (for
example scrolling smoothness, or the dialog window's keyboard resize) is worth a second look
before that; send the log.
