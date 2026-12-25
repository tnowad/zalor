# Sync V2 and trusted-device linking: network and session flow

How the official Zalo PC client (26.11.20, `zpw_ver` 698) drives the crypto that
`crates/zalo-sync` already ports, so zalor can drive it the same way. Covers the full
1-1 (and group) history copy from the phone ("Sync V2", `transfer_sync2`) and the
trusted-device link done during QR login.

Sources: the minified bundles under `~/Projects/zalo-for-linux/app/pc-dist` (read with
`rg -o` and short `dd` windows only), zca-js `src/sync/*` and `src/apis/syncMessages.ts`
@ `7d514b9`, ctdozlite @ `67fda61` (`src/history_sync.rs`, `src/chat.rs`,
`src/socket.rs`), and the module docs in this directory. No traffic was captured for
Sync V2 and no request was sent. The only capture so far
(`capture-2026-12-06-qr-login.md`) stops before the websocket opens.

Tags: **[L]** confirmed by zalor's own live run (§0.1);
**[C]** read directly in the official bundle (or proven by the wasm port);
**[W]** seen on the wire in capture web-1 (`capture-2026-12-06-web-1-ws.md`, Zalo Web ran a
full sync there, values redacted); **[P]** stated by prior art only; **[I]** inferred.

Note: the paragraph below predates §0.1. Capture web-1 *did* record a Sync V2 run from Zalo Web
(`web-api-catalog.md` §6); its shapes are tagged [W] in §0.1.

Bundle short names (offsets are byte offsets; search strings survive rebuilds):

| Name | File under `pc-dist/` |
|---|---|
| **SW** | `shared-worker.6ed8ac72dac5ca3df561.js` (sync engine, `sync2-proto` wasm wrapper, downloader) |
| **MS** | `lazy/main-startup.37664a5491452dc8e034.js` (601 control router for sync, websocket request helpers, trusted-device runtime) |
| **DLMS** | `lazy/default-login-main-startup-shared-worker.459bb6df1994a71d701b.js` (socket API class, control switch, `IdentityKeyManager`, sync error enums) |
| **LS** | `lazy/login-startup.6f46af623c5aca11a149.js` (`key_sync`: QR and linking) |
| **LSMS** | `lazy/default-login-startup-main-startup.fe18a25970d4a3a91075.js` (device-list JSON mapper) |

`sync-v2-sub-worker.*.js` holds no protocol code: no `upload_batch`, `msgUrl` or
`batchType`. It is a database/logging worker. The sync engine runs in the hidden
"Shared Worker" window (SW). The websocket and the 601 router run in the renderer
(DLMS/MS). They talk through task managers (`syncRendererTaskManager` and
`syncWorkerTaskManager`).

---

## 0. Summary

1. PC (companion) always starts: it sends **ws cmd 590** with `ik` (identity public
   key), `ek` (fresh ephemeral public key), the queries and an optional one-time
   `tempKey`. The server relays the request to the phone. [C for the send, I for the relay]
2. The phone answers with **cmd 601 controls** `act_type:"transfer_sync2"`:
   `transfer_status` (phone state 1..10), then `upload_batch` /
   `transfer_error` events, each pointing to an uploaded file (`msgUrl`). [C]
3. The PC downloads each file with a plain `fetch(msgUrl)`. A file is a sequence of
   `[u32 LE len][chunk]`. In a `batchType 2` file each chunk is a `MetadataCipherProto`;
   decrypting it yields the session. In a `batchType 1` file each chunk is a
   per-message ciphertext. [C]
4. Each plaintext is **zstd**, then protobuf `Sync2.Conversation.SyncChunk` or
   `Sync2.Message.SyncChunk`. The field numbers are in §3. [C]
5. When every batch index from 0 to the `isLast` one has arrived, the session is
   fulfilled. The PC sends **cmd 591** (dispose) with an integer `reason`. There is no
   per-batch ack. [C]
6. The phone's identity key is **not checked against the trusted-device list**. It is
   whatever `MetadataCipherProto.identity_key` says, checked only by its own signature,
   and the official client discards it. The `ik` the PC sends is an **in-memory key
   generated once per app run**, not the trusted-device identity. [C]
7. Trusted-device linking is a **login-time** feature that the server turns on
   (`authentication.trusted_device.self_g` and `qr_format_trust_device` in
   `getServerInfo`). It runs over the QR long-poll URLs. Device-list updates arrive
   as 601 `user_devices` controls or from `GET /api/devices/linked`. Sync V2 does not
   need it. [C]

---

## 0.1 The sequence zalor implements (2026-12-06)

`crates/zalo-client/src/sync2` drives this; `zalor sync` (CLI) and "Sync messages from phone"
(desktop) call it. Each step says how sure we are. Nothing here was run against the live
server by the implementer; the user's first live run tests the [I] and [P] steps.

