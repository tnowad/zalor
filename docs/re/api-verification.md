# Unverified API calls: request/response audit

Date: 2026-12-06. Scope: every call in `crates/zalo-client/src/api/unverified.rs` (the
`unverified-api` feature), plus the basics a usable 1-1 chat needs (1-1 mark read /
delivered, image and file send), which are now implemented but not yet verified on the wire.

This is a read-only audit. No state-changing call was made. The live checks used only
`zalor whoami` and `zalor chats --json`. They confirmed that the session works, but
`get-last-msgs` returned no 1-1 `msgs[]`, so they add no 1-1 shape evidence. No ids, text
or secrets are reproduced here.

## Sources and method

| Tag | Source |
|---|---|
| **PC** | Official Zalo PC 26.11.20 renderer bundle `~/Projects/zalo-for-linux/app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js` (same code as Zalo Web, see `prior-art.md` §0). Cited as `PC@<byte offset>`. |
| **CAP** | Capture `web-1` (`crates/zalo-client/tests/fixtures/captured/web-1/http_exchanges.jsonl`, `web-api-catalog.md`). It has **no** 1-1 send, typing, react, undo, sticker, seen or upload request (§0 of the catalogue). The fixtures were re-checked: the only send/receipt paths are `group/sendmsg`, `group/typing`, `group/deliveredv2` and `subtab/seen`. |
| **ZCA** | zca-js `7d514b9c` (`src/apis/*.ts`), the source `unverified.rs` was ported from. |
| **TBL** | `endpoints_table.rs` (generated from `pc-network.md` Appendix A). |

**How the PC bundle was validated as ground truth.** The same PC functions that build the
unverified 1-1 calls also build the captured group calls, in the other branch of the
same `if`. Their group branches reproduce the captured wire shapes exactly:

- `sendZText` (`PC@15534272`) gives group `message, clientId, imei, ttl, visibility, grid`
  and query `zpw_ver, zpw_type, nretry`. This is the same as CAP.
- `sendIsTyping` (`PC@15543989`) gives group `{grid, imei}`, the same as CAP.
- `sendGroupDeliveredV2` gives `{msgInfos: json<{seen, data, grid}>, imei}`, the same as CAP.

So the 1-1 branches of these functions can be trusted for key names, order and types.
The server's reaction to them is still unproven.

Shared transport facts (PC):

- Every call is `POST`. The form body is `params=<SessionCodec AES of JSON.stringify(obj)>`.
  The query is `_getCommonParams()` = `zpw_ver, zpw_type`.
- `nretry=<n>` is appended **only** when the caller passes an `idReq`
  (`param_nretry`, `PC@18149306`). The counter starts at 0 and only goes out when the
  server setting `enable_nretry` is on (default on).
- `ttl` is appended by `buildParams` → `iiq4.f` (`PC@16756305`) as `ttl = opts.ttl ?? 0`,
  **after** the base keys and before the target key (`toid`/`grid`).
- `buildParams(..., {src:true})` (stickers, photos, files) also runs the tracking
  transform (`PC@4063153`). It always sets `zsource` (the tracked source, else `-1`) and,
  for a suggested sticker, `suggestKeyword`.

## 1. Per-call table

Status: **matches** = names, nesting, types, host, path, codec and query agree with PC.
**mismatch** = zalor sends something PC does not, or misses something PC sends.
**unknown** = no evidence either way. **unverified** = implemented from the PC spec, but
not captured on the wire. Response shapes are **unknown** for every call:
none of them was captured, and PC only checks `error_code`. The response types in
`unverified.rs` are lenient (`#[serde(default)]` + `flatten`), so a different answer
will not fail parsing.

