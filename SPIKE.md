# Spikes S5 to S8: Android platform probe

Throwaway code in `spikes/platform-probe`: one small Java app, "zalor platform probe"
(`io.github.tnowad.zalor.probe`), framework APIs only, no Rust, no account, no network permission.
minSdk 26 (as zalor), targetSdk and compileSdk 36. It places no phone calls.

## Status

The app compiles and `lintDebug` reports 0 errors. It has **not run** on any device or emulator.

| Spike | Question | Verdict |
| --- | --- | --- |
| S5 | Audio from an overlay with the activity closed | NEEDS PHONE |
| S6 | Overlay permission for a sideloaded APK | NEEDS PHONE |
| S7 | Self-managed calls, CallStyle, full screen | NEEDS PHONE (two devices) |
| S8 | Reply from Android Auto | NEEDS PHONE (and the Desktop Head Unit) |

## Build and install

Needs JDK 17 or newer and the Android SDK with `platforms;android-36` and `build-tools;36.0.0`
(no NDK). The wrapper fetches Gradle 9.9.4; the Android Gradle plugin (9.5.3) comes from Google's
Maven repository, so the first build needs a network.

```sh
export JAVA_HOME=/path/to/jdk          # if java on PATH is older than 17
export ANDROID_HOME=/path/to/android-sdk
sdkmanager "platforms;android-36" "build-tools;36.0.0" "platform-tools"
cd spikes/platform-probe
./gradlew :app:assembleDebug           # Windows: gradlew.bat :app:assembleDebug
```

APK: `spikes/platform-probe/app/build/outputs/apk/debug/app-debug.apk`.

**Do not `adb install` it for the first install.** adb installs skip the restriction S6 is about.
Copy it to the phone and open it there:

```sh
adb push app/build/outputs/apk/debug/app-debug.apk /sdcard/Download/zalor-probe.apk
```

Then on the phone: Files app > Downloads > `zalor-probe.apk` > allow that app to install > Install.
If an adb-installed copy exists, remove it first (`adb uninstall io.github.tnowad.zalor.probe`).

## Phone steps

