# Linux: the session, the network and service managers

zalor runs the same way under any init system. Everything below is found at run time from the
environment and the buses. Nothing depends on systemd being PID 1, and anything that is missing
is simply skipped. The unread count for status bars (Waybar, Polybar, i3blocks) is in
[bars.md](bars.md).

| What | Where it comes from | Without it |
| --- | --- | --- |
| Clean quit on `SIGTERM`, `SIGINT`, `SIGHUP` | the kernel (`src/startup/signals.rs`) | n/a |
| Reconnect at once after a suspend | `org.freedesktop.login1` `PrepareForSleep` (systemd-logind or elogind, `src/system/session.rs`) | the client notices the wall clock jumping, within 5 s |
| Reconnect when the network comes back | `org.freedesktop.portal.NetworkMonitor`, else `NetworkManager` `State` (`src/system/network.rs`) | the client retries on its own schedule |
| Save before shutdown | a logind *delay* inhibitor plus `PrepareForShutdown` | `SIGTERM` at the end of the session does the same |
| Lock with the screen | logind session `Lock` and `LockedHint`; `org.freedesktop.ScreenSaver` / `org.gnome.ScreenSaver` `ActiveChanged` | the app lock stays manual (Ctrl+L) |
| Readiness, status, watchdog | `NOTIFY_SOCKET` (`sd_notify`), or `--ready-fd N` / `ZALOR_READY_FD` (`src/service.rs`) | nothing is sent |
| Log priorities | `JOURNAL_STREAM` matching stderr (`src/startup/logging.rs`) | the plain `env_logger` format |
| Start at login | a systemd user unit, else the XDG autostart entry (`src/startup/autostart.rs`, [settings.md](settings.md#start-at-login)) | n/a |

## The tray

zalor shows its icon in one of two kinds of tray, never both
(`apps/zalor/src/tray/linux.rs`):

| Tray | Bars | Used |
| --- | --- | --- |
| `StatusNotifierItem` (D-Bus) | KDE, Xfce, Cinnamon, Waybar and most Wayland bars, GNOME with the `AppIndicator` extension | whenever a watcher with a host is on the session bus |
| `XEmbed` (`_NET_SYSTEM_TRAY`, `src/tray/xembed.rs`) | i3bar, Polybar, stalonetray, trayer and other old X11 trays; `snixembed` is not needed | only in an X11 session (`DISPLAY` set, no `WAYLAND_DISPLAY`) with no such host |

On the `XEmbed` icon, a left click shows or hides the window and a right click opens a menu zalor
draws itself (Escape, the arrows and Enter work too): show or hide, the unread chats, do not
disturb, mute all and Quit. The other switches of the `StatusNotifierItem` menu are in Settings.
There is no tooltip. The menu is set in the bundled Inter, so CJK letters and emoji in a chat's
name show as boxes.

Either icon counts for close-to-tray and `--minimized`. zalor follows a tray manager or panel that
restarts, and moves the icon when a `StatusNotifierItem` host appears or leaves. With neither,
close-to-tray turns itself off and a hidden window is shown again. A tray that comes up only after
zalor gets the icon then, but a `--minimized` start has shown the window by that time.

To try the `XEmbed` side on a private X server:

```sh
ZALOR_TEST_X11_DISPLAY=:99 dbus-run-session -- cargo test -p zalor tray::platform -- --ignored \
    --skip hold_the_icon --test-threads=1
```

## Signals

The first `SIGTERM`, `SIGINT` or `SIGHUP` takes the same path as Quit in the tray: the window
state, the settings and the chat cache are written, and the client closes the realtime socket. If
the window does not take the request within 3 seconds, the shell's quit watchdog ends the process.
A second signal exits immediately with status 128 + the signal number.

## systemd

"Start zalor when I log in" writes `~/.config/systemd/user/zalor.service` and enables it when
`systemctl --user is-active graphical-session.target` succeeds. That is true on GNOME, KDE Plasma
and other sessions that start through systemd, and false on most bare window-manager sessions, which
then get the XDG entry alone. With the unit the entry is written as well, as a fallback that stands
aside when the unit starts ([settings.md](settings.md#start-at-login)). The unit:

- is `Type=notify`: it is active once zalor is up. While it runs, `systemctl --user status zalor`
  shows `Online`, `Connecting`, `Connection lost; reconnecting` or `Signed out`.
- has `WatchdogSec=60s`. The client loop beats every 5 seconds and a ping goes out only after a
  beat, so a hung zalor is killed and restarted (`Restart=on-failure`).
- is `PartOf=` and `Requisite=` `graphical-session.target`, so it stops with the session and never
  starts outside one.
- stops with `SIGTERM` to zalor itself (`KillMode=mixed`), which saves and quits as above.

Its first line marks it as written by zalor. A `zalor.service` without that line is the user's own,
and the setting leaves it alone. To write your own unit, keep `Type=notify` (or use
`Type=exec`) and let the session export `DISPLAY`/`WAYLAND_DISPLAY` to the user manager
(`systemctl --user import-environment` or `dbus-update-activation-environment --systemd`).

Logs: `journalctl --user -u zalor`, and `-p warning` for warnings and errors only. When zalor
starts from the XDG entry on a systemd desktop, its unit is named after the desktop file instead
(`app-io.github.tnowad.Zalor@autostart.service` or an `app-…scope`).

## Sway, i3 and other bare window managers

These do not read `~/.config/autostart` themselves, and most do not start
`graphical-session.target`. "Start zalor when I log in" then writes files that nothing reads until
the session does one of the following. zalor does not edit a window manager's configuration.

- Run the XDG entries with [`dex`](https://github.com/jceb/dex) (keep the setting on). In
  `~/.config/sway/config`:

  ```
  exec dex --autostart --environment sway
  ```

  i3's default configuration already has `exec --no-startup-id dex --autostart --environment i3`,
  which works once `dex` is installed.
- Or start zalor from the configuration (turn the setting off):

  ```
  exec zalor-desktop --minimized
  ```

- Or have the session start `graphical-session.target` (for example with uwsm, or sway-systemd),
  then switch the setting off and on so the unit is written.

A tray icon needs a bar with a tray: StatusNotifierItem (swaybar, Waybar), or on X11 also
`XEmbed` (i3bar, Polybar), see [the tray](#the-tray). `--minimized` leaves the window open
without one. A bar can also show the unread count as text ([bars.md](bars.md)).

## Without systemd

elogind provides the same `org.freedesktop.login1` interface, so sleep, shutdown and the lock work
on `OpenRC`, runit, s6 and dinit systems that run it. The network portal does not need
`NetworkManager`.

Start at login uses the XDG autostart entry, which the desktop or session starter reads. To
supervise zalor with your init system's user services instead, start it with `--minimized` and
give it the graphical session's environment (`DISPLAY` or `WAYLAND_DISPLAY`,
`DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR`). Turn "Start zalor when I log in" off so it does
not start twice; a second start would only hand over to the first and exit. The definitions below
are starting points to adapt. The binary is `/usr/bin/zalor-desktop` in the distribution packages.

**s6 / s6-rc / 66**: readiness through `notification-fd`.

```sh
# zalor/run
#!/bin/sh
exec 2>&1
exec zalor-desktop --minimized --ready-fd 3
```

```
# zalor/notification-fd
3
```

**dinit** (user service, `~/.config/dinit.d/zalor`):

```ini
type = process
command = /usr/bin/zalor-desktop --minimized
ready-notification = pipevar:ZALOR_READY_FD
restart = on-failure
```

**runit** (a user `runsvdir`, for example from turnstile): no readiness protocol.

```sh
# zalor/run
#!/bin/sh
exec 2>&1
exec zalor-desktop --minimized
```

**`OpenRC`** (user services, `OpenRC` 0.60 or later): no readiness protocol.

```sh
#!/sbin/openrc-run
description="zalor, an unofficial Zalo client"
supervisor=supervise-daemon
command=/usr/bin/zalor-desktop
command_args="--minimized"
respawn_delay=5
```

All of them stop zalor with `SIGTERM`, which saves and quits.

## Flatpak and Snap

Inside Flatpak, the network portal and the session bus work as on the host. The system bus
(logind) is not reachable unless the manifest allows `--system-talk-name=org.freedesktop.login1`,
and without it a resume is noticed by the clock check. Start at login uses the Background portal
([settings.md](settings.md#start-at-login)).
