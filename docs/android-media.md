# Audio, calls and camera on Android

## What was there before (branch `feature/android-real`)

| Area | Compiled in | What happened on a phone |
|---|---|---|
| Voice message and video playback | yes: `voice-audio` turns on `zalor-audio/cpal` (AAudio) for the whole build | should work; no permission needed |
| Voice message recording | yes (`cpal_in`) | no `RECORD_AUDIO` in the manifest and nothing asked for it: the recorder failed with a raw device error |
| Call audio | no (`call-audio` off) | the call connected, then a toast "this build has no audio support"; the peer heard nothing |
| Camera | no (`call-camera` off; `nokhwa` has no Android backend) | a toast "this build has no camera support" |
| Screen sharing | no (`screen-share` off; `xcap` is a stub) | the button still showed on wide screens and offered an empty list |

Video messages decode with OpenH264 (needs `libc++_shared.so`, which `build-apk.sh` packs) and
play their sound through the same output as voice messages.

## What it does now

- **Voice messages and video messages** play through cpal (AAudio), as before.
- **Recording** asks for `RECORD_AUDIO` on the first tap of the microphone button. The composer
  says to allow it and record again; once Android stops asking, it says where to turn it on.
- **Calls** use `CallAudio.java`, not cpal: `MODE_IN_COMMUNICATION`, transient audio focus, the
  `VOICE_COMMUNICATION` capture source and `AcousticEchoCanceler`, 16 kHz mono both ways. The
  software echo canceller of `zalo-call-media` still runs after the platform's.
  - Route: a wired, USB or Bluetooth headset if there is one; else the earpiece for a voice call
    and the loudspeaker once the camera has been used.
  - The screen goes off at the ear while the earpiece is in use (proximity wake lock).
  - Hanging up, an error or a panic of the call thread drops the audio guard, which restores the
    mode and focus. If the process dies, Android restores them itself.
  - A refused microphone leaves the call running, listen-only, with a message.
- **Camera**: `CameraFeed.java` (Camera2, about 640x480), permission on first use, rotated
  upright in Rust, closed while the activity is paused. A tap on your own picture switches front
  and back; Settings > Calls picks which one a call starts with. An upright picture is encoded
  upright (the encoder rung's sides swapped). The preview is not mirrored.
- **Screen sharing** has no button (it would need MediaProjection).

The code is in `apps/zalor-android/src/media`, the Java classes next to `ZalorActivity`, and the
backend takes the devices through `zalor_backend::platform_media`. Permissions are asked for
through `Permissions.java`, which needs nothing from the activity.

The demo build (`DEMO=1`) has no calls: its fake backend is built without the `calls` feature.
Recording and playback can be tried there.

## Needed from the foreground service

A call whose app goes to the background keeps its microphone only under a foreground service.
The service has to:

- declare `android:foregroundServiceType="microphone|camera"` and the permissions
  `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MICROPHONE` and `FOREGROUND_SERVICE_CAMERA`;
- call `startForeground` while the app is still in the foreground (when the call starts or is
  answered), and only with the types whose runtime permission is held, or Android 14 throws;
- stop when the call ends.

`zalor_backend::call_media::set_hook` is the place to start and stop it from: it runs when a
call's audio starts and its result is dropped when the audio stops. It is not installed on
Android yet. The hook runs before the user has necessarily answered the microphone question, so
the service must check the permission. `phoneCall` as a type would instead need
`MANAGE_OWN_CALLS` and the Telecom API.

The camera is closed while the activity is paused, so the service does not keep video going.

## Controls still to add in the call views

- A loudspeaker switch in the call bar and the video call controls, shown when
  `zalor_ui::call_controls()` is `Some`: `speaker_on()` for its state, `set_speaker(bool)`.
- A visible "switch camera" button (`flip_camera()`), if the tap on the preview is not enough;
  the group call's own tile does not switch.

## To confirm on a device

None of the Java has run on a device or emulator. To check: both permission questions and their
refusals; playback and recording; echo on a loudspeaker call; each route and plugging a headset
in mid-call (Android 12 and older versions differ); the screen at the ear; music resuming after
a call; camera orientation for front and back in each rotation; pausing and resuming with the
camera on. Also: a headset unplugged during voice message playback probably stalls it (AAudio
disconnects the stream and `zalor-audio` does not reopen it).
