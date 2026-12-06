# Zalo end-to-end encryption (E2EE)

How the official Zalo PC client (26.11.x, `~/Projects/zalo-for-linux/app/pc-dist/`) encrypts
1-1 and group chats, and what zalor implements (`crates/zalo-e2ee`,
`apps/zalor/src/real/e2ee.rs`). Read-only study of the user's own install; nothing was copied.

Marks:

| Mark | Meaning |
|---|---|
| **[V-bundle]** | Read in the PC bundle (`compact-app-pc.6ed8ac72dac5ca3df561.js`, offsets `PC@n`) or in `libs/libsignal-protocol.static.js` (`LS`). |
| **[V-node]** | Checked by running Zalo's own `libsignal-protocol.static.js` in Node (`crates/zalo-e2ee/tests/gen_vectors.js`); zalor reproduces the bytes (`tests/vectors.rs`). |
| **[V-cap]** | Seen on the wire in capture web-1 (`capture-2026-12-06-web-1-ws.md` §2.3, §3.5, §3.6). |
| **[I]** | Inferred from code paths or naming, not observed. |
| **[U]** | Unknown. |

No live E2EE traffic has been sent or received by zalor yet; see §12 for the test plan.

## 1. Summary

- Zalo PC ships **libsignal-protocol-javascript** (the old Signal JS library, emscripten
  curve25519 + WebCrypto) as `libs/libsignal-protocol.static.js`, with the HKDF info strings
  renamed: `WhisperText` → `ZaloText`, `WhisperRatchet` → `ZaloRatchet`, `WhisperMessageKeys`
  → `ZaloMessageKeys`. Zalo also added a session-timestamp check (`getSessionTs`) and logging.
  **[V-bundle]** (`LS`, `initSession`, `calculateSendingRatchet`, `encrypt`, `doDecryptWhisperMessage`)
- So the protocol is libsignal v3: X3DH (no one-time prekey required), Double Ratchet, AES-256-CBC
  + HMAC-SHA256/8, `WhisperMessage`/`PreKeyWhisperMessage` protobufs with version byte `0x33`.
  No sealed sender. **[V-bundle] [V-node]**
- Group chats use libsignal **sender keys**, reimplemented in the bundle with info `ZaloGroup`.
  **[V-bundle]**
- Key management and session setup go over the **chat websocket** (cmds 540–564), not HTTP.
  There is no HTTP prekey-bundle endpoint. Encrypted messages are sent with HTTP
  (`/api/e2ee/pc/message/*`, `/api/e2ee/pc/group/*`) and arrive on the websocket (551/552,
  offline queues 513/515/713/715, 514). **[V-bundle] [V-cap]**
- The server is the only trust anchor: `isTrustedIdentity` always returns `true` (no identity
  check, no safety numbers in the protocol path), and PC derives its identity key from
  `SHA-256("<uid>:<deviceId>")`. **[V-bundle] [V-node]**

## 2. Device identity and registration

### 2.1 Devices

One E2EE device per platform per account: `DeviceIds {MOBILE: 0, WEB: 1, PC: 2, SYSTEM: 3,
UNKNOWN: 6}`. A peer device is the libsignal address `name = "<uid>_<deviceId>"`,
`deviceId = <deviceId>`; its string form `"<uid>_<d>.<d>"` keys the session store.
**[V-bundle]** (`DeviceIds`, `Object(l.c)(e,t)` = `` `${e}_${t}` ``, `SignalProtocolAddress`)

zalor signs in as Zalo PC, so it uses device 2 (`zalo_e2ee::device::PC`).

### 2.2 Keys (`_generateIdentityAsync`, `_generatePreKeyBundleAsync`) [V-bundle]

