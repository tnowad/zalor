# Capture 2026-12-06 `web-1`: websocket, realtime events and crypto

Source: `~/.local/share/zalor-capture/web-1/` (Zalo Web, `chat.zalo.me`, `zpw_type=30`,
redact mode, throwaway account, `tools/capture/web`). This document holds structure, key
names, paths, cmd numbers, codes, lengths and placeholder categories only. No captured
value is reproduced. `salt` was not opened.

Scope: the websocket, its realtime events, WebCrypto, and the session cipher. The login
flow and the HTTP API catalogue are covered elsewhere (`web-api-catalog.md`,
`capture-2026-12-06-qr-login.md`).

Files that matter here:

| File | Records | Content |
|---|---|---|
| `page-de5ccf7d.jsonl` | 2176 | the `chat.zalo.me` page: **all** websocket records (`ws.*`, 105 frames on one socket `s1`), `webcrypto.*`, `session.encode_aes` (222) / `decode_aes` (220), HTTP |
| `worker-59322af4.jsonl` | 251 | **not the socket**: a dedicated worker with `wasm.call` ×150 (libzproto / trusted-device exports) and its own HTTP |
| other `worker-*`, `service_worker-*`, `iframe-*`, `browser-*` | 3–26 each | attach/hook bookkeeping, a few static fetches |

On Zalo Web the socket lives in the page, not in a worker (the PC client runs it in the
hidden "Shared Worker" window).

Socket lifetime in the capture: 52.9 s from the AUTHEN frame to the last frame; the page
file ends 66 s after it. No `ws.close` / `ws.error` (the capture ended with the socket open).

---

## 1. Leak audit

Tools: `to_fixtures scan` on the session, then a structural pass over every leaf string,
JSON-in-string and **object key** in every file (phone, IPv4, email, home path, local
user/host, uid-like digit runs and `uid_ver` strings, ids used as object keys, base64 /
hex runs, avatar URLs with unredacted paths, `data:` URIs, cookies and set-cookie,
non-placeholder values under name/text/secret keys).

`to_fixtures scan`: **44 findings**, all in `page-de5ccf7d.jsonl`:

| Line(s) | JSON path | Scan category | Verdict |
|---|---|---|---|
| 373 | `plain<json>.data[2].status` | phone-number-like | **real**: a contact's profile status text, unredacted, contains a phone number |
| 657 | `raw.hmac` | phone-number-like | false positive (HMAC digits) |
| 809, 810 | `aad_hex` | phone-number-like | false positive (random GCM AAD hex), but see "IV/AAD in clear" below |
| 453, 469, 475 | `url`, `response_url` | long blob | static/sticker CDN paths (public) |
| 484, 1035 | `body_text<json>[N].thumbImg` / `.iconUrl` (36) | long blob | public sticker catalogue (`/api/emoticon/pcweb/getAllCate`) |

### Real leaks found by the structural pass (not flagged by `scan`)

All are in `page-de5ccf7d.jsonl`, inside the **session-cipher plaintexts**
(`session.decode_aes.plain` / `session.encode_aes.plain`, JSON strings) or HTTP bodies.
The redact policy walks values, not object keys, and does not know these key names.

| Line(s) | JSON path | Category |
|---|---|---|
| 417 | `plain<json>.data.profiles.<KEY>` (71 keys) and `.profiles.<KEY>.id` (62) | contact uids as object keys and values |
| 573, 640, 1065 | `plain<json>.data.changed_profiles.<KEY>` | contact uids as object keys |
| 409 | `plain<json>.data.gridInfoMap.<KEY>` (51 keys) | group ids as object keys |
| 409 | `plain<json>.data.gridInfoMap.<KEY>.memVerList[]` (418 values) | group-member `uid_version` strings |
| 409 | `plain<json>.data.gridInfoMap.<KEY>.adminIds[]` (8) | group-admin uids |
| 388; 389 | `plain<json>.data.gridVerMap.<KEY>` (decode); `plain<json>.gridVerMap<json>.<KEY>` (encode) | group ids as object keys |
| 410, 559, 637 | `plain<json>.friend_pversion_map[]` (63) | contact `uid_version` strings (request plaintext) |
| 438 | `plain<json>.friend_ids<json>[]` | contact uid (request plaintext) |
| 445 | `plain<json>.data.<KEY>` | uid as object key |
| 449 | `plain<json>.data.labelData<json>[].conversations[]` (2) | conversation ids |
| 534; 561; 371 | `plain<json>.data.chatEntries[].id`; `.data_list[].id` (20); `.items[].id` | uids |
| 636, 743, 811, … (39 lines) | `plain<json>.data.data.<KEY>` (`/api/gid/decrypt`) | globalId → uid map (keys are globalIds, values uids) |
| 179, 182 | `body_text<json>.data.chatUid` (`authen/qr/waiting-scan`, `waiting-confirm`) | **the logged-in account's own uid** |
| 336, 373, 607 | `plain<json>.data[].status`, `.data.profile.status` (25 values) | profile status free text (personal content; one has a phone number) |
| 336, 373, 573, 607, 640, 1065 | `…sdob` (48 values); 373 `…dob` (23 large integers) | birthdays |
| 597, 668, 678 | `payload_text<json>.data.deviceName` (ws.send cmd 590) | device label, 23 chars (no local user or host name in it) |

