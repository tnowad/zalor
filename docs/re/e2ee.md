# Zalo end-to-end encryption (E2EE)

How the official Zalo PC client (26.11.x, `~/Projects/zalo-for-linux/app/pc-dist/`) encrypts
1-1 and group chats, and what zalor implements (`crates/zalo-e2ee`,
`crates/zalor-backend/src/real/e2ee/`). Read-only study of the user's own install; nothing was copied.

Marks:

| Mark | Meaning |
|---|---|
| **[V-bundle]** | Read in the PC bundle (`compact-app-pc.6ed8ac72dac5ca3df561.js`, offsets `PC@n`) or in `libs/libsignal-protocol.static.js` (`LS`). |
| **[V-node]** | Checked by running Zalo's own code in Node: `libsignal-protocol.static.js` (`crates/zalo-e2ee/tests/gen_vectors.js`), and the group and attachment ciphers cut out of the renderer bundle (`tests/gen_group_media_vectors.js`); zalor reproduces or decrypts the bytes (`tests/vectors.rs`, `tests/group_media_vectors.rs`). |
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
- Group chats use libsignal **sender keys**, reimplemented in the bundle with info `ZaloGroup`;
  group E2EE ships switched off (`e2ee.group.deactivated`). PC never rejects a group message
  signature (§9.1). **[V-bundle] [V-node]**
- Attachments are AES-256-GCM encrypted before upload, the key (with the tag) travelling
  encrypted inside the message; Zalo's "version 2" video mode reuses the CTR keystream per
  4 KB block and leaves the last partial block in the clear (§5.4). **[V-node]**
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
| one-time prekeys | 20 at a time, ids registration id + 3 … + 22, continuing (`signal_cur_opid`). Refill on 549 `REQUEST_PREKEYS` with 542 `SUBMIT_PREKEYS` (§2.4). |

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

### 2.4 Prekey refill and lifecycle [V-bundle]

| Item | PC (`handleRequestPrekeys`, `handleDeleteKey`, `handleDisableE2ee`, `handleEnableE2ee`, `handleAckMessage`) |
|---|---|
| 549 `REQUEST_PREKEYS` | `sessionData.type` (`RequestKeys`): 1 `OP_KEYS` → `_genBatchOPKeys(regId, 20)` (ids `regId + 2 + n`, `n` going on from the last batch) and 542 `{deviceId, id: regId, opKeys}`; 2 `BUNDLE_KEY` → `submitNewBundle()` (a new registration id, signed prekey and 20 one-time prekeys; the identity is re-derived, so unchanged), **skipped when the item came from the offline queue**. Then 545 `{gid: msgId, cmd: 549, subCmd: 0, sid, deviceId}`. |
| Signed prekey | `generateSignedPreKey` is called only in `_generatePreKeyBundleAsync`, i.e. with a new bundle (549 type 2, a 564 mismatch, a restored database, recovery after repeated init failures). **No timed rotation.** Old signed and one-time prekeys stay in the database. |
| Local count | PC does not count its uploaded one-time prekeys; the server asks. |
| 548 `NOTIFY_DELETE_KEY` | `deleteType` 0: the device is marked stale (`markStale`, re-init before the next send); 1: downgrade (stale, or E2EE turned off with the peer when `default_11_allow_downgrade` is off and unencrypted messages are allowed); 3: re-init now. Group keys of the device are dropped. Acked with 545 **`cmd: 547`** (`DELETE_KEY`). |
| 550 `SUBDEVICE_UNSUPPORT` | `{uid, err: -1, ts, unsupports: [{uid, deviceId}]}` after a send: the first owner other than us is warned about once; the devices are marked stale (or the chat downgraded, by config). |
| 580 `DISABLE_E2EE` | `sessionData.threadId`: E2EE messaging with that peer is turned off (`TURN_OFF`); `ignore` → only acked. Acked 545 cmd 580. |
| 581 `ENABLE_E2EE` | `sessionData.data` = the peer's uid: `initSessionWith(uid, -1, {isReinit})` (541/543), status ENABLED. Acked 545 cmd 581. |
| Offline | The same items come in the session queue (516/517) with their own `cmd`. |

