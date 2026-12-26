# Spikes S3 and S4: a runtime that outlives the activity

Throwaway proof code on `spike/android-runtime` (from `origin/main` at `8340fb9da`), for
`docs/android/integration-design.md`, "Spikes". Demo backend only; no Zalo server is contacted.

## A pass would not prove this

- **S4 does not test the network.** An alarm in the app stands in for the server's packet. A pass
  says the process and runtime live through the night and can still post a notification. It does
  **not** say that a real socket stays connected, that Zalo keeps the session, or that packets reach
  the phone in Doze.
- **S4 does not test restart after a kill.** If the phone kills the process, nothing brings it back
  until the user opens zalor (`DeliveryService` is `START_NOT_STICKY`). A pass only says that these
  two phones did not kill it that night.
- Neither spike tests reboot, calls, a live account or the app lock.

## Verdict

| Item | Result |
| --- | --- |
| S3: runtime survives activity destruction, a new activity attaches | **NEEDS PHONE**. Built for arm64, never run |
| S4: a demo message still notifies after 8 h with the screen off | **NEEDS PHONE**. Built for arm64, never run |
| Design inference: destroying the activity while the process lives blocks the Java main thread | **Confirmed by reading the code**, not by running it (steps below can) |

Why the inference holds:

1. `android-activity` 0.6.1, `src/native_activity/glue.rs:400-408`: `onDestroy` sends `Destroy` and
   waits on the Java main thread until `android_main` has returned.
2. winit fork, `src/platform_impl/android/mod.rs:289-292`: `Destroy` only logs a TODO, so the event
   loop goes on and `android_main` never returns.
3. winit fork, `src/event_loop.rs:118-119`: even if it returned, the next activity could not make
   an event loop.

## What was tried

- `apps/zalor-android/src/runtime.rs`: client, `SharedModel`, `ModelThread` and notifier are made
  once per process and kept in a static. `android_main` runs once per activity: it attaches, runs
  the UI, and returns (no `_exit`) when Android destroyed the activity. A quit still ends the
  process as before. `DeliveryService` holds the process, unchanged (`START_NOT_STICKY`: a killed
  process is not restarted).
- `ZalorActivity.onDestroy` tells Rust first, so the closing UI does not stop the client.
- The winit patch below.
- Journal and demo messages: `src/spike.rs`, `SpikeApp/SpikeLog/SpikeAlarm/SpikeLogActivity.java`,
  a connection counter in `zalor-fake`. The fake's chatter (a group message every 40 s) is off.
- Installs beside zalor as `io.github.tnowad.zalor.spike`, "zalor spike runtime", with a second
  icon "zalor spike log".

## The winit patch

`spike/winit-android-recreate.patch`: two files, 5 lines added, 4 removed. `MainEvent::Destroy`
leaves the event loop, and Android may build a second one. It is **already applied** to the copy of
the pinned fork (`3fd7ae64`) in `spike/vendor/winit` (library only, 3.5 MB), which `Cargo.toml`
points `[patch.crates-io] winit` at. There is no patch step when building. For real use the change
goes into the `storytold/winit` fork and the pin moves.

## Problems found (line numbers as on `origin/main`)

The winit patch alone is not enough. A surviving process also needed:

| Problem | Where | In the spike |
| --- | --- | --- |
| The UI's exit sends `Command::Shutdown`, which would stop the client | `crates/zalor-ui/src/app/mod.rs:1437` | fixed |
| `Waker` keeps the first egui context, so later windows are never woken | `crates/zalor-ui/src/app/wiring.rs:35` | fixed (Android only) |
| The platform's wake context is a `OnceLock` | `crates/zalor-ui/src/platform/mod.rs:292` | fixed |
| Once-per-process installs keep the first activity's `AndroidApp` | `apps/zalor-android/src/platform.rs:23`, `voice_controls.rs:14` and others using `java::with_object` | fixed (`runtime::current_app`) |
| `MediaBridge` holds the first activity, so permission questions and the settings page use a destroyed one | `apps/zalor-android/src/media/bridge.rs:16`, `MediaBridge.java` | **not fixed**; phase 1 |
| A notification tapped between two activities is sent into a dropped channel | `apps/zalor-android/src/notify.rs` `nativeOpen` | fixed; a tapped link (`nativeLink`) has the same gap, not fixed |
| **Bug on main today**: destroying any activity (a bubble too) unregisters `Notify`'s lifecycle callbacks, after which foreground/background is no longer seen | `Notify.java:783` | fixed here; worth fixing on main by itself |

Other things to know:

- A timer inside the process does not advance while the phone is suspended. The S4 run sends both
  kinds of message to show this. Anything zalor schedules in-process is affected.
- Unrelated to the spike, with rustc 1.100.1 `clippy -D warnings` fails on untouched code:
  `manual_is_multiple_of` (`crates/zalor-ui/src/search/typed.rs:235`) and, for the Android target,
  `missing_const_for_thread_local` (`crates/zalo-redact/src/lib.rs:124` and others).

## Checks run