| # | Step | What zalor does | Evidence |
|---|---|---|---|
| 1 | Identity key `ik` | Curve25519 pair (`0x05 \|\| u`, 33-byte public). Kept **per account** in `<data_dir>/sync2.json` (0600, `{version, uid, identityKey: b64(private), pending:[syncId]}`), reused by every run and launch; a file for another uid is replaced. | Crypto [C, wasm KATs]. Official lifetime is per process [C]; ctdozlite keeps one per account [P]. Persisting is zalor's choice [I]; whether a stable `ik` changes anything on the phone (prompt, notification crash) is unknown |
| 2 | Trusted-device registration | **None.** Sync V2 does not use the trusted identity (§1.2, §1.3); the `Z1@` QR exists only in the QR login when `getServerInfo` enables `self_g` and `qr_format_trust_device` (off in both captures). `zalor sync` shows no QR. | [C] bundle; [W] web-1 synced without any linking step. Whether `force_trusted_device` blocks 590 for untrusted devices: open (§7.4) |
| 3 | Leftovers | Every `syncId` in `pending` gets 591 `reason 3` (OutDated) before the first request; removed when answered. | [C] `cleanOldSyncSession` |
| 4 | Start | ws **590** subCmd 0 `{data:{syncId(32 base62), syncType:0, ek, ik, toDevice:0, tempKey, deviceName, req:{type, priority, queries, batchSize:2000}, ver:1, ussidx}, reqId}`. First request: `type "conversation"`, priority 0, one query `{partition:"", from, to:2^53-1, limit:2^31-1}`. Then `type "message"`, priority 2, ≤30 queries `{partition:"oneone/<gid>"\|"group/<gid>", from, to:lastTs, limit:2^31-1}`. `ussidx` counts 0,1,2… per run; fresh `ek` per request. `deviceName` = the device's computer name. HTTP 12888 is not used. | Shape [W]+[C]; hostname [C] (`getDeviceName(){return $znode.os.hostname()}`); priorities and limits [P] zca-js; `from` default 30 days ([I] zalor) |
| 5 | `tempKey` | The `temp_key` of a `transfer_msg` control (603 queue; pushed when the user ticks "sync messages" while confirming a QR login) goes into the **first** 590 only, when `imei` is null or ours and the control is ≤10 min old; else `""`. The CLI listens 3 s after connecting for one. | Shape `{temp_key, imei:null, pc}` [W]; first-only [C]; 10-min limit [I]; that it makes the phone answer status 5 without a prompt [I] |
| 6 | 590 answer | `{reqId, err, ts}`; `err 211` → "not supported", other non-zero → refused (no 591: the server did not open a session). A transport failure → 591 reason 2 to be safe. | [W] shape; 211 [C] |
| 7 | Phone approval | 601 `transfer_sync2/transfer_status {syncId, fromDevice, status}` for our `syncId` and `fromDevice` 0 (or absent): 3 → **user must confirm on the phone** (UI: "ACTION NEEDED"), 4/5 → confirmed, 1 → active, 2 → idle → one **592** `{syncId, toDevice:0}` (flat), 6/7 → cancelled by user, 8/9/10 → busy/low storage/logged out. | Codes [C]; shape [W]; 592 automatic once [P] zca-js (official trigger [I]) |
| 8 | Timers | confirm 120 s (armed after the 590 answer and on status 3), batch 30 s (on 1/4/5 and each batch), wake-up 180 s (after 592). Expiry → 591 reason 2. | Values [P] zca-js (official 10 s defaults are overridden by remote config [C], keys not captured) |
| 9 | Batches | 601 `upload_batch {err, reqId, ts, fromDevice, msgUrl, syncId, ik, batchType, idx, isLast, scopes:[{partition,from,to}]}`; `transfer_error` (`errorCode`). Dedupe by `idx`; done when the number of distinct `idx` equals last `idx`+1. `err≠0` → that batch's scopes are reported as failed, the rest is kept. | [W] shape; completion rule [C]; `isLast` as int/bool/string accepted |
| 10 | Download | `GET msgUrl` (seen as `https://transfersync.zaloapp.com/api/<token>/download?key=&exp=&sig=`) through the session's HTTP client (its cookie jar sends any cookies it holds for that host), 60 s, 3 attempts 1 s apart, **before** 591. | Host/shape [W] (44 GETs); timeouts [C]; cookies needed or not, URL lifetime: open (§7.2); before-591 [P] ctdozlite |
| 11 | Decrypt | `[u32 LE len][chunk]…`; metadata batch (type 2) first: `decrypt_metadata(chunk, ik, ek.private)` → session record; message batches: `decrypt_message(session, chunk)`. Empty plaintexts dropped. A message batch with no session → error. | [C] wasm KATs; [W] `zprotoSync2DecryptMetadata`/`DecryptMessage` calls in web-1 |
| 12 | Decode | zstd (one or more frames, ruzstd) → `Sync2.Conversation.SyncChunk` / `Sync2.Message.SyncChunk` (§3). Messages deduped by `globalId`, or `c<clientId>` when it is 0. | Schemas [C]+[P]; never decoded from a real batch yet [I] |
| 13 | Ids | `/api/gid/decrypt` `{globalUids: json[...]}` → `{data:{gid: uid}}`, 50 per call, for conversation ids, senders, quote owners and mentions (`-1` = @All kept). Unresolved conversations are not stored. In a 1-1 chat an unresolved sender that is not the peer is taken to be the account. | Call [W] (39 calls in web-1); chunking [P]; 1-1 inference [I] |
| 14 | Close | **591** `{data:{syncId, toDevice:0, reason}, reqId}`, `reason` an integer: 1 success, 0 user cancel/reject, 2 error, 3 outdated. No per-batch ack. A 591 that fails keeps the `syncId` pending for step 3. | [W] shape and reason 1; other reasons [C]; integer requirement [P] |
| 15 | Map | Each message becomes the `GroupMsg` shape the apps already show (`msgId`, `cliMsgId`, `uidFrom`, `idTo`, `ts`, `msgType` string, `content` text or JSON object, else built from the first attachment). `msgType` numbers → strings (`1` webchat, `3/4/31` chat.photo, `22` share.file, …). | Numbers [P] ctdozlite, unverified; strings from the web's `msgType` values |
| 16 | Store | `<data_dir>/history/<uid>/u_<uid>.json` / `g_<group id>.json` (0600 files, 0700 dirs), merged across runs. `zalor history --user` reads it; group history falls back to it when `getrecentv2` is empty; the desktop adds the conversations to the chat list and fills their logs. Logout removes it and `sync2.json`. | zalor |

**Live run, 2026-12-06 (desktop, test account, started by the user)** **[L]**: the server
accepted zalor's 590s; the phone answered with `transfer_status` events that passed the
`fromDevice` 0 filter and with `upload_batch` events; every `msgUrl` downloaded through the
session's HTTP client; metadata and message chunks decrypted with the persisted `ik`; zstd +
protobuf decoded; `/api/gid/decrypt` resolved every sender; every session was closed (no
`syncId` left pending). Result: 54 conversations (34 one-to-one, 20 groups), 2 850 messages in
the default 30-day window. `msgType` numbers seen, with the attachment `action`s that confirm
them: 0 text (1559; `rtf` attachments for formatted text), 3 photo (733) and 4 (2), 10 sticker
(68), 12 "recommended" (206; `recommened.link`, `.calltime`, `.misscall`, `.user`,
`.groupcall`), 19 video (5), 20 `msginfo.actionlist` (59), 22 file (6), 23 gif (7), 24 (6),
26 poll (149; `create`/`vote`/`update`/`close`), 33 delete (1), 36 undo (49). Non-text
`content` is never JSON: it is a caption or label, and the details are in `meta.attachs`
(`params` is JSON). Not observed in that run: `tempKey` (no `transfer_msg` arrived), status 2,
cmd 592, failed batches.

