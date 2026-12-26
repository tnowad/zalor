# Architecture of the desktop app

How `apps/zalor` (binary `zalor-desktop`; `zalor` is the command line tool) and its crates fit
together, and why. The crates are listed in the [workspace](#crates); the official client's
protocol is in [re/](re/README.md).

## Crates

| Path | Role |
|---|---|
| `crates/zalo-proto` | Wire formats: TLV/BinNet, `ParamCipher`/`signkey`, session cipher, websocket frames |
| `crates/zalo-client` | Transport, host map, QR login, persisted session, typed API calls, Sync V2 (`src/sync2`) |
| `crates/zalo-realtime` | Realtime websocket client and typed events |
| `crates/zalo-sync`, `zalo-backup` | Sync V2 crypto and trusted-device linking; ZDB4.0 backup decryption |
| `crates/zalo-e2ee` | End-to-end encryption: X3DH, Double Ratchet, sender keys, key storage |
| `crates/zalo-call`, `zalo-call-media` | Call formats and state machines; Opus, H.264, devices, camera |
| `crates/zalor-audio`, `zalor-video` | Voice and video message playback |
| `crates/zalor-model` | App state, `ClientEvent`, `Command` and the reducer. No egui, no tokio |
| `crates/zalor-ui` | Screens and widgets. The only crate that uses egui |
| `crates/zalor-backend`, `zalor-fake` | The live client behind the model (the command and event table is in `src/real/mod.rs`); the scripted one behind `--fake` or `ZALOR_FAKE=1` |
| `crates/zalor-export`, `zalo-redact` | Writing exported chats; keeping secrets and content out of `Debug` output |
| `tools/capture` | Desktop and web capture, redaction, `to_fixtures` |
| `apps/zalor-cli` | The `zalor` command line tool |
| `apps/zalor`, `zalor-android`, `zalor-web` | The apps: desktop bootstrap, Android, web build |

Only `zalor-ui` depends on egui, eframe or winit, and `zalor-model` builds and tests without a
display.

## Async boundary

The client runs on a tokio runtime on its own thread; the UI thread is the eframe/winit main
thread and never blocks on it.

- UI and model to client: `Command`s through the `CommandSink` trait, so the UI crate does not
  depend on tokio.
- Client to UI: `ClientEvent`s to a model thread (`zalor_ui::ModelThread`), which applies them to
  the `State` in a `SharedModel` (`Arc<Mutex<ModelCore>>`) in batches of at most 256, sends
  follow-up commands, hands new-message notices to a `NoticeSink` and then wakes the UI. So events
  are applied without a window or a frame.
- Lock order between them: the UI may call egui while it holds the model lock; the model thread
  never holds it while it wakes the UI or calls the notifier. The backend's own locks are in
  [locks.md](locks.md).

## egui and winit

egui/eframe 0.37 and winit come from the storytold fork, through `[patch.crates-io]` in the root
`Cargo.toml` (the block craft-libs pins at `80a65f84`, less the crates zalor does not build;
`[patch]` only applies at the workspace root). The reason is Vietnamese input: the fork has
delete-surrounding and Wayland `text-input-v3` surrounding text, which upstream egui and winit
do not.

winit alone is not the git pin: `vendor/winit` is the fork at the rev craft-libs uses plus two
patches of zalor's (Z1 and Z2 in [its PATCHES.md](../vendor/winit/PATCHES.md), which also says how
to turn it back into a pin). Android needs Z1: without it the event loop neither ends when the activity is
destroyed nor starts again for the next one, so no connection could outlive the activity. Z2
passes a stylus's tool type, buttons and hovering on. Neither changes anything on other targets.
Moving the craft-libs pin means copying the new fork revision and applying both again.

- With git's `url.<ssh>.insteadOf https://github.com/` set, cargo's built-in git cannot fetch the
  fork: fetch once with `CARGO_NET_GIT_FETCH_WITH_CLI=true`.
- The rest of craft-libs (craft-ui, craft-settings, craft-ipc) is not used. craft-ui brings in
  crates that craft-libs builds with path patches a consumer cannot copy; `settings.json` and the
  single-instance socket are zalor's own small versions.

## Vietnamese input

Input methods work in one of three ways, and the app has to take all three:

1. Pre-edit (marked text): fcitx5 and ibus by default, macOS Telex/VNI.
2. Surrounding text: ibus-bamboo and fcitx5-unikey in that mode, macOS press-and-hold. Needs the
   fork.
3. Backspace emulation: Unikey and EVKey on Windows, ibus-bamboo's fake key events on X11.

On X11, winit speaks XIM only, so the desktop must set `XMODIFIERS`; fcitx5 works over it better
than ibus. On Wayland it uses `zwp_text_input_v3`: do not force the X11 backend in a launcher.
The composer keeps one persistent widget id, so that focusing again does not reset a
composition, and Enter does not send while a pre-edit is active.

**Not yet run** (needed before input can be called done): type `Tiếng Việt có dấu: ươ, Ư, ỗ, ặ, đ`
and edit inside a word on GNOME Wayland with ibus-bamboo (both modes), KDE Wayland with
fcitx5-unikey and fcitx5-bamboo, X11 with fcitx5-unikey, Windows 11 with Unikey and EVKey, and
macOS Telex. If X11 is not good enough, document "use Wayland".

## Fonts

`zalor-ui` bundles Inter (Regular, and SemiBold subset for names and titles), first in the
proportional family because egui's own face lacks some Vietnamese letters
(`fonts::tests::inter_alone_covers_vietnamese`), Phosphor for icons, and Noto Color Emoji
(COLRv1) for colour emoji, with egui's monochrome emoji as the fallback.

## Desktop integration

All in `apps/zalor`, with one hook module in `zalor-ui` (`shell/`: `DesktopHooks`,
`ShellRequest`, `ShellStatus`, `MessageNotice`), so the app crate needs no egui.

- Single instance and command line: [launch.md](launch.md).
- Tray: `ksni` (no GTK) on Linux, `tray-icon` on Windows and macOS. On an X11 session with no
  `StatusNotifierItem` host, zalor's own `XEmbed` icon instead ([linux.md](linux.md)). Without
  either (GNOME without AppIndicator) close-to-tray turns itself off; a host that appears later gets the icon,
  and a window hidden in a tray that goes away is shown again.
- Notifications and settings: [settings.md](settings.md). Sessions and service managers:
  [linux.md](linux.md).
- Start guard: a marker file is written at launch and removed once the window has painted; if it
  is still there, the next start runs in safe mode (`--safe-mode`).

## The window's life

With close-to-tray on, closing the window destroys or unmaps it while the process, tray,
notifier, model thread and client keep running; showing it again finds the same `State` and the
same `UiApp` (drafts, scroll positions). egui's context, fonts and GPU device are not rebuilt.

- Wayland, Windows, macOS: eframe runs a windowless root (a fork feature) and the UI is a
  viewport declared only while the window is open. Nothing relies on minimise, which tiling
  compositors ignore.
- X11 and XWayland, or when the windowless root cannot start (a GPU that needs a surface): the
  root viewport is the window, and closing unmaps it. A windowed root on Wayland cannot be
  hidden, so there closing quits.
- Leaving `run_native` on close and entering it again was rejected: nothing would pump the main
  thread between runs, where the Windows and macOS tray lives.
- The state machine is `crates/zalor-ui/src/app/lifecycle.rs`.
- The open chat counts as read only while the window exists, is shown and has focus
  (`State::set_attended`): otherwise a message there counts as unread, gets no receipt and is
  notified.