| Call (zalor type) | Status | Evidence | Fix needed |
|---|---|---|---|
| **`SendText`** — `POST {chat}/api/message/sms` 11151, query `nretry` | **matches** (request). Response unknown, `SendResult{msgId}` is lenient (`NumStr` takes a string or a number). | PC `sendZText` 1-1 branch: `{message, clientId:int, imei}` → buildParams (`ttl`) → `toid` = peer uid string; `_postSendMsg` with `idReq` gives `nretry` (`PC@15534272`). Group twin matches CAP byte for byte. ZCA: same keys. TBL: 11151 Chat. | None for plain text. Optional, as PC does: if the text has a URL, add `paramsExt: json<{containType:2, shouldParseLinkOrContact:1}>` after `imei` (`PC@14977717`, `buildParams`). **Caveat (not a shape issue):** PC sends a 1-1 thread whose message type is `MSG_E2EE` through `/api/e2ee/pc/message/sms` (16000, signal-encrypted `listParams`) instead. `sms` is only for non-E2EE threads. Expect an error on E2EE 1-1 threads, and surface it. |
| **`UserTyping`** — `POST {chat}/api/message/typing` 11144 | **matches** (request), as long as the caller sets `dest_type = 3` | PC `sendIsTyping`: `{toid, destType: DEST_TYPING.USER, imei}`, with `DEST_TYPING = {USER:3, PAGE:5}` (`PC@1720141`, the 1pet constants module). Plain `_post`, so no `nretry`. Group twin matches CAP. | Make 3 the default (add a `UserTyping::new(toid)` that sets `dest_type: 3`, or a const `DEST_TYPE_USER = 3`). Use 5 only for OA/page threads. Response: none decoded for the group twin. Keep `Value`. |
| **`SendSticker`** — `POST {chat}/api/message/sticker` 11154, query `nretry` | **mismatch** (missing `ttl`) | PC `sendSticker` (`PC@15543469`): `{stickerId, cateId, type, clientId, imei}` → buildParams with `src:true` → `zsource` (+ optional `suggestKeyword`) → `ttl` → `toid`. ZCA omits `ttl`, which is where zalor got its key list. | Send `stickerId:int, cateId:int, type:int, clientId:int, imei, zsource:int, ttl:int(0), toid`. Add `.with("ttl", 0)` before `toid`, and update the `unverified_shapes::stickers` test. `zsource` 101 is a real value (`SUGGESTION_DEFAULT` = 100+1 in the PC sticker-source enum). A panel pick is 105–107, and untracked is -1. Any of these should be accepted. |
| **`SendGroupSticker`** — `POST {group}/api/group/sticker` 11165, query `nretry` | **mismatch** (missing `ttl`) | Same function, group branch: `…, zsource, ttl, grid` (no `visibility`). | Add `ttl` (0) before `grid`. |
| **`React`** — `POST {reaction}/api/message/reaction` 12410 | **mismatch** (inner types and `msgType`) | PC `sendReactionMessage` (`PC@15535365`): `{react_list:[item], toid}`, no `imei`, no `nretry`. The outer shape matches. PC `sendReaction` (`PC@12212520`): `item = {message: json<{rMsg:[{gMsgID, cMsgID, msgType}], rIcon, rType, source}>, clientId}`, where **`gMsgID` = the message's `msgId` as a string** (store ids are strings; `""` for a not-yet-acked id), `cMsgID = parseInt(cliMsgId)` (number), **`msgType` = the target's client msg type** (text 1, photo 2, sticker 4, file 19, …, from `,D=1,L=4,…,B=19,j=2` at `PC@1719838`), and `source` defaults to 6. ZCA sends `gMsgID` as a number and `msgType` 1 always. | (1) Send `gMsgID` as a **string** (`NumStr`/`String`, not `u64`). zca-js numbers apparently work too, but PC sends strings. (2) Take the target's `msgType` from the caller instead of hard-coding 1. Map the wire `msgType`: `webchat`→1, `chat.photo`→2, `chat.sticker`→4, `share.file`→19 (see zca-js `getClientMessageType`). (3) Cosmetic: the item goes out as `clientId, message` because `serde_json::Value` sorts keys. PC sends `message, clientId`. Build it as `Params` if wire order matters. Valid `rType`/`rIcon` pairs from the PC default config (`PC@8512901`): `:>`/0, `:-h`/20, `:-((`/2, `/-strong`/3, `:o`/32, `/-heart`/5. These agree with `map.rs`. |
| **`GroupReact`** — `POST {reaction}/api/group/reaction` 12411 | **mismatch** (same inner fixes as `React`) | Same function, group branch: `{react_list, grid, imei}`. The outer shape matches. | Same as `React`. |
| **`Undo`** — `POST {chat}/api/message/undo` 11281 | **matches** except key order | PC `undoMessage` (`PC@15594497`): `{msgId, toid, clientId, cliMsgIdUndo}`, no `imei`, plain `_post` (no `nretry`). `msgId` is a string (`MessageIdUtil.normalize`, `t+=""`), `clientId` is a fresh client id (number), `cliMsgIdUndo` is the target's `cliMsgId` (string). Caller `_recallMessage`. Error 211 = recall not allowed or expired (`STR_ERR_UNDO_211`). ZCA order is `msgId, clientId, cliMsgIdUndo, toid`. | Reorder to `msgId, toid, clientId, cliMsgIdUndo` to match the wire (the server parses JSON, so this is cosmetic, but zalor's rule is wire order). Update the test. Response unknown. `UndoResult{status}` is lenient. Map `error_code` 211 to a user error. |
| **`GroupUndo`** — `POST {group}/api/group/undomsg` 11192 | **matches** except key order | PC: `{msgId, grid, clientId, visibility, cliMsgIdUndo, imei}`, where `visibility = getVisibility(conv)` (0 for normal groups, the same rule as `sendmsg`). | Reorder to `msgId, grid, clientId, visibility, cliMsgIdUndo, imei`. |
| **1-1 mark read** (implemented, unverified) — `POST {chat}/api/message/seenv2` 12118, query `nretry` | **unverified** (implemented from the PC spec, not captured) | PC `sendSeenV2` (`PC@15515681`) and its caller (`PC@1590097`): `{msgInfos: json<{data:[{cmi, gmi, si, di, mt, st, at, cmd, ts}], senderId}>, imei}`. Here `cmi` = cliMsgId, `gmi` = msgId, `si` = uidFrom, `di` = idTo if idTo ≠ uidFrom else `"0"`, `mt` = **wire** msgType string (`originMsgType\|\|msgType`), and `st/at/cmd/ts` = the message's values, or -1 when absent. At most 50 items. `senderId` = the peer uid. It is used when `ack_seen.v2_enable` (default on). The v1 fallback `/api/message/seen` 11150 sends hand-built `{"msg_ids":[…],"senderId":…}` with **unquoted** numbers. ZCA omits `imei` for 1-1 and zeroes `st/at/cmd/ts`, both of which are wrong against PC. | Implemented as `SeenV2` in `crates/zalo-client/src/api/unverified.rs`, used by `crates/zalor-backend/src/real/contacts/presence.rs` (`mark_user_read`). It is built like `GroupDelivered`'s `msgInfos` but with `senderId` (not `grid`) and **with** `imei`. The group twin is `POST {group}/api/group/seenv2` 12124 `{msgInfos: json<{data, grid}>, imei}`. The web capture never called it, and zalor uses `deliveredv2 seen:1` + `subtab/seen` for groups. Capture once on the wire to verify. |
| **1-1 delivered** (implemented, unverified) — `POST {chat}/api/message/deliveredv2` 12117 | **unverified** (implemented from the PC spec, not captured) | PC `_doSendDelivered` (`PC@20947223`) / `sendDeliveredV2` (`PC@15514719`): `{msgInfos: json<{seen:0\|1, data:[{cmi, gmi, si, di: idTo, mt, st, at, cmd, ts}]}>}`. There is **no `imei`** and no `senderId`/`grid` (unlike the group form). Plain `_post`, no `nretry`. | Implemented as `UserDelivered` in `crates/zalo-client/src/api/unverified.rs`, used by `crates/zalor-backend/src/real/contacts/presence.rs` to ack arriving 1-1 messages (`delivered`). Capture once on the wire to verify. |
| **Image send** (implemented, unverified) — upload then send | **unverified** (implemented from the PC spec, not captured) | Upload host and path (`getInfoUploadPhotoFromData`, `PC@4914361`): default `{file}/api/message/photo_original/upload` 11772 (group: `/api/group/…` 11820), `type=2` (group 11). When the server sets `file_photo_limit.enable_new_endpoint_upload_photo` (bundle default 0), use `{up_file}/api/{message\|group}/upload/photo` 12651/12652 instead. Chunk request (`PC@4083487`): `POST <path>?zpw_ver&zpw_type&params=<AES JSON>&type=<2\|11>`, multipart field **`chunkContent`** (one file slice), params `{totalChunk, fileName, clientId, totalSize, imei, chunkId (1-based, increasing), toid\|grid}`. A photo chunk answer has `data{photoId, thumbUrl, normalUrl, hdUrl, finished}`. Send: `POST {file}/api/message/photo_original/send` 11773 (group 11826), form `params` = `{photoId, clientId, desc, width, height, …photoBundle, toid\|grid, language}` → buildParams (`zsource`, `jcp`, `ttl`) → `imei` (`sendMsgPhotoAsync`, `PC@15584891`; `getFileAsyncItem`, `PC@4916364`). ZCA adds `rawUrl, hdUrl, thumbUrl, normalUrl\|oriUrl, hdSize, jcp` and keeps `chunkId = 1` for every chunk (a zca-js bug). | Implemented in `crates/zalo-client/src/api/upload.rs` (chunked upload, multipart in `Transport`) and driven by `crates/zalor-backend/src/real/attach/mod.rs` (`Attach`). Capture once on the wire to settle which URL keys of `photo_original/send` the server requires; the full shapes are in `attachments.md`. |
| **File send** (implemented, unverified) | **unverified** (implemented from the PC spec, not captured) | Upload: `{file}/api/message/asyncfile/upload` 11776 (group 13000), the same chunk scheme (`chunkContent`, `type=2\|11`). The answer has `data.fileId`. The URL then arrives on the websocket as a control with `act_type:"file_done"` (`content.fileId`, `content.data.url`). zalor-realtime already parses that event. Send: `POST {file}/api/message/asyncfile/msg` 11777 (group 13001), `{fileId, checksum, checksumSha:"", extension, totalSize, fileName, clientId, fType, fileCount, fdata, toid\|grid}` → buildParams (`zsource`, `ttl`) → `imei` (1-1 only) (`sendMsgFileAsync`, `PC@15583221`). Note PC writes `extension`, while ZCA writes `extention`. | Implemented in `crates/zalo-client/src/api/upload.rs` (`UploadFile` + wait for `file_done` + `SendFile`), driven by `crates/zalor-backend/src/real/attach/mod.rs`. Use PC's key `extension`; `checksum` is the file MD5. Capture once on the wire to verify. |

