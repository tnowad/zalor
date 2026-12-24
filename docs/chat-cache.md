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

The writer looks at the model every 2 s, so a crash loses at most what it lost before. It
writes only the files whose content differs from what is on disk. Each file is written beside
itself and renamed; `index`, `rows` and `people` change rarely and are also synced. A clean
exit writes the rest; so does the Android app when it is paused.

The order keeps a crash at any point harmless: stub and `index` first (the hidden set is never
older than the chats), then changed conversations, then files of removed conversations, then
`rows`, then the files of conversations that moved into `rows`. A full disk leaves the old
files; the writer tries again.

## Reading

`index` first, then `rows`, `people` and the conversation files (on several threads). A file
that cannot be understood is renamed to `<name>.unreadable` and costs what it holds; if that
is `index`, the whole folder is set aside.

## Deleting

The files go when the user signs out, and through "Remove other accounts' data". The next
sign-out also takes what was set aside.

## Earlier versions

`chat-cache/<uid>.json` was the whole cache. A file that still is one is the newest state: it
is restored, written into the folder, read back, and only then replaced by the stub. An
interrupted move starts over. `chat-cache.json`, older still, is moved the same way.

The stub is what an earlier version finds: it cannot read it as a cache, so it starts with an
empty list and writes its own file, which the next run of this version takes as the newest.
`zalor chats` of either version reads the hidden set from it. An earlier version that removes
the account (sign-out, "Remove other accounts' data") removes the stub; a folder without its
stub is therefore removed at the next start.

## Limits

- Start-up opens up to about 1000 files.
- A change to names rewrites `people` (about 1 MiB on a heavy account).
- A power cut can leave a conversation file empty on some file systems; it is set aside and
  the conversation is fetched again.