zalor's choices: a 549 type 2 renews the bundle as PC does (same identity key, new registration
id, `delSS` 0) and keeps the previous two bundles' keys; it also uploads a batch on its own when
fewer than 5 unused one-time prekeys are left **locally** (the server cannot hold more than we
uploaded and did not use, so this is a safe lower bound). Signed prekeys are not rotated on a
timer: a rotation needs a 540, which changes the registration id and makes every peer rebuild
its sessions, and PC does not do it.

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
...texts)`; empty strings are left empty, numbers are sent as 4 bytes little-endian). The fields
of each kind are in §5.5; attachments in §5.4.

### 5.4 Attachments [V-bundle] [V-node]

Modules `vPsb` (`PC@20659162`), `8I6r` (`PC@3438058`), `sg3c` (`PC@19472675`); the cipher was run
in Node (`tests/gen_group_media_vectors.js`) and zalor decrypts its output
(`tests/group_media_vectors.rs`).

- **LINEAR** (photos, files, thumbnails, voice; the default): AES-256-GCM through node `crypto`
  (`aes-256-gcm`, 16-byte tag, **no AAD**), random 32-byte key and 12-byte IV. The whole file is
  encrypted once as a stream; the upload chunks are slices of the ciphertext; **the tag is not
  uploaded**, it goes into the key: `e2esession = base64(key ‖ iv ‖ tag)`.
- **BLOCK_BY_BLOCK** (video, only with `enable_video_version_2`): AES-256-CTR, key 32, IV 16 (last
  4 bytes 0), `e2esession = base64(key ‖ iv)` plus `&version=2`. Each full 4096-byte block is
  encrypted with a **fresh cipher from the same key and IV** (the counter restarts every block),
  and a last partial block is **left in the clear** (the vectors show it). Finding: keystream
  reuse leaks the XOR of any two blocks, and the tail of every such video is plaintext. zalor
  reads this mode but never produces it.
- **Upload**: the same endpoints as plain uploads (`photo_original/upload`, `asyncfile/upload`),
  with `isE2EE: 1` after `chunkId` and before `toid`/`grid`, and `eeType: "normal"` after it (the
  default config `e2ee.force_upload_normal`). The 601 `photo_success` / `file_done` give the URLs;
  for E2EE photos PC does not copy the sizes. `enrichEncryptUrlV2` then appends
  `?e2esession=<key>` (`stringifyUrl`) to `fileUrl` (files) or `rawUrl, oriUrl, hdUrl, normalUrl`
  (photos). PC draws its own thumbnail and uploads it separately with its own key (the server
  cannot make thumbnails of ciphertext). E2EE photos are limited to 5 MB
  (`e2ee.max_resize_photo`).
- **In the message**: the `e2esession` value of each URL (everything after `=` up to `#`, so a
  `&version=2` is part of it) is replaced by its ratchet ciphertext for each device
  (`updateBase64Key`); the receiver decrypts it and puts the plaintext back.
- **Download** (`downloadE2ee` → `parseE2eeProtocol`): the URL is cut at `?e2esession` and
  fetched; the body is the ciphertext without tag; `parseKeyFromUrl` reads the key (`version=2`
  → CTR).

### 5.5 Fields per kind [V-bundle]

Receiving (`extractTextContentFromServer`, the decrypt switch of `decryptMsgFromServer`):

| type | ciphertexts, in order |
|---|---|
| text | `content` (or `content.title`, `content.params` for formatted text), `quote.msg`, `quote.fromD`, `quote.gOwnerId`, `quote.attach`, `mentions[].gUid`, `reference.data` |
| photo | key of `content.href`, `content.params`, key of `content.thumb`, `content.title`, `content.description`, `mentions[].gUid`, `reference.data` |
| file | key of `content.href`, `content.params`, `content.title`, key of `content.thumb`, `content.description`, `content.type`, `reference.data` |
| sticker | `content.id`, `content.catId`, `content.type` (numbers as 4 bytes little-endian, `numberToBuffer`), `extInfo.params` |
| voice / video | key of `href`, `params` (video: key of `thumb`, `title`), `reference.data` |

`gUid` and `gOwnerId` decrypt to *global* user ids, mapped to the viewer's ids with
`GET {profile}/api/gid/decrypt` (12054, `{globalUids: "[…]"}` → `{data: {globalId: uid}}`);
senders get them with `/api/gid/encrypt` (12053, `{noiseUids: […]}` → `{uid: globalId}`; the
method is inferred to be GET).

Sending, one entry per device (`buildMsgParams` → `buildParams`; keys in this order):

| kind (cmd) | entry |
|---|---|
| `sms` (16000) | `message, textProperties?, e2eeExt, ttl, toId, platform` |
| `sticker` (16001) | `stickerId, cateId, type` (encrypted numbers), `clientId`, `extInfo?`, `e2eeExt, ttl, toId, platform` |
| `quote` (16003) | fields encrypted `[text, qmsg, qmsgAttach, styles, ownerDName, owner global id]`; keys `toId, message, qmsgOwner, qmsgId ("1" when 0), qmsgOwnerDName, qmsgCliId, qmsgType, qmsgTs, qmsg, platform, textProperties?, qmsgAttach? (non-text quotes), e2eeExt, qmsgTTL, ttl` |
| `photo` (16004) | fields encrypted `[desc, prmE2EE, key(thumbUrl), key(normalUrl), key(hdUrl), key(rawUrl), key(oriUrl)]`; keys `photoId, clientId, desc, width, height, rawUrl, thumbUrl, normalUrl, hdUrl, oriUrl ("" for 1-1), prmE2EE`, tail; `prmE2EE` = `{flip, width, height, rotation, hdUrl, rawUrl, rawThumbUrl, id_in_group, is_group_layout, hd, group_layout_id, total_item_in_group}` with the keyed URLs |
| `file` (16005) | fields encrypted `[key(fileUrl), key(thumbUrl), prmE2EE, fileName, thumb]`; keys `fileId, fileName, clientId, fileUrl, [thumbUrl, thumbW, thumbH], prmE2EE, thumb`, tail; `prmE2EE` = `{fileSize, checksum, checksumSha, fileExt, fdata, fType}` |

