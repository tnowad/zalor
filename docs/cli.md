# The `zalor` command line tool

Unofficial, like the app: use a throwaway account (see the warning in the
[README](../README.md)). From a source tree, `cargo run -p zalor-cli -- <command>`.

```sh
cargo run -p zalor-cli -- login            # QR login, saves the session
cargo run -p zalor-cli -- whoami           # stored session, no network
cargo run -p zalor-cli -- chats --unread   # from this device; --online asks Zalo
cargo run -p zalor-cli -- history --user ID --since 2026-01-01 --contains invoice
cargo run -p zalor-cli -- search invoice   # every chat on this device
cargo run -p zalor-cli -- export --group ID -o export.zip --ask-password   # encrypted
cargo run -p zalor-cli -- sync             # copy history (1-1 too) from the phone; confirm there
cargo run -p zalor-cli -- tail             # follow realtime events (takes over Web/PC)
cargo run -p zalor-cli -- logout           # delete the local session
./target/release/zalor backup decrypt backup.zbak out/  # asks for the key
```

`zalor --help` and `zalor <command> --help` list every option (`login --dry-run` prints the
first request without touching the network).

**Passwords and keys.** The password of an encrypted export and the key of `backup decrypt`
can be given in four ways:

| | export password | backup key |
| --- | --- | --- |
| asked on the terminal, not shown | `--ask-password` (twice) | `--ask-key`, or give nothing |
| a file (line breaks at its end are dropped) | `--password-file PATH` | `--key-file PATH` |
| standard input | `--password-file -` | `--key-file -` |
| environment variable | `ZALOR_EXPORT_PASSWORD` | `ZALOR_BACKUP_KEY` |

`--password` and `--key` still work, with a warning: what is on the command line can be read by
other programs on the computer and stays in the shell's history. A prompt or a file named on
the command line is used instead of the variable.

```sh
pass show zalo-backup-key | zalor backup decrypt backup.zbak out/ --key-file -
```

**Reading is offline.** `chats`, `history`, `search` and `export` read the app's chat cache,
the synced history and the downloaded files, and connect only with `--online`. `me`, `friends`,
`groups`, `labels` and the commands below always connect. Hidden chats are left out unless
their PIN is given (`--hidden-pin` or `ZALOR_HIDDEN_PIN`, with `--online`); while it is not
known which chats are hidden, none is shown.

**Status bars.** `zalor bar` gives the running app's unread count to Waybar, Polybar, i3blocks and
scripts, without a network connection ([bars.md](bars.md)).

**Scripts.** `--json` documents are versioned ([export.md](export.md)). Exit codes: 0 done,
1 failed, 2 wrong arguments, 3 session expired, 4 not logged in, 5 nothing matched, 6 nothing
on this device (`--online` would ask Zalo), 7 hidden chat, 130 cancelled.

A build writes man pages and bash, zsh, fish and PowerShell completions to
`target/<profile>/share`; `packaging/linux/install-files.sh` installs them.

Commands that change state (each takes `--user ID` for a 1-1 chat or `--group ID`). The 1-1,
receipt, reaction and recall calls follow the official PC client but have not been confirmed on
the wire yet ([docs/re/api-verification.md](re/api-verification.md)); on failure they print
the server's `error_code` and message.

```sh
zalor send --user ID hello there           # prints the msgId and cliMsgId of the sent message
                                           # --without-timer-check: if the disappearing times cannot be read
zalor typing --user ID                     # "typing..."
zalor read --user ID                       # read receipts for the newest synced messages
zalor react --user ID --msg MSG_ID --icon heart   # type from the stored message, or --type
zalor recall --user ID --msg MSG_ID        # your own message; error 211 = refused/too old
```
