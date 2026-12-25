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
writer tries again. A history that does not exist yet starts with what is loaded; until that
first write is complete (file `seeded`) it is made again at the next start, so it can be
interrupted at any point.

**Layout.** One folder per account and one per conversation, named like the chat cache's files
(a salted MD5), 0700, files 0600:

```
<data>/messages/<uid>/salt
<data>/messages/<uid>/seeded              the first write is complete
<data>/messages/<uid>/lock                held while writing
<data>/messages/<uid>/limits              the limits the user chose for it
<data>/messages/<uid>/cleared             a second copy of each chat's "cleared before"
<data>/messages/<uid>/<hash>/meta          per segment: size, time and id range, removed ids
<data>/messages/<uid>/<hash>/0000000001.seg   JSON lines: the conversation, then one per message
```

A segment is append-only until something in it changes, and takes at most 500 lines or about
128 KiB. A change (recall, delete, reaction, expiry) rewrites that one segment beside itself and
renames it, so removed text leaves the disk, as do set-aside copies of that conversation. A new
message is one append and one `fdatasync`. `meta` is written when a segment is added or
rewritten; a segment whose size differs from what `meta` says is read again. A lost `meta` is
rebuilt from the segments; the time up to which a deleted chat or a limit removed everything is
also in `cleared`. When both are lost, nothing older than the oldest message left in that chat
is taken back. An interrupted append is cut off, and one whose write or sync fails is taken back. A
file with an unreadable line is set aside (`.unreadable`), its readable lines are written again,
and the app says that part of the history is damaged. The lock file keeps a second process from
cutting off what the first appended. Temporary files of an interrupted rewrite are removed when
the conversation is next opened.

No database: the figures below do not call for one.

**Joined sources.** What a phone sync stored (`history/<uid>/`) is copied into the history when
a conversation is opened after the sync; imported and freshly synced messages pass through the
model and are recorded like any other. Ids removed or recalled here are remembered, so a copy
from elsewhere does not bring a message back, also not into global search.

**Reading.**

- A 1-1 chat pages from the history (50 at a time; 500 loaded messages stay the usual window,
  and the open chat keeps what was paged back to until it is left).
- A group pages from the server as before. When a request fails or comes back empty, the history
  answers instead.
- A jump (search result, star, notice) to a message older than what is loaded reads
  everything from it on.
- The search inside a chat reads every stored message of it: the count covers them, and going to
  an older match loads the history back to it. It waits 150 ms for the typing to stop, and keeps
  the newest 2 000 matches.
- A pinned message that is not loaded is loaded from the history and jumped to; when it is not
  here, the pin's copy is shown.
- "Go to date" (beside the search filters) loads back to the first message of that day or later.
- Global search and the search inside a chat read only the segments that can match (below).
- The shared photos, files and links lists are of the loaded messages; "Load older messages"
  pages the history.