The tail is `e2eeExt` (`{version: 0, compat_version: 0, sender_iid, iid}`; `retry` first on a
resend), `ttl`, `toId`, `platform`. There is no 1-1 mention send (only groups have mentions).
The answer's message id is `msgId`, or `minGlobalMsgId` (`parseE2eeResp`).

### 5.6 Group forms, links, GIFs and forwards [V-bundle], unverified on the wire

Read from the newer PC bundle `compact-app-pc.6e40982504e66f1664fe.js` (`sendMsgE2ee`
`@15565806`, `buildMsgParams` `@13069613`, `sendFileAsync` `@13087560`, `sendLinkMessage`
`@13078217`, `sendGif` `@13080919`, `forwardMessage` `@13093000`, `transformForwardMessage`
`@15573767`, the upload classes `@4068648`, the receive switch `@6443319`).

A **group** takes one entry instead of one per device, encrypted with the sender key and posted to
`/api/e2ee/pc/group/<kind>` as `{...entry, clientId}`. The tail is `grid, clientId, e2eeExt, ttl`
(zalor adds `visibility: 0` before `grid`). Photos and files have the same fields as 1-1; a group
photo names the original `oriUrl` where a 1-1 one has `normalUrl`.

| kind (1-1 / group cmd) | entry before the tail | ciphertexts, in order |
|---|---|---|
| `link` (16002 / 16102) | `msg, href, src, title (src when empty), desc, thumb, type, prmE2EE, mentionInfo` | `msg, href, src, title, desc, thumb, media JSON` |
| `gif` (16011 / 16113) | `thumb, width, height, prmE2EE, msg "", type 0, href, src, action` (`recommend.gif`) | `href, {width, height}, thumb`; nothing is uploaded |
| `forward` (16012 / 16112) | `msgInfo` (a JSON string); `msgType` goes beside the entries, not in them | by `msgType`, inside `msgInfo` |

`msgInfo` of a forward, with the fields zalor sends:

- 3, voice: `{voiceUrl (keyed), prmE2EE}`
- 5, video: `{videoUrl, thumbUrl (both keyed), duration, width, height, fileSize, title,
  prmE2EE {video_width, video_height, duration, fileSize, video_rotation}}`
- 6, contact card: `{title, thumb, desc (JSON {gUid, phone?, qrCodeUrl}), href, action
  "recommened.user"}`; `gUid` is the *global* id
- 7, location: `{desc, title, prmE2EE {latitude, longitude, placeId, isUserLocation, srcId}}`.
  PC also leaves `lat`/`lon` readable; zalor does not send them.

PC has no encrypted send of a *new* video, voice message or contact card of its own: it uploads
and then forwards (video, `@3664988`), and only forwards voice messages and cards. zalor composes
new ones the same way. **This composition is the least certain part.** A video's upload keeps
`isE2EE` off (the `Video` upload class does not set it) although the bytes are ciphertext; photos,
files, voice, both thumbnails and the poster set it. A photo's own thumbnail is a second
`photo_original/upload` with `eeType: "thumb"`, its own key, in `thumbUrl`. PC has no E2EE bank-card
endpoint. PC's `/api/e2ee/pc/{message,group}/contact` (16006 / 16106) is for Official Account
cards only (`forwardContactOA`), which zalor does not send.

**Upload names.** PC's upload of an encrypted attachment carries the file's real name
(`fileName` and the multipart `filename`, `buildSendChunksInfo`), which the server can read.
zalor sends a neutral name there instead (`photo.jpg`, `file.pdf`, `video.mp4`, `voice.m4a`,
`thumb.jpg`; only a short extension is kept); the real name travels only inside the encrypted
message. zalor's own choice, **unverified**: the server is assumed not to need the name.

**What the server can read of an encrypted send:** the ids (chat, devices, client, photo, file),
ciphertext sizes, the endpoint used (so the kind) and a file's extension, a photo's and a GIF's pixel size, a
video's size, length, byte count, a GIF's picker source, a link card's type number, and the
`msgType` of a forward. Looking a contact up for a card (`mget-qr`, `gid/encrypt`,
`getprofiles`) tells the server which contact; the composer's link preview sends the address
(§13.4).

Receiving, further ciphertext fields: `recommened.link` (`href, params, title, thumb`, or the key
in `thumb` when it is an `e2esession` URL, `description, type, mentions`), `recommened.vip` /
`.stickerset` (`title, thumb, href, description`), a contact card (`title, thumb, description,
href`), `chat.gif` (`href, params, title, thumb, description, type`), `chat.location.new`
(`description, params, title`), `chat.doodle` (key in `href`, `params`), each with
`reference.data`. Other `chat.recommended` actions (call logs) are the server's and are not
decrypted.

## 6. Sending and multi-device fan-out [V-bundle]

`encryptForAllDevice` / `getBroadcastAddress`: the targets are every active device of the peer
(from the metadata of 563/541) **plus every other device of our own account**; inactive devices
are skipped and stale sessions re-initialised first. Each target gets its own ciphertext.