**What the first live run settles** (in this order of risk): the phone actually answers a
590 from zalor (step 7; §7.4); `fromDevice` of real statuses is 0 (step 7); whether `msgUrl`
downloads need anything (step 10); the zstd/protobuf decode of real chunks (step 12); the
`msgType` numbers (step 15); and whether a stable `ik` is accepted run after run (step 1).

Logs: target `zalo_client::sync2`, debug level, prefix `sync2:`. They name commands, the first
6 characters of `syncId`s, statuses, batch `idx`/`isLast`/`batchType`/`err`, scope counts, URL
host and segment count, byte and chunk counts, and top-level JSON keys of answers. They never
contain keys, `tempKey`, URL queries, ids from the payload or message text.

---

## 1. Session start

### 1.1 Who initiates, and what is sent [C]

The PC sends the request. SW class `Vo` (search `syncType:ko.d.SyncFull,ek:`, SW
@282600) builds it:

```js
{ syncId,                       // generateRandomString(32), base62  (ctdozlite: hex is rejected [P])
  syncType: 0,                  // SyncFull (1 = SyncOnDemand, unused here)
  ek: base64(ek.publicKey),     // 33 bytes, 0x05 || u, standard base64
  ik: base64(ik.publicKey),     // 33 bytes
  toDevice: 0,                  // TargetDevice.Mobile (Web 1, PC 2)
  tempKey,                      // one-time key, only on the first session of a run, else ""
  deviceName,                   // `sync2-device-helper`.getDeviceName()
  req: { type: "conversation" | "message",
         priority,              // one value per request (else "Permission denied")
         queries: [{partition, from, to, limit}],   // one type per request
         batchSize: 2000 },     // options.transferBatchSize
  ver: 1,
  ussidx }                      // per-run counter: nextIndex(userSyncSessionId), from 0
```

Transport (DLMS @14356470, search `requestSyncMessage(e,t=1e4)`):

| cmd | name | ws payload JSON | client timeout |
|---|---|---|---|
| 590 | `SYNC_MESSAGE.REQUEST` | `{data: <request above>, reqId}` | 10 s |
| 591 | `SYNC_MESSAGE.ACK_DELETE_SYNC_SESSION` | `{data: {syncId, toDevice, reason}, reqId}` | 3 s |
| 592 | `SYNC_MESSAGE.REQUEST_MOBILE_WAKE_UP` | `{syncId, toDevice, reqId}` (no `data` wrapper) | 3 s |

All three use `subCmd 0`. `requestAsyncV2` adds `reqId` (`getReqId(cmd)`: `cmd_<cmd>`
for some commands, otherwise `genNextReqId()`) and resolves on the frame whose
`data.reqId` matches. The frame header is the usual one (`pc-network.md` §3.1).

MS wraps each call in a retry (search `Uhe.withRetry`): 3 attempts, backoff 1 s, then
2 s, capped at 3 s. 590 is not retried after `NO_NETWORK`, `TIMEOUT` or server code
`211`. The request is refused locally unless the socket is `OPEN`. A socket close
while 590 is pending gives `RequestSocketClosed` (1800). A 590 answer with
`code == 211` gives `ClientNotSupport` (1000). Any other non-zero code gives
`Net:<code>`.

**HTTP alternative**: `/api/transfer-sync-v2/request-sync` (cmd 12888, file domain,
params `enc({reqId, data: JSON.stringify(request)})`) exists in the API class (DLMS
@12427561), but nothing in this build calls it. ctdozlite uses it as a fallback when
its socket is down [P]. zalor should use ws 590 only. [C]

**Which partitions**: `"oneone/<globalId>"` or `"group/<globalId>"`. A PC conversation
id that starts with `g` is a group (SW class `Vn`, search
`s?"group":"oneone"`). PC-noised ids are converted with `/api/gid/encrypt`
(cmd 12053, `{noiseUids}`), and back with `/api/gid/decrypt` (12054) [C].
ctdozlite takes `globalId` from `getprofiles/v2` and `getmg-v2` instead, and reports
`err 999` for every partition when it used `/api/znoise` ids [P]. A conversation-list
request uses one query `{partition:"", from, to, limit}` [C for the shape, P for the
values: zca-js uses `to = MAX_SAFE_INTEGER, limit = 2^31-1`, ctdozlite `limit 1000`].
A message request carries up to 30 partitions in zca-js (`to` = the conversation's
`lastTs`) [P].

### 1.2 Keys [C]

- **`ik`**: DLMS module `Bw1J` (`IdentityKeyManager`, @3829269) generates one key pair
  per process, lazily, through the worker (`generateIKKeyPair`, then
  `sync2-proto.genIdentityKeyPair`, then `zprotoEd25519GenerateKeyPair`). It keeps
  the pair in memory, stores it as base64, and `removeIdentityKeyPair` resets it. It is
  **not** the trusted-device identity (`Trust.db`) and not the E2EE signal identity.
  Every sync entry point (`syncConversations`, `syncMessages`, `prepare*`) passes
  `ik: await IdentityKeyManager.getIdentityKeyPair()`.
- **`ek`**: SW `sync2-proto.genSyncKeyPair()` makes a fresh pair per session (per
  590), `{ik: identityKey, ek: new}` (SW @245583).
- Prior art differs: zca-js uses one `ik` per `syncMessages()` call [P]. ctdozlite
  persists `ik` per account and says a new `ik` on every sync made the phone app crash
  when the sync notification was tapped [P, unverified]. The official per-process
  lifetime lies between the two.
- In zalo-sync: `KeyPair::generate`, then `PublicKey::to_bytes()` (33 bytes) and
  base64 for `ik`/`ek`.

### 1.3 Where the MetadataCipher comes from, and phone identity [C]

The `MetadataCipherProto` is **not** sent on the websocket. It is chunk(s) of a
`batchType 2` (MetadataEmbedded) file, downloaded like any batch (§2). SW
`decryptChunk` (@282600) runs, for every chunk of such a file:
`decryptMetaData(chunk, ek.privateKey)` (this calls `zprotoSync2DecryptMetadata`
with the stored `ik`), and `resolveSessionRecord(result.sessionRecord)`.

The phone's identity key is `MetadataCipherProto.identity_key` (field 4). The wasm
checks the signature over `0x06 0x03 || le64(session_aad) || ssk` with that **same**
key, so the check proves consistency, not identity. The JS wrapper returns
`senderIdentity`, and nothing in any bundle reads it (`rg senderIdentity` has hits only
in the wasm glue in SW). No device-list lookup happens. In zalo-sync,
`sync::decrypt_metadata` returns `sender_identity`. zalor may optionally pin it
(§5.5).