| Key | How PC makes it |
|---|---|
| identity | `KeyHelper.generateIdentityKeyPair(SHA-256(utf8("<uid>:<deviceId>")))`: the hash is the private key (clamped). Anyone who knows the uid can compute a PC's identity key. **[V-node]** (vector `identity_from_uid`) |
| registration id | `16383 & random u16` (0 is treated as missing). Sent as `iKey.id`; peers call it `iid`. |
| signed prekey | id = registration id + 1; `XEdDSA(identity, 0x05 ‖ spk.u)` (libsignal `curve25519_sign`, deterministic). **[V-node]** |
| one-time prekeys | 20 at a time, ids registration id + 3 … + 22, continuing (`signal_cur_opid`). Refill on 549 `REQUEST_PREKEYS` with 542 `SUBMIT_PREKEYS`. |

Keys are `0x05 ‖ u` (33 bytes) and sent base64. zalor: `identity::LocalIdentity` follows the
numbering, but **draws a random identity key** (peers do not check identities, so this
interoperates; `zalo_pc_identity` reproduces Zalo's for the test).

### 2.3 Registration over the websocket [V-bundle] [V-cap]

Requests are `{data: <body>, reqId}`; answers carry `data` with `err` (0 = ok).

| cmd | body | answer `data` |
|---|---|---|
| 564 `GET_KEY_ID` | `{platformType: <deviceId>}` | `{err, keyId, submitTs}` (`err` -1: nothing registered) |
| 540 `SUBMIT_BUNDLE` | `{delSS: 0\|1, key: {deviceId, preKey: {iKey: {id: regId, key: b64(IK)}, signature: b64, spKey: {id, key}}, opKeys: [{id, key}] ×20}}` | `{err, keyExists, iid, ts, devices: []}` |
| 542 `SUBMIT_PREKEYS` | `{deviceId, id: regId, opKeys: [{id, key}]}` | — |
| 563 `GET_LIST_USER_E2EE` | `{reqIid: 1}` or paged `{reqIid: 1, first, lastId}` | `{ts, threads: [{uid, devices: [{di, iid}]}], uids, waitUids, pendingUids: [{uid, deviceId, ts}], hasMore, lastId}` |

Start-up (`initializeAsync`, `PC@…GpJY`): load the local keys; 564 and compare `keyId` with the
local registration id; on a mismatch, a missing key, a restored or corrupted database: generate
a new bundle and 540 it (`delSS` 1 when `enable_notify_delete_session`), then init sessions with
the account's other devices (§3), then 563 and merge the thread list, marking every listed peer
"stale" so sessions are rebuilt lazily. **[V-bundle]**

`delSS` 1 makes the server tell peers (548 `NOTIFY_DELETE_KEY`) to drop their sessions with this
slot. **[I]** from the name and the `enable_notify_delete_session` / `_actualTsSentDeleteKey`
bookkeeping.

## 3. The trusted-device requirement; how a new PC joins

What the bundle shows:

1. A new PC (or a re-login with a fresh database) registers its own keys (540). Nothing in the
   E2EE code checks the trusted-device linking of `trusted_device_protocol.md`; the E2EE
   initialiser has no trust gate. **[V-bundle]** (no `trust` reference in the E2EE module)
2. It then sends a session init (543) to its **own** other devices (the phone), carrying the
   plaintext `{"subDevice":[…]}`. The phone answers with 544 and starts including the PC in its
   fan-out. **[V-bundle]**
3. Peers learn of the new device through 548 (from `delSS`) and the 541 device list; they
   rebuild sessions on their next send (`checkSessionThenInit`, `re_encrypt_for_stale_sessions`).
   **[V-bundle] [I]** (the server side of 548)
4. Messages sent before that were encrypted for the old keys: they show "Waiting for this
   message" / "Unable to show this message right now" (`CHANGE_DEVICE`, iid mismatch), and can
   only come over with "Sync messages from phone" (Sync V2, plaintext transfer).
   **[V-bundle]** (`MESSAGE_ERRCODE.CHANGE_DEVICE`, `STR_E2EE_WAITING_MSG`)

Error 10002 ("chat needs a trusted device") is **not** in the bundle's E2EE code; it comes from
the alolite ADR (`prior-art.md`). It is probably the server refusing a plain `message/sms` to an
E2EE thread from a device without E2EE keys. **[I]** zalor maps it to a notice (§11).

Error texts the PC shows when a device lacks keys: "Re-login into Zalo on your mobile device and
Zalo PC and try upgrading again" (`STR_E2EE_UPGRADE_FAIL_MISS_BUNDLE_KEY_*`, 541 `err` -9).
**[V-bundle]**

## 4. Session setup (X3DH)

### 4.1 Fetching bundles: 541 `GET_BUNDLE` [V-bundle] [V-cap]

Body `{uids: [{uid, deviceId}], isReInit, msgInfoNoti, isAutoUpgrade}`; `deviceId` -1 = all
devices. Answer `{err, keys: [{uid, err, keys: [{deviceId, preKey: {iKey: {id, key}, signature,
spKey: {id, key}}, opKeys: [{id, key}]}]}], errData: [{uid, deviceId, err}]}`; only `opKeys[0]`
is used. Errors: -1 unknown, -2 no bundle, -3 not supported, -4 timeout, -5 own device not
supported, -6 group permission, -7 device inactive too long, -8 blocked, -9 own device without
bundle (`errData` says which: 0 phone, 1 web, 2 PC), -10/-11 blacklist, -12 not E2EE-by-default.

### 4.2 Key agreement (`initSession`) [V-bundle] [V-node]

```
initiator (Alice, from Bob's bundle; verifies XEdDSA(IK_b, SPK_b) first):
  EK = new key pair
  master = 0xFF×32 ‖ DH(IK_a, SPK_b) ‖ DH(EK, IK_b) ‖ DH(EK, SPK_b) [‖ DH(EK, OPK_b)]
  RK = HKDF-SHA256(master, salt 0×32, "ZaloText")[0..32]
  R  = new ratchet key pair;  (RK, CK_s) = HKDF(DH(R, SPK_b), salt RK, "ZaloRatchet")
  session: sending chain keyed by R.pub, lastRemoteEphemeral = SPK_b, previousCounter 0,
           pendingPreKey {preKeyId?, signedKeyId, baseKey: EK.pub}
responder (Bob, on a PreKeyWhisperMessage):
  master = 0xFF×32 ‖ DH(SPK_b, IK_a) ‖ DH(IK_b, EK) ‖ DH(SPK_b, EK) [‖ DH(OPK_b, EK)]
  RK as above; our ratchet key = SPK_b; lastRemoteEphemeral = EK; no chain yet
```

HKDF is RFC 5869 (three 32-byte blocks, counter from 1). A missing one-time prekey on the
responder is only logged, and the session is built without it (the MAC then fails). Bob deletes
the one-time prekey after the first successful decrypt.

### 4.3 The init message: 543 `INIT_SESSION` [V-bundle] [V-cap]

After building a session the sender encrypts `{"subDevice":[<its other device ids>]}` (or `[]`)
and sends `{type, uidTo, data: [{deviceId, data: <envelope>}]}`. `type` is 1 when turning E2EE on
with the peer (`initType "enable"`) or forwarding sub-devices, else 0. Answer `{reqId, ts, err}`.
The receiver gets it as an `eesession` item (§7) and answers with 544 `ACK_INIT_SESSION`
`{type: 1, uidTo, data: [{deviceId, ts, data: <envelope of {"subDevice":[…]}>}]}` (or `type 0`
with `{iid}` when it could not decrypt), then 545 `DONE_PROCESS_SESSION`.

## 5. Message format

### 5.1 Protobufs (`signal/MessageProtocol.proto`, package `MessageProto`) [V-bundle]

```proto
message SignalMessage       { optional bytes ratchetKey = 1; optional uint32 counter = 2;
                              optional uint32 previousCounter = 3; optional bytes ciphertext = 4; }
message PreKeySignalMessage { optional uint32 registrationId = 5; optional uint32 preKeyId = 1;
                              optional uint32 signedPreKeyId = 6; optional bytes baseKey = 2;
                              optional bytes identityKey = 3; optional bytes message = 4; }
message SenderKeyMessage    { optional uint32 id = 1; optional uint32 iteration = 2; optional bytes ciphertext = 3; }
message SenderKeyDistributionMessage { optional uint32 id = 1; optional uint32 iteration = 2;
                              optional bytes chainKey = 3; optional bytes signingKey = 4; }
```

(The file also has libsignal's storage messages; the JS library keeps sessions as JSON instead.)

### 5.2 Framing [V-bundle] [V-node]

```
message keys:  (AES key, MAC key, IV‖_) = HKDF(chain message key, salt 0×32, "ZaloMessageKeys")
WhisperMessage (type 1)  = 0x33 ‖ SignalMessage ‖ HMAC-SHA256(MAC key,
                           IK_sender ‖ IK_receiver ‖ 0x33 ‖ SignalMessage)[0..8]
                           ciphertext = AES-256-CBC/PKCS#7(key, IV[0..16], plaintext)
PreKeyWhisperMessage (type 3) = 0x33 ‖ PreKeySignalMessage{…, message = whole WhisperMessage}
envelope (what goes in JSON) = base64(type ‖ body)       (concatMsgWithType / splitTypeAndMsg)
```

Version check: high nibble ≥ 3 and low nibble ≤ 3. Every message is a type 3 until the first
reply from the peer decrypts (`pendingPreKey`).

### 5.3 Several ciphertexts per message [V-bundle]

A message is encrypted field by field, each a separate ratchet message (`encrypt(e, deviceId,
...texts)`, empty strings are left empty): text → `[text, styles JSON]`; mention → `[text,
styles, gUid…]`; photo/file/video/voice → `[base64 AES key of the uploaded file
(`e2esession=` URL parameter), params, thumb key, title, description, …]`; sticker → `[id, catId,
type, params]`. Media are uploaded encrypted with AES (linear AES-GCM or block-by-block, `version=2`)
and the key travels inside the ratchet message. zalor handles text only.

## 6. Sending and multi-device fan-out [V-bundle]

`encryptForAllDevice` / `getBroadcastAddress`: the targets are every active device of the peer
(from the metadata of 563/541) **plus every other device of our own account**; inactive devices
are skipped and stale sessions re-initialised first. Each target gets its own ciphertext.

1-1 text, `POST {chat_e2e}/api/e2ee/pc/message/sms` (cmd id 16000, query `nretry`), form
`params = encodeAES(JSON)` with

```
{listParams: JSON.stringify([
   {message: <envelope>, textProperties?: <envelope>,
    e2eeExt: JSON.stringify({version: 0, compat_version: 0, sender_iid?: <our regId>, iid: <their regId>}),
    ttl: 0, toId: <uid of that device's owner>, platform: <deviceId>}, …]),
 destType: 3, threadId: <peer uid>, clientId}
```

`sender_iid` is added when the server config `e2ee.attach_sender_registration_id` is set
(1-1 only). The other kinds use the same shape at `/api/e2ee/pc/message/{quote,link,gif,sticker,
photo,file,contact,forward,undo,multi_undo,delete,deleteconver}` and receipts at
`/api/e2ee/pc/t/message/{delivered,seen}`. Groups: `/api/e2ee/pc/group/*` with one entry (the
sender-key ciphertext) plus `clientId`. The answer shape is not captured. **[U]**

## 7. Receiving

### 7.1 Commands and queues [V-bundle] [V-cap]

| cmd | what |
|---|---|
| 551 `RECEIVE_ONEONE`, 552 `RECEIVE_GROUP`, 535 `PUSH_MISS` | online pushes, same container as 501/521 (`msgs`, `groupMsgs`) |
| 513, 713 (PC), 515, 715 (Web), 514 (group) | offline E2EE message queues (server config `socket.e2ee_queues`, `offline_msg_e2ee_pc`) |
| 516 (PC), 517 (Web) | offline session queue: `eesession[]` |
| 543 / 544 (subCmd 1) pushes | `eesession[]`: inits from peers, acks of ours |
| 545 | `DONE_PROCESS_SESSION` request: `{queueName: "", info: [{gid: msgId, cmd, subCmd: 0, sid: uidFrom, deviceId}]}` |
| 548 `NOTIFY_DELETE_KEY`, 549 `REQUEST_PREKEYS`, 550 `SUBDEVICE_UNSUPPORT`, 553/554 delivered/seen acks, 580/581 disable/enable, 582 group downgrade | control pushes |

`eesession` item: `{cmd, subCmd, msgId, sessionData: {uidFrom, uidTo, reqServerTs, forwardTs,
data: <envelope>, deviceId, msgId, type}}`. **[V-cap]**

### 7.2 A message [V-bundle]

An E2EE message is a normal message item (`msgId, cliMsgId, msgType, uidFrom, idTo, content,
paramsExt, ts, …`) where `content` holds the envelope (text) or an object whose fields hold
envelopes; `paramsExt.platformType` is the **sender's device id**; and `e2ee` is a JSON string
`{version, compat_version, iid, sender_iid, retry}`. A message is E2EE when it came on one of
the cmds/queues above or carries `e2ee` (`getMsgE2eeStatus`). `uidFrom "0"` from our own device 2
is our own send echoed back ("receiving msg on sender chain, skip"). The server delivers to each
device only the entry addressed to it **[I]**. A message with `compat_version` above what the
client knows is shown as failed.

## 8. Decryption and ratchet state [V-bundle] [V-node]

- Chain step: message key `HMAC(CK, 0x01)`, next chain key `HMAC(CK, 0x02)`; counters start at -1.
- New ratchet key from the peer (`maybeStepRatchet`): derive the old receiving chain's keys up to
  `previousCounter`, close it (keep its message keys, drop its chain key; at most 10 old chains),
  add a receiving chain `HKDF(DH(our R, their R'), RK, "ZaloRatchet")`, drop our sending chain
  (`previousCounter` = its counter), make a new ratchet key and a new sending chain.
- Skipped message keys stay per chain; at most `MAX_MESSAGE_KEYS` (2000, server config
  `e2ee.max_message_keys` can only raise it) ahead.
- A session record holds up to 40 sessions (keyed by base key); one is open. Decryption tries the
  open one, then the archived ones newest first; a duplicate (`MessageCounterError`) stops the
  search; the session that worked becomes open (PC's `getSessionTs` can prevent that for old
  messages). A prekey message with a known base key reuses that session.
- Errors map to `MESSAGE_ERRCODE`: -2 old counter, -3 no record, -4 too many keys, -5 changed
  device, -6 no session, -7 bad MAC, -8 closed chain, -9 bad version.

zalor's `session.rs` implements these rules; `tests/vectors.rs` replays a Zalo transcript
(prekey messages out of order, three ratchet steps, an old-chain skipped key) and matches every
ciphertext byte for byte.

## 9. Group E2EE (sender keys) [V-bundle]

- `GroupCipher`: chain `seed' = HMAC(seed, 0x02)`, message seed `HMAC(seed, 0x01)`; message
  keys `HKDF(seed, 0×32, "ZaloGroup")` → IV (16) ‖ AES-256 key (32); AES-CBC.
- `SenderKeyMessage` = `0x33 ‖ proto{id, iteration, ciphertext} ‖ XEdDSA(signing key)` (64).
- Sender-key distribution: per member device over the pairwise sessions, 561
  `INIT_SESSION_GROUP` `{type, uidTo, data: [{deviceId, data, ts}], tId: <group>}`; group
  compatibility 562; group list `/api/group/getlg/e2ee`.
- **Finding:** PC's `verifySignature` checks `message[0 .. len-64+1]` (one signature byte too
  many) and treats libsignal's `verifySignature` result (which is `true` when verification
  **fails**) as success, so it never rejects a group message signature. **[V-node]** (Zalo's
  `Curve.verifySignature` returns `false` for a valid signature, `true` for a tampered one.)
