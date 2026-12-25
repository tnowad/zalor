# zalor capture

Records what the official Zalo PC client sends and receives, at the points where
zalor's protocol code has to match it, so the reconstructions in `docs/re/` can be
checked against real traffic and turned into known-answer test vectors.

It runs inside the official client (through [zalo-for-linux](../../../zalo-for-linux))
and writes JSONL files to `~/.local/share/zalor-capture/<session>/`. It never opens a
network connection of its own. Use it with a **throwaway account** only.

## How it gets into the client

The zalo-for-linux **Userscripts** plugin cannot do this job:

- it only injects into `pc-dist/index.html` and `child.html`, at `dom-ready`, after the
  webpack bundles have run. The QR login runs in `login.html`, and the websocket and
  libzproto run in `shared-worker.html`. That page is a hidden `BrowserWindow` titled
  "Shared Worker", not a real SharedWorker. The trusted-device wasm runs in a Web Worker
  (`trust-worker.*.js`, driven by workerpool);
- userscripts run in the page's main world, where there is no `fs` and no
  `process.env`. The `$znode`/`$zelectron` bridges are frozen by `contextBridge`, so the
  capture could not read `ZALOR_CAPTURE` or write 0600 files.

The Dev Mode plugin's DevTools do not reach the hidden Shared Worker window either.

So the capture is a **build-time patch**, `patch-zalor-capture.js`, written like
zalo-for-linux's `scripts/patches/patch-*.js` (`main()`, `patchContent`-style pure
functions, the zalo-for-linux logger when available). It does not modify the
zalo-for-linux repo. It edits the generated, git-ignored `app/` directory, and every
edit sits between `zalor-capture:begin`/`end` markers so `--revert` can remove it:

| Edit | Context | Purpose |
|---|---|---|
| `pc-dist/zalor-capture.js` (copy of `hooks/zalor-capture.js`) | all pages | the hooks |
| `<script src="zalor-capture.js">` as the first script of `login.html`, `index.html`, `child.html`, `shared-worker.html`, `compact-app.html` | renderer main world | hooks load before any webpack chunk |
| sink appended to `main-dist/preload-render.js`, `preload-shared-worker.js`, `compact-app-preload.js` | preload (isolated world, Node) | reads `ZALOR_CAPTURE`, redacts, writes 0600 files, exposes `window.__zalorCaptureSink` |
| guarded `importScripts("zalor-capture.js")` prepended to `pc-dist/trust-worker.*.js` | trust Web Worker | wasm export hooks; batches go to the page over `postMessage` |

**Inert unless enabled.** When capture is not enabled, the preload exposes nothing,
the page script returns before it wraps anything, and the worker prelude does nothing
because the page never adds the `#zalor-capture` marker to the worker URL.

## What is captured

Each line is one event: `{v, t, seq, ctx, kind, ...}`. `t` is epoch milliseconds,
`ctx` is the page (`login`, `render`, `shared-worker`, `trust-worker`, ...), and the
sink adds `pid` and `wseq`.