### 1.4 States, timeouts and dispose

Phone status (`transfer_status.status`). It is accepted only when
`data.fromDevice == 0` (Mobile) and `data.syncId` matches (MS
`sync-events-handler`, @2584502) [C]:

| code | name (bundle) | official reaction (SW `onConnectionChanged`) |
|---|---|---|
| 1 | Active | resume the paused batch wait, or arm `batchTimeout` |
| 2 | Idle | pause the batch wait (`keepBatchWaitAcrossIdle`) or clear it. The PC may send 592; the official trigger is `RemoteDatabase.wakeup()` from the renderer [I: UI-driven]. zca-js sends 592 automatically, once [P] |
| 3 | WaitingConfirm | arm `connectTimeout` |
| 4 | Confirmed | step `Preparing`, arm `batchTimeout` |
| 5 | BypassConfirmed | same as 4 (expected when `tempKey` is valid [I]) |
| 6 | UserReject | fatal |
| 7 | UserCancel | fatal |
| 8 | MasterDeviceBusy | fatal (syncing with another device) |
| 9 | MasterDeviceLowStorage | fatal |
| 10 | MasterDeviceLogout | fatal |

`crates/zalo-sync::chunks::SyncDeviceStatus` matches this table.

Session steps (SW enum `Go`) [C]: `Init 0, Requested 1, Preparing 2 (confirmed),
ReceivingBackup 3, Fulfilled 4, Released 5`. A step never goes backwards.

Timers (SW `$o` session manager @291310, `Vo` session) [C]:

| Timer | Default in SW | Remote-config key (MS `getTimeoutConfigs`) | Armed |
|---|---|---|---|
| `connectTimeout` (error 1200 ConnectTimeout, UI "user did not confirm") | 10 000 ms | `<root>.{auto_sync,manual_sync}.awaiting_mobile_timeout_ms` | after the 590 ack (if non-zero), and on status 3. It counts from the first request of the run (`max(0, timeout - elapsed)`), and it is 0 once any session of the run has been confirmed |
| `batchTimeout` (1400) | 10 000 ms | `….batch_timeout` | after the 590 ack when `connectTimeout` is 0, on status 1/4/5, after every batch |
| `wakeupTimeout` (1300) | 180 000 ms | `….wakeup_timeout` | after a successful 592 |
| session record wait | 60 000 ms (fixed) | | first time a message batch needs the session before the metadata has been decrypted (`waitSessionRecord`, SW @290419) |
| download | 60 000 ms, 3 retries, 1 s delay, 2 concurrent | | per file (SW @382061) |

The defaults are overwritten by server remote config (`auto_sync` when started after
login, `manual_sync` from settings). Other keys in the same group: `batch_fail_policy`,
`max_percent_batch_fail`, `sync_conv_list`, `sync_recent_chat`, `max_time_range_d`,
`max_number_of_conv`, `max_number_of_msg_per_conv`,
`show_idle_banner_after_not_receive_user_confirm_event_in_ms`. The root key name was
not traced [I]. zca-js uses 120 s to confirm and 30 s between batches [P], a safer
default for zalor until the config is captured.

Dispose (591) `reason` (DLMS enum, search `e[e.OutDated=3]`) [C]: `0 UserCancel,
1 SyncSuccess, 2 Error, 3 OutDated`. It must be a JSON integer; a string leaves the
phone stuck on "syncing" [P, ctdozlite]. `crates/zalo-sync::chunks::DisposeReason`
has all four (`OutDated = 3` added with the driver).

- `release(reason)` sends 591 only if the step is past `Init`. If the 590 ack arrives
  after a release, the client sends a late 591 with the stored reason. [C]
- Each `{syncId, toDevice}` is saved in SecureLocalStorage key `sync-session-<uid>`
  when requested and removed after the dispose is acknowledged. At the next start,
  `cleanOldSyncSession` (SW @294925) sends 591 with `reason 3` (OutDated) for every
  leftover. [C]

Client-side error codes (DLMS module `o7eC` @14258808) [C]: batch `err` values set by the
phone are `0 Success, 101 EncryptMeta, 102 DecryptMeta, 201 EncryptMessage,
202 DecryptMessage, 301 Serialize, 302 Deserialize, 401 Compress, 402 Decompress,
501 IO, 502 PartitionNotFound, 601 NoiseId, 701 UploadError, 702 DownloadError,
999 Unknown`. Local codes are `1000 ClientNotSupport, 1100 Timeout,
1200 ConnectTimeout, 1300 WakeupTimeout, 1400 BatchTimeout, 1500 Network,
1600 BackupRangeError, 1700 DatabaseClosed, 1800 RequestSocketClosed`.

### 1.5 "Transfer after login" (`tempKey`) [C unless marked]

The phone can offer a sync while it confirms a QR login (the wait-confirm answer has
`needSyncMsg` [C, capture]). The server then pushes a 601 control
`{act_type:"transfer_msg", act:"transfer_after_login", data:{temp_key, imei, …}, ts}`.
MS accepts it when `temp_key` is non-empty, `imei` equals our client id, and the event is
recent (search `isTransferAfterLoginControlEvent`, `processTransferWhenLogin`). Its
`temp_key` becomes the `tempKey` of the **first** 590 of the run; later sessions send
`""` (SW `create`: `this.syncSessions.length ? "" : this.oneTimeKey`). The phone is
expected to answer status 5 (BypassConfirmed), with no prompt [I]. ctdozlite parses
the same event [P].

`transfer_msg` is also the Sync **V1** act_type. DLMS routes it to the V2 handler only
when `SyncController.isFeatureEnabled()`, and otherwise to the V1
`SyncMessageController` (search `case"transfer_msg":`). V1 (`pull_mobile_msg`
12000, RSA + `.db.crypt`) is out of scope. ctdozlite says Android phones answer only
V1 [P, unverified].

---

## 2. Delivery of the history

### 2.1 Control events [C]

Everything comes as cmd 601 `controls[].content` with `act_type:"transfer_sync2"`
(DLMS search `case"transfer_sync2":this._processSync2Ctrl`). `content.data` may be a
JSON string (zca-js parses it [P]). MS classifies (`sync-events-handler`):

