# The `zalor` command line tool

Unofficial, like the app: use a throwaway account (see the warning in the
[README](../README.md)). From a source tree, `cargo run -p zalor-cli -- <command>`.

```sh
cargo run -p zalor-cli -- login            # QR login, saves the session
cargo run -p zalor-cli -- whoami           # stored session, no network
cargo run -p zalor-cli -- chats            # also: me, friends, groups, history
cargo run -p zalor-cli -- sync             # copy history (1-1 too) from the phone; confirm there
cargo run -p zalor-cli -- history --user ID   # 1-1 history from the synced copy (--group ID: server)
cargo run -p zalor-cli -- tail             # follow realtime events (takes over Web/PC)
cargo run -p zalor-cli -- logout           # delete the local session
ZALOR_BACKUP_KEY=... ./target/release/zalor backup decrypt backup.zbak out/
```

`zalor --help` and `zalor <command> --help` list every option (`login --dry-run` prints the
first request without touching the network).

Commands that change state (each takes `--user ID` for a 1-1 chat or `--group ID`). The 1-1,
receipt, reaction and recall calls follow the official PC client but have not been confirmed on
the wire yet ([docs/re/api-verification.md](re/api-verification.md)); on failure they print
the server's `error_code` and message.

```sh
zalor send --user ID hello there           # prints the msgId and cliMsgId of the sent message
zalor typing --user ID                     # "typing..."
zalor read --user ID                       # read receipts for the newest synced messages
zalor react --user ID --msg MSG_ID --icon heart   # type from the stored message, or --type
zalor recall --user ID --msg MSG_ID        # your own message; error 211 = refused/too old
```