Host, path, command id and codec: every implemented row agrees with TBL (Chat 11151, 11144,
11154, 11281; Group 11165, 11192; Reaction 12410, 12411). All are session cipher, POST,
form field `params`. No row uses ParamCipher or signed plain.

## 2. What would make basics fail

1. **E2EE 1-1 threads.** `/api/message/sms` is only what PC uses for non-E2EE threads.
   Threads that the account has on E2EE go through `/api/e2ee/pc/message/*`, with libsignal
   payloads that zalor cannot produce. This is the most likely reason a correct-looking
   1-1 send would fail. Test on a non-E2EE friend first, and report the server
   `error_code` as it is.
2. **Reactions on non-text messages.** The hard-coded `msgType: 1` is wrong for photos,
   stickers and files. The server may reject the reaction or attach it to nothing.
3. **Stickers** lack `ttl`. This is probably tolerated, because `ttl` defaults to 0
   server-side for text. Fix it anyway.
4. **1-1 read receipts are unverified.** zalor sends `message/seenv2` (`SeenV2`), but the
   call has not been captured on the wire, so 1-1 threads may stay unread on other devices.

Nothing found would break **1-1 text send** or **1-1 typing** on a non-E2EE thread.

## 3. Promotion order for a usable 1-1 chat

1. **`SendText`**: request verified against PC, with the group twin captured. Promote
   after one live send to a non-E2EE friend. Check `data.msgId` and the cmd 501 own echo.