| `act` | `data` fields | Meaning |
|---|---|---|
| `transfer_status` | `syncId, status, fromDevice` | phone state (§1.4) |
| `upload_batch` with `err == 0` | `syncId, idx, isLast, err, msgUrl, batchType, scopes[{partition, from?, to?}]` | one file is ready |
| `upload_batch` with `err != 0`, or `transfer_error` | the same, with `errorCode` (MS copies it to `err`) | the phone failed this batch; `scopes` says which partitions are lost |

`batchType` is `1` Message or `2` MetadataEmbedded (`chunks::BatchType`). For a
metadata batch SW renames every scope partition to `metadata_<syncId>`, and a non-zero
`err` rejects the session record, so every message batch of that session fails.

`isLast` is truthy on the last index; ctdozlite sees `1` [P]. The JSON type is
unconfirmed: accept a bool, a number or a numeric string.

### 2.2 Transport of the files [C]

`msgUrl` is an absolute URL. SW downloads it with `fetch(url, {signal, keepalive:true})`:
no extra headers, no cookies set by the code, no Zalo params (SW `executeDownload`,
@382061). The status mapping is 404, then `DOWNLOAD_STATUS_404`; ≥500, then
`DOWNLOAD_SERVER_ERROR`; any other non-2xx, then `DOWNLOAD_STATUS_NOT_200`. Files are
kept in Cache Storage by URL. zca-js downloads with the session's cookie-bearing
`request` [P]. Whether the host needs cookies, and whether the URL expires (in time,
or after 591), is **open**. Download before sending 591 (ctdozlite does, on
purpose [P]).

Framing: `[u32 LE length][chunk]` repeated, with a trailing partial length ignored
(SW class `Ul`, search `getUint32(e,!0)`). This is `chunks::split_chunks`.

### 2.3 Ordering, completion, acks [C unless marked]

- `idx` is one counter per `syncId` that covers **both** batch types: metadata and
  message batches both go through `handleResponse`, then `checkRequestfulfilled`.
- Duplicate `idx` values are dropped (`dedupBatchInfo`). `isLast` sets
  `totalBatch = idx + 1`. The session is **Fulfilled** when the set of distinct
  `idx` has `totalBatch` entries. Then the batch timer stops.
- Arrival order is not guaranteed. A message batch may come before the metadata batch;
  decrypting it waits up to 60 s for the session record. zca-js and ctdozlite decrypt
  metadata files first and queue message files [P].
- One partition may be split over consecutive indices. `expanseScopeIfNeeded` sets
  `to(idx) = from(idx-1) - 1`, so **higher `idx` means older messages** inside a
  partition [I from the code].
- **No per-batch ack** exists: no cmd is sent per batch, and nothing besides 590,
  591 and 592 appears in the sync channel. The only end-of-run signal is 591.
- **Resume after an interruption** is not a protocol feature [C]. A dead session is
  disposed (OutDated at the next start, or Error/UserCancel). The application then
  sends **new** 590s for the uncovered ranges. After a `BatchTimeout` on a
  multi-partition request, `takeUndeliveredScopes` re-requests the partitions with
  no successful scope, up to `rePrepareMaxRounds`. On restart, a `syncState.isStarted`
  flag makes MS offer "resume", which requests what is missing.
- The official engine downloads **lazily**: a scope's file is fetched and decrypted
  when a DB query needs it, with prefetch. Batch-at-the-end, as in zca-js, is
  equivalent for zalor.

---

## 3. Payload after decryption

Per chunk (SW loader `cc.load`, @304600) [C]:

```
chunk --decrypt--> plaintext --zstd decompress--> bytes --protobuf--> SyncChunk
```

The metadata batch goes through the **same** pipeline (`buildMetadata` calls
`loader.load`). Its plaintext is also a zstd `SyncChunk`, possibly empty: zca-js
drops empty metadata plaintexts [P]. The conversation and message databases use
separate loaders: `conversation-builder` (`deserializeConversation`) and
`message-builder` (`deserializeMessage`). zstd is `ZstdInit` (`decompress` on a stream
decoder). It is not BinNet/TLV, and `zalo-proto`'s parsers are not involved.

Protobuf schemas, from the jspb `deserializeBinaryFromReader` switches in SW (search
`proto.Sync2.Message.Message.deserializeBinaryFromReader=`, @13731). They are identical to
zca-js `src/sync/proto.ts` [C]:

```proto
package Sync2;
enum Shared.PlatformType { UNSPECIFIED=0; MOBILE=1; WEB=2; PC=3; SYSTEM=4; }

message Conversation.SyncChunk { PlatformType platform = 1; repeated Conversation conversations = 2; }
message Conversation.Conversation {
  string convId = 1;            // global noised id
  ConvType convType = 2;        // 0 unspecified, 1 ONEONE, 2 GROUP
  bool   respondedByMe = 3;
  uint64 lastTs = 4;            // ms
  uint64 lastGlobalId = 5;      // read as string by jspb
  uint64 lastClientId = 6;
}

message Message.SyncChunk { PlatformType platform = 1; repeated Partition partitions = 2; }
message Message.Partition { string id = 1; repeated Message messages = 2; }  // "oneone/<gid>" | "group/<gid>"
message Message.Message {
  string senderId = 1;          // global noised id
  uint64 clientId = 2;          // cliMsgId
  MessageStatus msgStatus = 3;  // 0 unspecified, 1 FAIL, 2 SENDING, 3 SENT, 4 RECEIVED, 5 SEEN
  int32  msgType = 4;
  uint64 timestamp = 5;         // ms
  int64  globalId = 6;          // msgId; "0" when absent (zca-js keys on cliMsgId then)
  string content = 7;           // text, or a JSON string for non-text types [P]
  MetaData meta = 8;
}
message Message.MetaData {
  repeated Attach attachs = 1; repeated Mention mentions = 2;
  Reference reference = 3; Quote quote = 4; Properties property = 5; uint64 ttl = 6;
}
message Message.Attach {        // all optional
  string type = 1; string extInfo = 2; string action = 3; string params = 4;
  string title = 5; string href = 6; string thumb = 7; string description = 8;
  int32 catId = 9; int32 id = 10; int32 childNumber = 11; string remains = 12;
  string zinstantData = 13; string zinstantMsg = 14;
}
message Message.Mention   { string uid = 1; int32 pos = 2; int32 len = 3; int32 type = 4; }  // uid "-1" = @All [P]
message Message.Reference { int32 type = 1; string data = 2; }
message Message.Quote {
  string attach = 1; string ownerId = 2; int64 ts = 3; string fromD = 4;
  uint64 cliMsgId = 5; uint64 globalMsgId = 6; string msg = 7; int32 cliMsgType = 8;
  uint64 ttl = 9; string partialQuote = 10;
}
message Message.Properties { int32 size = 1; int32 color = 2; int32 type = 3; int32 subType = 4; string ext = 5; }
```

