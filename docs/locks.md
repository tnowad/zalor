# Lock order in the backend

A thread that holds one of these locks may only take one that comes later in the list. Two
threads that take two locks in opposite orders can each wait for the other for good; with the
write fence in the cycle it takes only sign-out to close it, over three or four locks.

| Order | `Rank` | The lock | Where |
|---|---|---|---|
| 1 | `VanishOrder` | the disappearing times, while one is changed and told | `real/chat/vanish/times.rs` |
| 2 | `Queue` | the send queue | `real/outbox` |
| 3 | `VanishTimes` | the disappearing times | `real/chat/vanish/times.rs` |
| 4 | `Writing` | `Fence::write`, and sign-out's wait for those writes | `real/files/tasks.rs` |
| 5 | `KeyStore` | the end-to-end key store and its file lock | `real/e2ee/shared.rs` |
| 6 | `Names` | the name table | `real/live.rs` |
| 7 | `ListCache` | the chat list's cache | `real/live.rs` |
| 8 | `Known` | the messages known for reactions, pins and recalls | `real/live.rs` |
| 9 | `Social` | friends and requests | `real/live.rs` |
| 10 | `Versions` | the list versions | `real/stores/versions_live.rs` |
| 11 | `Drafts` | the drafts | `real/stores/draft_store.rs` |
| 12 | `Writer` | one snapshot writer, while its file is written | `real/stores/list_store.rs` |
| 13 | `Deletions` | the history deletions taken up again since the start, while one is finished | `storage.rs` |
| 14 | `Started` | the histories cleaned up since the start | `real/scrub.rs` |
| 15 | `Synced` | the synced history, while a file of it is rewritten | `real/scrub.rs` |
| 16 | `Files` | the files of the account's data folder | `cache/mod.rs` |
| 17 | `HistoryFile` | one history's lock file | `cache/history` |
| 18 | `Downloads` | the index of downloaded files | `real/files/download_index.rs` |
| 19 | `SignedOut` | `Fence::send`, held while an event is sent | `real/files/tasks.rs` |

The sign-in counts (`cache/sign_ins.rs`) are a leaf, so they may be read under the model's lock.

A lock that is not listed is a leaf: nothing is locked while it is held. A new lock under which
another is taken gets a `Rank` in `crates/zalor-backend/src/lock_order.rs` and a row here.

Debug and test builds check the order before they would wait. A test run ends at once with
`lock order: X taken while Y is held` and a backtrace; a debug app panics. Release builds check
nothing. `real/tests/all_at_once.rs` runs encrypted and plain sends, receiving, timer changes and
sign-out together, and says what each thread holds if it does not end.

Not covered by the check:

- The model's lock (`SharedModel`). The cache writer takes it under `Files`, so `Files` is never
  taken while the model is locked. The UI does not depend on the backend and reaches it only
  through channels that do not block.
- The async locks (`tokio::sync`: the key store's `work`, one download's lock). A task holds
  them across `await`; they are not re-entrant, so code under one must not take it again.

## Two copies of zalor on one account

The single-instance guard is per profile's runtime folder and can be off (no home directory, a
running copy that does not answer), and a service or a sandboxed build can have a runtime folder
of its own. So two processes can use one data folder. What they share on it:

| File | What it says |
|---|---|
| `outbox/<uid>.lock` | OS lock, held by the one copy that has the stored queue and sends it. The other keeps only its own messages, in memory |
| `outbox/<uid>.ok` / `.dirty` | whether the stored queue says what was last asked of it |
| `outbox/<uid>.stop/*.json` | notes from the copy that does not send |
| `signed-out/<uid>` | the account signed out; its files go |
| `e2ee/<uid>.json.lock` | OS lock around each change of the key store |

The copy without the lock cannot see or edit the other's queue. When it deletes a chat, blocks a
person, leaves a group, is told of a recall or presses "stop", it writes a note
`{"at": ms, "stop": …}` (written and synced, then renamed into place). The copy with the lock reads
the folder before each step of its queue, right before a send and every second while something
is queued. It applies a note to what was queued up to `at`, and removes it once its queue with
that done is on disk; applying one twice does no harm. A note it cannot understand holds
everything. Notes left while no copy sends are read at the next start.

No lock is added: the notes are files of their own, each written by one process and removed by
one. What this cannot do: a request already made is not taken back, and a note can come up to a
second after it. A note that cannot be written is said, with the advice to close the other copy.
