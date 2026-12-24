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
   the end of the backlog.
2. `zalor-backend` turns the checkpoint into a `SaveMark` that follows the events into the model.
   The end-to-end session state is already on disk by then, together with the plaintext of each
   envelope it decrypted (`zalo-e2ee` journal), so an envelope that comes again is still readable.
3. The cache saver (every 2 s, and at exit) takes the marks with the snapshot, writes the file
   and syncs it, and only then calls them, in order. A mark waits for session items (keys) that
   were still being handled. Calling it saves the cursor and drops the kept plaintexts.
4. After sign-out nothing more is saved. After a failed write nothing is acknowledged.

Items that come again are dropped by id: messages and group event lines by message id, reactions
by sender and reaction id (kept with the message).

### Bound

Received events count against `max_pending_events` (8192) and `max_pending_bytes` (32 MiB) until
the cache holding them is written. At the bound the client stops reading the socket. While a
request waits for its answer it reads on, up to twice the bound, then reconnects
(`DisconnectReason::Backlog`) and pulls from the saved cursors.

### The command line

`zalor tail` and `zalor sync` save no cursors: what they receive is pulled again by the app.

## What can still be lost or repeated

- The cache keeps the newest 68 messages of a conversation. Older ones of a long burst are
  acknowledged once the cache is written, and are only on the server (groups) or the phone (1-1).
- A message whose frame cannot be decoded is passed by the next frame's cursor.
- The server may drop entries of a full or old queue.
- Imported phone history is confirmed to the phone before it is written; it can be synced again.
- A crash between a desktop notification and the next cache write (up to 2 s) shows the
  notification again.
