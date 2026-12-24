# The chat cache

The cache is what makes start-up instant: the chat list, names, hidden set and the newest 68
messages of up to 1000 conversations, read before the window opens. Code:
`crates/zalor-backend/src/cache/`.

## Why a folder per account

It was one JSON file, rewritten whole. A heavy account (2000 chats, 10 000 people, 1000 cached
conversations) made that 18 MiB every 2 s while messages arrived. Two layouts were considered:

- **A folder with one file per conversation.** One new message rewrites one file of about
  15 KiB. A damaged file costs one conversation. No compaction, no replay.
- **An append-only log with compaction.** Fewer bytes per message, but it needs record
  framing, checksums, torn-tail handling and a compaction that rewrites the whole 18 MiB.

The first is simpler and already small enough, so it is used. No database.

## Layout

```
chat-cache/<uid>.json        stub: {"format":"folder","hidden":[...]}
chat-cache/<uid>/            0700
    index                    account, hidden set, starred, notices, disappearing-message ttls
    rows                     the chat-list rows of conversations without a file of their own
    people                   names and avatar urls
    <32 hex digits>.chat     one conversation: its row, segment, mention mark, ttls, messages
```

A file name is the MD5 of a random salt (kept in `index`) and the conversation id, so it names
no contact, group or id; it is valid on every system. All files are 0600. Symbolic links are
not followed.

## Writing

The writer sleeps until the model says something changed (`State::on_change`), waits 2 s and
writes, so a crash loses at most what it lost before and an idle app does nothing. It writes only
the files whose content differs from what is on disk, and looks again at everything when a file
is no longer the size it wrote. Each file is written beside itself and renamed; `index`, `rows`
and `people` change rarely and are also synced. A clean exit writes the rest; so does the Android
app when it is paused. A write that fails is tried again after 2 s.

The order keeps a crash at any point harmless: stub and `index` first (the hidden set is never
older than the chats), then `people`, changed conversations, then files of removed conversations, then
`rows`, then the files of conversations that moved into `rows`. A full disk leaves the old
files.

## Reading

`index` first, then `rows`, `people` and the conversation files (on several threads). A file
that cannot be understood is renamed to `<name>.unreadable` and costs what it holds; if that
is `index`, the whole folder is set aside.

## Deleting

The files go when the user signs out (`State::signed_out_by_user`), and through "Remove other
accounts' data"; both also take what was set aside. A session that cannot be used (a locked
keyring, an expired or rejected login) deletes nothing.

When the account signs in again, or after another account, its folder is read back into the
model before anything is written, and what the writer remembered of it is forgotten (the key is
the account and `State::data_epoch`). After `zalor logout` in a terminal the next start shows
nothing of that account.

When a disappearing message expires, its conversation file and `rows` are written without it,
and every copy that was set aside and could hold its text is removed: those of that file and of
`rows`, and those of the whole cache. This lasts while the account stays loaded
(`State::expired_in`). Temporary files of an interrupted write are removed when the folder is
next opened.

## Earlier versions

`chat-cache/<uid>.json` was the whole cache. A file that still is one is the newest state: it
is restored, written into the folder, read back, and only then replaced by the stub. An
interrupted move starts over. `chat-cache.json`, older still, is moved the same way.

The stub is what an earlier version finds: it cannot read it as a cache, so it starts with an
empty list, and what it then writes there is taken as the newest by the next run of this
version. `zalor chats` of either version reads the hidden set from it. An earlier version that
removes the account's file (sign-out, "Remove other accounts' data", and in some versions a
session that failed) removes the stub. A folder without its stub is then set aside as
`<uid>.unreadable` at the next start: nothing of it is shown, and it is deleted with the
account's other files.

A backup archive still holds the chat cache as one `chat-cache/<uid>.json` document. A restore
into the signed-in account goes into the running app, which saves it.

## Limits

- Start-up opens up to about 1000 files.
- An expired message's text stays in a set-aside copy until the message has been swept by a
  running zalor; after one expiry, unrelated set-aside copies of the whole cache go too.
- A change to names rewrites `people` (about 1 MiB on a heavy account).
- After a sign-out with an earlier version, the folder stays on disk (set aside) until the
  account signs out again here or "Remove other accounts' data" is used.
- A power cut can leave a conversation file empty on some file systems; it is set aside and
  the conversation is fetched again.
