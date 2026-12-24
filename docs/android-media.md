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
