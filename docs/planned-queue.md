# Planned messages and the send queue: one format with "not before"

Plan only. Nothing here is built. It is about feat/writing's planned messages
(`writing/<uid>.json`, `WritingData::planned`) and the send queue (`outbox/<uid>.json`).

## What an older version does with what it does not know

Read from `stores/outbox_store.rs` and `outbox/mod.rs`:

| Added to `outbox/<uid>.json` | An older zalor | Result |
|---|---|---|
| a field (`not_before`) in an entry | ignores it | **sends at once** |
| a new `state` or `payload` variant | cannot read the file, renames it `.json.bad`, starts empty | **the whole queue is gone from view** |
| a folder under `outbox/<uid>/` for an id it does not list | sweeps it at start | **the files are deleted** |

So a message that must not go before a time can never be in `outbox/<uid>.json`, and its file
copies can never be under `outbox/<uid>/`, not even marked as held.

A file an older version does not open is neither sent early nor changed. Sign-out of an older
version may remove it (it removes what its folders hold by the account's name), which is right.

## The format

One file beside the queue, `planned/<uid>.json` (0600), copies under `planned/<uid>/<id>/`:

```json
{
  "version": 1,
  "entries": [
    {
      "id": 7,
      "not_before": 1800000000000,
      "late_after": 120000,
      "hold": null,
      "item": { "conv": "u:…", "encrypted": false, "chosen": 0, "payload": { "Text": "…" } }
    }
  ]
}
```

- `item` uses the queue's own `payload`, `encrypted` and `chosen` (the disappearing time), so
  everything the queue can send can be planned, with one serializer.
- `not_before` is wall-clock Unix milliseconds. `late_after`: past `not_before + late_after`
  nothing goes by itself (today `LATE_MS`).
- `hold` is why it waits for the person (today's `PlanState` other than `Waiting`), as a string.
  **Any value a reader does not know means: held, do not send.**
- No `local_id` is stored. It is given when the entry moves to the queue.

Reading rules, from the first release that has the file:

1. A `version` above the reader's: read nothing into the queue, write nothing, say that a newer
   zalor planned messages here.
2. An entry that cannot be parsed (a new payload kind) is kept as raw JSON, shown as "made by a
   newer zalor", and written back unchanged. It is never dropped, and one such entry does not
   spoil the others.
3. Unknown fields are kept and written back.
4. A file that is not JSON is set aside and said, as the queue does.

Rule 2 is the one to build first: it cannot be added to versions already out.

## Moving an entry to the queue

Only the process that holds `outbox/<uid>.lock` does it. Each step is on disk before the next:

1. Check what is checked today (chat there, not blocked, encryption, disappearing time, quote).
2. Mark the entry `"hold": "going"`.
3. Take the new local id and write it into the planned entry (`"queue_id"`), then add it to
   the queue under that id.
4. Remove it from the planned file.

At start, an entry held as `going`: in the queue (an item with `queue_id`) means step 4 is
finished now; not there means it may or may not have gone, so it stays held and the person
decides. The queue item itself carries no new field: an older version that rewrites the queue
would drop one, but it keeps the local ids.

The `.ok`/`.dirty` mark of the queue and of `writing_store` applies to this file as well: after
a take-back or a write that did not finish, everything due is held.

## Moving from `writing/<uid>.json`

`planned` moves once to the new file and is left empty in the old one. A build that has only
feat/writing's format then shows no planned messages and sends none. If feat/writing ships
before this, it needs reading rule 2 for its own file first, or a new `PlanState` will make it
set the whole writing file aside.

## Open

- Whether the backend (which holds the lock) rather than the model runs the clock. It should:
  two copies of zalor then cannot both send a planned message.
- The limit on planned entries (100 today) against the queue's 200.