**Search index.** Beside each segment a small file (`<number>.idx`, 0600 like the segment and,
like it, not encrypted beyond the disk's own encryption) holds a Bloom filter over the letter
groups of its folded words, of the words with their marks and of its senders, the kinds of
message in it, and its time span. It holds no text and gives no results: it only says which
segments are worth reading, and every hit is read from the segment. So what is recalled,
deleted or expired cannot be found through it; a segment's signature is removed before the
segment is rewritten, and it goes with the folder on "Delete history" and sign-out. It is made
by the first search that needs it, or in the background 45 seconds after sign-in; a missing,
damaged (checksum) or outdated (size or time) one is made again, so a crash costs only time.
The copy a phone sync stored has the same beside each of its files. The index zalor kept before,
`search-index/<uid>.json` with every synced text in it, is removed at the next start.

A search reads newest first, eight segments at a time, and stops once it has 100 good matches
that nothing unread is newer than; the screen then says that only the newest are shown. With
marks typed, segments that can hold them exactly are read first.

Measured with a million made-up messages in 200 chats (170 MB, 2,200 segments; release build,
warm disk cache; `measure_a_million` in `cache/history/index/tests.rs`): the index is 10 MB
(5.8% of the history) and builds in 6 s. A search for a common word takes 40 ms, two words
140 ms, a rare word or one that is not there 250-300 ms, a rare syllable with its marks or keys
left behind up to 1 s; inside one chat 5 ms. Reading everything, as before, takes 3.2 s.

**Holes in a group.** The server's pages are recorded as verified stretches
(`docs/re/cache-system.md` §3.2). Where a stretch starts after an older loaded message, the two
may not be next to each other: a "Load missing messages" button sits there and asks the server
for the page before it. It goes once the stretches join. When the server answers with nothing,
it turns into a line saying so and is not asked again (until the next start). 1-1 chats have no
history call and no button.

**Backups.** "Include message history" in the export adds `message-history/<uid>.json` (a JSON
record a line) to the archive, under the same password as the rest. The newest 128 MiB are taken;
the app says when that left older ones out. A restore adds them to what is here: a message
recalled or deleted on this computer, older than a chat's deletion or a limit, or whose
disappearing time is over, does not come back. A restore never brings a smaller limit.

**Limits.** Settings, Data & storage, "Message history limits": at most 256 MB, 1 GB, 4 GB or
everything (default), and 30 days, 1 year, 3 years or everything (default). Choosing a smaller
limit asks first and says what it will remove. The history keeps the limits the user chose
(`limits`) and removes nothing for a limit unless Settings say the same: when they differ, or
either cannot be read, the app says so and Settings asks which to keep. Disappeared messages go
whatever the limits say. The oldest segments go first (a segment holds up to 500 messages in the
order they arrived, so the order is by segment), the deleted ids stay, and what a limit removed
is not stored again. Starred messages and collections have their own copies and stay; a pin keeps only its preview.
The limits are applied when the writer starts, after 4 MiB were added and when a new limit is
first seen. The page shows the size. Sign-out and "Remove other accounts' data" remove the
folder.

## Privacy

The "Not encrypted" mark of a message is kept with it and put back when it is read, searched or
restored from a backup. Hidden chats are stored like any other and left out of search while hidden; they cannot be
opened without the PIN. On disk they are protected by their permissions, and by
encryption where there is a secret store (below). Disappearing messages carry their time: they are not read once it is over and
are removed from the disk at the next limit check, or at once when a running app sees them go.

## Encrypted at rest

**Off by default** (`zalo_client::at_rest::account::open`): an account with nothing sealed gets no
key, nothing is changed over and the secret store is not asked. What follows holds for data that
is sealed already, and for tests, which turn sealing on for their own folders.

Encrypted under the account's key, on a device with a secret store:

| What | Where |
| --- | --- |
| Message history and its search index | `messages/<uid>/…/meta.s`, `.sseg`, `.sidx` |
| Synced history (from the phone) and its search signatures | `history/<uid>/<conv>.json.s`, `.json.sidx` |
| Chat cache | every file in `chat-cache/<uid>/`, under its own name |
| Drafts and their pictures | `drafts/<uid>.json.s`, `drafts/<uid>.pictures/` |
| Send queue, chosen disappearing times | `outbox/<uid>.json.s`, `<uid>.times.json.s` |
| The queue's copies of attachments | `outbox/<uid>.files/` |
| Photo search index | `ocr-index/` |

**Not encrypted**, so still readable from a copied disk: imported history
(`imported-history/`), downloaded and decrypted media, the lists cache (contacts, groups), tasks
and reminders, recent searches, the cache's stub (`chat-cache/<uid>.json`, the ids of hidden
chats), the history's `salt`, `cleared`, `limits`, `seeded`, `late.json` (ids of messages
recalled or reacted to while the key was away), and what an earlier version set aside as
unreadable while it was plain. An attachment being sent is opened under
`outbox/<uid>.files/<id>.open/` for as long as the send takes (removed after it, and at start).

**Against whom.** It helps when somebody has a copy of the disk or of the home folder without
the secret store: a stolen or discarded computer, a backup of the files, another user who can
read them. It does **not** help against a program running as you, which can ask the secret store
for the key just as zalor does, nor where the secret store itself is opened by the same copy (a
keyring file with no or a known password).

**Saying so.** Settings > Privacy > "Data on this device" and the diagnostics report say which
it is: encrypted, changing over, not encrypted because there is no secret store, or the key not
being available now.

**Key.** One per account, 32 random bytes, in the system's secret store as `data:<uid>`
(`zalo_client::at_rest`; on a phone the files sealed by the Android Keystore stand in). Fetched at
sign-in, at most 20 s; deleted at sign-out, so that files that could not be removed cannot be read.