Lower-severity:

| Where | Category |
|---|---|
| `webcrypto.decrypt/encrypt/import_key` `iv_hex`, `aad_hex` (131 / 128 records) | GCM IV/AAD in clear, while `ws.recv.decoded` redacts the same values. Not secret, but links each frame to its decrypt call |
| `webcrypto.import_key.key_data.head` (67), `wasm.call.in[].bytes.head` (94) | `$redacted` byte records keep the first 2 bytes (4 hex) of the buffer. For `import_key` that is 16 bits of the raw AES key |
| `url`/`response_url` of avatar images (34 + 34) | avatar CDN host and short directory segments kept; file name redacted |
| `body_text<json>.data.image` (165, 2139) | `data:image/png;base64,` prefix kept; payload redacted (OK) |

Checked clean: all `Cookie` (281) / `Set-Cookie` (28) headers and all 18 handshake
headers redacted; `cookies_sent[].value` and `cookies.snapshot` values empty; no IPv4
(only Chrome version numbers in `ua`), no email, no home path, no local user/host name,
no `viewer_key` / QR `code` in clear; ws message `content`, `dName`, uids, E2EE keys,
`tempKey`, `msgUrl`, `ek`/`ik` all placeholders.

Policy gaps for `tools/capture/lib/redact.js` (not applied; tools/ is out of scope):
redact **object keys** that are uids/group ids/globalIds; add `memVerList`, `adminIds`,
`friend_pversion_map`, `friend_ids`, `conversations`, `chatUid`, `send2me_id`,
`status`, `sdob`, `dob`, `deviceName` and `id` inside profile/group maps; redact
`iv_hex`/`aad_hex` in `webcrypto.*` like in `ws.recv`; drop `head` from `$redacted`
records of key material. Over-redaction to fix at the same time: control `act` /
`act_type` (protocol enums, needed to route cmd 601/603) are redacted as text.

---

## 2. Websocket protocol vs `crates/zalo-proto/src/ws.rs` and pc-network.md §3

### 2.1 Handshake

- URL: `wss://ws3-msg.chat.zalo.me/` with query names **`zpw_ver`, `zpw_type`, `t`**, in
  that order (`zpw_ver` 3 digits, `zpw_type` 2 digits, `t` 13 digits = `Date.now()`).
  Matches §3.1 (`getSocketUrl()` + `&t=`).
- Request headers (names): `Upgrade`, `Origin`, `Cache-Control`, `Accept-Language`,
  `Pragma`, `Connection`, `Sec-WebSocket-Key`, `Accept-Encoding`, `User-Agent`,
  `Sec-WebSocket-Version`, `Host`, `Sec-WebSocket-Extensions`. No
  `Sec-WebSocket-Protocol`. **No `Cookie` in the recorded handshake**: CDP's
  `webSocketWillSendHandshakeRequest` omits it, so cookie auth (§3.1 [I]) is still not
  confirmed on the wire.
- Response: `101 Switching Protocols`; headers `Upgrade`, `Access-Control-Allow-Origin`,
  `Sec-WebSocket-Accept`, `Connection`, `Access-Control-Allow-Credentials`,
  `Access-Control-Allow-Methods`. No `Sec-WebSocket-Extensions` in the answer:
  permessage-deflate is offered by the browser but not negotiated.
- All 105 frames are binary (opcode 2).

