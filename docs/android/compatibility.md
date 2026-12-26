# Android 8 to 16: what differs and what zalor does

From reading the manifest and the Java code. minSdk 26, targetSdk 35, compileSdk 36. **None of
it was run on a device or an emulator**; [device-checks.md](device-checks.md) is what to try.

| Area (from API) | Rule | zalor |
|---|---|---|
| Foreground start (26) | A service started with `startForegroundService` must call `startForeground`, or the app is killed | All three services do; one with nothing to hold goes through `Services.giveUp`. Delivery is stopped only once it is in the foreground (`Notify.syncService`) |
| Background starts (26, 31) | No background `startService`; from 31 no foreground service started from behind | Delivery and calls start while resumed; voice playback with the message, while the app is visible, and a refusal there is caught. A notification button that finds nothing to press stops the service without asking for the foreground |
| Service types (29, 34) | From 34 each type needs its permission and only what the manifest lists | `specialUse` (delivery), `microphone`/`camera` as granted (call), `mediaPlayback` (voice), `shortService` to leave. Permissions declared for each |
| Service time limits (34, 35) | `shortService` minutes; `dataSync`, `mediaProcessing` hours | None of the limited types hold anything |
| Microphone, camera (30, 34) | Only a service started in front may use them | `CallService` starts while resumed; a refusal is caught |
| Notification permission (33) | `POST_NOTIFICATIONS` is asked | Asked once when notifications or delivery are wanted; the media notification is exempt |
| Channels (26) | Every notification needs one | Made in `Notify.configure`, `VoiceControls`, `Services`, before use |
| PendingIntent (31) | Mutability must be said | All say it; mutable only for inline reply and bubbles |
| Trampolines (31) | A notification may not start an activity through a receiver | Taps that open something use `getActivity`; the receiver only acts |
| Receivers (34) | Own registrations say whether they are exported | Only system broadcasts are registered; flagged not exported from 33 |
| Exact alarms (31, 33) | Permission needed | None are asked for. Reminders while zalor is closed use the inexact `setAndAllowWhileIdle` (`ReminderAlarms`), so they can be minutes late, more so in Doze. The notification has the same words for all, none of a reminder's own |
| Boot, clock, wake locks (26) | Alarms are lost at a restart; only listed implicit broadcasts reach a manifest receiver | `ReminderAlarms` sets them again on `BOOT_COMPLETED` and `MY_PACKAGE_REPLACED`, and on `TIME_SET` and `TIMEZONE_CHANGED`, where a repeat keeps its time of day and a one-off its moment. A force stop drops them until zalor is opened. The only wake lock is the proximity one during a call |
| Package visibility (30) | Other apps are invisible unless queried | `<queries>` for Translate and Define; the rest starts intents and handles "no app" |
| Bluetooth (31) | `BLUETOOTH_CONNECT` for Bluetooth APIs | Not used: routing goes through `AudioManager` (`setCommunicationDevice` from 31, SCO before) |
| Storage (29, 33) | Scoped storage; media permissions | None held: MediaStore, the system pickers, and from 29 only; before it "save" opens a picker |
| Edge to edge (35) | Forced | Drawn edge to edge from 30 with insets applied; before, the system pads |
| Back (33, targetSdk 35) | `OnBackInvokedCallback` | Always registered from 33, so leaving goes through zalor |
| Predictive back, large screens (36) | New defaults for targetSdk 36 | Not targeted yet; check orientation and resize rules before raising it |
| 16 KB pages (35 devices) | Native libraries aligned to 16 KB | The release builds with NDK r28, which does so. Not checked on such a device |
| Newer APIs (27 to 34) | Must be guarded | Guarded by `SDK_INT`; lint runs with 0 errors |