`ttl` in every entry is the chat's disappearing time in milliseconds, 0 for none
(`docs/re/vanish.md` §6). **Unverified live.**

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
(1-1 only; on by default). The other kinds use the same shape at `/api/e2ee/pc/message/{quote,
link,gif,sticker,photo,file,contact,forward,undo,multi_undo,delete,deleteconver}` (entries in
§5.5) and delivery receipts at `/api/e2ee/pc/t/message/delivered` (§10). Groups:
`/api/e2ee/pc/group/*` with one entry (the sender-key ciphertexts) plus `clientId` (§9). The
answer's message id is `msgId` or `minGlobalMsgId`; the rest of the answer is not captured. **[U]**

## 7. Receiving

### 7.1 Commands and queues [V-bundle] [V-cap]

| cmd | what |
|---|---|
| 551 `RECEIVE_ONEONE`, 552 `RECEIVE_GROUP`, 535 `PUSH_MISS` | online pushes, same container as 501/521 (`msgs`, `groupMsgs`) |
| 513, 713 (PC), 515, 715 (Web), 514 (group) | offline E2EE message queues (server config `socket.e2ee_queues`, `offline_msg_e2ee_pc`) |
| 516 (PC), 517 (Web) | offline session queue: `eesession[]` |
| 543 / 544 (subCmd 1) pushes | `eesession[]`: inits from peers, acks of ours |
| 545 | `DONE_PROCESS_SESSION` request: `{queueName: "", info: [{gid: msgId, cmd, subCmd: 0, sid: uidFrom, deviceId}]}` |
| 548 `NOTIFY_DELETE_KEY`, 549 `REQUEST_PREKEYS`, 580/581 disable/enable, 561 group sender key, 546 group stale, 559 group init failed, 582 group downgrade | `eesession` control items (§2.4, §9) |
| 550 `SUBDEVICE_UNSUPPORT`, 553/554 delivered acks (resend requests), 557/558 their queue acks | acks (§2.4, §10) |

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

## 9. Group E2EE (sender keys)

Sources: the group manager of the bundle (`PC@6165856`–`6187997` for the cipher classes,
`onReceiveInitGroup` `PC@6228782`, `onE2eeGroupMembersChange` `PC@6240046`). The cipher was run
in Node (`tests/gen_group_media_vectors.js` cuts those classes out of the bundle at run time);
zalor reproduces the distribution message and every ciphertext byte for byte
(`tests/group_media_vectors.rs`). **[V-node]** unless marked.

- **Off by default.** The PC config ships `e2ee.group.deactivated: true`; the server can turn it
  on. A group is E2EE when it is in `GET {group}/api/group/getlg/e2ee` (12146, common params; the
  answer shape is not captured **[U]**), when a member's 561 arrives, or a 552/514 message does.
  **[V-bundle]**
- **Cipher.** `GroupCipher`: chain `seed' = HMAC(seed, 0x02)`, message seed `HMAC(seed, 0x01)`;
  message keys `HKDF(seed, 0×32, "ZaloGroup")` → IV (16) ‖ AES-256 key (32); AES-CBC/PKCS#7.
  `SenderKeyMessage` = `0x33 ‖ proto{id, iteration, ciphertext} ‖ XEdDSA(signing key, 0x33 ‖
  proto)` (64 bytes). In a message: `base64(0x04 ‖ SenderKeyMessage)`; PC refuses any type byte
  but 4.
- **Keys.** Key id: a random 16-bit number; chain seed 32 random bytes; signing key a Curve25519
  pair, public key `0x05 ‖ u` (33 bytes). A record keeps 5 states per sender, newest first; a
  message is tried with the states of its key id (key id 0 means the newest). Name:
  `g<group>::<uid>_<device>::<device>`. A new key is made only when the record is empty (after
  `needResetKey`: delivered-fail −6, restore, overflow; or `deleteSession`: disable, downgrade,
  leave). No timer. **[V-bundle]**
- **Distribution, 561 `INIT_SESSION_GROUP`.** Plaintext over the pairwise session: the
  `SenderKeyDistributionMessage` = `0x33 ‖ proto{id, iteration, chainKey, signingKey}` (raw
  bytes, no JSON); envelope `base64(type ‖ body)` as for 1-1. Body, one per member device:
  `{type, uidTo, data: [{deviceId, data, ts}], tId: <raw group id>}`; `type` 0 `CREATE`
  (receivers enable E2EE and answer everyone with their key), 1 `REINIT` (the receiver sends its
  key back to us), 2 `RESPONSE` (nothing more). The receiver acks with 545; when the pairwise
  decrypt fails it sends 559 `{groupId, uidTo, toDeviceId, ts, err: -1}`. **[V-bundle]** (the
  distribution bytes **[V-node]**)
- **Members.** Someone joins: PC sends its **existing** key to the new members (`RESPONSE`), no
  re-key. Someone leaves or is removed: PC drops their keys, **keeps its own key** and sends
  nothing. 546 `ACK_GROUP_SESSIONS_STALE`: PC resends its key to that device. 548: the device's
  keys are marked stale. **[V-bundle]**
- **Send.** `POST {group_e2e}/api/e2ee/pc/group/<kind>` (`sms` 16100, `mention` 16111, `quote`,
  `sticker`, `photo`, `file`, …), params = the one entry plus `clientId`:
  `{message, textProperties?, visibility, grid, clientId, e2eeExt: "{\"version\":0,\"compat_version\":0}", ttl}`
  (no `iid`/`sender_iid` for groups). Each field is its own group ciphertext. Mentions:
  `mentionInfo` with each `gUid` encrypted. **[V-bundle]**; `visibility` 0 and `ttl` 0 **[I]**.