2. **`UserTyping`**: shape verified. Default `dest_type` to 3, then promote with the same
   live session (harmless if the answer is ignored).
3. **1-1 mark read (`SeenV2`)**: implemented from the PC spec above (with `imei`,
   `senderId`), plus 1-1 `deliveredv2` (no `imei`) for parity with groups. Capture once on
   the wire to promote.
4. **`React`/`GroupReact`**: make `gMsgID` a string, pass the target `msgType`, then live
   test one `/-strong` (3) on a text message and check that it echoes in `reacts`
   (cmd 610/611).
5. **`Undo`/`GroupUndo`**: reorder keys, map error 211, then live test on a fresh own
   message.
6. **Image, then file send**: implemented in `api/upload.rs` (multipart transport,
   `UploadPhoto`/`SendPhoto`, then `UploadFile` + `file_done` + `SendFile`). Do one capture
   of a real image send (1-1, under 1 MB and over 1 MB) before promoting, because the exact
   URL keys of `photo_original/send` are not settled.
7. `SendSticker`/`SendGroupSticker`: add `ttl`. Low priority.

Update: image and file send (step 6) are implemented in `api/upload.rs`, with
multipart in `Transport`, and driven by `crates/zalor-backend/src/real/attach/mod.rs`. The full shapes,
including albums, the `photo_success`/`file_done` wait, contact cards and bank cards, are in
`attachments.md`. 1-1 read and delivered receipts (step 3) are implemented as `SeenV2` and
`UserDelivered` in `api/unverified.rs`, used by `crates/zalor-backend/src/real/contacts/presence.rs`. All of
them are still unverified on the wire.