- zalor: `group.rs` has the cipher and distribution message (verifying signatures correctly);
  group send/receive is not wired, and E2EE group messages show a notice.

## 10. Thread flag and key storage

- **Thread flag** [V-bundle]: per peer, `E2eeMeta.status == ENABLED` in the local metadata,
  filled from 563 (`threads`, `uids`), from received inits, and from 580/581. `isOnE2ee(uid)` is
  what makes the composer use `/api/e2ee/...`. Server config `e2ee.default_11` ("E2EE by
  default") auto-upgrades 1-1 chats (`autoUpgradeE2ee`: 541 with `isAutoUpgrade`, 543 type 1).
- **PC storage** [V-bundle]: `ZaloData/Database/_production/<uid>/E2ee.db` (sessions, prekeys,
  metadata, `E2eeMeta`), plus local-storage keys `_signalik`, `signalrk`, `_signal_mypk`,
  `_signal_myspk`, `_signalsession`, `signalsubdevices`, … (`SIGNAL_STORE_POSTFIX` family);
  database encryption state in `database-config.json` (`pc-network.md`). A backup of decrypted
  messages (`backup_deciphered`) lets PC re-show messages after a duplicate.
- **zalor storage**: `<data dir>/e2ee/<uid>.json`, mode 0600, written to a temporary file and
  renamed: local identity (private keys), sessions (root/chain/message keys, base64), peers and
  their devices, own devices. Not keyring-wrapped yet.

## 11. What zalor does

| Step | Behaviour |
|---|---|
| connect | 563 (read-only, as Zalo Web does on start): peers get a lock in the header; status `NotReady` with the "not set up" text unless registered. If registered: 564; a different `keyId` → "another Zalo PC registered" notice. |
| register | Only with `ZALOR_E2EE=register`: new identity, 540 (`delSS` 1), then 541/543 with own devices, then 563 again. |
| receive | Messages of E2EE cmds/queues are decrypted in place (text and formatted-text title); failures show `Encrypted message: this computer cannot read it…`. Own echoes from device 2 are dropped. `eesession` items are decrypted and answered with 544 + 545 (when registered). |
| send | To a peer on the E2EE list: sessions are completed with 541/543 where missing or where the device's registration id changed, the text is encrypted for each peer device and own device, and sent with `SendE2eeText`. Not registered → the send fails with the "not set up" text. A plain send answered 10002 marks the chat with the trusted-device notice. |
| UI | A lock after the name in the header (grey when ready, amber when not, hover text); a notice under the header when not ready. |

Not done: media, stickers, quotes and mentions in E2EE chats; E2EE receipts
(`/api/e2ee/pc/t/message/*`); 548/549/550/580/581 handling (549 prekey refill in particular);
group E2EE; keyring wrapping; E2EE history from the server (1-1 history comes from the phone sync).

## 12. Live test plan (for the user)

Nothing here was run live. Each step changes account state as noted.

1. **Read-only** (no flag): start zalor normally. Expected: E2EE chats show a lock and the
   "not set up" notice; log line `e2ee:` shows the 563 list was read. Risk: none beyond what
   Zalo Web does on every start (563 with `reqIid: 1`).
2. **Register** (changes state): quit the official Zalo PC first (zalor and Zalo PC share device
   slot 2; registering replaces Zalo PC's E2EE keys, and Zalo PC would re-register on its next
   start, replacing zalor's). Start `ZALOR_E2EE=register zalor`. Expected log: bundle accepted,
   init sent to the phone. Keep Zalo open on the phone. Risks: peers' sessions with "PC" are
   dropped (`delSS` 1); the phone and peers re-init with the new keys; messages sent to the old
   PC keys become unreadable on PC (they stay on the phone). Rollback: start the official Zalo
   PC, which re-registers its own keys.
3. **Receive**: have the E2EE contact send a text. Expected: plaintext in zalor. If it shows the
   unreadable notice, keep `RUST_LOG=zalor=debug,zalo_e2ee=debug` logs (they print no keys or
   texts) and the error name (bad MAC, no session, …).
4. **Send**: reply from zalor. Expected: the contact's phone shows the text, and so does your own
   phone (fan-out to own devices). Risk: a malformed `listParams` is refused by the server (no
   message sent) or delivered undecryptable ("Waiting for this message" on the phone).
5. **Remove**: delete `<data dir>/e2ee/<uid>.json` to forget zalor's keys locally (the server
   keeps the bundle until another PC registers).
