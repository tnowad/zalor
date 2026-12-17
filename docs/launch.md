# Launching zalor: single instance, links, files, desktop actions

Code: `apps/zalor/src/single_instance.rs` (the hand-off), `apps/zalor/src/launch.rs` (what a
command line means), `crates/zalor-ui/src/send_to.rs` (the "Send to..." dialog),
`ShellRequest::{Raise, Launch}` in `crates/zalor-ui/src/shell.rs`.

## Single instance

One zalor per user. The first launch takes `$XDG_RUNTIME_DIR/zalor/zalor.lock` and listens on
`zalor.sock`. A later launch sends its activation token and its command line over that socket,
waits for `ok` and exits. The running instance raises its window and carries out the command line.
This is a private socket, not a D-Bus name: it needs no session bus, works the same on
Windows and macOS, and cannot be "stolen" by another program owning a name. The cost is that the
desktop cannot D-Bus-activate zalor (`DBusActivatable`); a launcher always starts the binary,
which then hands off, so the user sees the same result.

## Command line

| Argument | Effect |
| --- | --- |
| `https://zalo.me/g/<id>`, `zalo://...g/<id>` | The "Join group" dialog with the link filled in. |
| `https://zalo.me/<phone>`, `.../phone/<phone>` | The add-friend page with the number looked up (Message or Add friend). `0...`, `84...` and `+84...` all work. |
| `zalo://creategroup` | The new-group dialog. |
| `/path/file`, `file:///path/file` | A "Send to..." picker, then the files are sent like dropped ones. Directories and missing files are skipped; at most 50. |
| `--new-message` | The chat list with the search box focused. |
| `--toggle-mute` | Silences message notifications for 1 hour, or lifts the mute. Stored as `muted_until_ms` in `settings.json`. Calls still ring. |
| `--quit` | Quits the running instance. |
| `--minimized` | Start hidden in the tray. On a second launch it alone changes nothing (autostart does not steal focus). |

Links and files wait until the account is signed in (a first launch with a link on the QR login
screen runs it after login). `zalo.me` and `zaloapp.com` are accepted, like the original client
(`doActionWithUri` in its `compact-app-pc` bundle). The original's `/alias/<name>` form needs the
friend cache and is not handled.

## Desktop files (`packaging/linux`)

- `io.github.tnowad.Zalor.desktop`: `Exec=zalor-desktop %U`, `MimeType=x-scheme-handler/zalo;`
  and the actions New message, Mute notifications for 1 hour, Quit.
- `io.github.tnowad.Zalor.OpenWith.desktop`: `NoDisplay=true`, `Exec=zalor-desktop %F` and the common
  file types, so zalor is offered under "Open with" without becoming the default viewer of PDFs or
  pictures. Installed by `install-files.sh` and the deb and rpm assets.

## Start on login

Settings, General: "Start zalor when I log in" writes (or removes)
`~/.config/autostart/io.github.tnowad.Zalor.desktop`; "Start minimised" adds `--minimized`. See
`settings.md`.

## Wayland focus

winit's `focus_window` does nothing on Wayland, and the xdg-activation token a second launch
(`XDG_ACTIVATION_TOKEN`) or a notification server (`ActivationToken` signal) provides can only be
applied by winit at window creation, which the eframe fork reads for the first window only
(`FailedOpens::startup_token`). So an external token cannot be applied to an existing window
without a change to that fork (for example a `Frame` or `ViewportCommand` call that runs
`WindowExtWayland::activate_with_token`, which the winit fork already has). What zalor does now:

- The first launch's own `XDG_ACTIVATION_TOKEN` is applied by eframe to the first window.
- A second launch raises the window: closed to the tray, a new window is created (compositors
  normally focus a new window); open but unfocused, it asks for attention
  (`xdg_activation` urgency through `RequestUserAttention`), which most compositors show as an
  urgent window, and some focus.
- The token is passed along and logged, ready for the day the fork can use it.