Notes:
- Ids in the payload (`convId`, `senderId`, `quote.ownerId`, `mentions.uid`) are
  global noised ids. Resolve them in bulk with `/api/gid/decrypt` (zca-js: chunks of
  50) [C for the endpoint, P for the batching].
- Attachments carry **no file bytes**: `href`/`thumb` are URLs and `params` is JSON
  [P]. Media is fetched separately, like live messages.
- `msgType` values: ctdozlite maps `0/1` text, `2` doodle, `3/4/31` photo, `6` voice,
  `10` sticker, `12` recommended, `15` list action, `18` location, `19` video,
  `20` system, `21/24` webcontent, `22` file, `23` gif, `25` live video, `26` poll,
  `33` delete, `36` undo, `53` webcontent v2 [P, unverified].

---

## 4. Trusted-device linking over the network

### 4.1 When it is used [C]

- `getServerInfo` `settings.authentication.trusted_device{self_g, qr_format_trust_device, logo_qr}`
  goes to `key_sync.mergeServerConfig` (LS). The new QR (`Z1@…`) is generated only when
  **both** `self_g` and `qr_format_trust_device` are 1 (LS `genFirstQR`, @33314).
  Otherwise the PNG `base64_qr` (or a self-rendered `qr_cnt`) is shown. The first
  capture had all three set to `false`.
- reqqr sends `self_g` and `qr_form` (= `qr_format_trust_device`) as 0 or 1.
- After login, MS remote config `trusted_device{force_trusted_device, disable_keychain_enc,
  enc_algorithm, time_window_keep_alive_on_expired=180000}` controls the kickout of
  untrusted or expired devices (`pc-network.md` §4.3).
- Sync V2 does not use the trusted identity (§1.2). Whether the server refuses 590
  from an untrusted device under `force_trusted_device` is **open**.

### 4.2 Requests and fields [C unless marked]

| Step | Carrier | Fields | zalo-sync |
|---|---|---|---|
| 1. QR | reqqr answer `token_id` (or `ntk` for QR2) | QR text `Z1@basE91(LinkingQrProto{token, identity_key, linking_secret, timestamp, device_type, relink_id})` | `generate_linking_secret`, `LinkingQr::to_qr_string`; `relink_id()` for re-link |
| 2. Scan | `GET <chk_wait_scan>&lang=` | `data.link_data{enc_link_data, enc_link_hmac}` (base64) | `create_companion_linking_proof` |
| 3. Confirm | `GET <chk_wait_cfirm>` + `&encLinkingMetaData=&encAccountSign=&encDeviceSign=&encPK=` (`encodeURIComponent`, LS `genUrlWaitingConfirm`) | proof `linking_metadata`, `account_signature`, `device_signature`, own public IK. The byte-to-string encoding is base64 [I] | `CompanionLinkingProof` |
| 4. Device list | confirm answer `data.devices` | handed to `completeLinkingDevice(devices, uid)`, then `completeDeviceLink(uid, {devices})` (LS @36690). It fails if a re-link uid differs | `verify_device_list` (after JSON→proto, below) |
| QR2 | wait_scan `error_code -20` | `genSecondQR(ntk|qr_cnt, base64_qr, regen_qr, uid, master_id)`: reuse the state if uid and masterId match and `regen_qr == 1`, otherwise delete the link history and create a new state with `masterId` | |
| re-link failure | `-21` | `triggerClearRecordAfterQR2RelinkFailed` deletes the link history | |
| list push | cmd 601 `{act_type:"user_devices", act:"update_user_devices", data, ts}` (DLMS `case"user_devices"` @11951947, MS @2079174) | `data` is the device list | verify, then upsert into `TrustStorage.DeviceList` |
| list pull | `GET {aext}/api/devices/linked` (cmd 15302, `params=enc({imei})`); the answer `data` is session-AES JSON; 3 tries; `error_code 221` means wait until `nextTs` (DLMS `ngVA` @14237726) | `{devices:{…}}` | same |

**Device-list JSON** (LSMS `toQualifiedDeviceList`, @57987) [C for the mapping, I for
base64]:

```text
devices.masterId      -> DeviceListProto.master_id
devices.encIdentity   -> identity_key (primary IK)
devices.lastUpdateTs  -> timestamp
devices.encSignature  -> signature
devices.companions[]  -> {id -> CompanionDeviceProto.id, linkId -> link_id, encIdentity -> identity_key,
                          platform, status, expireTs -> expiration,
                          encAccSign -> account_sig, encDeviceSign -> device_sig}
```

The JS passes this as a **struct** (`VerifyDeviceListFromStruct`). zalor must rebuild
`DeviceListProto` with each companion as a `CompanionDataProto{data = encode(CompanionDeviceProto)}`
and call `verify_device_list(bytes, primary_ik)`. The list signature covers the
canonical prost encoding of those `CompanionDataProto`s, so field order and the
omission of defaults matter. Whether JSON `platform` uses the JS enum (`Web 1, Pc 2`) or
the wire value (`Web 0, Pc 1`) is **open**. Try both against the signature.

Expiry policy (not ported, `trusted_device_protocol.md` "Still open"): MS
`checkExpirationForCurrentDevice` calls `handleCaseExpired(remaining)` when 24 h or
less remain and `handleDeviceRecovered` otherwise. A queue-control overflow triggers
`handleDeviceListOverflow`, which does a pull.

The LinkingBridge 201–206 handshake still has no entry point.

---

## 5. Rust integration plan

**Status (2026-12-06):** implemented as `crates/zalo-client/src/sync2` (one module instead of
the split below): `SyncIo` plays the `SyncChannel` role (ws request, download, id lookup);
`session.rs` has the sans-IO `Collector` and the request/dispose I/O; `run.rs` the whole run;
`identity.rs` the persisted `ik` and pending `syncId`s; `store.rs` the local history;
`convert.rs` the mapping to `GroupMsg`. zstd and the `Sync2` protobufs are in
`crates/zalo-sync/src/history.rs`. The trusted-device path (§5.3) is **not** implemented.

### 5.1 Crate placement

