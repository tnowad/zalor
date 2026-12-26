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
  A voice message holds the audio focus, plays on behind other apps and with the screen off
  (`android-build.md`), and goes to the earpiece when held to the ear.
- **Recording** asks for `RECORD_AUDIO` on the first tap of the microphone button. The composer
  says to allow it and record again; once Android stops asking, it says where to turn it on.
  It captures with `AudioRecord` (`media/mic.rs`: `MIC` source, mono 16-bit, 44.1 kHz), not
  cpal. cpal's AAudio stream cannot choose the input preset, which is then "voice recognition";
  a Lenovo TB320FC (Android 15) opened it, failed every read inside its HAL and handed the app
  silence. A recording of pure silence is refused instead of sent. Each recording logs one line
  of numbers (`voice recording ...`) when the microphone closes.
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

## The call service

A call whose app goes to the background keeps its microphone only under a foreground service:
`CallService`, of type `microphone|camera`, driven by `zalor_backend::call_media::set_hook` and
by the model (a call that was placed or answered, so that it starts while the app is still in
front). `CallNotify.java` starts it only from the foreground and only with the types whose
permission is held (Android 14 throws otherwise), starts it again when a permission is granted
mid-call, and stops it when the call ends. `phoneCall` as a type would need `MANAGE_OWN_CALLS`
and the Telecom API. The camera is closed while the activity is paused, so the service does not
keep video going.

"Accept" on the incoming-call notification opens the app and answers once it is in front. With
the app lock on, it answers only after unlocking: the lock screen can end, mute and switch the
loudspeaker of a call, and decline one, but does not answer it. While our camera or screen is
being sent it says so and can turn it off; turning it on again needs an unlock.

## Controls in the call views

Shown where `zalor_ui::call_controls()` is `Some`, which is Android:

- a loudspeaker switch, in the video stage (an icon next to Mute) and in the voice call bar;
- "Switch camera" in the stage's control row or its overflow menu, and a tap on your own picture
  (the group call's own tile does not switch on a tap).

## To confirm on a device

None of the Java has run on a device or emulator. A refused microphone or camera during a call
shows a translated dialog.
To check: a call left in the
background; answering from the notification; both permission questions and their
refusals; playback and recording; echo on a loudspeaker call; each route and plugging a headset
in mid-call (Android 12 and older versions differ); the screen at the ear; music resuming after
a call; camera orientation for front and back in each rotation; pausing and resuming with the
camera on; a headset plugged or unplugged during voice or video message playback (it should pause,
and resume on the next tap).