### 2.2 Header

`u8 version | u16 LE cmd | u8 subCmd | payload` holds for all 105 frames (`raw.head` and
the capture's own header parse agree; `Frame::decode` re-checked in
`tests/captured.rs`). **version = 1 on every frame, both directions.** Every frame has
a payload (minimum 6 bytes: header + `{}`).

### 2.3 cmd / subCmd pairs

| cmd | sub | in | out | encrypt (in) | zalo-proto name / meaning on the wire |
|---|---|---|---|---|---|
| 1 | 1 | 1 | – | 2 | `AUTHEN`: key + queue list |
| 2 | 1 | 1 | 1 | none | `PING`/`KEEP_CONNECTION`: ping and pong |
| 4 | **1** | 4 | 4 | none | `PING_ACTIVE`, but with subCmd 1, not `KEEP_ACTIVE` (2) |
| 504 | 0 | 2 | – | 1 | `CLEAR_UNREADS_1_1` (here for a group, `isGroup`) |
| 510 | 1 | 1 | 1 | 2 | **not in zalo-proto**: pull queue `510_1` (zca-js: old 1-1 msgs) |
| 511 | 1 | 1 | 1 | 2 | **not in zalo-proto**: pull queue `511_1` (zca-js: old group msgs) |
| 515 | 0 | 1 | 1 | 2 | **not in zalo-proto / pc-network**: pull queue `515_0` |
| 517 | 0 | 1 | 1 | 2 | `signal::SESSION_OFFLINE_WEB`: pull queue `517_0`, returns `eesession` |
| 518 | 0 | 1 | 1 | 2 | `signal::OFFLINE_ACK_ONE_ONE`: pull (no `lastActionId` in answer) |
| 521 | 0 | 2 | – | 2 | `PUSH_MSG_GROUP` |
| 522 | 0 | 6 | – | 1 | `PUSH_STATUS_GROUP` (delivered/seen) |
| 537 | 0 | 1 | 1 | **0** | `PULL_LIST_INTERACTIVE_FILE` |
| 540 | 0 | 1 | 1 | 2 | `signal::SUBMIT_BUNDLE` (own E2EE pre-keys) |
| 541 | 0 | 2 | 2 | 2 | `signal::GET_BUNDLE` |
| 543 | 0 | 2 | 2 | 2 | `signal::INIT_SESSION` |
| 544 | 1 | 1 | – | 2 | `signal::ACK_INIT_SESSION`, pushed with an `eesession` |
| 545 | 1 | 1 | 1 | 2 | `signal::INIT_SESSION_MOBILE` / `DONE_PROCESS_SESSION` |
| 563 | 0 | 1 | 1 | 2 | `signal::GET_LIST_USER_E2EE` |
| 590 | 0 | 3 | 3 | 2 | `SYNC_MESSAGE_REQUEST` (sync v2) |
| 591 | 0 | 3 | 3 | 2 | `SYNC_MESSAGE_ACK_DELETE_SYNC_SESSION` |
| 601 | 0 | 38 | – | 2 | `CTRL_PUSH_CTRL` (all sync-v2 progress here) |
| 603 | 1 | 1 | 1 | 2 | `CTRL_PULL_CTRL` |
| 610 | 1 | 1 | 1 | 2 | `CTRL_PULL_REACT` |
| 611 | 1 | 1 | 1 | 2 | `CTRL_PULL_REACT_BIG_GR` |
| 621 | 0 | 1 | – | 2 | `CLOUD_NEED_VERIFY` |

Totals: 78 in, 27 out. Not seen: 501/502 (no 1-1 traffic in this run), 612/613
(reactions), 602 (typing/actions), 3000, 600.

Request/response correlation: every request except cmd 2 has a top-level `reqId` that
the answer echoes (in `data.reqId`). E2EE/signal requests (540/541/543/545/563) use
12-character reqIds with a fixed alphabetic prefix; the others 5–6 characters.

### 2.4 AUTHEN (cmd 1) and the key

- First inbound frame, 6 ms before the first outbound frame. The client sends **no auth
  frame**; its first frame is the ping.
- Payload: `{key: <redacted:secret>, encrypt: 2, data: <redacted:blob>, error_message: "", error_code: 0}`.
  **The AUTHEN `data` itself is AES-GCM + gzip encrypted with the `key` of the same frame.**
