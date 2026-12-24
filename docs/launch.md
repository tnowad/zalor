# Launching zalor: single instance, links, files, desktop actions

Code: `apps/zalor/src/startup/single_instance.rs` (the hand-off), `apps/zalor/src/startup/launch.rs` (what a
command line means), `crates/zalor-ui/src/messages/send_to.rs` (the "Send to..." dialog),
`ShellRequest::{Raise, Launch}` in `crates/zalor-ui/src/shell/mod.rs`.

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
| `https://zalo.me/<phone>`, `.../phone/<phone>` | After a question showing the number (it is sent to Zalo), the add-friend page with it looked up (Message or Add friend). `0...`, `84...` and `+84...` all work. |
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

winit's `focus_window` does nothing on Wayland; a client takes focus only by presenting an
xdg-activation token the compositor issued. The eframe fork applies only the launch's own
`XDG_ACTIVATION_TOKEN`, to the first window. For later tokens zalor does it itself, with no fork
change (`crates/zalor-ui/src/shell/activation.rs`): eframe's `NativeOptions::viewport_hooks` tells it each
window's `wl_display` and `wl_surface` pointers, and it binds `xdg_activation_v1` on that display
and calls `activate(token, surface)`. Where the tokens come from:

- A second launch (launcher, `zalo:` link, "Open with"): `XDG_ACTIVATION_TOKEN` travels over the
  single-instance socket and is applied with the `Raise` (`launch::token_request`).
- A notification click: the server emits `ActivationToken(id, token)` just before
  `ActionInvoked`; `notify::dbus::TokenBook` keeps it by notification id (10 s, single use) and the
  click waits up to 250 ms for it. mako, KDE and GNOME send it.
- The tray (StatusNotifierItem `Activate` has no token), KRunner (`Run`) and GNOME search
  (`ActivateResult`: timestamp only) pass none, and a client can only request a token with an
  input serial from its own surface, which it does not have in the background. Those still ask for
  attention (`RequestUserAttention`: urgency, which some compositors turn into focus). A window
  that was closed to the tray is recreated, and compositors normally focus a new window.
- X11: `Focus` works (`focus_window`); tokens are not used.
