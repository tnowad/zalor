# Status bars: the unread count in Waybar, Polybar, i3blocks and others

`zalor bar` writes the unread count of the running desktop app. Linux only.

It asks the app over the D-Bus session bus. It opens no network connection, reads no session or
chat file, and never carries message text. It shows nothing while the app is not running or is
signed out, and with `--follow` it picks the count up again when the app comes back.

```text
zalor bar [--format text|waybar|polybar|i3blocks|json] [--follow] [--hide-zero] [--prefix TEXT]
zalor bar --toggle
```

- `--follow` keeps running and writes a line at each change.
- `--prefix TEXT` goes before the count, and is left out when there is nothing to show. Use it
  for an icon or a label, so that no bare label is left behind while the app is closed.
- `--hide-zero` also shows nothing while there is nothing unread.
- `--toggle` shows or hides the window, as a click on the tray icon does.

The count is the tray's: a muted chat counts only when you are mentioned.

**Chat names.** The Waybar tooltip and the `json` format list up to five unread chats by name, but
only while message previews are on for notifications in Settings (the preview switch and both
the one-to-one and group switches). Behind the app lock only the count is given. Any program of
your desktop session can ask the app for this, as it can for the tray's menu.

The command is the `zalor` CLI, which the deb, rpm, Arch and Flatpak packages install. The
AppImage starts the app only. Inside Flatpak, write
`flatpak run --command=zalor io.github.tnowad.Zalor bar ...` wherever `zalor bar ...` stands
below.

## Waybar

In `config.jsonc`, then add `"custom/zalor"` to one of the `modules-*` lists:

```jsonc
"custom/zalor": {
    "exec": "zalor bar --follow --format waybar --prefix 'Zalo '",
    "return-type": "json",
    "on-click": "zalor bar --toggle",
    "restart-interval": 5
}
```

The CLI escapes the markup itself: do not set `"escape": true`. `class` and `alt` are one of
`unread`, `read`, `locked`, `signed-out`, `stopped`, for `style.css`:

```css
#custom-zalor.unread { font-weight: bold; }
```

## Polybar

```ini
[module/zalor]
type = custom/script
exec = zalor bar --follow --format polybar --prefix "Zalo "
tail = true
click-left = zalor bar --toggle
```

## i3blocks

A left click shows or hides the window.

```ini
[zalor]
command=zalor bar --follow --format i3blocks --prefix "Zalo "
interval=persist
format=json
```

## i3status (i3bar, swaybar)

i3status cannot run a command itself. With `output_format = "none"` in the `general` section of
its configuration, this script puts the count before its line; use it as `status_command`. The
count follows at i3status's own interval.

```sh
#!/bin/sh
i3status | while read -r line; do
    zalo=$(zalor bar --hide-zero --prefix 'Zalo ')
    printf '%s\n' "${zalo:+$zalo | }$line"
done
```

## Others

Anything that runs a command and shows its output takes the plain form, for example xfce4's
generic monitor, yambar or tmux:

```sh
zalor bar --prefix 'Zalo '            # once
zalor bar --follow                    # a line at each change
```

For eww or a script of your own, `--format json` gives every field:

```text
{"chats":[{"count":2,"name":"..."}],"locked":false,"running":true,"signed_in":true,"unread":2}
```

```lisp
(deflisten zalor `zalor bar --follow --format json`)
```

## The D-Bus interface

The app owns `io.github.tnowad.Zalor.Status` while it runs. The object
`/io/github/tnowad/Zalor/Status` has the interface `io.github.tnowad.Zalor.Status1`:
`Status() -> s` (the JSON without `running`), the signal `Changed(s)` and `Toggle()`.