- Decoded data: `{qCmds: [{cmd, subCmd, queueName}] ×5, ctrl_qCmds: [{cmd, subCmd, queueName}] ×3, bk_cmds: {"610_1", "603_1", "511_1", "510_1", "611_1": str}}`.
  `qCmds` lists 515/0, 517/0, 518/0, 510/1, 511/1; `ctrl_qCmds` lists 610/1, 611/1, 603/1.
  The client then pulls exactly these eight queues (2.1 s after AUTHEN) with
  `{first: bool, reqId, lastId: digits|int, preIds: []}`.
- Key: WebCrypto `importKey("raw", AES-GCM)` with a **16-byte** key (AES-128-GCM); one
  distinct key for the whole socket, re-imported for each of the 64 decrypts.

### 2.5 Ping / keepalive

- Server config (`settings.features.socket`, getServerInfo and getLoginInfo):
  `ping_interval` 180000 ms, `max_msg_size` 4096, `enable_chat_socket` and
  `enable_ctrl_socket` true, `disable_lp` true; `settings.keepalive.keepalive_duration`
  120 s.
- cmd 2/1 ping is sent once, **6 ms after AUTHEN** (not after `ping_interval`); the pong
  arrived 6 ms later. No second ping within the 53 s of socket life (consistent with
  180 s). Ping and pong payloads are both the bare `{"eventId": int}` (13 digits,
  `Date.now()`); the pong echoes the same value. **The pong has no envelope**
  (`error_code`/`encrypt`/`data` absent).
- cmd 4 is sent with **subCmd 1** and payload `{at: int, reqId: str}` (small `at`); the
  reply is `{}` with subCmd 1, again no envelope. Sent 4 times at +18.4, +34.8, +44.7,
  +52.9 s: irregular, activity-driven, not a timer.

### 2.6 Encrypt modes, codec, key length

| encrypt | frames | cmds | stage |
|---|---|---|---|
| none (no envelope) | 5 | 2, 4 | `no-data` |
| 0 | 1 | 537 | `inline`: `data` is a **JSON string** holding a second `{error_code, error_message, data}` |
| 1 | 8 | 504, 522 | base64 → **gzip** |
| 2 | 64 | all others | AES-GCM → **gzip** |
| 3 | 0 | – | not seen |

- All 72 compressed payloads are **gzip** (`1f 8b`; the client's own decrypt output also
  starts with the gzip magic in all 64 `webcrypto.decrypt` records). None is zlib.
- AES-GCM layout confirmed: the client's `decrypt` input is the base64-decoded blob minus
  32 bytes (iv 16 + aad 16), `tagLength` 128, IV and AAD 16 bytes each.
- Every decoded body (encrypt 1 and 2, and the encrypt-0 string) is a **second envelope**
  `{error_code, error_message, data}`; the event is in its `data`.

### 2.7 Where zalo-proto / pc-network disagree with the wire