| Data | Hook | Events | Confidence |
|---|---|---|---|
| HTTP wire: URL, host, path, query pairs, method, headers, body, status, response text | `XMLHttpRequest.prototype.open/send` (Zalo's `Toxo` wrapper uses a real XHR); `fetch` | `http.request`, `http.response` | solid |
| Binary response bodies of `fetch` and XHR (`arraybuffer`/`blob`), e.g. the Sync V2 batch files from `transfersync.zaloapp.com/api/<token>/download` | a clone of the `fetch` response is read with `arrayBuffer()`, so the app's own read is untouched; images, audio, video, fonts and wasm are skipped | `http.response.body_bin`, `len`, `body_ms` (download time after the headers). See "Binary bodies" below | solid |
| Session-cipher plaintext and ciphertext, with the key (`zpw_enk`) | static `encodeAES`/`decodeAES` of the DLMS session-cipher module, found by shape (`encodeAES`+`decodeAES`+`getSecretKey`; the module id changes between builds: `z0WU`, then `z/wE` in 26.11.20) | `session.encode_aes`, `session.decode_aes` (linked to the request by `plain_seq` and to the response by `response_id`). The bundle retries a failing call up to 3 times through `this`; that is one event with `attempts` (1 to 4) and `ok` | solid |
| ParamCipher (pre-login, `enc_ver=v2`): plaintext params, `zcid`, `zcid_ext`, encrypted `params`, `signkey`, encrypt key | static `encryptParam` of the API class (`fBUP`, `n.default=pe`) | `api.encrypt_param` (linked by `encrypt_param_seq`) | solid |
| ParamCipher responses: envelope with ciphertext, and the decrypted object | static `decryptResp` of the API class | `api.decrypt_resp` | solid. The decrypted *text* is not seen, only the parsed object |
| commandId of each API request | static `_request` of the API class | `api.request` (`cmd_id`, URL or `{domain_type,path}`) | solid |
| Websocket lifecycle and frames: URL, raw bytes, header (version, cmd, subCmd), payload text | `WebSocket` constructor wrapper; `open`/`message`/`error`/`close` listeners and `send` | `ws.connect` (before the real constructor), `ws.open` (constructed), `ws.connected` (`open` event), `ws.send`, `ws.recv`, `ws.error` (`stage` = `ctor` when the constructor threw, `event` for the `error` event), `ws.close` (`code`, `was_clean`, `frames`) | solid |
| Websocket decrypted payload | the hooks' own decoder, following pc-network.md §3.1: AUTHEN `key`, `encrypt` 0/1/2/3, AES-GCM with iv=`[0:16]` and aad=`[16:32]`, inflate | `ws.recv.decoded` (`ok`, `stage`, `codec`, `iv_hex`, `decoded_text`) | **check on first run**: a wrong layout guess shows up as `decoded.ok=false` with a `stage` |
| What the client itself decrypted | `SubtleCrypto.prototype.decrypt/encrypt/importKey` (AES only) | `webcrypto.decrypt`, `webcrypto.import_key` (match `iv_hex` with `ws.recv`) | best effort: the socket code calls `U.subtle`, assumed to be `window.crypto` |
| trusted_device_protocol calls, semantic level | workerpool RPC to `trust-worker` (`{id, method, params}` / `{id, result}`) | `worker.call`, `worker.result` | solid |
| TrustProtocol, `linking-trust-service`, `sync2-proto` (libzproto) and `key_sync` methods, with arguments and results | `ModuleContainer.resolve*` of the DI module (`jDHv`) is wrapped. A resolved instance of one of those tokens gets its methods wrapped | `di.call` | **check on first run**: an instance obtained only through `@inject` and never through `ModuleContainer.resolve` stays unhooked |
| Sync V2 zstd and protobuf step: `decompress`, `deserializeMessage`, `deserializeConversation` (and `compress`, `serialize*`) | the encoder singleton (`zi` in the 26.11.20 shared-worker bundle, `ModuleContainer.resolve(zi)`; its token is a class, so it is found **by shape**: an object with `decompress` + `deserializeMessage` + `deserializeConversation`). Resolved instances and the class prototype (for `new`) are wrapped | `di.call` with `service: "sync2-encoder"`, `hook.installed fn=di:sync2-encoder` | **check on first sync**: method names from the 26.11.20 bundle |
| wasm exports, lowered level: export name, numeric args, bytes behind (ptr,len) pairs, the retptr record | `WebAssembly.instantiate(Streaming)` returns an Instance whose `exports` wraps every `zproto*` function | `wasm.instantiate`, `wasm.call` | **heuristic**: (ptr,len) pairs are guessed, and the retptr is the last `__wbindgen_add_to_stack_pointer(-16)` result |
| Login/QR flow, in order | HTTP paths under `/api/login/`, `/api/exta/` and so on; `chk_wait_scan`/`chk_wait_cfirm` paths learned from the decrypted `reqqr`; `key_sync` calls; trust RPC | `login.step`, and the converter's `login_flow.json` | solid for HTTP; the `key_sync` steps depend on the DI hook above |
| Post-login bootstrap milestones (what runs between `getLoginInfo` and the websocket) | found by method name on module exports, their prototypes, and instances returned by `ModuleContainer.resolve*`: `setDecryptKey`, `setEndpoints`, `mergeServicesMap_v3`, `waitForDBMigrate`, `tryEncryptFastTrack`, and the snowflake DB-migration controller (`start`+`wait`+`retryStart`+`doStart`) | `session.set_key` (`has_key`, `key_len`, `key_bytes`; never the key, in any mode), `config.endpoints` (argument shapes, `ws_count` = number of `zpw_ws` URLs), `config.service_map` (`has_new`, `new_keys`, `v3_keys`), `db.begin` / `db.end` / `db.error` (`fn` = `waitForDBMigrate`, `tryEncryptFastTrack`, `sf.start`, `sf.wait`; `call` links begin to end; `phase` = `reject` or `throw`) | solid for the 26.11.20 bundle; method names may change in other builds |
| hook health | | `hook.installed` (`fn` = `step:<name>` for each install step with `ok` and `reason`, `websocket`, `webpack-require`, `api-class`, `session-cipher`, `di-container`, `di:<service>`, `session-key`, `endpoints`, `service-map`, `db:*`), `capture.error`, `capture.start` | |

The hooks reach webpack modules without knowing module ids. `window.webpackJsonp`
is pre-created with a `push` accessor, so every chunk's module factories get wrapped
before the runtime sees them. The runtime's `__webpack_require__` is taken from the
first factory call (or from a probe chunk when the script loads late), and the
runtime chunk's own factories are then wrapped through `req.m`. Targets are found by
the shape of their exports, so a new Zalo build with new module ids still works.

Not captured: traffic from the Electron **main process** (the `service_map_pc.bin`
bootstrap, Sentry, zlog, `setAppCookie`; the `zpw_sek` value is in the wait-confirm
response), `dal-worker`, `sync-v2-sub-worker`, and libsignal E2EE.

### What to check after each capture

1. `hook.installed` events with `fn` = `api-class`, `session-cipher`, `di-container`,
   `webpack-require` appear in `login-*.jsonl` and in the main page's file. If
   `api-class` or `session-cipher` is missing, the module shapes changed in this
   Zalo build.
2. Every page file has `hook.installed` for `step:webpack`, `step:xhr`, `step:fetch`,
   `step:websocket`, `step:subtle`, `step:wasm`, `step:worker` (`ok: false` with a
   `reason` when there was nothing to hook) and `fn: websocket`. A missing step with
   a `capture.error where=install:<step>` means that hook threw.
3. The page that runs `authenticate()` (`index-*.jsonl`, ctx `render`) has
   `hook.installed` for `session-key`, `endpoints`, `service-map` and the `db:*`
   targets, and after `getLoginInfo`: `db.begin`/`db.end` pairs for
   `waitForDBMigrate`, `sf.start`, `sf.wait`, then `config.endpoints` (with
   `ws_count` > 0), **one `session.set_key` per login** (`has_key: true`), and
   `config.service_map`. Then `ws.connect`, `ws.open`, `ws.connected` within seconds.
4. `session.decode_aes` / `session.encode_aes` have `ok: true` and `attempts: 1`.
   `ok: false` with `attempts: 4` means the call failed every retry, usually
   because `setDecryptKey` has not run yet.
5. `ws.recv` events have `decoded.ok: true`, and a `stage` other than `key`, `decrypt`
   or `envelope`. `codec` says which inflate container worked (pako's default is zlib
   = `deflate`).
6. `wasm.instantiate` events exist for `libzproto_wasm` (in `shared-worker`) and
   `trusted_device_protocol` (in `trust-worker`), and `wasm.call` events show
   sensible `in[].len`.
7. `di.call` events for `trust-protocol` and `key_sync` exist during the QR login.
   If they do not, rely on `worker.call` for the trust module.
8. During a Sync V2 run ("sync messages from phone"): `di.call` for `sync2-proto`
   (`decryptMetaData`, `decryptMessage`) and `sync2-encoder` (`decompress`,
   `deserialize*`), and one `http.response` with `body_bin` per `msgUrl` download, in
   `shared-worker-*.jsonl`.

Run `jq -r .kind ~/.local/share/zalor-capture/<session>/*.jsonl | sort | uniq -c` for
an overview.

### Troubleshooting

**Logged in, but no `ws.connect`**: look at the `db.*` and `session.set_key` events
in the main page's file:

```sh
jq -c 'select(.kind|test("^(db\\.|session\\.set_key|config\\.|ws\\.)")) | {t,kind,fn,call,phase,ms,error,has_key,ws_count}' \
   ~/.local/share/zalor-capture/<session>/index-*.jsonl
```

- A `db.begin` without a matching `db.end` (same `call`) is the step that hangs. A
  `db.error` is the step that failed, with its message.
- All `db.*` pairs complete but no `config.endpoints` / `session.set_key`: the stall is
  after the DB steps (the IndexedDB re-encryption pass in `authenticate()`, which has no
  hook).
- No `db.begin` at all after `getLoginInfo`: the bootstrap stopped earlier
  (`_checkNeedResetBeforeStartDb`), or this build renamed the methods; check
  `hook.installed` for `db:*`.
- `session.set_key` present but no `ws.connect`: the key and endpoints were set, so
  look at the shared-worker page instead.

A suspect, not a conclusion: zalo-for-linux's `scripts/patches/patch-db-cross-v4.js`
says the platform id has to be switched away from 25 for the patch's features to work,
while the installed `main-dist/main.js` (and the wire, `zpw_type=25`) still uses 25 for
Linux. If the DB steps stall, try that patch with another platform id. First run once
without capture (`npm start` without `ZALOR_CAPTURE`) on the same profile, to rule the
hooks out.

## Steps

### 0. Prerequisites

- `~/Projects/zalo-for-linux` with an extracted and **patched** app, Linux natives
  included (`npm run build:native && npm run prepare-app`). `npm start` must work. An
  extracted but unpatched `app/` starts, logs in, then stalls in the DB migration
  forever: it never opens the websocket, because without SQLite its start-up never finishes (the
  shared worker dies while loading). So `zalor-capture-run`
  refuses to start (exit 1) when
  `app/native/nativelibs/sqlite3/binding/napi-v6-linux-<arch>/node_sqlite3.node` or
  `app/native/nativelibs/db-cross-v4/prebuilt/linux/electron/<arch>/db-cross-v4-native.node`
  is missing.
- A throwaway Zalo account on a phone you control (this is the QR "primary" device).
  The capture includes your own messages and contact list. Do not use a real account.

### 1. Install the patch

```sh
node ~/Projects/zalor/tools/capture/patch-zalor-capture.js ~/Projects/zalo-for-linux/app
node ~/Projects/zalor/tools/capture/patch-zalor-capture.js --status ~/Projects/zalo-for-linux/app
```

Run it after `npm run apply-patches`, and again after every re-extract or re-patch,
**and after every change to `hooks/` or `lib/`** (the sink embeds `lib/redact.js`). It
is idempotent. Remove it with `--revert`, or with a fresh `npm run extract`.

`--status` prints `installed`, `absent` or `outdated` (installed from older sources than
this checkout) per file and exits 1 unless everything is installed and current.
`zalor-capture-run` runs it and refuses to start otherwise, so a capture never runs with
an old redaction policy.

To build an AppImage with the capture inside (not recommended), copy
`patch-zalor-capture.js` into `zalo-for-linux/scripts/patches/`, set
`ZALOR_CAPTURE_SRC=~/Projects/zalor/tools/capture` so it finds the hook sources, and
run it after the other patches. Never distribute such a build.

### 2. Start a capture

```sh
~/Projects/zalor/tools/capture/zalor-capture-run                # redact mode (default)
~/Projects/zalor/tools/capture/zalor-capture-run --raw          # full secrets, local test vectors only
~/Projects/zalor/tools/capture/zalor-capture-run --session qr-login-1
```

The launcher sets `ZALOR_CAPTURE=1`, `ZALOR_CAPTURE_SESSION`, and `ZALOR_CAPTURE_RAW=1`
with `--raw`, then runs `npm start` in zalo-for-linux. It also sets `XDG_CONFIG_HOME`
to `~/.local/share/zalor-capture-profile`. Zalo keeps its data under
`$XDG_CONFIG_HOME/ZaloData`, so the throwaway account gets its own profile and your
normal `~/.config/ZaloData` is not touched. With `--real-profile` the normal profile is
used instead; quit the running client from the tray first, because a second launch
only focuses the running instance.

Other ways to enable capture (they apply to every launch, so remove them afterwards):

- `ZALOR_CAPTURE=1 npm start` (or `ZALOR_CAPTURE=raw`), from the zalo-for-linux dir;
- `touch ~/.local/share/zalor-capture/enable`, or write `raw` into that file. Without
  `ZALOR_CAPTURE_SESSION` the session is named `auto-<date>-p<zygote pid>`.

Optional: put literals that must never appear in the output (your real name, your own
phone number) in `~/.local/share/zalor-capture/scrub.txt`, one per line. The sink
replaces them wherever they appear.

### 3. Scenarios

Start each scenario with a new `--session` name, so each capture holds one flow.

**QR login** (fresh profile, so the client starts at the login screen):
1. `zalor-capture-run --session qr-login`.
2. Wait for the QR code. Expect `getServerInfo`, then `reqqr` (`api.encrypt_param`
   `api_name=reqqr`), then `worker.call generateIdentityKeyPairAndLinkingSecret` and
   `generateLinkingQR` if the server asks for the trusted-device QR format.
3. Scan it with the throwaway account's phone and confirm on the phone. Expect
   `login.step wait_scan`, `createCompanionLinkingProof`, `wait_confirm`, then
   `getLoginInfo` in the main page, `ws.open`, and the AUTHEN frame (`cmd` 1).
4. Leave the client idle for about 3 minutes: pings (`cmd` 2) and `/keepalive`.
5. Quit from the tray.

**Send and receive a 1:1 message**: open a chat with a second throwaway account and
send a short text. Expect `session.encode_aes` (with `toid` and `message`), then
`POST /api/message/sms`. From the other account, send a text back. Expect `ws.recv`
`cmd` 501, with `decoded.decoded_text` holding the message.

**Group message**: in a throwaway group, send a message (`/api/group/sendmsg`) and
receive one (`ws.recv cmd 521`).

**Reaction**: react to a message (`/api/message/reaction` or `/api/group/reaction`),
and have the other account react to yours (`cmd` 612 / 610).

**Also worth a session each**: typing indicator, seen/delivered, recall a message
(`/api/message/undo`), send a sticker, send a photo (upload + `photo_original/send`),
edit your profile status, log out (`/api/login/logOut`), and restart the client
while still logged in (the `getLoginInfo` path without QR).

Write down what you did and when, for example in `notes.txt` next to the session.
The timestamps make the events easy to find.

**Next capture (closes the gaps of the first real captures).** One session of **at
least 5 minutes** once logged in, on two throwaway accounts (A in the client, B on a
phone), at least 30 s per step, with times in `notes.txt`:

1. 1-1: A sends a text to B (`/api/message/sms`); B replies (`ws.recv` cmd 501).
2. React to a message in the 1-1 chat and in a group; have B react to one of A's
   (cmd 612 / 610).
3. Recall one 1-1 and one group message (`/api/message/undo`, group undo).
4. Send a sticker (1-1 and group).
5. Upload and send an image, a large image (> 1 MB, chunking) and a file.
6. Open a group and scroll back twice (history paging).
7. Mark a chat read (seen / delivered receipts).
8. **"Sync messages from phone"** (Sync V2): start it in Settings, confirm on the
   phone, wait until it finishes. Expect `ws.send` cmd 590, `ws.recv` cmd 601
   `transfer_sync2` statuses and `upload_batch` items, one `msgUrl` download per batch
   (`http.response.body_bin`), `di.call` `sync2-proto` and `sync2-encoder`, then
   `ws.send` cmd 591. Use `--raw` for this one if you want the batch files themselves
   (they are written to `bodies/`); `docs/re/sync-v2-flow.md` §6 has the full list.
9. Leave the client idle for a minute, then quit from the tray.

### 4. Where the output goes

```
~/.local/share/zalor-capture/            0700
  <session>/                             0700
    meta.json                            mode (redact|raw), schema
    salt                                 HMAC salt for this session. NEVER share
    <page>-<pid>.jsonl                   one file per page and renderer process, 0600:
                                         login-, index- (ctx "render"), shared-worker-,
                                         child-, compact-app-. Trust-worker events land
                                         in the file of the page that started the worker
    bodies/<page>-<pid>-<wseq>.bin       raw mode only (0700 dir, 0600 files): binary
                                         response bodies, referenced from the JSONL
~/.local/share/zalor-capture-profile/    the throwaway account's Zalo profile (cookies!)
```

### 5. Redaction

In the default **redact** mode the preload replaces values before they reach the disk.
Each value becomes `<redacted:CATEGORY[:len=N]:HMAC12>`, where HMAC12 is
HMAC-SHA256 with the session's random salt. Equal values get equal placeholders within
one session, so request/response linking and "same uid here and there" still work.
Placeholders cannot be matched across sessions.

- secret: `zpw_enk`, `zpw_sek`, `zpw_kt`, `token`, `dkey`, `key`, `enk`, `zcid`,
  `zcid_ext`, `signkey`, `imei`, `viewerkey`/`viewer_key`, private keys, signatures, QR
  tokens, cookies, headers other than `Content-Type`, and any other key whose name ends
  in `key` or `token` (`*_key`, `*Key`, `*_token`);
- ip: `public_ip` (and `*_ip`), plus any value that is an IPv4 or IPv6 address, and IPv4
  addresses inside free text;
- phone, id (`uid`, `toid`, `grid`, `userId`, ..., `computer_name`, e-mail), name
  (`display_name`, `zaloName`, `deviceName`, ...), text (`message`, `content`, `msg`,
  `title`, ...);
- **ids used as object keys** (`profiles`, `changed_profiles`, `gridInfoMap`,
  `gridVerMap`, the globalId map of `/api/gid/decrypt` `data.data`, getminiprofiles):
  keys of 9+ digits (optionally `_<version>` or a `g` prefix), uppercase alphanumeric
  globalIds of 16+ characters and long hex get the **same placeholder as the equal
  value**, so "this key is that uid" still links. Uid-sized numbers (15-20 digits) that
  are values of such a map are ids too;
- id lists and fields: `memVerList[]`, `adminIds[]`, `friend_pversion_map[]`,
  `friend_ids`, `globalUids`, `gid`, `labelData[].conversations[]`, `globalMsgId`,
  `send2me_id`, `chatUid` (also inside HTTP `body_text`), and `id` of the elements of
  `chatEntries`, `data_list`, `items`, `members` and of id-keyed map entries.
  `<uid>_<version>` strings keep the version: `<redacted:id:…>_3`;
- personal fields: `status` (profile status text: always inside a profile-like object,
  elsewhere unless it is a number or a short lower-case enum such as `pending`),
  birthdays `sdob`, `dob` (category `dob`), `deviceName`;
- media: `avatar`, any key containing `avatar`, `thumb`, `cover`, ... and every URL
  inside a `profile` object keep only scheme and host; the whole path (and the query)
  becomes one placeholder;
- time: timestamps under a `profile` object (`profile.time`, `*_time`, `*date*`, `dob`,
  ...);
- the home directory (the OS user name) becomes `~` everywhere, for example
  `file://~/Projects/zalo-for-linux/app/pc-dist/login.html` in `capture.start.href` and
  `wasm.instantiate.url`;
- in other URLs, long path segments that contain a digit (or are 32+ hex digits),
  with or without a file extension, are hashed;
- every ciphertext and every unknown base64 or hex blob of 24+ characters, plus any
  string that looks like a phone number or an e-mail address. Exception: method names
  in `hook.installed.methods` are kept;
- every byte array (`{$b64}`) becomes `{len, head (2 bytes; 4 for websocket frames), hmac}`,
  **without `head`** for key material and wasm buffers (`webcrypto.import_key`,
  `wasm.*`, `di.call`, `worker.*`, and any bytes under a secret key);
- binary response bodies (`body_bin`) become `{len, hmac}` (size and hash only; with
  the response's `duration_ms` / `body_ms` that is the timing);
- `webcrypto.*` `iv_hex` / `aad_hex` are hashed like `ws.recv.decoded.iv_hex`, with the
  same placeholder, so a frame and its decrypt call still match;
- avatar hosts (`*-ava-*`, `avatar`): **every path segment** of the URL, not just the
  file name, becomes one media placeholder, in request URLs as in avatar fields (same
  placeholder for the same URL);
- `data:` URIs (the QR login image) keep the `data:…,` prefix; the payload is a blob
  placeholder. `code` strings of 24+ characters (the QR session code) and `viewer_key`
  are secrets. (These used to be web-only rules in `web/lib/writer.js`.);
- kept on purpose: the protocol enums `act` / `act_type` of cmd 601/603 controls, even
  below a text key, and `mime`;
- query/form values other than `zpw_ver`, `zpw_type`, `type`, `client_version`,
  `enc_ver`, `lang`, `t`, `ts`, ... (`zcid_ext` is no longer on that list);
- JSON inside strings (payloads, plaintexts) is parsed, redacted key by key, and
  re-serialized. 64-bit integers become strings.

A value that was redacted once is remembered for the rest of the process and scrubbed
from any later string. The policy is in `lib/redact.js`.

**Binary bodies.** In **raw** mode a binary `fetch`/XHR response body is written whole
(up to 64 MB) to `bodies/<page>-<pid>-<wseq>.bin` (0600, in a 0700 dir), and the event
keeps `body_bin: {file, len, stored, sha256[, truncated]}`. In **redact** mode nothing is
written: `body_bin` is `{$redacted: "bytes", len, hmac}`. `to_fixtures scan` does not read
`.bin` files; never share them.

To check a policy change against an existing capture, re-redact it into a scratch
directory and scan that (the session's own salt is loaded, never printed or copied):

```sh
node ~/Projects/zalor/tools/capture/re-redact.js ~/.local/share/zalor-capture/<session> /tmp/<scratch>/<session>
python3 ~/Projects/zalor/tools/capture/to_fixtures scan /tmp/<scratch>/<session>
rm -rf /tmp/<scratch>
```

**Raw** mode (`--raw`) writes everything unchanged: session keys, cookies, the
websocket key, message text, wasm key material. Only raw captures give working
known-answer vectors (key + plaintext + ciphertext). Keep raw captures on this
machine. When done, log the throwaway session out in the client or on the phone, so
`zpw_sek` and `zpw_enk` stop working, and delete the session directory.

### 6. Review before sharing anything

Share fixtures, not captures. Never share `salt`, the profile directory, or a raw
session. With the salt, short values such as phone numbers can be brute-forced back
from their placeholders.

```sh
S=~/.local/share/zalor-capture/<session>
# automated scan: unredacted secret keys, phone-like strings, long base64/hex, your literals
python3 ~/Projects/zalor/tools/capture/to_fixtures scan "$S" \
    --needle '<your phone>' --needle '<your uid>' --needle '<your display name>'
# the same on the generated fixtures
python3 ~/Projects/zalor/tools/capture/to_fixtures scan ~/Projects/zalor/crates/*/tests/fixtures/captured/<name>
# eyeball every distinct key and the non-placeholder strings
jq -r 'paths(scalars) | map(tostring) | join(".")' "$S"/*.jsonl | sed 's/\.[0-9]\+/[]/g' | sort -u | less
jq -r '.. | strings | select(test("^<redacted:") | not)' "$S"/*.jsonl | sort | uniq -c | sort -rn | less
```

`scan` exits 1 when it finds something. Besides needles, phone-like strings and long
blobs, it flags non-placeholder values under secret keys (including `viewer_key`,
`zcid_ext`, `public_ip` and any `*key` / `*token` name), IPv4/IPv6 addresses, avatar
and profile image URLs whose path is not a placeholder, and home directory paths
(`/home/<user>`, `/Users/<user>`). It also walks **object keys**: id-shaped keys
(uids, group ids, globalIds), long digit runs under id-bearing keys (`uid`, `*Uid`,
`gid`, `memVerList`, `friend_pversion_map`, `id` inside `profiles` / `chatEntries` /
`data_list` / `items`, values of id-keyed maps), birthdays (`sdob`, `dob`), profile
`status` text and `deviceName`. Known false positives are kept quiet: digit runs inside
hex (`$redacted` `hmac`/`head`, GCM IV/AAD) are not phone numbers, URLs are checked for
blobs segment by segment (public CDN and help-page paths), and JSON inside a string is
judged value by value. Look at each finding: a `msgId` or a `cliMsgId` is fine. An unknown field with a name, an avatar URL query, or a
non-placeholder value under a secret key is not. Fix the policy in `lib/redact.js`
(add the key to `KEY_RULES`), re-apply the patch, and capture again. Do not hand-edit
captures.

### 7. Convert to test vectors

```sh
python3 ~/Projects/zalor/tools/capture/to_fixtures convert ~/.local/share/zalor-capture/<session> --dry-run
python3 ~/Projects/zalor/tools/capture/to_fixtures convert ~/.local/share/zalor-capture/<session>
# raw sessions additionally need --allow-secrets; the files are then written 0600
```

The converter writes `crates/zalo-proto/tests/fixtures/captured/<name>/` and
`crates/zalo-client/tests/fixtures/captured/<name>/`. **Captured fixtures stay out of
git until they have been reviewed**: run `scan` on them, read the keys and strings as in
§6, and only then `git add` them, in a commit of their own. Raw fixtures
(`--allow-secrets`) never go into git. It refuses to overwrite a
non-empty directory unless you pass `--force`. Use `--repo`, `--proto-crate` and
`--client-crate` to send the files elsewhere.

| File | Mode | Records |
|---|---|---|
| `ws_headers.jsonl` | both | `dir, sock, frame, header_hex, version, cmd, sub_cmd, encrypt, decode_ok, decode_stage, codec` |
| `ws_frames.jsonl` | raw | the above plus `raw_hex, payload_text, cipher_key_b64, iv_hex, aad_hex, decoded_text`, for `zalo_proto::ws::{Frame, CipherKey, decode_data}` |
| `session_cipher.jsonl` | raw | `op, key_b64 (zpw_enk), plaintext, ciphertext_b64`, for `SessionCipher` |
| `param_cipher.jsonl` | raw | `api_name, plain, plaintext_json, encrypt_key, zcid, zcid_ext, enc_ver, encrypted_params, type, client_version, signkey`, for `ParamCipher`, `derive_encrypt_key`, `signkey`. `plaintext_json` is re-serialized (JSON.stringify order), so compare after decrypting as JSON if bytes differ |
| `param_cipher_responses.jsonl` | raw | `encrypt_key, ciphertext, plain` (compare as parsed JSON) |
| `wasm_calls.jsonl` | both (bytes as hex only in raw) | `module, export, argv, in[{arg,len,bytes}], ret, retptr{words,bytes}` |
| `wasm_api_calls.jsonl` | both | `via (di/trust-worker), service, fn, args, result, error` |
| `http_exchanges.jsonl` (client) | both | `method, host, path, query_keys, form_keys, cmd_id, cipher (session/param), api_name, request_plain, status, error_code, response_plain` |
| `login_flow.json` (client) | both | ordered `{t_ms, ctx, source, step, path, status, error_code}` |
| `manifest.json` | both | source session, mode, `contains_secrets`, counts |

Bytes are `{"hex": ...}` in raw fixtures and `{"$redacted":"bytes",...}` otherwise.

## Uninstall

```sh
node ~/Projects/zalor/tools/capture/patch-zalor-capture.js --revert ~/Projects/zalo-for-linux/app
rm -rf ~/.local/share/zalor-capture-profile          # the throwaway account's session
rm -f ~/.local/share/zalor-capture/enable
```

## Development

```sh
node --test tools/capture/test/*.test.js                                    # redaction, sink, patch, hooks
python3 -m unittest discover -s tools/capture/to_fixtures -p 'test_*.py'    # converter, uses node for the redact round trip
for f in tools/capture/hooks/*.js tools/capture/lib/*.js tools/capture/*.js; do node --check "$f"; done
(cd tools/capture/web && node --test test/*.test.js)                         # web capture, see web/README.md
```

The tests use synthetic data only. `test/patch.test.js` also patches *copies* of the
real `app/` bundles in a temp dir, when they exist, and checks that they still parse.

| File | Role |
|---|---|
| `hooks/zalor-capture.js` | page and worker hooks (browser JS, no dependencies) |
| `lib/sink-preload.js` | preload sink: enable switch, session dir, salt, 0600 writer, `contextBridge` |
| `lib/redact.js` | redaction policy |
| `patch-zalor-capture.js` | install, revert and status (`outdated` detection) for zalo-for-linux `app/` |
| `zalor-capture-run` | launcher (native-module and patch checks, env, isolated profile, `npm start`) |
| `re-redact.js` | re-applies the current policy to an existing session, into a new directory |
| `to_fixtures/` | `convert` and `scan` (Python 3 stdlib) |