| Secret store | Nothing sealed yet | Sealed files there |
| --- | --- | --- |
| none, or refuses to keep a key | plain files, `0600`, as before | left alone, a message says so |
| locked, silent, or the entry gone | a key is never invented over what it cannot open | the same |

While there is no key, new messages go to plain files beside the sealed ones; they are taken in
at the next sign-in that has it.

**Files.** A sealed file is `zalor-rest-1\n`, the key's id (8 bytes of its SHA-256) and records
`length (u32 LE), nonce (12), AES-256-GCM ciphertext and tag`. Nonces are random, one per record,
so no counter can go back after a crash or a restored copy. A record is bound to
`messages/<conversation folder>/<file>` and to its offset. One append is one record; a cut one at
the end is an interrupted append; a record that does not open costs what it held and nothing
else. `meta.s`, `NNNNNNNNNN.sseg` and `.sidx` take the place of `meta`, `.seg` and `.idx`, in the
same folders: a zalor that does not know them neither reads nor rewrites them. Its sign-out
removes them; its "Delete history" goes conversation by conversation over what it can read and
**leaves them** (and they come back when a newer zalor starts). `salt`, `cleared` (folder names and times), `limits`,
`seeded` and `lock` stay plain. Folder names are salted hashes as before; file sizes and times
show how much was written when.

**Changing over** (`History::encrypt_all`, in the background some seconds after sign-in, and for
a conversation that is read or written before that) takes one conversation at a time under the
history's lock. A conversation with nothing sealed yet: each segment is sealed as it is and read
back, `meta.s` is written last, then the plain files are removed. Until `meta.s` is there the
plain files are whole and are what is read. A conversation with both (an interrupted removal,
messages written without the key or by an older zalor): the plain lines are applied to the sealed
history segment by segment, checked, and only then removed. A full disk leaves the plain files
where they are and readable. A search reads a conversation that is still plain as it is.

**Drafts and the queue** (`at_rest::kept`): `<uid>.json.s` beside where `<uid>.json` was. A
plain file beside the sealed one is newer (written without the key or by an older zalor). The
drafts of both are kept: where a chat has two, the newer is in the composer and the other is
offered beside it ("Add to the message" or "Discard"); nothing typed or erased removes it
otherwise, also when the key arrives while the app runs. The two queues are joined, and what
waited sealed is held for the user to send.

**The chat cache** is sealed file by file in place (`cache/sealed.rs`): a file is bound to its
name, and plain and sealed ones are told apart by their first bytes. While the key is being
asked for (20 s at most) a sealed folder stays where it is and nothing is written for the
account; it is read in place once the key is there. A folder that cannot be
opened after that, or after a refusal, is moved to `<uid>.sealed` (`.sealed.1` and so on) and a plain cache is made. The window
does not wait for the secret store: the key is asked for on a thread of its own, and once it is
registered, in this run or a later one, the writer joins the folders into the running model
(`cache/join.rs`), field by field. An old folder is removed only after the joined cache was
written, read back and found to hold what only this device had; otherwise it is kept aside.

**A key that comes late** (past the 20 s of the sign-in) takes in the queue, the chosen
disappearing times and the drafts that were not read. Until a file has been taken in, what this
run writes of it goes beside the sealed one, plain, and nothing sealed is replaced or removed
(`outbox_store`, `BLIND`). A store that refuses instead of answering late is not asked again in
that run.

**A key that is lost for good.** Settings > Privacy > "Data on this device" then offers to start
again. After the question, the files that cannot be opened are moved, never deleted, to
`kept/<uid>/<day>-<ms>/` under the paths they had, a new key is made, and a restart finishes.
Backups work again. "Delete history" and sign-out remove what is kept there. Nothing is moved
when the key turns out to be there or the store does not answer. zalor has no way to read the
kept files again by itself.

Measured (release, a million messages in 200 chats, 170 MB, loaded machine, plain then sealed):
newest page of every chat 404 / 404 ms, 100 pages back 193 / 207 ms, 200 messages stored one by
one 99 / 106 ms, index build 3.9 / 4.1 s, searches the same within the noise; changing over 1 s.
`ZALOR_SEARCH_BENCH_SEALED=1` with `measure_a_million` measures the sealed side.