| # | Item | zalo-proto / doc | Wire | Impact |
|---|---|---|---|---|
| 1 | cmd 4 subCmd | `sub_cmd::KEEP_ACTIVE` (2) documented "with `PING_ACTIVE`" (ws.rs, pc-network §3.2, `roundtrip.rs` builds 4/2) | 4/**1**, payload `{at, reqId}`, reply `{}` | realtime must send 4/1 |
| 2 | Ping/pong replies | `Payload` assumes the envelope; `decode_data` on a pong returns `UnsupportedEncrypt(None)` | bare `{eventId}` / `{}` | dispatch cmd 2 and 4 before envelope decoding |
| 3 | cmd table | `cmd` has no 510, 511, 515 (comment says 510/511 are zca-js only) | 510/1, 511/1 and 515/0 are queue pulls the server itself lists in AUTHEN `qCmds` | add constants |
| 4 | Inflate | pc-network §3.1 says "zlib inflate" | gzip on every frame | ws.rs already sniffs gzip, OK; fix the doc |
| 5 | encrypt 0 | pc-network: "`data` is already a JSON value" | `data` is a JSON **string** of an inner envelope | `decode_data` returns it as a string (as its doc says); realtime must parse it |
| 6 | Inner envelope | ws.rs module doc: decode → "UTF-8 JSON" | decoded JSON is `{error_code, error_message, data}` again | check inner `error_code`, unwrap `.data` |
| 7 | AES key | 16/24/32 accepted | 16 bytes | OK |
| 8 | Header/version, AUTHEN key, iv/aad split, 48-byte minimum, base64, URL `t` | as documented | matches | OK |

---

## 3. Realtime event catalogue (for `crates/zalo-realtime`)

Shapes are the **inner `data`** after decoding (outer envelope and inner envelope
stripped). Types: `int`, `bool`, `str`, `digits` (a decimal string), `id`/`name`/`text`/
`secret`/`blob` = a value the capture redacted with that category, `json` = a string
holding JSON. `[…]` = array of, `{…}` = object.

### 3.1 Message-queue envelope (cmds 504, 510, 511, 515, 517, 518, 521, 522, 544)

All message-side pushes and pull answers share one container; empty arrays are present.

| Key | Type | Notes |
|---|---|---|
| `lastActionId` | digits | queue cursor; absent on 504/518/522 |
| `more` | int | |
| `msgs` | [msg] | 1-1 messages (empty in this run) |
| `groupMsgs` | [msg] | group messages |
| `pageMsgs` | [] | |
| `clearUnreads` | [clearUnread] | |
| `delivereds` | [delivered] | |
| `seens`, `groupSeens` | [] | empty in this run |
| `queueStatus` | {`"<cmd>_<sub>"`: {`ids`: [digits], `lastId`: digits, `evict`?: int}} | per-queue cursors, e.g. `511_0`, `511_1` on a 521 push |
| `reqId` | str | only on pull answers |
| `eesession` | [eesession] | E2EE session setup items |

### 3.2 Group message (521 `groupMsgs[]`)

| Key | Type | Use for `Message` |
|---|---|---|
| `msgId` | digits | server message id |
| `cliMsgId` | digits | client id (dedupe against own sends) |
| `realMsgId` | digits | |
| `actionId` | digits | ordering / cursor |
| `msgType` | str | `"webchat"` for text in both messages |
| `uidFrom` | id | sender |
| `idTo` | id | group id (the conversation) |
| `userId` | id | |
| `dName` | name | sender display name |
| `ts` | digits | ms timestamp (string) |
| `status` | int | |
| `content` | text | for `webchat` a plain string (redacted here); other `msgType`s presumably objects |
| `notify` | digits | |
| `ttl` | int | disappearing-message ttl |
| `uin`, `topOut`, `topOutTimeOut`, `topOutImprTimeOut` | digits | |
| `propertyExt` | {`color`: int, `size`: int, `type`: int, `subType`: int, `ext`: json {`shouldParseLinkOrContact`: int}} | text style |
| `paramsExt` | {`countUnread`: int, `containType`: int, `platformType`: int} | unread counter for the conversation update |
| `cmd` | int | 521 |
| `st`, `at` | int | |

No 1-1 message (501) arrived in this capture; zca-js/PC shapes for `msgs[]` are
expected to match minus the group fields.

### 3.3 Receipts and read state

| cmd | Array | Item shape |
|---|---|---|
| 522 | `delivereds[]` | `{msgId: digits, seen: int, deliveredUids: [id], seenUids: [id], realMsgId: digits, groupId: id, mSTs: int}` |
| 504 | `clearUnreads[]` | `{idTo: id, lastMsgId: digits, lastCliMsgId: digits, isGroup: int, type: int, sct: int, ts: digits}` (a group here: `isGroup`) |

Fields for a conversation update: `idTo`/`groupId` (conversation), `isGroup`,
`lastMsgId`, the receipt `msgId` and uid lists, `paramsExt.countUnread` from 521.

### 3.4 Controls and reactions (601, 603, 610, 611)

Container: `{lastActionId: digits, more: int, controls: [control], reacts: [], reactGroups: [], clearUnreads?: [], queueStatus: {"603_0"|"603_1"|"604_0"|"610_1"|"611_1": {...}}, reqId?: str}`.

| Item | Shape |
|---|---|
| `controls[]` | `{actionId: digits, controlId: digits, content: {act: text, act_type: text, data: json, ts?: int}}` |
| 601 `content.data` (sync batch, 44 items) | `{err, reqId, ts, fromDevice, msgUrl: text, syncId, ik, batchType, idx, isLast, scopes: [{partition, from, to}]}` |
| 601 `content.data` (sync status, 3 items) | `{syncId, fromDevice: int, status: int}` |
| 603 `content.data` (1 item) | `{temp_key: secret, imei: null, pc: int}` |

`act`/`act_type` are protocol enums but were redacted, so the routing values cannot be
named from this capture. `reacts`/`reactGroups` were always empty: **no reaction,
recall or typing event was captured** (the run sent 2 group messages and 2
`/api/group/typing` over HTTP, nothing else).

### 3.5 Other inbound shapes

| cmd | `data` shape |
|---|---|
| 1 | `{qCmds: [{cmd, subCmd, queueName}], ctrl_qCmds: [...], bk_cmds: {"<cmd>_<sub>": str}}` |
| 517, 544 `eesession[]` | `{cmd: int, subCmd: int, msgId: digits, sessionData: {uidFrom: id, uidTo: id, reqServerTs: digits, forwardTs: digits, data: blob, deviceId: int, msgId: digits, type: int}}` |
| 537 (encrypt 0, string) | inner `{error_code, error_message, data: {hasMore: int, actions: [{id, threadId: id, destType, clientmsgId, platform, deviceId: blob, fromUid: id, createdActionTime}], reqId}}` |
| 540 | `{reqId, data: {err, keyExists, iid, ts, devices: []}}` |
| 541 | `{reqId, data: {err, keys: [{uid: id, err, keys: [{deviceId, preKey: {iKey: {id, key}, signature, spKey: {id, key}}, opKeys: [{id, key}]}]}], errData: []}}` |
| 543, 590, 591 | `{reqId, ts, err}` (543 flat; 590/591 `{reqId, err, ts}`) |
| 545 | `{reqId}` |
| 563 | `{reqId, data: {ts, threads: [], uids: [], waitUids: [], pendingUids: [], hasMore, lastId: str}}` |
| 621 | inner envelope again: `{error_message, error_code, data: json {mycloudMedia: {pageSize, lastNoiseId, forceVerify, onboardingCompleted, auditLocalCloudQueue, correctCloudKey: secret}}}` |

### 3.6 Outbound shapes

| cmd/sub | Payload |
|---|---|
| 2/1 | `{eventId: int}` |
| 4/1 | `{at: int, reqId: str}` |
| 510/1, 511/1, 515/0, 517/0, 518/0, 603/1, 610/1, 611/1 | `{first: bool, reqId: str, lastId: digits|int, preIds: []}` |
| 537/0 | `{lastId: int, maxItem: int, reqId}` |
| 540/0 | `{reqId, data: {delSS: int, key: {deviceId, preKey: {iKey: {id, key}, signature, spKey: {id, key}}, opKeys: [{id, key}] ×20}}}` |
| 541/0 | `{reqId, data: {uids: [{uid, deviceId}], isReInit, msgInfoNoti, isAutoUpgrade}}` |
| 543/0 | `{reqId, data: {type, uidTo, data: [{deviceId, data: blob}]}}` |
| 545/1 | `{reqId, data: {queueName: str, info: [{gid: digits, cmd, subCmd, sid, deviceId}]}}` |
| 563/0 | `{reqId, data: {reqIid: int, first: bool}}` |
| 590/0 | `{data: {syncId, syncType, ek, ik, toDevice, tempKey, deviceName: str, req: {type: str, priority, queries: [{partition, from, to, limit}], batchSize}, ver, ussidx}, reqId}` |
| 591/0 | `{data: {syncId, toDevice, reason}, reqId}` |

---

## 4. Session cipher (`session.encode_aes` / `decode_aes`)

- Key: the `key` placeholder is identical on all 442 records and equals the `zpw_enk`
  placeholder in the decrypted getLoginInfo answer: one key, `zpw_enk`, for the session.
  **Key length cannot be read in redact mode** (the placeholder has no `len`, and the web
  hooks have no `session.set_key`). The 3 WebCrypto `AES-CBC` imports (32-byte keys, 3
  distinct, 16-byte plaintexts) are a separate local-storage use, not this cipher (which
  is CryptoJS and never touches WebCrypto).
- IV and padding: for the 168 records whose plaintext has no redaction (142 encode,
  26 decode), the ciphertext is exactly `16 × (⌊n/16⌋ + 1)` bytes for an `n`-byte
  plaintext: **PKCS#7, no IV in the ciphertext** (so a fixed IV; zero per the bundle).
  The two empty-string encodes give a 16-byte ciphertext (one full padding block). One
  decode is an outlier (the hook's plaintext is not byte-identical to what was
  decrypted, likely re-serialized).
- Encoding: standard base64 with padding (all lengths ≡ 0 mod 4), before URL-encoding.
- Envelope: HTTP answer `{error_code, error_message, data: <base64>}` → `decodeAES(data)`
  → **`{error_code, error_message, data}`** (all 220 decode plaintexts have exactly these
  three keys). Request plaintexts are a JSON object of parameters (or an empty string)
  sent as `params=` in the query (GET) or form body (POST).
- Records have no `ok`/`attempts` fields and `decode_aes` has no `response_id` on web, so
  responses can only be matched by order. Only 44 of 567 `http.response` records carry a
  body.
- APIs using it (requests linked by `plain_seq`, 204 of 222 encodes):
  - GET: `/api/message/sticker/sticker_detail` (64), `/api/message/sticker/category/sticker_detail` (53),
    `/api/gid/decrypt` (39), `/api/message/sticker/category/detail` (16),
    `/api/message/sticker/suggest/stickers` (4), `/api/hiddenconvers/get-all`,
    `/api/social/profile/me-v2`, `/api/message/sticker/category/list/v2` (2 each), and once each:
    `/api/v1/emoji-status/friends`, `/api/v1/emoji-status/resource-config`, `/api/friendboard/list`,
    `/api/board/listReminder`, `/api/board/pin/list`, `/api/archivedchat/list`, `/api/convlabel/get`,
    `/api/quickmessage/list`, `/api/recentsearch/list`, `/api/alias/list/v2`,
    `/api/conv/autodelete/getConvers`, `/api/conv/blocksharing/getConvers`, `/api/conv/getUnreadMark`,
    `/api/pinconvers/list`, `/api/preloadconvers/get-last-msgs`, `/api/friend/blocklistv2`,
    `/api/cm/getrecentv2`, `/api/social/friend/getfriends`, `/api/social/profile/deactive`,
    `/api/social/profile/extra`, `/api/social/profile/getmute`, `/api/message/giphy/trending`,
    `/api/message/sticker/personalized/list`, `/api/message/sticker/search`,
    `/api/message/sticker/suggest/keywords`, `/api/message/sticker/suggestion`,
    `/api/message/sticker/tenor/mapping`.
  - POST: `/api/social/friend/getprofiles/v2` (3), `/api/group/deliveredv2`, `/api/group/sendmsg`,
    `/api/group/typing` (2 each), `/api/group/getmg-v2`, `/api/social/friend/getminiprofiles`,
    `/api/social/group/members`.
  - `/api/group/sendmsg` plaintext keys: `message, clientId, imei, ttl, visibility, grid`.

---

## 5. Fixtures and tests

`to_fixtures convert` (redact mode) wrote:

- `crates/zalo-proto/tests/fixtures/captured/web-1/`: `ws_headers.jsonl` (105),
  `wasm_calls.jsonl` (150), `wasm_api_calls.jsonl` (6), `manifest.json`; plus
  `ws_shapes.jsonl` (105, added by hand: per-frame payload structure, type tags only,
  redacted values as `<redacted:CAT:000000000000>`).
- `crates/zalo-client/tests/fixtures/captured/web-1/`: `http_exchanges.jsonl` (621),
  `login_flow.json`, `manifest.json`.

`http_exchanges.jsonl` carried the uid leaks of §1 in `request_plain` (`gridVerMap` keys,
`friend_pversion_map`, `friend_ids`, a `globalMsgId`) and in `response_plain`
(`chatUid`, `send2me_id`); they were replaced by counter placeholders
`<redacted:id:N>` (126 values; noted in the manifest). After that, `to_fixtures scan`
reports 0 findings on both directories and the structural pass finds only public server
config ids (OA/support page ids, badge durations).

`crates/zalo-proto/tests/captured.rs` (8 tests, each skips with a message when the
fixtures are absent): every header through `Frame::decode` and back through `encode`,
version 1, the exact (dir, cmd, subCmd) count table, decode status/codec per encrypt
type, AUTHEN-first and ping-second, envelope keys per frame and `Payload` parsing, the
envelope-less pong (`UnsupportedEncrypt(None)`) and cmd 4/1, encrypt-0 string data, and
the 521 / 522 / 504 / 601 field sets.
