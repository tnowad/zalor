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
- **Scanning**: the document scanner and "Scan QR code" use the same camera; the code scan asks
  for the back one and can switch its light on.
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

## The call surfaces

What each may name is decided in `zalor_ui::call_surface`; a hidden chat, and every chat while
the app is locked, is "Zalo" with no picture, "Message" or "Call back". Not tried on a phone.

- **Ringing.** A notification on a loud channel (`calls_quiet` while zalor's sounds are off),
  with a full-screen intent to `IncomingCallActivity`, and the system's call style from
  Android 12. The screen is plain views over the lock screen. A locked phone names the caller
  only with "Show on the lock screen" on and no passcode; with a passcode the screen never
  does. A volume key on the screen stops the ringtone. It has Answer, Decline, for a video call "Answer without camera", and
  "Message", which declines and opens the chat.
- **Answering** needs no unlock, of the phone or of zalor, and opens no chat behind either lock:
  the call then stays on the call screen (mute, loudspeaker, hang up, timer). On an unlocked
  phone and app, zalor opens on the call. A missing microphone or camera permission is asked
  for on the screen; refused, the call is answered without it.
- **Ongoing.** A call-style notification with the timer, hang up, mute and loudspeaker, posted
  as the call service's own. Without the service (neither permission held) it is a plain
  notification with the same buttons. Android 16 is asked to make it a Live Update.
- **Missed.** "Call back" (not for a group) and "Message". "Call back" waits for an unlock and
  the chat for at most a minute, then does nothing.
- **Full-screen permission.** Android 14 lets the user refuse it: the call is then a heads-up
  notification. Settings > Notifications says so with a button to the system's page, and the
  first call placed offers it once.
- **Picture in picture** opens by itself on leaving the app (Android 12: auto-enter), with mute,
  camera and hang up. It never opens for a hidden chat, and closes when the app locks.
- With notifications refused, a call shows only in the app.

The behind-the-lock rule of the buttons: the camera is only turned off there. Mute, loudspeaker
and hang up work, as the call goes on.

## System call handling

"Use system call handling" (Settings, Notifications) registers the one running call with Android's
Telecom (`CallTelecom.java`): `TelecomManager.addCall` from Android 14, the self-managed
`ZalorConnectionService` on 8 to 13. It is **off by default** until it has worked on a phone.

- A headset, car or watch answers (a video call with the camera off) and hangs up.
- A phone call holds the Zalo call and gives it back. A group call, or one not connected yet,
  cannot be held: its microphone is muted instead, and unmuted unless the user had muted it.
- The system routes the sound. `CallAudio` asks it for a route only for what zalor decides itself:
  the loudspeaker switch, the output menu, a video call, a headset that left.
- The call's service also carries the phone call type, which lets it start without a screen.
- Where registering fails, takes more than 5 seconds or the system refuses the call, the call goes
  on as with the setting off. The system's call log gets nothing and call-log access is not asked.
- The name a car shows is the one the notification shows.

The output menu (the call bar of a voice call, and the call screen) does not need the setting: it
takes the place of the loudspeaker button when there is a headset.

## Controls in the call views

Shown where `zalor_ui::call_controls()` is `Some`, which is Android:

- a loudspeaker switch, in the video stage (an icon next to Mute) and in the voice call bar;
- "Switch camera" in the stage's control row or its overflow menu, and a tap on your own picture
  (the group call's own tile does not switch on a tap).

## Floating video

A video of the player goes into the system's picture in picture when the user leaves while it
plays (setting "Keep video playing when I leave", on) or presses the player's button.
`media/video_viewer/float.rs` says what may float: the app unlocked, no call, and the message
loaded, not disappearing, not recalled, in a chat that is not hidden. A video whose message is not
loaded (an old one from the media list) does not float. `VideoFloat.java` holds the audio focus and
`Pip.java` the window, which it shares with calls: a call always has it.

A video makes no media session, and there is no playback in the background: when the window goes
out of sight (closed, screen off, left with the setting off) the video pauses, and the player is
where it was on return. Playing in a chat head is not done (it needs the second render surface).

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
- A playing video and Home: the small window has the video's shape and grows out of the picture.
  Its buttons work; closing it stops the sound; expanding returns to the player.
- A call arriving while a video floats, a passcode locking the app, and the sender recalling the
  video: the window goes and the sound stops.
- Music playing before the video stops for it; a voice message and the video never sound together.
- System call handling on, on Android 14 or later and on one of 8 to 13: a phone call during a
  Zalo call in both directions, a car kit's and two headsets' buttons, the output menu, a call
  answered from a headset with the phone locked, and that nothing shows in the phone's call log.