Start-up and the chat cache (release, 5 000 chats, 100 000 cached messages, 100 000 profiles,
plain then sealed): read and apply at start 290 / 174 ms (within the machine's noise; the
question to the keyring does not hold up the window), saving everything 337 / 336 ms, saving one new message
54 / 45 ms, a look with nothing changed 6 / 3 ms. `ZALOR_SCALE_SEALED=1` with `scale_cache`.

**What cannot be read now** (no key, a late one, another one) is a third answer beside "content"
and "nothing" (`kept::Sealed::Unreadable`, `history::Unread`), and each reader says what it does
with it: nothing is written over it (new messages and drafts go to plain files beside it); a
backup, a move to another device and an export of such a chat fail instead of leaving it out;
"Delete history" removes the sealed files, which needs no key; `zalor` (the command line) asks
the keyring for the key when something is sealed, and says so when it cannot have it. Backups
hold drafts and their pictures opened, so the backup's password alone reads them.

Not noticed: a whole file put back from an older copy, or one cut at a record's boundary. A
damaged length in the middle of a file reads as an interrupted append, and the rest of that
segment goes at the next one. A key the secret store has lost for good leaves the history
unreadable and new messages plain; see "A key that is lost for good".

A recall or reaction that arrives while its message cannot be read waits in the
conversation's `late.json` and is applied once it can.

**An older zalor** does not read sealed files and does not write over them: it sees an empty
history, queue and drafts, keeps what it writes in plain files (joined later), and sets the chat
cache aside as `<uid>.unreadable`, which this version takes back. Its sign-out removes the
account's files. Its "Delete history" leaves the sealed history (see above).

Limits: a conversation with very many segments keeps the history's lock for the whole of its
change. Moving to another device carries an older draft that still waits as more text of the
chat's draft.

## Other copies

What is recalled or deleted also leaves the phone sync's copy (`history/<uid>/`) and its search
index: after each write of the history, after each phone sync (the phone may still have it),
after a restore, and once at every start. That start also removes what disappeared while zalor
was not running, before anything stored is shown or searched.

## Cost

`perf_heavy_account`, release, ext4 SSD, on a busy 72-thread machine (load 17 to 55), so the
times are upper bounds. 100 000 messages in one chat:

| What | Time |
|---|---|
| First write of 100 000 messages (25 MiB on disk) | 1.0 to 1.3 s |
| One new message, synced | 6 ms |
| Newest page / a page from the middle (50) | 4 ms / 5 ms |
| Recall of an old message | 10 to 20 ms |
| Search through all of it | 0.2 s, off the UI thread |
| Limit check at start | 2 ms |
| Paging all 100 000 into the window, 500 at a time | 0.9 s in total |
| Frame with 100 000 messages loaded, idle / scrolling | 6 ms / 7 ms (1 to 2 ms with a normal chat) |
| Memory: before / with all loaded / after leaving the chat | 180 / 287 / 200 MiB |

Start-up does not read the history. Restoring a heavy account's cache, warm, took 170 to 230 ms
on `integrate/round2` and 170 to 215 ms with the history (medians about 200 and 210 ms; single
runs under load reached 410 ms). The writer's first look after a start takes about 50 ms longer,
in the background.

The first run writes what the cache holds, in the background: about 1.2 s for 1 000
conversations of 68 messages on the loaded machine, sixteen conversations written and synced at a
time (9 s one after the other). It can be interrupted and is then made again. Quitting waits for
it. A burst of 1 000 messages over 200 chats is written in about 0.4 s.

The first write, a search of everything, an export and the limit check release the files between
two conversations or segments, so sign-in and sign-out do not wait for them; a removal meanwhile
stops them.

## Not done

- A hole is only known between two stretches the server has answered for: messages missed with no
  later page are not marked.
- Media are not kept by the history: it holds their addresses.
- When the server says a group has nothing older, what this device holds beyond that is not
  asked for.
- A recall that arrives before its message and is not followed by it leaves only the id.
- A deletion made in this app is lost if the app is killed before the writer's next pass (about
  2 s), as in the chat cache; a recall or deletion from the server comes again.
- An earlier zalor leaves the folder alone, also when signing out. What it received meanwhile is
  not added when this version runs again, beyond what later arrives or is paged.