| Crate | Owns | Additions needed |
|---|---|---|
| `zalo-sync` (pure, no I/O) | crypto (`sync`, `trust`, `keys`), framing (`chunks`) | `DisposeReason::OutDated = 3`; a `BatchError` enum (codes in §1.4); prost `Sync2` messages from §3 (`history` module); optional `DeviceListProto` builder from typed parts (no serde) |
| `zalo-realtime` (ws, being built) | frames, cmd 1 key, ping, reconnect, `RealtimeEvent::Control` for 601 | **request/response by `reqId`**: `request(cmd, sub_cmd, body, timeout) -> Result<Value>`, with `{data, reqId}` wrapping for 590/591 and the raw body plus `reqId` for 592, and an error when the socket closes while a request is pending (to map to 1800). Keep 601 generic; the typed sync parse lives in the client |
| `zalo-client` | HTTP, session, login | new `sync_v2` module (below); `login::qr` trusted path; `api` calls `gid/encrypt` (12053), `gid/decrypt` (12054), `devices/linked` (15302); a zstd decoder (`ruzstd`, pure Rust) |

`zalo-client` does not depend on `zalo-realtime` today. The driver should take a small
trait so neither crate has to depend on the other:

```rust
trait SyncChannel {
    async fn request(&self, cmd: u16, body: serde_json::Value, timeout: Duration) -> Result<Value>;
    fn controls(&self) -> impl Stream<Item = ControlEvent>; // act_type/act/data of 601
}
```

The app (`apps/zalor`, `apps/zalor-cli`) implements it on top of `RealtimeHandle`.

### 5.2 `zalo-client::sync_v2` modules

| Module | Responsibility | zalo-sync calls |
|---|---|---|
| `wire.rs` | serde types: `SyncRequest` (§1.1), `Dispose{sync_id, to_device, reason: u8}`, `WakeUp`; `SyncControl` parsed from `ControlEvent` (`TransferStatus`, `UploadBatch`, `TransferError`, `TransferAfterLogin{temp_key, imei, ts}`, `UserDevices`), accepting string, number or bool fields | `SyncDeviceStatus::from_code`, `BatchType::from_code` |
| `keys.rs` | process-lifetime `ik` (one `KeyPair` per logged-in run, reset on logout; optionally persisted per account, see §1.2), fresh `ek` per session | `keys::KeyPair::generate`, `PublicKey::to_bytes` |
| `session.rs` | **sans-IO** state machine per `syncId` (below). Input: control events, request results, timer expiry. Output: actions | |
| `batch.rs` | download, split, decrypt, decompress, decode | `chunks::split_chunks`, `sync::decrypt_metadata(chunk, &ik, &ek.private)`, `sync::decrypt_message(&session, chunk)`, `history::{ConversationChunk, MessageChunk}::decode` |
| `run.rs` | the whole run: one conversation session, then message sessions of at most 30 partitions with one priority each, sequential `ussidx`, `tempKey` on the first only; dedupe messages by `globalId`, or `c<clientId>` when it is `0` | |
| `ids.rs` | PC id to `oneone/`/`group/` + global id (12053); global to uid (12054, chunks of 50) | |
| `store` (app side) | persist pending `syncId`s; at startup send 591 `OutDated` for leftovers | `DisposeReason::OutDated` |

State machine (mirrors SW `Vo`/`Go`; times come from config, with zca-js values as
defaults):

```text
Init --send 590--> (ack code 0) Requested       ack!=0: 211 => ClientNotSupport, else Net error -> Released(Error)
Requested/any:  status 3            -> arm confirm timer (connectTimeout)
                status 4|5          -> Preparing, arm batch timer
                status 1            -> arm batch timer
                status 2            -> pause batch timer; optionally send 592 once, arm wakeup timer
                status 6..10        -> Released(UserCancel for 6/7, Error otherwise); 591
                upload_batch/err    -> ReceivingBackup; dedupe idx; record scope; isLast => total=idx+1;
                                       re-arm batch timer; if |idx set| == total -> Fulfilled
                timer expiry        -> Released(Error) with ConnectTimeout/BatchTimeout/WakeupTimeout; 591
Fulfilled       -> download+decrypt all files (metadata files first) -> 591 SyncSuccess -> Released
user cancel     -> 591 UserCancel -> Released
```

Output actions: `Send590(SyncRequest)`, `Send591(reason)`, `Send592`,
`Download{idx, url, batch_type}`, `ArmTimer(kind, ms)`, `Done(result)`. Keeping it
sans-IO makes replaying a captured 601 sequence a plain unit test.

### 5.3 Trusted-device path (`zalo-client::login::qr`)

1. Read `trusted_device{self_g, qr_format_trust_device}` from the getServerInfo
   answer. When both are 1, send `self_g=1, qr_form=1` in reqqr.
2. Generate `KeyPair` and `generate_linking_secret`, then
   `LinkingQr{token: token_id, …, device_type: Pc}.to_qr_string()`. The UI renders that
   string instead of `base64_qr`.
3. On wait-scan `link_data`, base64-decode, call `create_companion_linking_proof`,
   and append the four `enc*` params to `chk_wait_cfirm`.
4. On confirm, convert `data.devices` (JSON) to `DeviceListProto` and call
   `verify_device_list(bytes, proof.primary_identity)`. Check that our IK is listed.
   Persist `{uid, ik pair, linking_secret, primary_ik, linking_timestamp, device list}`
   in the keyring or session store (it is the official `Trust.db` equivalent).
5. Later: on a 601 `user_devices/update_user_devices` push, or a pull from
   `/api/devices/linked`, re-verify and replace.
6. Re-link (`-20`, `-21`): `relink_id(primary_ik, companion_ik, secret, linking_ts)`.

### 5.4 Test fixtures to derive from a capture