Note the phone model and Android version (the log's first line has them). Every screen has
**Copy log** and **Share log**; the log is shared and survives restarts.

### First

1. Open the probe, tap "Grant microphone and notifications", allow both.

### S6, overlay permission (Android 15 or newer; do it before anything else)

1. Open "S6". The log shows `canDrawOverlays=false` and `packageSource=3` or `4` (file install).
2. Tap "Open the overlay permission screen" and follow only these two lines:
   1. *Turn on "Allow display over other apps" for zalor platform probe. If Android says it is a
      restricted setting, tap OK.*
   2. *Then open Settings > Apps > zalor platform probe > the three dots > Allow restricted
      settings, and turn the switch on again.*
3. Return. Expected: `canDrawOverlays=true`. It is also a pass if line 1 alone was enough.
4. Send: the log, whether the switch was blocked, the exact wording Android showed, whether the
   three-dot entry was there, and any wording of the two lines that did not match.

### S5, audio from an overlay (Android 15, 16, 17)

1. Open "S5", tap "A: overlay WITH holder service, close app". A draggable panel stays on the home
   screen. Wait 30 seconds.
2. Tap buttons 1 to 6 one at a time, waiting for each to finish. Play buttons beep for 3 s; record
   buttons record 4 s (speak) and play it back. Note for each: heard or not.
3. Reopen the probe, then repeat steps 1 and 2 with "B: ... WITHOUT any service".
4. Android 17 only: run `adb shell cmd audio set-enable-hardening throw` and repeat steps 1 to 3.
   Afterwards run `adb shell cmd audio set-enable-hardening disable` and reboot.
5. Also once with mode A: lock and unlock the phone, open another app, then press 1 and 2.
6. "Remove overlay and holder service" when done.

Expected (from the documents, not verified): in mode A buttons 1 and 2 work, because the holder
service was started while the app was visible. In mode B they fail on 15+ (focus `REFUSED`, or a
peak of 0). Button 4 may be refused (`startForeground REFUSED`); 6 should work. A recording line
ending in `peak 0` or `silenced by system: true` is a failure even without an error.

Send: both logs (with and without hardening) and the heard/not heard list per mode and button.

### S7, calls (two phones; at least one Android 14+)

1. Open "S7", tap "Report full-screen permission". If false, open "Full-screen intent setting".
2. Tap "Ring in 8 s (TelecomManager.addCall)", lock the phone. Expected: it rings, the call screen
   appears over the lock screen. Answer there. Expected: beeps, and every 3 s
   `microphone peak N` with N above 0 when you speak. Tap "Next audio route" a few times:
   speaker and earpiece change audibly. Hang up.
3. Ring again with the phone unlocked on the home screen; answer from the notification.
4. **Headset:** with a Bluetooth headset (and a car kit if there is one), ring with the phone
   locked and answer with the headset button only. Expected: `answer from Telecom`, beeps in the
   headset. Check whether the microphone line shows sound or `REFUSED` / peak 0. Hang up from the
   headset too.
5. **Cellular during the test call:** while connected, have someone ring your phone number and
   answer it. Expected: `HELD by the system`, beeps stop; after that call ends, `resumed`.
6. **Test call during a cellular call:** start the 8 s timer, then be on an ordinary call when it
   fires. Note whether it rings, is refused (log says why) or takes over.
7. Do steps 2 to 6 again with "Ring in 8 s (ConnectionService)". On Android 8 to 13 only this one.
8. Once with the full-screen setting off: expected a heads-up notification only.

Send: the logs from both phones, and for each step what you saw and heard.

### S8, reply from the car

Set up the Desktop Head Unit (DHU) once:

1. On the computer: `sdkmanager "extras;google;auto"`. It lands in
   `$ANDROID_HOME/extras/google/auto/`. On Linux also `chmod +x desktop-head-unit` and install
   `libc++1` and `libc++abi1`.
2. On the phone: update Android Auto from the Play Store. Open Settings > Apps > Android Auto >
   the in-app settings, scroll to About > Version, tap "Version and permission info" 10 times, OK.
3. In Android Auto's three-dot menu > Developer settings, turn on "Unknown sources".
4. Three-dot menu > "Start head unit server". In Android Auto settings > Previously connected
   cars, check "Add new cars to Android Auto" is on.
5. Plug the phone in, unlock it, then:

```sh
adb forward tcp:5277 tcp:5277
cd $ANDROID_HOME/extras/google/auto && ./desktop-head-unit
```

Accept the prompts on the phone.

Test, with the DHU running:

1. Open "S8", tap "Post A in 8 s", lock the phone. Expected: the message appears in the DHU.
2. In the DHU open it and reply by voice (click the mic or press `m`, speak into the computer's
   microphone). Also try "mark as read" on a fresh post.
3. Back on the phone, the log should show `REPLY arrived, A: ..., device locked, ..., text: ...`.
4. Repeat with B (no unlock required) and C (what zalor posts today). Also repeat A and B with the
   phone unlocked.
5. Without the DHU: post A on a locked phone and tap Reply on the lock screen; expected it asks to
   unlock. B should not.

Expected: C is not shown or cannot be answered in the car (no semantic actions). Whether A's reply
is delivered from a locked phone is the open question. Send: the log, and for A, B, C whether the
car showed it, let you reply, and whether the phone asked for anything.

## Documented platform rules

| Rule | Source |
| --- | --- |
| Android 17, any target: playback, focus and volume need a visible activity or a foreground service that is not `shortService`; refusals are silent. Target 37 also needs a service with while-in-use (WIU) capability. `cmd audio set-enable-hardening enable\|disable\|throw` exists from 17 beta 3 | https://developer.android.com/about/versions/17/changes/bg-audio |
| Target 35+: audio focus needs the top app or a foreground service | https://developer.android.com/media/optimize/audio-focus |
| Target 35+: the overlay permission allows a background foreground-service start only while an overlay window is visible | https://developer.android.com/about/versions/15/behavior-changes-15#fgs-sysalert |
| A microphone service cannot be created from the background, even with that exemption; WIU exemptions are notification, widget, system component, a visible app's PendingIntent and a few roles. An overlay tap is not listed | https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start |
| `addCall` (API 34): needs `MANAGE_OWN_CALLS`, a registered PhoneAccount with `CAPABILITY_SUPPORTS_TRANSACTIONAL_OPERATIONS`, and a declared `ConnectionService` subclass with another component name (used to allow opening an activity); post a `CallStyle` notification | https://developer.android.com/reference/android/telecom/TelecomManager#addCall(android.telecom.CallAttributes,%20java.util.concurrent.Executor,%20android.os.OutcomeReceiver%3Candroid.telecom.CallControl,android.telecom.CallException%3E,%20android.telecom.CallControlCallback,%20android.telecom.CallEventCallback) |
| Self-managed `ConnectionService`: `CAPABILITY_SELF_MANAGED` account; Telecom neither rings nor notifies; without hold support the system may drop the call for another one | https://developer.android.com/reference/android/telecom/ConnectionService |
| With Telecom, change routes through Telecom, not `setCommunicationDevice` or SCO | https://developer.android.com/develop/connectivity/telecom/voip-app/telecom |
| Full-screen intent, 14+: granted at install to every app, Google Play revokes it for apps that are not calling or alarm apps; without it, a heads-up notification | https://source.android.com/docs/core/permissions/fsi-limits |
| Android Auto: `com.google.android.gms.car.application` meta-data; reply action with `SEMANTIC_ACTION_REPLY`, shows no UI, one `RemoteInput`; mark-as-read with its semantic action, shows no UI | https://developer.android.com/training/cars/communication/notification-messaging |
| Apps not from a trusted store need Android Auto's "Unknown sources" | https://developer.android.com/training/cars/testing |
| DHU setup | https://developer.android.com/training/cars/testing/dhu |
| Restricted settings: allow from the app's info page, three-dot menu (the page does not list the overlay permission) | https://support.google.com/android/answer/12623953 |

## Corrections to the design (docs/android/integration-design.md)

From documentation, to be confirmed by the phone runs:

1. **3c:** `addCall` is not just a plain call. It needs its own PhoneAccount capability and, when
   not using core-telecom, a `ConnectionService` subclass in the manifest on 34+ too.
2. **2, voice from a head:** "unsure whether a microphone service may start from an overlay tap" -
   the documents say it may not from the background. Before falling back to "open the app", try a
   transparent activity that starts the service (buttons 5 and 6).
3. **4, background audio:** the Android 17 rule excludes `shortService`, and `DeliveryService` is
   declared `specialUse|shortService`; it counts only while running as `specialUse`. Targeting 37
   adds the WIU requirement, so a service restarted by the system or at boot cannot play.
4. **3a:** "full-screen intent on 14+ is granted by default only to calling and alarm apps" is
   Google Play's policy. A sideloaded APK keeps it unless the user turns it off.
5. **5, Android Auto:** `Notify.java` sets neither semantic actions nor "shows no UI". With the
   framework builder the second is the extra `android.support.action.showsUserInterface=false`
   (androidx's key, as the probe does; confirm with S8). The manifest meta-data is also missing.
6. **S5 row:** the hardening command exists only on Android 17; on 15 and 16 the test is without it.
7. **3a [infer] `CallStyle`:** AOSP rejects a CallStyle notification that has neither a foreground
   service, a user-initiated job nor a full-screen intent. Seen only through a third-party mirror
   of the framework source (https://gitlab.e.foundation/e/os/android_frameworks_base), not in
   official documentation.

## Limits of the probe

- Target 36, the newest platform installed where it was written: the target-37 rules are only
  exercised through the Android 17 hardening command.
- The call audio has no echo canceller and requests no focus or audio mode itself under Telecom.
- "Mode A" stands for zalor's delivery service started from the app; boot-started delivery is not
  probed.
