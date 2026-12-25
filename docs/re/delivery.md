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
   (`docs/chat-cache.md`) and into the message history (`docs/history.md`), and only then calls them, in order. A mark waits for session items (keys) that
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

- The cache keeps the newest 68 messages of a conversation; older ones are in the message
  history, within its limits. A burst longer than a loaded window is recorded as it arrives.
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
(`crates/zalor-backend/src/real/outbox`). Nothing here adds an endpoint. Forwards and tasks do
not go through it.

What goes through the queue, and what does not:

| Send | Queue |
|---|---|
| Text, styled text, reply, mention, urgent; quick messages and invite links sent as text | yes |
| A link card, and the styled text that follows it | yes |
| The caption of a forwarded photo or video into an encrypted chat, sent after the media arrived | yes, as an entry of its own: written before it leaves, encrypted when sent, and sent again alone, also after a restart |
| Sticker, GIF | yes |
| Photos, files, videos, voice, contact card, bank card; pasted and dropped files | yes |
| Forwards (one or many, plain or encrypted), their note, and the caption inside them | **no**: not repeated by itself; what fails is told |
| Tasks, reminders, polls, notes, call invitations | **no**: not messages written in the composer |

In an encrypted chat the queue keeps what was written, unencrypted on disk (see below), and it
is encrypted when it is sent, with the keys of that moment.

- **Never twice.** A send is repeated by itself only when it certainly did not leave: no
  connection could be made, or the server said the session is gone. This is told by the kind of
  `zalo_client::Error`, not its words. Everything unclear is *unconfirmed*: removed when its echo
  or a group's recent history shows its `cliMsgId`, else only the user sends it again. A queue
  that cannot be written sends nothing.
- **One process.** `outbox/<uid>.lock` is held while the queue is used; another process of the
  same data folder neither sends nor writes it.
- **Backlog.** One at a time with a pause, the first one pause after the connection is back.
  Which server codes mean "too fast" is not known, so any refusal (and HTTP 429) holds the rest
  until the user says "send". The user can pause it too. What waited over an hour, or whose
  time is ahead of the clock, is held.
- **The chat moved on.** Left, removed, disbanded, deleted here or blocked here: the message
  stays, unsent. A recalled message is taken out of waiting replies to it, which then wait for
  the user. A message written in an encrypted chat goes without encryption only after the user
  was told so and said "send again". The disappearing time is the chat's when the message goes;
  `docs/re/vanish.md` §6 says how long it is waited for and what goes without it.
- **On disk** it is as protected as the chat cache: files 0600, not encrypted by zalor. Files up
  to 100 MB are copied (500 MB per account), larger ones and folders are referenced and refused
  when changed or gone. A copy of a picture or video that was not attached as a file is written
  without its location and device details; where they cannot be removed there is no copy, and
  the send cleans it or refuses. A video keeps its chosen cover, and a new try goes as it did.

**Unverified against live Zalo:** whether the server drops a repeated `clientId`, whether the
echo of one's own 1-1 message reaches this device after a reconnect (zalor relies on neither:
it asks), and whether a recall or group change queued while offline arrives within the pause
before the first waiting message goes.

## Outbox and several accounts (for the merge with feat/accounts)

The rule: **waiting messages stay with their account; only a send in progress holds up a
switch.** The merge needs:

1. `State::sending()` is here already (`state/chat/outbox.rs`): only a queue entry being sent,
   or an upload or `Pending` row outside the queue, counts. That branch deletes its own copy in
   `state/switch.rs` and uses this one.
2. A switch ends the old sign-in through `Runner::end_session` (it stops the queue's task), and
   the model's queue is cleared by the same `end_sign_in` as at sign-out. It must **not** close
   the queue's writer while files are still being copied: a closed writer means signed out, and
   the copies are removed. Waiting out the copies, then closing it, keeps a late write of the
   old sign-in from replacing the queue after a switch back.
3. "Remove from this device" removes the same paths as a sign-out (`outbox/<uid>.json`, `.tmp`,
   `.bad`, `.lock`, `outbox/<uid>/`, `drafts/<uid>/`), and its question should name how many
   unsent messages go.
4. A send that is cut off by a switch is *unconfirmed* when the account comes back.

feat/accounts keeps its own notes in `docs/accounts.md`, "Merging with the outbox"; where they
name `docs/outbox.md`, they mean this section.
