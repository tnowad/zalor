# Delivery: when a queue cursor is saved

The realtime server keeps per-account queues (`docs/re/pc-network.md`). A pull sends `lastId`,
the cursor of the last data the client has, and `queueStatus` in answers and pushes gives the new
one.

## What is known

- Zalo PC saves the cursor of its message queues only after the data is in its database
  (`enableWaitSaveId`, `saveActionId` in the PC bundle; control queues do not wait). It pulls the
  next page from the answer's cursor without waiting for that.
- `evict: 1` in `queueStatus`: the server's queue overflowed and dropped entries.
- Not known: how long the server keeps what is behind a cursor, or whether a later cursor lets it
  delete. zalor assumes nothing older than the saved cursor ever comes again.
- 1-1 messages have no history endpoint (only a phone sync brings them back). A lost one stays
  lost.

## zalor

1. `zalo-realtime` emits a frame's events, then a `Checkpoint` with its cursors. It saves nothing
   by itself. While a queue's backlog is being pulled, cursors from pushes of that queue wait for
   the end of the backlog. Pulls go on while the server says `more` and the cursor moves.
2. `zalor-backend` turns the checkpoint into a `SaveMark` that follows the events into the model.
   The end-to-end session state is written by then, together with the plaintext of each envelope
   it decrypted (`zalo-e2ee` journal), so an envelope that comes again is still readable.
3. The cache saver (woken by a change or a mark, then after 2 s, and at exit) takes the marks
   with its look at the model, writes the changed files, syncs them and their folders
   (`docs/chat-cache.md`), and only then calls them, in order. A mark waits for session items (keys) that
   were still being handled (given up after 2 minutes). The kept plaintexts are dropped, the key
   store is written, and then the cursor is saved.
4. Nothing is acknowledged while the cache or the key store cannot be written (a banner says so
   for the cache), after sign-out, or for an account that another one has replaced. Sign-out also
   removes the plaintexts from the key store, which it keeps.

### What comes again

After a kill, a reconnect or a restart, what is behind the saved cursor is pulled again.

- Messages and group event lines are dropped by message id: no second row, unread count,
  notification or read receipt. One older than a full cache window is not counted either.
- A recall that arrives before its message is remembered until then.
- Reactions are dropped by sender and reaction id (kept with the message).
- "Delivered" is reported to the server again (it may not have gone out before).
- An expired disappearing message and an old call invitation are ignored.
- A reminder push, and a friend request after a restart, can be announced again.
- A "cleared unread" from another device zeroes the count again, also for messages that followed
  it and are already in the cache.

### Bound

Received events count against `max_pending_events` (8192) and `max_pending_bytes` (32 MiB) until
the cache holding them is written. At the bound the client stops reading the socket. While a
request waits for its answer it reads on, up to twice the bound, then reconnects
(`DisconnectReason::Backlog`) and pulls from the saved cursors. A backlog therefore drains at up
to 8192 events per save.

### The command line

`zalor tail` and `zalor sync` save no cursors: what they receive is pulled again by the app.

## What can still be lost or repeated

- The cache keeps the newest 68 messages of a conversation. Older ones of a long burst are
  acknowledged once the cache is written, and are only on the server (groups) or the phone (1-1).
- A message whose frame cannot be decoded is passed by the next frame's cursor (counted in the
  log). A backlog page that cannot be decoded keeps the cursors of later pushes back.
- The server may drop entries of a full or old queue.
- Imported phone history is confirmed to the phone (591) after it is downloaded and before it is
  written, as each sync session closes; a failed or interrupted write is mended by syncing again.
- A kill between a desktop notification and the next cache write (up to 2 s) shows the
  notification again.
- Messages that arrive while the key store is locked are not readable, and are acknowledged.

## Only live use can tell

- How long the server keeps what is behind an old `lastId`, and whether pulling the next page
  from a newer one lets it delete what was not yet saved (Zalo PC pulls the same way).
- Whether the server minds "delivered" or a session acknowledgement said twice.
- The page size of a pull, and so how fast a real backlog drains.

## zalor's outbox

Every send is written to `outbox/<uid>.json` before it leaves, one at a time per conversation
(`crates/zalor-backend/src/real/outbox`). Nothing here adds an endpoint. A send that certainly
did not leave (no connection) is tried again by itself. One whose answer was lost is removed when
its echo or the group's recent history shows its `cliMsgId`, and is otherwise left for the user.

**Unverified against live Zalo:** whether the server drops a repeated `clientId`, and whether the
echo of one's own 1-1 message reaches this device after a reconnect. zalor relies on neither to
avoid a repeat: it asks.
