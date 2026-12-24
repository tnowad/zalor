# The message history on this device

The chat cache (`docs/chat-cache.md`) keeps the newest 68 messages of a conversation for an
instant start. The history keeps the rest: every message the client has seen, so that scrolling
up, jumping to a message, search and the shared media lists reach back past the cache. 1-1 chats
have no history endpoint, so for them this is the only copy besides the phone's.
Code: `crates/zalor-backend/src/cache/history/`; reading: `real/chat/local_history.rs`.

## Design

**Filling.** The model records each change to a message (`HistoryOp`): a message arriving
(live, a cloud page, a phone sync, an imported backup, an own send once the server has it), a
reaction, a recall, "delete for me", expiry, a deleted or left chat. The cache writer takes the
list with its look at the model and writes it in the same pass. It does not wait for a message
to fall out of the cache, so a message is durable as soon as the cache is, and a burst longer
than a window holds loses nothing. A queue cursor is committed only after both are on the disk
(`docs/re/delivery.md`); if the history cannot be written, nothing is acknowledged and the
writer tries again. A history that does not exist yet starts with what is loaded.

**Layout.** One folder per account and one per conversation, named like the chat cache's files
(a salted MD5), 0700, files 0600:

```
<data>/messages/<uid>/salt
<data>/messages/<uid>/<hash>/meta          per segment: size, time and id range, removed ids
<data>/messages/<uid>/<hash>/0000000001.seg   JSON lines: the conversation, then one per message
```

A segment is append-only until something in it changes, and takes at most 500 lines or about
128 KiB. A change (recall, delete, reaction, expiry) rewrites that one segment beside itself and
renames it, so removed text leaves the disk, as do set-aside copies of that conversation. A new
message is one append and one `fdatasync`. `meta` is written when a segment is added or
rewritten; a segment whose size differs from what `meta` says is read again, so a stale or lost
`meta` costs nothing. An interrupted append is cut off; a file with an unreadable line is set
aside (`.unreadable`) and its readable lines written again.

No database: the figures below do not call for one.

**Joined sources.** What a phone sync stored (`history/<uid>/`) is copied into the history when
a conversation is opened after the sync; imported and freshly synced messages pass through the
model and are recorded like any other. Ids removed here are remembered, so a copy from
elsewhere does not bring a message back.

**Reading.**

- A 1-1 chat pages from the history (50 at a time; 500 loaded messages stay the usual window,
  and the open chat keeps what was paged back to until it is left).
- A group pages from the server as before. When a request fails or comes back empty, the history
  answers instead.
- A jump (search result, star, notice, pin) to a message older than what is loaded reads
  everything from it on.
- Global search reads every segment, as well as the synced copy's index.
- The shared photos, files and links lists are of the loaded messages; "Load older messages"
  pages the history.

**Limits.** Settings, Data & storage, "Message history": at most 256 MB, 1 GB (default), 4 GB or
everything, and 30 days, 1 year, 3 years or everything (default). The oldest segments go first,
and what a limit removed is not stored again. They are applied when the writer starts, after 4
MiB were added and when a new limit is first seen. The page shows the size. Sign-out and "Remove
other accounts' data" remove the folder.

## Privacy

Hidden chats are stored like any other and left out of search while hidden; they cannot be
opened without the PIN. The files are protected as the chat cache's are: by their permissions,
not by encryption. Disappearing messages carry their time: they are not read once it is over and
are removed from the disk at the next limit check, or at once when a running app sees them go.

## Cost

`perf_heavy_account`, 100 000 messages in one chat (ext4 SSD, release):

| | |
|---|---|
| PERF_TABLE | |

## Not done

- Media are not kept by the history: it holds their addresses.
- "Go to date" has no screen yet.
- The in-chat search bar looks in the loaded messages only.
- A group's page from the history can have holes where this device missed messages; the server's
  pages have none.
- When the server says a group has nothing older, what this device holds beyond that is not
  asked for.
- A backup archive holds the chat cache, not the history.
- A recall that arrives before its message and is not followed by it leaves only the id.
