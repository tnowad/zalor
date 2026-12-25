# The chat cache

The cache is what makes start-up instant: the chat list, names, hidden set and the newest 68
messages of up to 1000 conversations, read before the window opens. Code:
`crates/zalor-backend/src/cache/`.

Older messages are kept in the message history ([history.md](history.md)), which the same writer
fills.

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

A file name is the MD5 of a random salt (kept in `index`) and the conversation id. It is valid on
every system, which an id is not (`u:1`), and a list of the names (a log, a file manager's
recents) says nothing about who the account talks to. It protects nothing from whoever reads the
files: the salt and the ids are in them. Files are 0600 and folders 0700 on Linux and macOS;
Windows and Android rely on the data folder being the user's or the app's own. Symbolic links
are not followed.

## Writing

The writer sleeps until the model says something changed (`State::on_change`), waits 2 s and
writes, so a crash loses at most what it lost before and an idle app does nothing. It writes only
the files whose content differs from what is on disk, and looks again at everything when a file
is no longer the size it wrote. Each file is written beside itself and renamed; `index`, `rows`
and `people` change rarely and are also synced. A clean exit writes the rest; so does the Android
app when it is paused. A write that fails is tried again after 2 s.

Conversation files are written beside themselves, synced together in batches of 64 and then
renamed; the folders are synced once at the end of the write. One new message costs one file
sync and one folder sync (Windows has no folder sync; NTFS journals names): on a heavy account on
an ext4 SSD about 15 ms in the background for one message, 0.15 s for 200 changed conversations.

The order keeps a crash at any point harmless: stub and `index` first (the hidden set is never
older than the chats), then `people`, changed conversations, then files of removed
conversations, then `rows`, then the files of conversations that moved into `rows`. Between the
last two steps the old file of such a conversation still wins over its new row. A full disk
leaves the old files.

The writer holds one lock from its look at the model to its last file, and sign-out and
"Remove other accounts' data" remove under it. A signed-out account is not written again until
it signs in. A sign-in takes the same lock, so between the steps of a write (and between batches
of conversation files) the writer lets whoever is waiting go first; if anything was removed
meanwhile it stops there and the next write reads the folder again. The order above is what
keeps a folder written only part of the way harmless.

The Media Box settings, collections and notes are in `organizer`, written after `index`. It is a
file of its own so that an earlier version, which writes `index` anew, leaves it in place.
Folders, their order, the archive and snoozes are in `arrangement`, for the same reason.

## Queue cursors

A mark (`docs/re/delivery.md`) is called only after a write that covers it has succeeded: the
conversation files, `index`, `rows`, `people` and the folders are on the disk, and during the
move from a single file, the stub is in place. A power cut therefore leaves no empty or torn file
whose messages the server was told to drop. Marks of what will not be written (signed out,
account data dropped) are never called.

## Reading

`index` first, then `rows`, `people` and the conversation files (on several threads). A file
that cannot be understood is renamed to `<name>.unreadable` and costs what it holds; if that
is `index`, the whole folder is set aside.

## Deleting

The files go when the user signs out (`State::signed_out_by_user`), and through "Remove other
accounts' data"; both also take what was set aside. A session that cannot be used (a locked
keyring, an expired or rejected login) deletes nothing.

When another account takes over, what this one had is written at once, as any write; messages
that could not be applied go to `set-aside/` first (docs/accounts.md).

When the account signs in again, or after another account, its folder is read back into the
model before anything is written, and what the writer remembered of it is forgotten (the key is
the account and `State::data_epoch`). After `zalor logout` in a terminal the next start shows
nothing of that account.

When a disappearing message expires, or a message is recalled or deleted, its conversation file
and `rows` are written without it, and every copy that was set aside and could hold its text is
removed: that conversation's own copies, and any other copy (of `rows` or of a whole cache) that
names the conversation or cannot be read. This happens once per conversation each time the
folder is opened (`State::expired_in`). Temporary files of an interrupted write are removed at
the next start or when the folder is next opened.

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

An earlier version starts empty, and its file is taken as the newest. What is nowhere else is
taken over from the folder: stars (kept on this computer only) and 1-1 messages (no history on
the server, and their queue cursors have passed them). Group messages are fetched again.
Disappearing messages whose time is over and messages recalled since stay gone; a 1-1 message
or chat deleted in the earlier version can come back.

A backup archive still holds the chat cache as one `chat-cache/<uid>.json` document. A restore
into the signed-in account goes into the running app, which saves it.

## Limits

- Start-up opens up to about 1000 files.
- The text of an expired or recalled message stays in a set-aside copy until a running zalor
  hears of it; one that expired or was recalled in an earlier run is not looked for again.
- A damaged `chat-cache.json` of the earliest versions, set aside, stays until a message of a
  conversation it names is expired, recalled or deleted: it names no account to remove it with.
- A change to names rewrites `people` (about 1 MiB on a heavy account).
- After a sign-out with an earlier version, the folder stays on disk (set aside) until the
  account signs out again here or "Remove other accounts' data" is used.
- Downgrading to 0.1.0, which knows only `chat-cache.json`, and signing out there leaves the
  folder; upgrading again shows that account's cache.
- Start-up with 1000 cached conversations (18 MiB) takes about 0.2 s on a desktop with two
  cores, and reads about 1000 files (measured: `perf_heavy_account`).

## A message that panics

A panic while a message is applied would otherwise come back at every start: the queue sends the
message again, or the cache hands it back. It is caught where it happens
(`zalor-model/src/state/guard.rs`): what the message changed is undone and the other messages go
on as usual, so their queue cursor is saved.

- A message that arrived, or a cached one that panics while it is restored, is written to
  `set-aside/<n>.json` in the account's folder (at most 2048 files and 16 MiB, the newest)
  before anything is acknowledged. One that panics while the client still parses it is kept
  there as it came. Nothing reads them back yet. They go away with the account, and when a
  message of their conversation is recalled, deleted or disappears.
- A banner says how many messages could not be shown, and how many older ones were dropped to
  stay within those limits.
- One in a page of history is left out and counted; the server still has it.
- A cache file that panics the parser is renamed (`.unreadable`), like any damaged file.
- A row that panics while the chat is drawn says "This message can't be shown". The chat list,
  search results, pinned and starred messages and notifications have no such guard.

A panic in another kind of event is logged and that event is skipped. The guard needs
`panic = "unwind"`: the build fails with `abort`, except for the web, which has no queue that
sends a message again. Aborts are not caught: a stack overflow (the nesting of what is parsed
from a message is bounded) or running out of memory.