The `unverified_shapes` tests in `crates/zalo-client/src/api/tests/unverified_shapes.rs` assert the current
key lists, so update them with each fix above.

## Password login (`login/password.rs`, unverified)

From the 26.12.10 login bundle (`login-startup`, `default-login-main-startup-shared-worker`);
none of it was seen on the wire. All three calls are on the auth domain with `ParamCipher`,
like `reqqr`.

| Call | Request | Answer |
|---|---|---|
| `getCaptcha` (11325, GET, `getcaptcha`) | `client_time, imei, computer_name` | `{captcha_img: base64 PNG, token, expiration_time}` |
| `loginByPasswv2` (11176, POST form, `loginbypasswv2`) | `phone_num, iso_country_code, password, cptch_token, cptch_answer, make_answer, language, logged_uids, computer_name, imei, salt[, cptch_cert, question_type, answer_type, answers]` | `{uid, dkey, zpw_sek, ...}`; then `getLoginInfo` as after a QR login |

`password` is the `PasswordCipher` blob of `pc-network.md`. Error 18036 asks a security question:
`data` (not encrypted, as every non-zero answer) is `{content, choices: [{title, value, thumb}],
questionType, answerType, cptch_cert}`; the same call is repeated with `make_answer` 1, the
picked values joined by commas, an empty captcha and `cptch_cert`. Not done: `quest_cert`
(PC sends one kept from an earlier login, which may spare the question), `viewerkey`,
`last_uid`.

## Password recovery (`login/reset.rs`, unverified)

Same source and transport as password login; never seen on the wire.

| Call | Request | Answer |
|---|---|---|
| `GET /api/register/verifyPhone` (`verifyphone`) | `imei, phone_num, iso_code, active_type` 1, `computer_name, language, context` 2, `cptch_token, cptch_answer` | sends the code; error 18073 (no new code) goes on to the code page too |
| `GET /api/register/validateActiveCode` (`validateactivecode`) | `imei, computer_name, phone_num, iso_code, otp_code, time_zone, reset_passw` 1, `active_type` 3, `language` | `{enk, token, requireSEQ, question}` |
| `GET /api/login/loginByResetPwd` (`loginbyresetpwd`) | `phone_num, iso_code, passwd, re_passwd, imei, time_zone, language, computer_name, resetpwd_token[, question_type, answer_type, answers]` | a sign-in answer |

`passwd` is the new password under AES-256-CBC with a zero IV and `enk` as the base64 key (the
session cipher). PC also reads `getServerInfo` `settings.authen.passw_rules` to check the new
password before sending it, and offers the code by voice call or Zalo message.

## What is verified against captures

Session `web-1`, redacted; the fixtures (`crates/*/tests/fixtures/captured/web-1`) stay out of git
until reviewed. As of 2026-12-07:

- Websocket frame headers, payload envelopes and `encrypt` handling (`zalo-proto`
  `tests/captured.rs`), and a replay of the captured session against `zalo-realtime`
  (`tests/fake_server.rs`).
- Request query and form keys and response parsing of the 18 default `zalo-client` calls
  (`src/api/tests.rs`). The QR login flow follows
  [capture-2026-12-06-qr-login.md](capture-2026-12-06-qr-login.md); `login_flow.json` does not
  drive a test.
- Realtime event shapes: the queue container, group messages, delivery receipts, clear-unread,
  E2EE session items, controls, 537 actions, 621.
- The ciphers (`ParamCipher`, session cipher, websocket key) are checked against JS vectors from
  zca-js and the official bundle; known-answer vectors from a raw capture are still to do.

Not seen on the wire: the `unverified-api` calls above (both apps enable the feature),
attachment sends, the changing calls of group administration, group tools and contacts, calls,
E2EE, and the 1-1 message, recall, receipt, typing and reaction events.
