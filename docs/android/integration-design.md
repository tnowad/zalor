# Android system integration: design

Status: approved; phase 0 under way. No feature here is built. Written against `origin/main` at
`8340fb9da`.

Marks used below: **[code]** read in this repository, **[doc]** read in official Android
documentation (links in [Sources](#sources)), **[zalo]** read in the decompiled manifest, strings or
classes of Zalo Android 26.12.01, **[infer]** my inference or knowledge not checked for this
document. Unmarked sentences in "Design" paragraphs are proposals. **[doc]** and **[infer]** say
what the documents or I claim, not what a phone does: **nothing in this file has been confirmed on
a phone**, and "Unconfirmed on a phone" points at the spike that would do it.

No part of zalor for Android has run on a device or emulator yet (`docs/android-build.md`)
**[code]**. That still holds; see "How the work proceeds".

## How the work proceeds

Instructions from the user:

- No Android emulator is run on this machine.
- The user builds and checks on their own laptop and phone after the work is complete. Phases go
  ahead without waiting for phone results.
- Work that depends on the surface host (phases 3 and 4) is kept on separate branches, so that a
  failed S1 or S2 can drop it for the fallback without unpicking the rest.

So a "Pass" or "Fallback" in the spike table is applied when the result arrives, possibly after the
code that depends on it is written, and device tests named below are the user's, at the end. Spikes
S5 to S8 have a probe app and phone steps (`SPIKE.md` and `spikes/platform-probe` on
`spike/android-platform-probe`); it compiles and has not run.

## One page

**The problem under everything.** Two facts limit all of it **[code]**:

1. The chat UI draws into exactly one window. winit's Android backend has one `WindowId`, and
   `EventLoop` can be created once per process. This is why `BubbleActivity` is a `TextView` and a
   reply field.
2. The connection, the model and the notifier live on the stack of `android_main`
   (`apps/zalor-android/src/lib.rs`). They belong to the activity: swiping zalor away ends delivery,
   and nothing (widget, tile, boot, bubble) can start them.

**Recommendation.** Fix both, in this order.

1. Move the runtime (client, `SharedModel`, `ModelThread`, notifier) out of the activity into one
   per-process object, held up by the existing `DeliveryService`.
2. Add a **surface host**: our own Android view (`SurfaceView`/`TextureView`) plus a Rust render
   thread with its own `egui::Context` and `egui-wgpu` renderer, reading the same `SharedModel`.
   Every secondary surface (bubble, chat head, second window) is one viewport of that host and runs
   the real chat pane. The main window stays on eframe for now.
3. Fallback if the host spike fails: grow `BubbleActivity` natively (history, pictures, reply) over
   JNI. Cheaper, but a second chat UI that will always trail.

**What you get, by phase**

| Phase | Content | Size |
| --- | --- | --- |
| 0 | Device bring-up and spikes | M |
| 1 | Runtime outlives the activity | L |
| 2 | Cheap system surfaces: notifications, calls UI (CallStyle, full screen), widgets, tiles, shortcuts, Auto, calendar/TTS | M, parallel |
| 3 | Surface host; real chat in bubbles | L |
| 4 | Chat heads over other apps; floating video and floating call | L |
| 5 | Telecom, contacts entry, document provider, large-screen and desktop mode | L |

**Biggest risks**

- A second `UiApp` in a second egui context over one model is unproven. Some per-window duties
  (notices, shell requests, read state) assume one. Spike S1 and S2.
- Keeping the process after the activity dies needs a change in the winit fork and in teardown.
  Spike S3.
- Overlay on recent Android: a sideloaded APK may have the "display over other apps" switch blocked
  until the user allows restricted settings (secondary source). Spike S6.
- Features are built before any phone result exists, so a failed spike costs rework.
- Nothing has run on hardware; OEM battery managers can undo any background promise **[infer]**.

**Decisions for you** are listed [at the end](#decisions-for-you).

## Ground rules for every surface

**Dead process.** Zalo's push cannot reach zalor, so a killed process hears nothing: no messages, no
calls, no badge updates. Only the user (tap, widget, tile, share), a reboot, or an alarm can start it.
`force-stop` additionally cancels pending intents and disables widgets on Android 15+ **[doc]**.
Surfaces must show stale data honestly ("updated 14:02" or "not connected"), never a silent zero.

**One session.** Every surface reads and writes through the one `SharedModel` and the one client
thread. No surface, service or receiver opens a connection. If the runtime is not running, a surface
starts the runtime (the same one), not a client of its own.

**Privacy.** These rules come from `docs/android-build.md` ("App lock, home screen and large
screens") and `crates/zalor-ui/src/shell/home_view.rs` **[code]**. `docs/locks.md` is about mutex
order and two copies on one account, not the app lock. "Passcode" means the account has an app
passcode, whether or not it is locked right now.

| Surface | With a passcode | Hidden chat (and until hidden chats are known) |
| --- | --- | --- |
| Message notification | Generic text, `VISIBILITY_SECRET`, no actions when locked | Generic, no actions, no shortcut |
| Bubble, chat head | Not offered; open ones close when a passcode is set | Never offered; open one closes when hidden |
| Incoming/ongoing call | While locked: "Zalo", no name, no avatar (`notify.rs:593`) | "Zalo", no name **[infer: extend to calls]** |
| Widgets | Count only | Never listed, never counted; a pinned one turns generic |
| Shortcuts, share targets | None; pinned ones lose their name | None; pinned ones lose their name |
| Quick Settings tile | State and count only | Not counted |
| Floating video, PiP | Closes when the app locks | Never floats |
| Media controls | Name no chat (already so) | Same |
| Contacts entries, documents provider | Removed / empty | Never present |
| Android Auto, Wear | Gets only what the notification holds | Same |
| TTS, calendar, clipboard, drag | Only from an unlocked, visible chat | Only after its PIN, never automatic |

One function (`home_view::home` and `mobile_notify`) already decides most of this. New surfaces take
their data from it, not from `State`, so the rule cannot be forgotten.

**Permissions.** Sensitive ones are opt-in, asked when the feature is first used, after one sentence
saying why. A refusal leaves the app working and is not asked again unprompted.

## 1. Second render surface

### How it works today

| Fact | Evidence **[code]** |
| --- | --- |
| Activity is `NativeActivity`; `android_main` runs the whole app | `ZalorActivity.java`; `apps/zalor-android/src/lib.rs:58-72` |
| Process is ended with `_exit` when the UI returns | `apps/zalor-android/src/lib.rs:70-83` (comment and `end_process`) |
| "Call it once per process: winit cannot create a second event loop" | `crates/zalor-ui/src/platform/android.rs:29-31` |
| The guard is real, reset only for web | winit fork `src/event_loop.rs:69,118,131` |
| One window id; `InitWindow`/`TerminateWindow` map to resume/suspend; `Stop`/`Destroy` are TODO; no IME events | winit fork `src/platform_impl/android/mod.rs` (~214, ~285-298, ~745) |
| Waker attaches to the first context only and repaints only `ViewportId::ROOT` | `crates/zalor-ui/src/app/wiring.rs:20-37` |
| IME, accessibility, insets, platform, waker are process globals | `platform/android_ime.rs:49`, `android_a11y.rs:29`, `android_window.rs:14`, `mod.rs:113,256,292` |
| One `visible/focused/background/watched` set in the model | `app/model.rs:116-153,249-301` |
| Per-chat windows already exist on desktop: own view, attach state and caret, swapped into the one `UiApp` | `app/popout.rs:163-305` |
| Android is excluded from them | `app/popout.rs:152-157` |
| `conversation_pane` is a `UiApp` method | `app/screens.rs:658` |
| Building a `UiApp` writes the process-wide lock flag: `with_surface` makes an `AppLock` from an empty store, which publishes "unlocked" | `app/mod.rs` (`with_surface`), `account/app_lock_ui.rs` (`AppLock::new`, `publish`). Unconfirmed on a phone |
| A new `UiApp` has default `AppPrefs`: no passcode, no mutes, theme "System" | `app/mod.rs` (`with_surface`, `with_app_prefs`); the stored ones are in the notifier's hub, `apps/zalor-android/src/notify.rs`. Unconfirmed on a phone |
| Each main window pass sets `watched` to none and replaces `shown_apart` | `app/popout.rs` (`show_popouts`, at its end). Unconfirmed on a phone |
| Account clean-up in `UiApp` acts on process globals (shares, handed-out copies, voice) | `app/mod.rs` (`follow_account`). Unconfirmed on a phone |
| The idle lock hears the input of the main context only | `app/actions.rs` (`follow_idle`), `account/idle_lock.rs` (`listen`). Unconfirmed on a phone |
| File pickers and permission prompts run through `ZalorActivity` | `ZalorActivity.java`, `FileActions.java`, `Permissions.java`. Unconfirmed on a phone |

Process lifetime **[infer]**: `android-activity` starts a new `android_main` thread for each activity
instance and `onDestroy` waits for it to stop, while winit ignores `Destroy`. If the system destroys
the activity but keeps the process, the Java main thread would block. Today this is hidden because
the manifest handles configuration changes and the process usually dies with the activity. Keeping
the runtime alive (phase 1) makes it a real case that must be handled.

### Options

| Option | What | Verdict |
| --- | --- | --- |
| **A. Surface host** | Our `View` + Rust render thread, own `egui::Context`, `egui_wgpu::Renderer` on a wgpu surface made from the `ANativeWindow`; input, IME, accessibility over JNI | **Recommended.** Real UI, independent of winit, works in an activity and in an overlay window |
| A2. Host owns the main window too | Drop `NativeActivity`/eframe on Android | Cleanest end state (one context, no event-loop limit, real hover and wheel, several instances). Large and risky; revisit after A works |
| B. Second `NativeActivity` | Another egui app instance | Rejected: one event loop per process; a second process would need its own connection |
| C. Move the one window between activities | Main activity becomes the bubble | Rejected: cannot show main and bubble together |
| D. Native views chat | `RecyclerView`, `EditText` over JNI | **Fallback.** Second implementation of bubbles, stickers, reactions, voice |
| E. Mirror main window pixels | Offscreen render, copy to the other surface | Rejected: one layout size, one focus, dead when the activity is gone |
| F. Teach winit/eframe several Android windows | Patch the forks | Rejected: deep fork work for a single `WindowId` design; the fork's `PATCHES.md` excludes feature work |

Sharing one `UiApp` across both contexts is not an option: textures and widget memory belong to one
`egui::Context`, and two threads cannot run passes on one context **[infer]**.

### Design of A

**First requirement.** The app lock, hidden chats, mutes and theme reach a surface before its first
frame, and are followed afterwards. A surface that does not know them yet draws nothing of a chat.
This has tests of its own (WP3a) and nothing else in phase 3 merges before they pass. It comes from
the facts above **[code]**; unconfirmed on a phone. The S1/S2 spike code (`SPIKE.md` on
`spike/android-surface-host`, not yet run on a phone) does not meet it.

```
                 runtime (process singleton)
        client thread - SharedModel (Mutex) - ModelThread - Notifier
              |                                   |
      main window (eframe)                 surface host (one render thread)
      NativeActivity                       one Context, one UiApp, one wgpu device
                                           viewport per surface:
                                             BubbleActivity   -> SurfaceView
                                             ChatHead overlay -> TextureView
                                             second window    -> SurfaceView
```

- **One host, many viewports.** The host behaves like the windowless root: each frame it calls
  `show_viewport_immediate` for every live surface and renders each with its own wgpu surface. This
  is what `popout.rs` does, so the swap-view logic is reused, not copied. An undeclared viewport is
  dropped by egui at the end of the parent's pass, so closing is automatic **[code: egui
  `context.rs` `end_pass`]**.
- **Java side.** `ZalorSurfaceView` (one class) reports surface created/changed/destroyed, touch,
  keys, focus, insets and density. It returns an `InputConnection` built from `ImeView`'s editable,
  and is its own `AccessibilityNodeProvider` from `A11yTree`. No `InputLayer` panel is needed, since
  the view receives events itself. `ImeView` and `InputLayer` need only a replaceable sink in place
  of their static natives to serve a second view **[code]**; unconfirmed on a phone (S2).
- **Rust side.** One `unsafe` call (`create_surface_unsafe` from the `ANativeWindow`), in one module
  with `#[expect(unsafe_code)]`. The host's logic is not `cfg(android)`, so that the lock, hidden
  chat and attention rules are tested on the desktop.
- **Waking.** `Waker` holds a list of subscribers, not one context.
- **What a surface may show.** The runtime owns `AppPrefs` and the lock state. A secondary `UiApp`
  reads the lock and never writes it. No chat is drawn while locked, while it is hidden, while the
  hidden list is unknown (`hidden_withheld`), or before the prefs arrived. Theme, accent, zoom, mutes
  and chat preferences are applied before the first pass. Use of a surface resets the idle lock's
  timer.
- **Attention.** One entry per surface, the main window's per-chat windows included; the model takes
  the union for read receipts, notification suppression and history trimming. No pass replaces the
  whole set.
- **One composer per chat.** A chat open in a surface is "popped out": opening it in the main window
  raises the surface, as desktop does. A recording stays where it started.
- **Who owns app-wide duties.** Only the main `UiApp` saves preferences and handles shell requests.
  Account clean-up on process globals runs once, in the runtime, and closes every surface. When
  there is no main window, the runtime does the few duties that matter (notices, calls).
- **Pickers and prompts.** A surface cannot use `ZalorActivity`: it may be gone or behind. The
  bubble's own activity starts pickers and permission prompts, an overlay uses a transparent
  activity, and the result returns to the surface that asked.
- **Lock.** The host draws the existing lock screen or closes the surface; it never draws chat under
  a lock. `FLAG_SECURE` follows the same setting on every window.
- **Memory.** A second wgpu device, font atlas and texture cache. The host is created on first use
  and destroyed 60 s after the last surface closes. Budget to be measured (S1).
- **Frames.** Passes hold the model lock, so the two render threads take turns. Never run a pass on
  the Java main thread.

Size L. Depends on phase 1 for surfaces without the main activity (a bubble opened from a
notification while the process is alive but the activity is not).

## 2. Bubbles and chat heads

### Runtime that outlives the activity (prerequisite)

- **Now [code]:** `DeliveryService` (`specialUse`) keeps the process while the activity exists.
  Runtime is activity-owned.
- **Design:** `Runtime` built once per process by `android_main` *or* by a service/receiver through a
  new JNI entry; holds client, model, model thread, notifier and vault. The activity attaches and
  detaches. `_exit` runs only when nothing holds the runtime. `DeliveryService` becomes
  `START_STICKY`, restarts the runtime when the system restarts it, and (opt-in) starts on boot.
  Its notification has "Disconnect".
- **Needs:** winit fork patch so the event loop can be made again after the activity is destroyed,
  and leaving the loop on `Destroy`; audit of every global that assumes one launch.
- **Versions [doc]:** `specialUse` may start from `BOOT_COMPLETED` (not on Android 15's barred list);
  `dataSync` is limited to 6 h a day and is unsuitable. Android 14+ asks Play for a justification of
  `specialUse`; irrelevant outside Play.
- **Lock and preferences:** the runtime holds `AppPrefs` and the lock flag, so that a surface has
  them with no main window ("First requirement", section 1). Today the flag is written by whichever
  `AppLock` was made or changed last **[code]**; unconfirmed on a phone.
- **Account changes:** the runtime does the process-wide clean-up once.
- **Vault [code/infer]:** its key needs no user authentication, so the runtime can start on a locked
  phone after first unlock. Nothing runs before first unlock.
- **Settings:** "Stay connected" (exists as delivery), "Start after restart" (default off),
  battery-optimisation hint (link only).
- **Failures:** OEM kill; vault unreadable (show "open zalor to sign in"); two starts racing (one
  lock around construction).
- **Tests:** unit tests of the attach/detach state machine; device: swipe from recents, "Don't keep
  activities", reboot, `adb shell am kill`.
- Size L. Files: `lib.rs`, new `runtime.rs`, `DeliveryService.java`, `ZalorActivity.java`, winit fork.

### Bubble with the real chat

- **Now [code]:** `Notify` sets `BubbleMetadata` (height 600) on named conversations without a
  passcode; `BubbleActivity` shows lines as text and a reply field.
- **Design:** `BubbleActivity` hosts `ZalorSurfaceView`: history, media, stickers, reactions, voice
  record and play, composer, emoji/sticker panel, header with "open in zalor" and call buttons. Back
  closes panels first, then collapses. Full-screen media viewer opens inside the bubble. Pickers and
  permission prompts are started from the bubble activity and their results returned to the host;
  `FileActions` and `Permissions` are bound to `ZalorActivity` today **[code]** (unconfirmed on a
  phone), and until they are not, attach, record and save are hidden in the bubble.
  Nothing of the chat is drawn before the lock, hidden list, mutes and theme are known.
  Also offer "Open as bubble" inside the app (posts the conversation notification with
  `setAutoExpandBubble`, only on a user action).
- **Zalo [zalo]:** `ZaloBubbleActivity` hosts its real chat view; refuses with a passcode.
- **States:** none -> notification with bubble -> collapsed (activity destroyed **[doc]**) ->
  expanded (surface created, draft restored) -> collapsed/dismissed. Locked phone shows a
  notification, not a bubble **[doc]**.

```
 (A)2            +------------------------------+
      tap  ->    | < Lan            call  video  [open] |
                 |  ........ history ........   |
                 |          [sticker]    14:02  |
                 |  [+] [message...      ] [mic]|
                 +------------------------------+
```

- **Android:** 11+ (API 30) conversation bubbles; user chooses none/selected/all per app **[doc]**.
  Android 17 lets users bubble any app **[doc]**, which puts `ZalorActivity` itself in a bubble:
  its layout must work at bubble size. Below 30: notification, or chat head.
- **Permissions:** POST_NOTIFICATIONS. No new ones.
- **Settings:** "Bubbles" on (the system still decides).
- **Failures:** host fails to start -> current text view; passcode set or app locked -> close;
  chat left or hidden, or the hidden list unknown -> close; process restarted with an old bubble -> runtime starts, loading state.
- **Tests:** demo backend; rotation, collapse/expand keeps draft, IME, TalkBack, lock. New numbered
  items in `device-checks.md`.
- Files: `BubbleActivity.java`, `ZalorSurfaceView.java`, `apps/zalor-android/src/surface/`,
  `zalor-ui/src/host/`. Size M after the host.

### Chat head overlay (like Zalo's Mini Chat)

- **Now:** nothing.
- **Design:** a `ChatHeadService` adds `TYPE_APPLICATION_OVERLAY` windows: up to 3 heads stacked,
  drag with spring, snap to the nearer edge, a close target at the bottom (capture radius ~80 dp),
  unread badge, tap to expand into a panel with a head row and one `ZalorSurfaceView`. Expanded: the
  window takes focus so the keyboard works; collapsed: `FLAG_NOT_FOCUSABLE`, sized to the head only,
  so it never covers touches elsewhere. Back, a tap outside or screen off collapses. Position and
  set of heads are remembered. Never use it as a stand-in for PiP **[doc]**.
- **Zalo [zalo]:** "Mini Chat": spring head, close target at 80 dp, foreground service with "N active
  conversations", stops at zero, gated on the overlay permission and a setting, refused with a
  passcode. Its service is declared type `location`; do not copy that.

```
   heads (collapsed)              expanded
  +-------------------+        +-------------------+
  |               (A)3|        | (A)3 (B)  (C)1    |
  |               (B) |        | +---------------+ |
  |                   |        | | Lan        [x]| |
  |      ( X )        |        | |  history      | |
  |   drop to close   |        | | [message..][>]| |
  +-------------------+        +-+---------------+-+
```

- **Flow:** Settings "Chat heads over other apps" or chat menu "Float" -> explanation -> system
  screen (on Android 11+ the user picks zalor in a list **[doc]**) -> return -> check
  `canDrawOverlays`. Off: no nagging.
- **Coexistence:** API 26-29: chat heads only. API 30+: bubbles by default; chat heads opt-in, and
  while on, zalor posts no `BubbleMetadata`, so one message never makes two heads. A new message adds
  or badges a head only for chats the user floated, or all direct chats if set so.
- **Foreground service:** reuse `DeliveryService` (the process is already held). Starting an FGS from
  the background on the strength of the overlay permission needs a visible overlay window on target
  35+ **[doc]**.
- **Voice messages from a head:** recording needs a `microphone` FGS. A service that needs the
  microphone cannot be created from the background, the overlay permission's start exemption does
  not change that, and an overlay tap is not among the listed exceptions **[doc]**. So the mic
  button first opens a transparent activity that starts the service while it is visible, then
  finishes; the overlay permission allows starting that activity from the background **[doc]**.
  Whether recording then goes on is **[infer]**. Unconfirmed on a phone (S5). Fallback if it does
  not: the mic button opens the chat in the app.
  ([FGS start limits](https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start),
  [activity start limits](https://developer.android.com/guide/components/activities/background-starts))
- **Pickers:** an overlay cannot receive activity results: a small transparent trampoline activity
  does the picking **[infer]**. The microphone uses the same kind of activity.
- **Android:** overlays are hidden over the lock screen and some system screens **[infer]**. Sideload
  restriction on 15+ (S6). Without the permission: bubbles or notifications.
- **Settings:** off by default; "Which chats" (ones I float / direct chats); "Collapse on screen off".
- **Failures:** permission revoked while showing (remove windows, turn setting off); window token
  errors; IME insets on API < 30 (keep the panel in the top half); passcode or hidden -> remove.
- **Tests:** drag/snap math in unit tests; device matrix API 26, 30, 34, 36; with another app's
  keyboard open; rotation; fold.
- Files: `ChatHeadService.java`, `ChatHeadView.java`, `OverlayPermission.java`,
  `HeadTrampolineActivity.java` (pickers, microphone), `apps/zalor-android/src/heads.rs`. Size L.
  Depends on host.

## 3. Calls

**Now [code]:** a `calls` channel notification with Decline and Accept, insistent ring, 60 s timeout;
accept only when foreground and unlocked; `CallService` (`microphone|camera`); own `AudioTrack`/
`AudioRecord` with speaker/Bluetooth routing and a proximity wake lock (`CallAudio.java`); PiP
(`CallPip.java`). No `CallStyle`, full-screen intent, show-when-locked or Telecom.

**Zalo [zalo]:** self-managed `ConnectionService` with a video-capable phone account, `CallStyle`,
full-screen call activity with `showWhenLocked`/`turnScreenOn`, PiP, a floating video call view,
contacts account with call rows. It also asks for phone state and call log access; zalor should not.

### 3a. CallStyle and full-screen incoming (do first)

- **Design:** API 31+ `Notification.CallStyle` incoming/ongoing (chip with timer, hang up, mute);
  older versions keep actions. A small `IncomingCallActivity` (native views, not egui, so it appears
  instantly and needs no render surface): name or "Zalo", avatar, Accept, Decline, "Message".
  Full-screen intent, `showWhenLocked`, `turnScreenOn`.
- **Lock rule:** answering keeps today's rule (unlock, then app lock, then answer). Decline works
  from the lock screen. The screen shows "Zalo" only, if a passcode or a secure keyguard applies.

```
 +------------------------+     heads-up (screen on, unlocked)
 |        (avatar)        |     +-------------------------------+
 |     Lan  / "Zalo"      |     | Lan - incoming video call     |
 |   incoming video call  |     |      [Decline]   [Answer]     |
 |                        |     +-------------------------------+
 | (Decline)    (Answer)  |
 |        Message         |
 +------------------------+
```

- **States:** ringing -> answering (unlock) -> connecting -> ongoing -> ended; also missed (60 s),
  answered elsewhere, caller cancelled: all remove the screen and notification.
- **Android:** `CallStyle` 31+ **[doc]**; it must belong to a foreground service or carry a
  full-screen intent (or a user-initiated job). That rule is from a third-party mirror of the
  framework source, not official documentation
  ([mirror](https://gitlab.e.foundation/e/os/android_frameworks_base)); post it only from a service
  or with the intent. Unconfirmed on a phone (S7).
- **Full-screen intent, 14+:** every app is granted it at install; Google Play revokes it for apps
  that are not calling or alarm apps **[doc]**
  ([limits](https://source.android.com/docs/core/permissions/fsi-limits)). A sideloaded APK keeps
  it until the user turns it off. Still check `canUseFullScreenIntent()` and offer the settings
  screen; without it, a heads-up notification.
- **Permissions:** `USE_FULL_SCREEN_INTENT`. Asked at first call placed or in call settings.
- **Settings:** "Full-screen incoming calls" on if granted; ringtone is the channel's.
- **Failures:** OEM blocks background starts; ring with no sound in Android 17 background audio
  (let the notification channel ring; do not play it ourselves).
- **Tests:** `docs/android-media.md` cases plus locked, DND, screen off.
- Size M. Files: `CallNotify.java` (split from `Notify.java`), `IncomingCallActivity.java`.

### 3b. Ongoing call surfaces

Ongoing `CallStyle` notification (needs 3a; no new permission except the promotion one below; no
setting; if promotion is refused it stays an ordinary ongoing notification), Live Update promotion on 16+ (`POST_PROMOTED_NOTIFICATIONS`; calls
are a listed fit, chat messages are not **[doc]**), PiP with mute/hang up actions and
auto-enter on 12+ **[doc]**. Test: home gesture during a call, hang up from PiP, lock. Size S.

### 3c. Telecom (self-managed)

- **Design:** register calls with the system so that: a cellular call and a Zalo call hold each
  other properly, Bluetooth headset and car buttons answer and hang up, the system picks audio
  routes, watches ring. No new library: `TelecomManager.addCall` on API 34+ is a Java API, and a
  self-managed `ConnectionService` serves 26-33. (`androidx.core:core-telecom`, which the
  documentation recommends, would bring Kotlin, which this Java-only build has off.)
- **What `addCall` needs without that library [doc]:** `MANAGE_OWN_CALLS`; a registered
  `PhoneAccount` with `CAPABILITY_SUPPORTS_TRANSACTIONAL_OPERATIONS`; a `ConnectionService`
  subclass declared in the manifest on 34+ too, with `BIND_TELECOM_CONNECTION_SERVICE` and a class
  name different from that account's component (Telecom binds it to let the app open an activity);
  and a `CallStyle` notification. So 26+ all declare the service, and 26-33 register a second kind
  of account (`CAPABILITY_SELF_MANAGED`). Unconfirmed on a phone (S7).
  ([addCall](https://developer.android.com/reference/android/telecom/TelecomManager),
  [ConnectionService](https://developer.android.com/reference/android/telecom/ConnectionService))
- **Audio:** with Telecom, routing goes through it, not `setCommunicationDevice`/SCO **[doc]**, so
  `CallAudio.java` gets two routing back ends. This is the main cost.
- **Proximity, headset:** keep the wake lock for earpiece voice calls; media-button answer comes from
  Telecom.
- **Permissions:** `MANAGE_OWN_CALLS` (normal), `BLUETOOTH_CONNECT` only if we list device names
  (runtime, asked from the route menu). `FOREGROUND_SERVICE_PHONE_CALL` and type `phoneCall`.
- **Call log:** off. Self-managed calls can be logged by the system only if the app asks
  **[infer]**; do not ask.
- **Failures:** Telecom refuses (another emergency call): show "cannot call now"; OEM bugs: setting
  "Use system call handling" (default on after it passes S7).
- **Dead process:** no ring at all. Telecom does not wake us.
- **Tests:** real cellular call during a Zalo call both directions; car kit; two headsets.
- Size L.

### 3d. Contacts entry and call shortcuts

Opt-in "Show Zalo in Contacts": a sync-less account type writing rows "Message / Call / Video call"
**only for contacts the user picks**, matched locally; nothing is read from or uploaded to Zalo. Needs
`READ_CONTACTS`, `WRITE_CONTACTS`, an authenticator service. Android 17 narrows contacts columns
**[doc]**. Simpler first step, no permission: pinned "Call Lan" shortcut and `ACTION_INSERT` to add a
contact. Recommend shortcuts now, account later or never (size L, high privacy surface).

## 4. Floating video and background audio

**Now [code]:** the video player floats only inside the app window; `PlaybackService`
(`mediaPlayback`) with a `MediaSession` that names no chat, 10-minute paused timeout.

**Video, design:** enter **PiP** when leaving with a video playing (no permission, the supported
way **[doc]**). The catch: one activity, so PiP shows the whole app window; the UI must switch to a
video-only layout, as calls do (`calls/mod.rs:45`). Android has one PiP window: a call wins over a
video. An overlay video window (host surface, needs the chat head permission) allows watching *while
using zalor's own chats from a head*; do it only after heads exist. **Zalo [zalo]:** floating video
call view over other apps; PiP on call screens.

```
  +------------------+
  | other app        |
  |       +--------+ |   tap: play/pause, close, expand
  |       | video >| |
  |       +--------+ |
  +------------------+
```

- States: playing -> PiP -> expanded (back to chat at that message) / closed (audio stops).
- Lock or hidden: close. Auto-enter only while playing.
- Android 8+; low-RAM devices may lack PiP **[doc]**. Setting "Keep video playing when I leave", on.
- Files: `CallPip.java` -> `Pip.java`, video UI. Size M. Test: home gesture, resize, call arrives.

**Background audio, design:** voice messages keep playing with screen off, then queue the next unplayed
one in that chat; speed control in the notification; earpiece when held to the ear.

- **Android 17, whatever the target [doc]:** playback, audio focus and volume changes need a visible
  activity or a foreground service that is **not** `shortService`; refusals are silent
  ([background audio](https://developer.android.com/about/versions/17/changes/bg-audio)).
  `DeliveryService` is declared `specialUse|shortService` and runs as `specialUse`
  (`DeliveryService.java`); `shortService` is only the give-up path (`Services.java`) **[code]**.
  Audio must never rely on a service in that state.
- **Targeting 37 [doc]:** the service also needs while-in-use capability, which one started by the
  system or at boot does not have. So audio starts its own service from the user's action:
  `PlaybackService`, started when a voice message starts playing (`VoiceControls.java:125`), and
  from a chat head on the tap.
- **Testing:** `cmd audio set-enable-hardening` exists from Android 17 only; on 15 and 16 the test
  runs without it, where targeting 35+ already needs the top app or a foreground service for audio
  focus **[doc]** ([audio focus](https://developer.android.com/media/optimize/audio-focus)).
- Unconfirmed on a phone (S5). Size S.

## 5. Notifications

Depends on nothing for most rows; actions on a dead process need phase 1. Settings live in Android's
channel screens plus zalor's existing notification settings; defaults are on unless said.

**Now [code]:** `MessagingStyle`, inline reply and mark read (authentication required on 12+),
bubbles, channels messages/messages_silent/groups/mentions/other/calls/background/backup/playback,
one group with summary. **Zalo [zalo]:** channels, inline reply, `CallStyle`, Auto notification
support.

| Item | Design | Versions, fallback | Size |
| --- | --- | --- | --- |
| Conversation space | `Person` with stable key and icon, `LocusId`, long-lived shortcut, so chats can be marked priority **[doc]** | 30+; else plain messaging style | S |
| Per-conversation settings | "Sound and priority" in chat info opens the system's conversation settings, creating a conversation channel only then | 30+; else channel settings | S |
| Channels | Add "reactions" and "reminders"; group them per account **[infer]** | 26+ | S |
| Actions | Reply, Mark read, Mute 1 h, Like. Smart replies stay the system's | | S |
| Picture previews | `MessagingStyle` data URI through `FileProvider` | 28+; "[Photo]" | S |
| DND | Read nothing; mark category and `Person` so the system can let starred people through **[infer]** | | S |
| Progress | Upload/download/backup notifications with cancel; `ProgressStyle` on 36+ | | S |
| Live Updates | Calls only (and a user-started long transfer) **[doc]** | 36+ | S |
| Android Auto | `automotive_app_desc` "notification" and its manifest meta-data; reply and mark read with semantic actions, no UI, one `RemoteInput` **[doc]**; see below | Setting "Show in car", default on; off with passcode | S |
| Wear | Bridged notifications with the same actions; no watch app **[infer]** | | S |

- **What zalor lacks today [code]:** `Notify.java` sets no semantic action and does not mark the
  actions "shows no UI", and the manifest has no `com.google.android.gms.car.application`
  meta-data. The car needs `SEMANTIC_ACTION_REPLY` and `SEMANTIC_ACTION_MARK_AS_READ`, no UI, and
  one `RemoteInput` on reply **[doc]**
  ([messaging for Auto](https://developer.android.com/training/cars/communication/notification-messaging)).
  With the framework builder "no UI" is the extra
  `android.support.action.showsUserInterface=false`, androidx's key **[infer]**. A sideloaded app
  also needs Android Auto's "Unknown sources" in a real car **[doc]**
  ([testing](https://developer.android.com/training/cars/testing)). Unconfirmed on a phone (S8).
- **Conflict to test (S8):** Auto and watches may not run actions that require authentication
  **[infer]**. Keep authentication on the lock screen; drop it for the car only if the test shows
  reply is impossible, and only as an opt-in.
- Android 15 hides notification content from screen sharing **[doc]**: nothing to do.
- **Permissions:** POST_NOTIFICATIONS (exists). Auto needs none.
- **Failures:** channel blocked by the user (settings screen shows it and links out); summary and
  bubble interplay (never cancel a bubbled notification **[doc]**); dead process: notifications stay,
  actions find no runtime. Today they clear and say the reply was lost **[code]**; with phase 1 they
  start the runtime and send.
- **Tests:** unit tests on `mobile_notify`; `notification` dumps; Desktop Head Unit for Auto; a watch
  or emulator.

## 6. Home and system surfaces

**Now [code]:** one unread widget (4 rows, counts), dynamic and sharing shortcuts, static "new
message"/"new group", themed icon (`monochrome` present). **Zalo [zalo]:** no widget, no tile; "create
shortcut to conversation".

### Widgets

- **Chat list** (grow the existing one): avatar, name, count, time; tap opens the chat; scrolls
  (`ListView` collection). No message text by default.
- **Single chat**: avatar + badge 1x1 or 2x1; configuration activity picks the chat; pin from chat
  info (`requestPinAppWidget`) **[infer]**.

```
 +-----------------------+   +---------+
 | zalor            (+)  |   | (avatar)|3
 | (A) Lan        3 14:02|   |   Lan   |
 | (B) Nhom lop   1 13:40|   +---------+
 | updated 14:05         |
 +-----------------------+
```

- States: signed out, loading, list, empty, passcode (count only), not connected (stale time),
  chat gone or hidden (generic, tap opens app).
- Android 8+; `updatePeriodMillis` stays 0, updates are pushed. Android 17 caps widget bitmap memory
  **[doc]**: small avatars.
- Setting "Show message text in widgets", off. Files: `ChatsWidget.java`, `ChatWidget.java`, layouts,
  `home_view.rs`. Tests: `home_view` unit tests; several launchers; resize; reboot. Size M.

### Shortcuts, tiles, icon

| Item | Design | Size |
| --- | --- | --- |
| Static shortcuts | Add "Search", "Scan QR"; "My Documents" | S |
| Pinned from the app | "Add to home screen" per chat, and "Call" | S |
| Quick Settings tiles | (1) "Mute notifications 1 h / until morning"; (2) "zalor" connected/unread, tap opens. Offer adding with `requestAddTileService` on 33+ **[infer]**. No names, no counts of hidden chats | S |
| Themed icon | Exists; Android 16 QPR2 auto-themes apps without one **[doc]**. Check the artwork | S |

Tiles and static shortcuts need no permission; tiles exist from Android 7, pinned shortcuts from 8.
No settings (the user adds or removes them). Failures: launcher refuses pinning (say so); mute tile
without a session (opens the app). Tests: `home_view` unit tests, then add, tap, lock and hide on a
device. Tiles depend on phase 1.

Dead process: a tile tap starts the runtime; an unbound tile shows its last state, so label it
"Open to refresh" when the runtime is not up.

## 7. Input and data exchange

| Feature | Now [code] | Deepest version | Permission, versions | Size |
| --- | --- | --- | --- | --- |
| IME pictures/GIFs | `commitContent` for `image/*` | Keep animation; add stickers/GIF mime types; `OnReceiveContent` for all insert paths | none; 25+ | S |
| Drag and drop | Drop in (`FileActions`), drag out (`Outward`) | Drop onto a chat row or a chat head; drag several; in bubble and second window | none; 24+ | S |
| Clipboard | Paste in, copy out marked sensitive | Paste images and files into composer | 12+ shows a system toast **[doc]** | S |
| Photo picker | `ACTION_PICK_IMAGES` used | Multi-select order, video | none | S |
| Share in | `SEND`, `SEND_MULTIPLE`, direct share | Multi-chat send sheet; capability binding `SEND_MESSAGE` **[doc]**; preview before send | none | S |
| Share out | share sheet | "Share" on every message and file, with preview | none | S |
| QR scanning | No camera scanning on Android (`open-items.md`) | Feed `CameraFeed` frames to the existing decoder; scan screen with torch | CAMERA at first scan | M |
| Calendar | none | "Add to calendar" from a reminder or message date: `ACTION_INSERT` | none | S |
| Contacts | none | "Add to phone contacts" via `ACTION_INSERT`; "Send contact" via picker. Local only | none | S |
| Read aloud | none | `TextToSpeech` on a message, on request only; stop on lock | none | S |
| Document provider | `FileProvider` only | "zalor" in the system file picker over *downloaded* files, grouped by date, never by chat name; empty with passcode; hidden chats absent | none; opt-in, default off | M |
| Text selection actions | `PROCESS_TEXT` in, translate/define out | keep | | - |

Zalo **[zalo]** has a contacts account and share targets; no document provider found.

Each row: asked at first use; failure = the system picker or app is absent (say so, keep the file);
tests = JVM-free unit tests of the Rust parsing, then device checks with Gboard, a second file app and
split screen. Sharing into a hidden chat is not offered; shared-in data never sends without a tap.

## 8. Large screens

**Now [code]:** resizeable, PiP, fold hinge support, `minWidth` 320 dp; target SDK 35 with a note that
36 needs the large-screen rules; touch plus an `InputLayer` for hover and wheel.

| Item | Design | Versions | Size |
| --- | --- | --- | --- |
| Target 36 | Test free resizing; on screens 600 dp+, orientation and resize limits are ignored, and 17 removes the opt-out **[doc]**. Edge-to-edge and predictive back become mandatory | 36 | M |
| Local network | "Move to another device" needs `ACCESS_LOCAL_NETWORK` when targeting 37 **[doc]** | 37 | S |
| Two chats side by side | "Open in new window": a host surface in its own task, adjacent launch | 24+ multi-window | M after host |
| Several main instances | Needs A2; until then, main + N chat windows | | - |
| Desktop mode / Chromebook | Window title, minimum size, keyboard shortcuts (reuse desktop's), right-click menus, hover, file drag | 12L+ | M |
| Foldables | Exists; add tabletop layout for calls (video above hinge) | | S |
| Keyboard and mouse | Keyboard-shortcuts help (`onProvideKeyboardShortcuts`), Enter sends, Ctrl+K search | | S |
| Stylus | Today it is a finger. Add handwriting into the composer (`setAutoHandwritingEnabled`, 33+) and palm rejection **[infer]** | | S |

Permissions: none, except local network on 37. Dependencies: the host for extra windows. Settings: none new except "Enter sends" with a hardware keyboard. Failures: surfaces on an external
display at another density (the host reads density per surface). Tests: resizable emulator, a fold,
desktop windowing.

## Build plan

Files are owned by one work package (WP) per phase. Other packages ask the owner for a hook.

**Shared files and owner**

| File | Owner |
| --- | --- |
| `AndroidManifest.xml`, `tests/manifest.rs`, `build.gradle.kts`, `res/values*/strings.xml` | the phase's integrator: others hand in a snippet |
| `Notify.java` | notifications WP only. First step of phase 2 splits calls into `CallNotify.java` |
| `apps/zalor-android/src/notify.rs` | phase 2 first splits it into `notify/{mod,messages,calls,home}.rs` in one commit: `mod` and `messages` to 2a, `calls` to 2b, `home` to 2c |
| `apps/zalor-android/src/lib.rs`, `ZalorActivity.java` | runtime WP (phase 1), host WP (phase 3), integrator otherwise |
| `zalor-ui` settings pages and i18n catalogue | integrator |
| `docs/background.md` (every new thread needs a row, a test counts them) | the WP adding the thread, merged by the integrator |

**Phase 0: bring-up and spikes.** Spike code and the steps to run it. Later phases do not wait for
the phone results; the user installs, runs `device-checks.md` and the spikes when the work is
complete ("How the work proceeds").

**Phase 1: runtime.** WP1a runtime object (`lib.rs`, `runtime.rs`, `live.rs`). WP1b lifetime
(`DeliveryService.java`, `Services.java`, boot receiver): the running service stays `specialUse`,
and `shortService` stays the give-up path only. WP1c winit fork patch and pin.

**Phase 2: system surfaces** (parallel; needs 1 only for boot/tile start)

| WP | Owns |
| --- | --- |
| 2a notifications, Auto, Wear | `Notify.java`, `notify/mod.rs`, `notify/messages.rs`, `mobile_notify.rs`, `automotive_app_desc.xml`. Includes semantic actions and "no UI" on reply and mark read; hands the car meta-data to the integrator |
| 2b call UI | `CallNotify.java`, `IncomingCallActivity.java`, `CallService.java`, `notify/calls.rs`, `CallPip.java` -> `Pip.java`. `CallStyle` only from a foreground service or with a full-screen intent |
| 2c widgets, shortcuts, tiles | `ChatsWidget.java`, `ChatWidget.java`, `Shortcuts.java`, `*Tile.java`, `notify/home.rs`, `home_view.rs`, `res/layout`, `res/xml` |
| 2d input and data | `FileActions.java`, `Outward.java`, `ImeView.java`, `CameraFeed.java`, `gallery.rs`, their `zalor-ui` screens |
| 2e audio | `PlaybackService.java`, `VoiceControls.java`, `voice_controls.rs`. Playback runs under its own service started by the user's action, never leaning on `DeliveryService` |

**Phase 3: host and bubbles.** On its own branch, started from `main`, not from the spike. The order
below comes from reading the code while writing the S1/S2 spike; unconfirmed on a phone. The spike's
`SPIKE.md` ("Phase 3 handoff") says which of its code to keep.

| Step | WP | What | Files |
| --- | --- | --- | --- |
| 1 | 3a | **What a surface may show** ("First requirement"): runtime-owned prefs and lock, a secondary `UiApp` that cannot write the lock, the gates, the idle timer. With tests: no text in a first frame under a passcode; building a second `UiApp` leaves the lock as it was; hidden and withheld draw nothing; theme and mutes right from the first frame | `app/mod.rs`, `account/app_lock_ui.rs`, `account/idle_lock.rs`, `app/popout.rs`, `zalor-ui/src/host/` |
| 2 | 3a | Watched and shown-apart chats per surface | `zalor-model` `state.rs`, `state/conversations.rs`, `state/trim.rs`; `app/model.rs`, `app/popout.rs`, `app/desktop.rs`, `app/actions.rs` |
| 3 | 3a | Account clean-up once; per-window part in each `UiApp` | `app/mod.rs`, `app/accounts.rs`, the runtime |
| 4 | 3a | One composer per chat; the host's frame and viewports; `Waker` subscribers | `app/popout.rs`, `app/wiring.rs`, `zalor-ui/src/host/` |
| 5 | 3b | Surface view, render thread, input, IME, TalkBack, `FLAG_SECURE` | `apps/zalor-android/src/surface/`, `ZalorSurfaceView.java`, `ImeView.java`, `InputLayer.java` (coordinate with 2d, merged first) |
| 6 | 3b | Pickers and permission prompts without `ZalorActivity`, results per surface | `FileActions.java`, `Permissions.java`, `apps/zalor-android/src/platform.rs`, `zalor-ui/src/platform/mod.rs` (coordinate with 2d) |
| 7 | 3c | `BubbleActivity` hosts the surface; the text view stays as fallback | `BubbleActivity.java`; `Notify.java` changes go to the notifications WP |

Steps 1 to 4 before 5 to 7, and step 1 before all.

**Phase 4: floating.** On its own branch, on top of phase 3's. WP4a chat heads (`ChatHead*.java`,
`heads.rs`, `HeadTrampolineActivity.java`: the transparent activity for pickers and for starting
the microphone service; its manifest entry goes to the integrator). WP4b floating video
(`Pip.java`, video UI).

**Phase 5: deeper.** WP5a Telecom (`CallAudio.java`, `ZalorConnectionService.java`, required on
34+ as well as below; both kinds of `PhoneAccount`; `MANAGE_OWN_CALLS`,
`FOREGROUND_SERVICE_PHONE_CALL` and the service's manifest entry to the integrator). WP5b contacts,
document provider. WP5c large screens and target 36/37.

## Spikes

| # | Question | Pass | If it fails |
| --- | --- | --- | --- |
| S1 | Host draws `conversation_pane` in a `SurfaceView` beside the live main window (demo backend) | Both scroll at display rate without visible stutter on a mid phone; extra memory under 150 MB; 50 create/destroy cycles with no crash | Fallback D |
| S2 | IME and TalkBack in the host view | Vietnamese Telex in Gboard composes correctly; TalkBack reads and activates a message | Fallback D |
| S3 | Runtime survives activity destruction and a new activity attaches | "Don't keep activities" and swipe/reopen 20 times: one connection (log), no ANR, no crash | Keep activity-bound runtime; bubbles/heads only while the app is in recents |
| S4 | Delivery survival | 8 h screen off on two vendors: demo message notifies | Tell users about battery settings; consider exact-alarm wakeups |
| S5 | From an overlay: play and record audio on Android 15-17 | Voice plays and records, on 17 also with `adb shell cmd audio set-enable-hardening throw` | Transparent activity starts the microphone service; if that fails too, mic button opens the app |
| S6 | Grant overlay to a sideloaded APK on 15+ | A normal user can grant it following our two-line instruction | Chat heads listed as "may be blocked"; bubbles first |
| S7 | `addCall`/`ConnectionService` with our own audio path | Cellular interrupt, headset answer and speaker switching work on 2 devices | Stay without Telecom |
| S8 | Auto/watch reply with authentication-required actions | Reply arrives from Desktop Head Unit | Opt-in "allow reply from car" |

## Decisions for you

| # | Decision | Recommendation |
| --- | --- | --- |
| 1 | May zalor stay connected after it is swiped away (permanent notification)? | Yes, on, with "Disconnect" in the notification |
| 2 | Start after reboot? | Opt-in, off |
| 3 | Chat heads despite the overlay permission and a possible sideload block? | Yes, opt-in, after bubbles |
| 4 | Surface host (A) or native fallback (D)? | A, gated on S1 and S2 |
| 5 | Later move the main window onto the host (A2)? | Decide after phase 3; not now |
| 6 | Telecom at all, and in Java without Kotlin? | Yes, framework APIs in Java, after phase 2 |
| 7 | Contacts account entries? | Not now; pinned shortcuts instead |
| 8 | Message text in widgets; reply from car without unlocking? | Both off by default |
| 9 | Raise target SDK to 36 (then 37)? | Yes, in phase 5 or sooner if published on Play |
| 10 | Where is the APK distributed? Play changes the rules for full-screen intent and `specialUse` | Assume sideload; design already works both ways |
| 11 | "Match Zalo" has so far meant the PC client. Is Zalo Android the model for these features? | Yes, for system surfaces only |

## Not verified

- No feature was built. The S5-S8 probe compiles; nothing has run on a device or emulator.
- Items marked **[infer]**, notably: `CallStyle` posting requirements, blocked `onDestroy` with a
  surviving process, overlay activity results and lock-screen visibility, Auto/Wear with
  authentication-required actions, widget pinning, tile adding, stylus APIs.
- The sideload restriction on the overlay permission comes from press and vendor pages, not official
  documentation.
- `CallStyle`'s posting rule rests on a third-party mirror of the framework source.
- Zalo behaviour is from static reading; it may be gated by server settings.

## Sources

- Bubbles: https://developer.android.com/develop/ui/views/notifications/bubbles
- Conversations: https://developer.android.com/develop/ui/views/notifications/conversations
- CallStyle: https://developer.android.com/develop/ui/views/notifications/call-style
- Live Updates: https://developer.android.com/develop/ui/views/notifications/live-update
- Full-screen intent limits: https://source.android.com/docs/core/permissions/fsi-limits
- Telecom: https://developer.android.com/develop/connectivity/telecom/voip-app/telecom and
  https://developer.android.com/reference/android/telecom/TelecomManager
- Foreground service types: https://developer.android.com/develop/background-work/services/fgs/service-types
- Background start limits: https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start
- Activity start limits: https://developer.android.com/guide/components/activities/background-starts
- Audio focus: https://developer.android.com/media/optimize/audio-focus
- ConnectionService: https://developer.android.com/reference/android/telecom/ConnectionService
- Android Auto testing: https://developer.android.com/training/cars/testing and
  https://developer.android.com/training/cars/testing/dhu
- Framework source mirror (secondary): https://gitlab.e.foundation/e/os/android_frameworks_base
- Picture-in-picture: https://developer.android.com/develop/ui/views/picture-in-picture
- Direct share: https://developer.android.com/training/sharing/direct-share-targets
- Android Auto messaging: https://developer.android.com/training/cars/communication/notification-messaging
- App widget configuration: https://developer.android.com/develop/ui/views/appwidgets/configuration
- Android 11 permissions: https://developer.android.com/about/versions/11/privacy/permissions
- Android 12: https://developer.android.com/about/versions/12/behavior-changes-all
- Android 15: https://developer.android.com/about/versions/15/behavior-changes-15 and
  https://developer.android.com/about/versions/15/behavior-changes-all
- Android 16: https://developer.android.com/about/versions/16/behavior-changes-16 and
  https://developer.android.com/about/versions/16/behavior-changes-all
- Android 17: https://developer.android.com/about/versions/17/behavior-changes-17,
  https://developer.android.com/about/versions/17/behavior-changes-all and
  https://developer.android.com/about/versions/17/changes/bg-audio
- Sideload restriction (secondary): https://androidauthority.com/android-15-restricted-settings-sideloading-3481098