- arm64 debug APK built with `build-apk.sh` (`DEMO=1`); JNI symbols present.
- `cargo ndk ... clippy -p zalor-android`, demo and live: no warning in `zalor-android`.
- `cargo clippy -p zalor-ui -p zalor-fake -p zalor-android --all-targets -- -D warnings
  -A clippy::manual_is_multiple_of`: clean.
- `cargo test -p zalor-android -p zalor-fake`; `-p zalor-ui --lib -- app::tests wiring platform::
  shell` (233 passed, 2 ignored); `-p zalor-backend --test background_jobs`: passed.
- No emulator and no device.

## Phase 1 handoff

Base it on `feat/android-integration`, which is splitting `notify.rs` into `notify/{mod,messages,
calls,home}.rs` and adding `CallNotify.java`. Do not merge or rebase this branch into it: redo the
kept changes by hand.

### Changes, in order

| # | Change | Files |
| --- | --- | --- |
| 1 | Fix on its own, can go to main now: register `Notify`'s lifecycle callbacks once and never unregister them when some activity is destroyed | `Notify.java` |
| 2 | winit fork change and pin (below) | `storytold/winit`; `Cargo.toml`, `Cargo.lock` |
| 3 | UI survives a second window: replaceable `Waker` and platform waker; `set_detaching` so the exit keeps the client. Host tests for both | `zalor-ui/src/app/wiring.rs`, `app/mod.rs`, `platform/mod.rs` |
| 4 | Runtime once per process; `android_main` attaches and returns on destroy; `onDestroy` tells Rust first. A small attach/detach state type with unit tests in place of the bare statics | new `runtime.rs`; `lib.rs`, `java.rs`, `platform.rs`, `gallery.rs` call path, `ZalorActivity.java`; `docs/android-build.md`, `docs/background.md`; the comment on `configuration_changes_do_not_recreate_the_activity` in `tests/manifest.rs` |
| 5 | Nothing keeps a destroyed activity (media bridge, alarms; below) | `media/bridge.rs`, `MediaBridge.java`, `alarms.rs`, `ReminderAlarms.java`, `ZalorActivity.java` |
| 6 | Taps between two activities are kept (below) | `notify/` |
| 7 | Run S3 again on the real build, with a live account for one night | - |
| 8 | The runtime can start without an activity; `DeliveryService` becomes `START_STICKY` (below) | `runtime.rs`, `lib.rs`, `live.rs`, the `install` functions, `DeliveryService.java`, `Notify.java`, `Services.java` |

Steps 1 to 7 are what S3 covers. Step 8 is not spiked at all and is the riskiest: ship it apart.

### Keep or throw away

Keep, as the starting point (strip the journal calls):

- the winit hunks (moved into the fork);
- the `zalor-ui` changes;
- `runtime.rs` and the `lib.rs` split, including `current_app` until step 8 replaces `AndroidApp`
  in the installs;
- the `java.rs` and `platform.rs` use of the newest activity;
- the `nativeDestroying` function (move it from `spike.rs` to `runtime.rs`) and its call in
  `ZalorActivity.onDestroy`;
- the `nativeOpen` fallback and the lifecycle-callback fix.

Throw away: `spike/`, the `Cargo.toml` path patch and `exclude` (and the `Cargo.lock` line),
the rest of `spike.rs`, `Spike*.java` and every `SpikeLog`/`spikeShown` line, the two exact-alarm
permissions, `android:name=".SpikeApp"`, the label, `applicationIdSuffix`, the `shortcuts.xml`
package, the `zalor-fake` connection hook, the `ping_every` change in `live.rs`, the spike rows in
`tests/manifest.rs` and `docs/background.md`, this file.

### Delivering the winit change