- **Receive.** 552/514 items: group `idTo`, sender `uidFrom` (0 = us), device
  `paramsExt.platformType`; the key id is inside the `SenderKeyMessage`. A missing key gives
  error 404/414; nothing is requested at once (the failure goes back in the delivered receipt,
  and the sender re-inits). **[V-bundle]**
- **582 `DOWNGRADE_E2EE_GROUP`.** Sent by an owner/admin `{destId, id, reason}`; received
  `sessionData.threadId` → the group is no longer E2EE. 562 `CHECK_COMPATIBLE_GROUP`
  `{uids, groupId, enableEE}` (admins only, err −6 otherwise). **[V-bundle]**

### 9.1 Signatures: Zalo never rejects, zalor does

`verifySignature` slices `message[0 .. len-64+1]` (one byte too many) and treats libsignal's
`verifySignature` result (`true` when verification **fails**) as success; so it throws only if a
signature verifies over the wrong span, which never happens. The vectors include a message whose
signature was altered: Zalo's code decrypts it (`pc_accepts_tampered_signature: true`).
**[V-node]**

zalor signs over `0x33 ‖ proto` (what PC signs) and **verifies over the same bytes, refusing a bad
signature** (`Error::BadSignature`). PC's own signatures verify under that check (vectors), so
this cannot break interop with a sender that signs as PC does. The trade-off: a client that signs
wrongly (none known) would have its group messages refused by zalor. The safe default stays.

## 10. Thread flag, receipts, typing and key storage

- **Thread flag** [V-bundle]: per peer, `E2eeMeta.status == ENABLED` in the local metadata,
  filled from 563 (`threads`, `uids`), from received inits, and from 580/581. `isOnE2ee(uid)` is
  what makes the composer use `/api/e2ee/...`.
- **Turning E2EE on for a 1-1 chat** [V-bundle]: PC can. A menu item (hidden when the server
  config `e2ee.default_11` is on) opens `E2EE_ONBOARDING`, then `initSessionWith(uid, -1,
  {forwardSubdevice: true, isManualUpgrade: true})`: 541 `{uids:[{uid, deviceId:-1}], isReInit: 0,
  msgInfoNoti: 1, isAutoUpgrade: 0}`, then 543 with `type` 1. With `default_11` on, PC upgrades
  friends automatically (`autoUpgradeE2ee`: 541 with `isAutoUpgrade: 1`, 543 type 1). There is no
  HTTP enable call. Turning it off is local only with `default_11`, else 580 `{destId,
  subDevices, id, reason, deviceUids, forward}`; the UI offers it only to staging accounts.
  zalor does not offer either (no UI); see §11.
- **Receipts** [V-bundle]: E2EE 1-1 delivery receipts go to `POST {chat_e2e}/api/e2ee/pc/t/
  message/delivered` (16200), `msgInfos = JSON.stringify({seen, data: [{cmi, gmi, si, di, mt, st,
  at, cmd, ts, fDI, rGmi, …}]})`: the plain item plus the sender's device and the real message id;
  nothing in it is encrypted. On a decrypt failure PC adds `err`, `errC`, `retry` and possibly
  `retry_key` (sha256 of the message) or `request_retry` (a ratchet ciphertext); the server relays
  that to the sender as 553 `delivereds`, and the sender re-inits and resends (`E2eeMessageResender`,
  same `cliMsgId`, `retry` in `e2eeExt`). Groups: 16203 `/api/e2ee/pc/t/group/delivered`, 554.
  **Read receipts use the plain `seenv2`** (16201/16204 exist but nothing calls them).
- **Typing** [V-bundle]: the plain `/api/message/typing` and `/api/group/typing`; nothing E2EE.
- **PC storage** [V-bundle]: `ZaloData/Database/_production/<uid>/E2ee.db` (sessions, prekeys,
  metadata, `E2eeMeta`), plus local-storage keys `_signalik`, `signalrk`, … (`pc-network.md`).
- **zalor storage**: `<data dir>/e2ee/<uid>.json`, mode 0600, written to a temporary file and
  renamed: local identity (private keys, retired bundles), sessions, sender keys, peers and their
  devices, E2EE groups, own devices. It is sealed with AES-256-GCM (random 12-byte nonce, AAD
  `zalor-e2ee-store-v1`) under a 32-byte key kept in the OS keyring (service `zalor`, account
  `e2ee:<uid>`; Secret Service, Keychain or Credential Manager): `{"sealed":1,"nonce","data"}`.
  It also holds what zalor remembers about trust (§13).
  Without a keyring (or when it refuses the key) the file stays plain 0600 and the log says so; a
  plain store is sealed on the next save once a keyring works. A sealed store whose key is not
  available is **left untouched** and the chats show `e2ee.store_locked`.