| Fixture | Built from | Test |
|---|---|---|
| `sync/590_send.json`, `590_ack.json`, `591_send.json`, `592_send.json` | `ws.send` and `ws.recv` with cmd 590/591/592 | `wire.rs` round-trip; `reqId` correlation in zalo-realtime |
| `sync/controls_<scenario>.jsonl` | `ws.recv` cmd 601 `decoded_text`, filtered to `transfer_sync2`, `transfer_msg` and `user_devices` | parse plus state-machine replay (expected actions and final reason) |
| `sync/kat_metadata.json` | **raw** `di.call` `sync2-proto.genSyncKeyPair` / `genIdentityKeyPair` results (private keys) plus `decryptMetaData` args and results | `decrypt_metadata` reproduces `sessionRecord`, `senderIdentity` and `plaintext` from real phone output |
| `sync/kat_message.json` | raw `di.call` `decryptMessage(chunk, sessionRecord)` args and results | `decrypt_message` |
| `sync/batch_<idx>.bin` | the downloaded file bytes (see the gap below) | `split_chunks` count equals the number of decrypt calls |
| `sync/chunk_conv.bin`, `chunk_msg.bin` (zstd) and `.json` (toObject) | the decompressed protobuf with its `toObject()` | `history` decode, field by field |
| `trust/link_*.json` | wait_scan `link_data`, `worker.call createCompanionLinkingProof` args and results, the confirm URL query, confirm `data.devices`, `worker.call verifyDeviceList`/`completeDeviceLink` | proof KAT; JSON→proto→`verify_device_list` must accept the real list |
| `trust/devices_linked.json`, `user_devices.json` | `/api/devices/linked` decrypted answer; 601 `user_devices` | the same verification |

### 5.5 Optional hardening

The official client trusts the metadata key blindly. If trusted-device linking is
active, zalor could warn when `MetadataDecrypted::sender_identity` differs from the
verified primary IK. Whether the phone signs sync metadata with that same key is
unknown, so the comparison stays a warning until a capture with both flows shows it.

---

## 6. Capture checklist

Prerequisite: the PC client must reach the websocket. In the first capture the
post-login bootstrap stalled before `setEndpoints`: the extracted app was not patched, so it had
no Linux sqlite3 or db-cross-v4 (see `tools/capture/README.md`, "Prerequisites"). Use `--raw` only for the KAT scenarios, on a
throwaway account, and keep raw output local.

**Hook coverage today** (`tools/capture/README.md`): `ws.send`/`ws.recv` (decoded 601
text), `http.request`/`http.response` (fetch included), `di.call` for `sync2-proto`
(SW resolves it with `ModuleContainer.resolve(da)`, so the hook should see it),
`wasm.call` for `zprotoSync2*` and `zprotoEd25519GenerateKeyPair`, and `worker.call`
for trust. **Gaps** to close before the sync capture is useful:

1. `fetch` responses with a binary content type keep only the status and length.
   Raw mode needs the body (base64) for `msgUrl` downloads, or the batch files have to
   be extracted from the profile's Cache Storage afterwards. A cached file is not
   fetched again, so clear the cache or use a fresh profile.
2. The zstd and protobuf step (SW singleton `zi`: `decompress`,
   `deserializeMessage`, `deserializeConversation`) is not in the `di.call` token
   list. Add it, or rely on `di.call decryptMessage` results plus offline zstd.
3. The redact mode must keep (as categories) `syncId`, `msgUrl` host/path shape,
   `ik`/`ek` lengths and `tempKey` presence, and must not drop the 601 `data` string.

**Events to check per run**: `ws.send cmd 590` (body shape, `reqId`); `ws.recv cmd 590`
(ack envelope, `data.reqId`, `err`); every `ws.recv cmd 601` with
`act_type` `transfer_sync2` (status sequence, `fromDevice`, `upload_batch` fields and
JSON types of `isLast`/`batchType`/`idx`/`scopes`); `http.request`/`http.response` for
each `msgUrl` (host, cookies sent or not, status, `content-type`, length, timing relative
to 591); `di.call sync2-proto.{genIdentityKeyPair, genSyncKeyPair, decryptMetaData, decryptMessage}`;
`ws.send cmd 591` (`reason`, and whether downloads finished first); `ws.send/recv 592`;
`http.*` to `/api/gid/encrypt|decrypt`; confirm that `/api/transfer-sync-v2/request-sync`
does **not** appear.

**Scenarios** (one `--session` each, with `notes.txt` timestamps):

| # | Scenario | Settles |
|---|---|---|
| S1 | Manual sync from Settings, confirm on the phone, small account (a few chats with text) | the happy path: 590 shape, status 3→4, metadata and message batches, `idx`/`isLast`, 591 reason 1, the first KAT (raw) |
| S2 | Sync after a fresh QR login, accepting "sync messages" on the phone | `needSyncMsg`, `transfer_after_login` (`temp_key`, `imei`, `ts`), `tempKey` in the first 590 only, status 5 |
| S3 | Reject on the phone; separately, cancel on the phone mid-transfer | statuses 6 and 7, 591 reason on each |
| S4 | Phone app sent to the background before confirming, then reopened | status 2, whether and when the client sends 592, the wake-up answer, status 1 |
| S5 | Phone offline (airplane mode) | no status; `connectTimeout` value from remote config; 591 reason |
| S6 | Cancel on the PC mid-transfer; separately, quit the PC mid-transfer and restart | 591 reason 0; at restart, 591 reason 3 (OutDated) for the saved `syncId` |
| S7 | Large history (one chat with thousands of messages, several chats, a group) | multiple message sessions (`ussidx` 0..n), a partition split across indices (`scopes.from/to`), arrival order, message batches before metadata, `batchSize` |
| S8 | Rich content in history: photo, file, voice, sticker, link, location, poll, quote, @mention and @All, recalled message, call log | `msgType` values, `content` JSON, `meta.attachs` fields (`href`/`thumb` hosts) |
| S9 | Android phone vs iPhone (if available) | whether Android answers `transfer_sync2` (ctdozlite claims it does not) |
| S10 | Trusted-device QR login, only when the server sends `self_g=1` and `qr_format_trust_device=1` (check `getServerInfo` first; the first capture had them off) | QR text, `link_data`, confirm URL `enc*` encoding, `devices` JSON (`platform` numbering, base64), `worker.call` proof and verify KATs |
| S11 | Re-login on the same profile after logout (re-link, QR2 `-20`); link or unlink another device while logged in | `relink_id`, `regen_qr`, 601 `user_devices/update_user_devices`, `/api/devices/linked` |

---

## 7. Open questions

1. The 590 ack envelope (`error_code` vs `data.err`) and every non-zero code besides 211.
2. Whether `msgUrl` needs cookies or headers, and its lifetime (in time, and after 591).
3. The remote-config root key and values for the timers and query limits, and the
   official `priority` constants (zca-js: High 0, Low 2; ctdozlite sends 1).
4. Whether the server rejects 590 from an untrusted device under `force_trusted_device`.
5. Whether the phone signs sync metadata with its trusted-device primary IK (§5.5).
6. The JSON `platform` numbering and the byte encoding in device-list and proof
   strings.
7. Who triggers 592 in the official UI, and what it answers.