- Today: root `Cargo.toml`, `[patch.crates-io]`, `winit` = `storytold/winit` at
  `3fd7ae64762f82a73b78bd24f453f82c4291067d` (branch `craft/0.30.13`, per the fork's `PATCHES.md`).
  The comment there says the block is kept identical to craft-libs' (`80a65f84`).
- Needed: a PR to the fork with the two hunks of `spike/winit-android-recreate.patch`, a row in its
  `PATCHES.md` (it is a fix, which that file allows; it forbids feature work) and a source guard
  like its other patches have. Then move the rev in craft-libs and in zalor's `Cargo.toml` to the
  merged commit, `cargo update -p winit`, and update `docs/architecture.md` if the craft-libs rev it
  names moves. Check what else landed on the branch after `3fd7ae64`: the new rev brings it along.
  This needs write access to `storytold`; if that is slow, the choice is zalor differing from
  craft-libs for this one line, noted in the `Cargo.toml` comment.

### Open items

- **Media bridge.** Give `MediaBridge` the application context, and have it (with `CallAudio` and
  `CameraFeed`) ask `ZalorActivity` for the current activity, a weak reference set in `onCreate` and
  cleared in `onDestroy`, only where a question or a screen is needed. With none: a refused answer,
  no crash. The one `OnceLock` in Rust can then stay. Test: record a voice message and place a call
  after a re-attach.
- **Vault.** Nothing to fix for re-attach: `Vault` holds no activity, so the
  kept `OnceLock` is harmless. Step 8 needs a way to make it without `activity.vault()`: `new Vault()` from
  Rust through the context's class loader.
- **Alarms.** Works across activities as it is (`ReminderAlarms` keeps only the application
  context). For step 8, make its constructor and `create` take a `Context`.
- **A link lost between activities.** In `nativeLink`, do what the spike does in `nativeOpen`: when
  `send` returns false, store it in `Hub::link`; `notify::start` takes it under the same lock that
  installs the new sender. Also test a reply and an Accept tapped while no activity exists. Pickers
  open at destroy time lose their answer; drop them quietly.
- **`START_NOT_STICKY`.** The runtime is built from an `AndroidApp`, which only an activity has.
  Step 8: build it from the `JavaVM` and the application `Context` (files directory, language, class
  loader), add a JNI entry that `DeliveryService` calls after `System.loadLibrary`, make `Notify`
  from a context, share the once-only setup of `android_main` (logger, panic hooks, private
  directories), and keep one lock around construction so a service start and an activity cannot make
  two. **Trap:** `android-activity` initialises `ndk_context` when the first activity is created,
  and `ndk-context` 0.1.1 asserts that this happens once. The headless path must not initialise it,
  so anything that reads it (audio through `cpal`, for one) must not run before an activity exists,
  or `android-activity` needs a patch too. Verify this first. Then return `START_STICKY`, handle the
  null intent, and test with `adb shell am kill` and on a phone that kills background apps. Starting
  after reboot stays a separate, opt-in item.

## Build and install

Needs: Rust 1.95 or newer through rustup (built with 1.100.1), `cargo-ndk` (4.1.2), a JDK 17 or
newer (21), Gradle 9.x (9.9.4), and the Android SDK with `platforms;android-36`,
`build-tools;36.0.0`, `ndk;28.2.13676358` and `platform-tools`.

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
sdkmanager "platforms;android-36" "build-tools;36.0.0" "ndk;28.2.13676358" "platform-tools"

# from the repository root; set ANDROID_HOME and JAVA_HOME to your installs, gradle on PATH
export ANDROID_HOME=... JAVA_HOME=...
DEMO=1 apps/zalor-android/build-apk.sh
adb install -r apps/zalor-android/android/app/build/outputs/apk/debug/app-debug.apk
```

`DEMO=1` is required: without it the build is the live client.

## Phone steps

Send back the text from "zalor spike log" (**Share log**) after S3 and again after S4, with the
phone's model and Android version (the log names them too).

### Setup

1. Install, open **zalor spike runtime**. Expect a QR code, then the demo chat list within about
   10 s, and a question about notifications: allow. A permanent "zalor" notification appears.
2. Open **zalor spike log**. Expect one `PROCESS START`, `runtime start`,
   `backend connection #1 of this process opened`, `delivery service in the foreground`.

### S3

3. Developer options, **Don't keep activities** on. Open the spike app, press Home, open it again,
   10 times. Expect the chat list every time, no frozen or black screen, no "isn't responding".
4. Turn that option **off**. Open the app, swipe it away from recents, open it again, 10 times.
   Expect the same.
5. Swipe the app away, open the spike log, tap **Quick run**, and when the first notification
   arrives (about 1 min) tap it. Expect the app to open on the chat with Nguyễn Thị Lan.
6. **Share log**. Pass: exactly one `PROCESS START`; `connection #1 opened` and no `#2`; every
   `activity destroy begin` is followed by `activity destroy end after N ms` (N small); no ANR.
   A second `PROCESS START` means the phone killed the process: send the log anyway, the
   `previous process ... ended:` line says why.

### S4 (on two phones of different makers)

Leave **Don't keep activities** off and do not exempt the app from battery optimisation.

7. Check the harness: **Clear log**, **Quick run**, lock the screen for 7 minutes. Expect 6
   notifications and, in the log, `NOTIFIED alarm-1..3` and `NOTIFIED timer-1..3`.
8. In the evening: open the spike app, swipe it away from recents, open the spike log, **Clear
   log**, **Start 8 h run**. Lock the screen, unplug, leave the phone still for at least 8.5 hours.
9. In the morning: open the spike log, **Share log**. Pass: `NOTIFIED alarm-16` is there with a
   small `late=` (under a minute or two), no `MISSED`, one `PROCESS START`. `timer-` lines that are
   hours late are expected information, not a failure. If it fails, repeat once with the app set to
   "Unrestricted" battery use and send both logs.

### Optional: see the block the patch removes

10. `patch -R -p1 -d spike/vendor/winit < spike/winit-android-recreate.patch`, build and install,
    turn **Don't keep activities** on, open the app, press Home, open it again. Expect a hang or
    "isn't responding", and `activity destroy begin` with no `destroy end`. Then restore with
    `patch -p1 -d spike/vendor/winit < spike/winit-android-recreate.patch`.