- **Several processes** (`real/e2ee/shared.rs`): a second window, another program or an old
  instance still closing may have the same store. Each read-change-write holds the lock of
  `<uid>.lock` beside it, never longer (nothing is held while waiting for the server), and the
  system drops the lock of a process that dies. The lock file holds a random stamp, renewed
  before every write: a copy whose stamp differs is read again before use, so the newer store
  wins and an older copy is never written over it. A process that keeps the lock for more than a
  second is taken as stuck: the others go on with their copy, write nothing and acknowledge
  nothing until it lets go; what they changed meanwhile is then dropped for the file's content.
  So that a dropped change costs nothing, nothing made from a change (a message, a sender key,
  an init or its answer, new prekeys or a bundle) is sent before the store is written, a full
  disk included; and a process that dropped one acknowledges nothing until it is restarted.
  Before anything goes out unencrypted (a message, an upload, a link preview) from a copy that
  may be behind, the file itself is read without the lock: when it says the chat is encrypted
  or turned off, or cannot be read, nothing goes (`e2ee.state_unknown`).
  A store whose lock cannot be taken at the start (held for 10 s, or the lock file cannot be
  opened) is not read into memory and not written (`real/e2ee/reopen.rs`). Its key is read
  from the keyring, never made, so that the file says which chats may be written to, and the
  others send as usual. An encrypted 1-1 or group message that arrives then is not
  acknowledged, nor is anything after it until the next start. The store is tried again with
  pauses growing from 1 s to 30 s, and at once when the user sends again; what was queued and
  held for it then goes, each message once and each chat in order. Where the system has no
  file locks, only the stamp protects. A version of zalor from before the lock does not take
  it.

## 11. What zalor does

| Step | Behaviour |
|---|---|
| connect | 563 (read-only, as Zalo Web does on start); when registered, `getlg/e2ee` (read-only); peers and E2EE groups get a lock; status `NotReady` with the "not set up" notice unless registered. If registered: 564; a different `keyId`, or none, → notice that Zalo no longer has this device's keys, most likely because another Zalo PC registered. |
| register | When the user confirms it (Settings > Privacy, or the button in a chat's notice; `ZALOR_E2EE=register` does it unasked, for development): the new identity is stored as *pending*, 540 (`delSS` 1), adopted on success, then 541/543 with own devices (a new session and init even where one exists), then 563. A refusal drops the pending keys. No answer keeps them: 564 then, and at the next connection, adopts them when `keyId` matches (at a connection, a non-match drops them). The wait for the phone's 544/543 is stored and survives a restart; "ask again" repeats 541/543, never 540. An answer without `err` (or a 564 one with neither `keyId` nor -1) is no answer. Limits (zalor's own): one 540 in 10 minutes, three in a day; a clock set back does not lift them (one set forward does). No 540 without a file for the keys, or while another process has the account (nor is a pending one settled by such a process). On Android only with the key store sealed. 549 type 2 renewals are not counted. If the app or the connection ends between adopting the keys and 541/543 reaching the phone, the next connection sends them once by itself; after that only "ask again" does. |
| 549 | type 1: 20 new one-time prekeys (ids continue), 542; type 2 (not from the offline queue): a new bundle for the same identity (new registration id, signed prekey, prekeys), 540 `delSS` 0, then re-init with own devices; the old bundle's keys stay (2 bundles) for messages on their way. Acked 545 (cmd 549). Also: 542 on its own when fewer than 5 unused prekeys are left locally. Stored prekeys are capped at 400. |
| signed prekey | Not rotated on a timer, as PC (§2.4). |
| 548 | type 0/1: the device's session is archived (still decrypts what was sent with it; the next send rebuilds it with 541/543); type 3: rebuilt now. The device's sender keys are dropped. Acked 545 with cmd 547, as PC. |
| 550 | The listed devices' sessions are archived (re-checked on the next send). |
| 580 / 581 | 580: the peer leaves the E2EE list (lock removed). 581: the peer joins it and sessions are set up. Acked 545. |
| receive | 1-1 and group messages of E2EE cmds/queues are decrypted field by field (§5.3, §5.5, §5.6): text, formatted text, replies, mentions (global ids mapped with `gid/decrypt`, cached), photos, files, stickers, voice, video, links, GIFs, contact cards, locations, doodles. Failures show the unreadable notice; the ciphertext is kept in memory (200 at most) and tried again when the sender's key or session arrives, which fills the notice in. What was sent before the key this computer got stays unreadable. Own echoes from device 2 are dropped. |
| send | Text, formatted text, replies (`quote`; the owner's global id from `gid/encrypt`), mentions (groups), stickers, links with their card, GIFs, photos (with their own encrypted thumbnail), files, videos, voice messages and contact cards go through the E2EE endpoints, per device in 1-1 (peer and own devices) and with the sender key in groups. Media is encrypted (AES-256-GCM) before upload; files and videos a piece at a time into an unnamed temporary file. Bank cards are refused. |
| forward | Into an E2EE chat a message is sent again by its kind (media is downloaded, decrypted and re-encrypted; a photo's caption follows as a text). Kinds without an encrypted form (polls, call logs, and the like) are refused. Attachments of an E2EE chat do not go to plain chats. |
| media | URLs with `e2esession` are fetched without the key and decrypted (pictures in the log, files saved or opened; saved files and videos on disk, never whole in memory). |
| groups | Sender keys stored from 561 (answering `CREATE`/`REINIT` with ours); 552/514 decrypted; a text to an E2EE group distributes our key to member devices that lack it (561) and goes to `/api/e2ee/pc/group/sms`. A member who leaves or is removed: their keys are dropped **and our key is replaced** (PC keeps its key; zalor re-keys so they cannot read what follows; members still accept a new key, they keep 5). 582 / our removal: the group is forgotten. |
| receipts | E2EE 1-1 delivered receipts to 16200 with `fDI`, `rGmi`; read receipts as before (`seenv2`). |
| storage | Keyring-sealed store (§10). |
| UI | A lock after the name (grey when ready, amber when not), the notice under the header; notices are i18n keys (English and Vietnamese). |
| trust | §13. |

Not done: 1-1 mentions (PC has none); bank-card sends (no E2EE endpoint: refused, never sent in
the clear); mentions inside a link message's card; progress and cancel for a forward;
resend requests (`err`/`retry_key` in delivered receipts, 553 handling), so a message zalor cannot
read is not re-requested; turning E2EE on with a contact (PC can, §10; turning it off is offered
after a 550); 559/546/562 beyond what is described; E2EE history from the server.

Turning encryption off (`off.rs`): after a 550 the user is asked once per contact and run
(PC's `E2EE_DOWNGRADE`, shown because `default_11_allow_downgrade` is on). Accepting sends 580
`{destId, subDevices: <our other devices>, id: <registration id>, reason: 2, deviceUids:
[{uid, deviceId}], forward: 0|1}` (`sendDisableE2ee`; `forward` 1 when no device of the peer is
known) and forgets the peer. **[V-bundle]**, not seen on the wire.

## 12. Live test plan (for the user)

Nothing here was run live. Each step changes account state as noted. Keep
`RUST_LOG=zalor=debug,zalo_e2ee=debug` (no keys or texts are logged).

1. **Read-only** (no flag): start zalor. Expected: E2EE chats and groups show a lock and the
   "not set up" notice; the key store is created sealed (check `<data dir>/e2ee/<uid>.json`
   starts with `{"sealed":1` and the keyring has `e2ee:<uid>` under `zalor`). Risk: none beyond
   563 (read-only).
2. **Register** (changes state): quit the official Zalo PC first (same device slot 2; see the
   previous plan). Settings > Privacy > "Set up encrypted chats", then confirm. Expected:
   bundle accepted, init to the phone, the phone's answer. Rollback: start the official Zalo PC
   (it re-registers) **[I]**. No command that only removes a registration was found, so zalor
   offers no "remove from this computer".
3. **Receive** text, a photo, a file, a sticker and a reply from the contact. Expected: all
   readable; the photo loads; the file saves and opens. Risk: none (receiving).
4. **Send** a text, a formatted text, a reply, a sticker, a photo and a file. Expected: the
   contact's phone shows each, and so does your own phone. Risks: a send shape the server
   refuses (error, no message) or a field the phone cannot decrypt ("Waiting for this message");
   the photo's thumbnail on the phone is the full photo (zalor uploads no separate thumbnail);
   `gid/encrypt` (GET assumed) could fail, failing the reply.
   Then, one at a time, a video, a voice message and a contact card: these three go by the
   forward call with a composition PC itself does not make (§5.6), the least certain part.
   A refusal shows the message as failed; a success must still be checked on the phone. Also a
   link and a GIF, and check that a file arrives under its own name.
5. **Prekeys**: after a few new contacts have messaged this computer, look for `uploaded 20
   one-time prekeys` in the log (549 or the low-water refill). Risk: low (542 adds keys only).
6. **Groups** (only if the server lists E2EE groups): send a text in an E2EE group. Expected:
   561 to each member device, then the message on everyone's phone. Risks: each member device
   gets our sender key (pairwise sessions are set up with every member: one 541 per member);
   a member removed afterwards makes zalor make a new key, which every remaining member receives
   on the next send.
7. **Keyring**: lock the keyring (or remove `e2ee:<uid>`) and restart. Expected: the
   "cannot open its encryption keys" notice, the file unchanged. Unlock and restart: back to
   normal. Removing the keyring entry for good loses the keys: register again (step 2).
8. **Remove**: delete `<data dir>/e2ee/<uid>.json` and the `e2ee:<uid>` keyring entry.

### Open points

- Nothing of 540/541/543/544/564 has been tried against Zalo, nor has going back to Zalo PC.
- The limits on 540 use this computer's clock: setting it forward lifts them.
- `ZALOR_E2EE=register` registers without asking. It is a development switch.
- The refusal to register on Android without a sealed store has no test on the host.
- A new bundle (549 type 2) that Zalo took and the store then could not keep is lost; the 564 of
  the next connection shows it.
- A renewal (549 type 2) sent by one process while another sets up new keys leaves the newer
  stored keys; the 564 of the next connection says whether Zalo has them.

## 13. Trust: what zalor tells the user

This is zalor's own behaviour. The official client accepts every identity key
(`isTrustedIdentity` is always true) and no safety number, security code or key fingerprint for a
chat was found in its bundles, so zalor shows none. Nothing here changes what is sent to Zalo.
Code: `zalo-e2ee/src/trust.rs`, `zalor-backend/src/real/e2ee/trust.rs`.

### 13.1 Messages in the clear

A wrong mark is worse than a missing one: nothing here was checked on live traffic. A message is
marked "Not encrypted" only in these two cases.

| Rule | Evidence | Weak point |
|---|---|---|
| A live push (501, 521) without an `e2ee` string into a chat that is encrypted (a peer, an E2EE group, or one turned off and not yet confirmed) | PC's own test: a message is E2EE when it came on an E2EE cmd or queue or carries `e2ee` (§7.2, `getMsgE2eeStatus`) **[V-bundle]** | No 1-1 message was captured (web-1 saw no 501) |
| A message of an E2EE cmd or queue whose media URL has no `e2esession` (photo, file, voice, video) or whose sticker number is a number | The receiving fields of §5.5 **[V-bundle]** | Not seen on the wire |

Not marked, because the evidence is not there (each is counted in the log without content, to
check it later):

- old-message answers (510, 511), the group history of the cloud, history copied by Sync V2: it
  has not been seen whether they keep `e2ee` or the cmd of an encrypted message;
- links, cards, GIFs, locations and recalls that came the encrypted way: which of their fields
  are ciphertexts is not known (§5.5);
- system lines, calls, polls, tasks, recalls and template cards, which the server makes;
- reactions (not messages) and chat-list previews.

A message the account's own other devices send is judged as any other: the phone and Zalo Web
encrypt into these chats, and the echo of this computer's own slot is dropped (§7.2).

### 13.2 Keys

The identity key of each device of each user is remembered on first use (541 bundles whose
signature verifies, prekey messages that decrypt). A different key for a known device is "the
security key changed". A key for a new device id is "a new device", only for users whose device
list was fetched before. Each chat has at most one notice, however many members or messages; it
stays until closed. Sends are not blocked. A store written before this takes the keys in its
sessions as known, silently. Bounds: 5000 users, 8 devices each, 5000 chats, 32 names a notice.

Limits: trust is on first use. The official PC derives its identity key from
`SHA-256("<uid>:<deviceId>")`, which anyone who knows the uid can compute, so a key check cannot
show that a message to or from an official PC (device 2) reaches that PC.

### 13.3 Encryption turned off

A 580 from the peer or another device, or a 582 downgrade, marks the chat off **[V-bundle]**
(§2.4, §9). The 563 list does not: PC merges it (`mergeMetaListFromServer` sets every listed
user, waiting ones included, to enabled and never disables one that is missing) **[V-bundle]**,
and zalor does the same, so a known chat that a list omits stays encrypted and the omission is
only logged.

Sends to a chat that is off (texts, replies, attachments, voice, stickers, GIFs, links, cards,
forwards, tasks) fail with a reason until the user confirms in the chat. The message stays in
the chat as failed, to be retried by hand. Turning it on again clears this. Turning it off from
this computer (after a 550) does not hold anything. Each send without encryption asks again
right before it goes, so a change during an upload stops it.

With a key store that cannot be opened, nothing is sent through those paths until the 563 list
has arrived.

### 13.4 Not covered

- A chat this computer has never seen as encrypted (first start, a removed key store) is sent
  as plain until the 563 list or an encrypted message says otherwise. Nothing is delayed.
- With a key store that cannot be opened, what it remembers (E2EE groups, chats turned off and
  not confirmed) is missing for that run.
- A computer without keys does not ask which groups are encrypted: `getlg/e2ee` is called only
  when registered (and when the key store cannot be opened). These notes record the endpoint
  (§9) but not when the official client calls it, nor that it answers a client that has not
  registered, so zalor does not try. Such a computer counts a group as encrypted once it has
  seen a 561 or a 552/514 message of it (stored with the account, so known at the next start),
  and as plain otherwise. A 582 takes it out again.
- A group left (or removed from) is forgotten; added again, it counts as encrypted only once
  the list, a 561 or a 552 says so.
- Creating a task, reminders, polls, notes, pins and reports send
  their text in the clear from encrypted chats, as PC does (its task creation posts the
  message's text in `extra.message`, and it parses links in E2EE chats) **[V-bundle]**. zalor
  says so where it copies an encrypted message, and in the poll and note forms of an encrypted
  chat, also while it is not known which kind the chat is. A message added to a collection stays on this computer and keeps the mark of an
  encrypted chat. Nothing typed leaves an encrypted chat before it is sent, nor while it is not
  known whether the chat is encrypted: unlike PC, no link preview is looked up, sticker
  suggestions come only from what is already on the computer, and the sticker and GIF
  searches the user starts say that they go to Zalo. Translation is not offered in encrypted chats
  (PC hides it), nor voice-to-text for encrypted audio.
- Forwarding a decrypted text, link, GIF, contact card or place to a chat that is not
  encrypted sends it in the clear, and so do "Save to My Documents" and the title of a pin.
  zalor asks first, once per action. What carries a file key (an attachment) is refused.

### 13.5 Sync V2

The phone's sync identity (`docs/re/sync-v2-flow.md` §1.3) is remembered and a different one
at a later sync is logged, without the key. It is not shown: no bundle reads it, and whether
the phone keeps it between app runs or how it relates to its E2EE identity is not known.
