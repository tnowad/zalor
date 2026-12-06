# zalor web capture

Records what Zalo Web (`https://chat.zalo.me/`, `zpw_type=30`, the same protocol as the
PC client) sends and receives, so `docs/re/` can be checked against real traffic and
turned into test vectors. The output uses the JSONL format of the desktop capture
(`../README.md`), so `../to_fixtures` reads it unchanged. Every record carries
`source: "web"` and the CDP target it came from.

> **This logs a throwaway Zalo account into Zalo Web.** Zalo allows one web/PC
> realtime session per account: logging in here **kicks any other Zalo Web or Zalo PC
> session** of that account, and vice versa. Use a throwaway account only. Its
> messages, contacts and session cookies end up in the capture and in the browser
> profile.

## How it works

`zalor-web-capture` starts a **headed** Chromium on its own profile
(`~/.local/share/zalor-capture-web-profile`, never your normal browser profile), talks
CDP to it over `--remote-debugging-pipe` (no TCP port that other local processes could
use), and opens `https://chat.zalo.me/`. You log in by hand.

- `Target.setAutoAttach({flatten, waitForDebuggerOnStart})` on the browser and,
  recursively, on every attached target, so the page, iframes, dedicated workers,
  shared workers and service workers are all covered.
- CDP `Network` on each target: every request and response with headers (including the
  `ExtraInfo` headers with `Cookie` and `Set-Cookie`), request bodies, response bodies
  (`getResponseBody`), cookies sent and set; websocket open, handshake, frames
  (binary payloads arrive base64) with timestamps, close.
- Response bodies are fetched by default for every XHR/fetch response except images,
  fonts, audio, video and wasm, whatever the mime type: Zalo's API answers with
  `text/javascript` (in `web-1` only 44 of 567 responses had a body because that mime
  was skipped) and the Sync V2 downloads with `application/octet-stream`. Documents get
  their body too; scripts, styles and images only with `--all-bodies`. A base64 body
  that is JSON stays `body_text` (with `body_base64: true`); any other base64 body is
  `body_bin` (see "Binary bodies").
- The launcher decodes websocket frames itself (`lib/decoder.js`: 4-byte header, then
  `encrypt` 0-3 with the AUTHEN key, AES-GCM, inflate) and records `decoded.ok`,
  `stage` and `decoded_text` in `ws.recv`, like the desktop tool.
- `hooks/zalor-web-hooks.js` is injected before any page script
  (`Page.addScriptToEvaluateOnNewDocument`) and into workers before their first script
  (an instrumentation breakpoint holds the worker while `Runtime.evaluate` installs the
  hooks). It records plaintext at the crypto boundary: `SubtleCrypto`
  decrypt/encrypt/importKey (the websocket AES-GCM, with the inflated output), the API
  class (`encryptParam`, `decryptResp`, `_request`), the session cipher
  (`encodeAES`/`decodeAES`), the DI container, wasm instantiation and `zproto*` exports,
  and workerpool RPC. Webpack modules are found by the shape of their exports, as in the
  desktop hook. Hook events reach the launcher through a CDP binding.
- The launcher links both sides like the desktop hooks did: `http.request.plain_seq` and
  `encrypt_param_seq` point at the `session.encode_aes` / `api.encrypt_param` record,
  and `session.decode_aes.response_id` points at the `http.response` (the `id` of the
  response whose JSON body `data` is the decoded ciphertext, also when one side is
  URL-encoded). This needs the API response bodies, which are now fetched by default.
- The Sync V2 zstd/protobuf encoder (`zi`, found by shape: `decompress` +
  `deserializeMessage` + `deserializeConversation`) is hooked like the desktop one:
  `di.call` with `service: "sync2-encoder"`.
- Redaction is `../lib/redact.js` (imported, not copied), with the same per-session
  HMAC salt. Default is **redacted**; `--raw` writes everything. All rules are in that
  file, including the ones first found here (`data:` URIs, `viewer_key`, the QR session
  `code`); `lib/writer.js` has no rules of its own any more.

### Differences from the desktop hooks (`../hooks/zalor-capture.js`)

`hooks/zalor-web-hooks.js` is a modified copy. It has no XHR, fetch or WebSocket
wrappers (CDP records the wire, for workers too); it writes to a CDP binding instead of
the Electron preload sink; it finds webpack globals by scanning for any
`webpackJsonp*`/`webpackChunk*` array (webpack 4 and 5 probes) instead of pre-creating
`window.webpackJsonp`; SubtleCrypto events add `decoded_text` and `inflated`;
`wasm.instantiate` is reported for every module; worker RPC is recorded for every
dedicated worker (no `#zalor-capture` marker). Details are in the file header.

### Record kinds

All the desktop kinds that apply (`http.request`, `http.response`, `api.request`,
`api.encrypt_param`, `api.decrypt_resp`, `session.encode_aes`, `session.decode_aes`,
`ws.open`, `ws.send`, `ws.recv`, `ws.close`, `webcrypto.*`, `wasm.instantiate`,
`wasm.call`, `di.call`, `worker.call`, `worker.result`, `login.step`, `hook.installed`,
`capture.start`, `capture.error`), plus web-only ones: `ws.handshake_request`,
`ws.handshake_response`, `ws.error`, `http.request_extra` (late `ExtraInfo` headers),
`cookies.snapshot` (after each page load and at exit), `page.navigate`,
`target.attach`/`target.detach`, `hook.status` (what webpack discovery found, 20 s after
start), `capture.note`, `capture.end`. Each record has `via`: `cdp`, `hook` or
`launcher`. `login.step` has `step_source` (`http` or `key_sync`) because `source` is
always `web`.

## Setup

```sh
cd ~/Projects/zalor/tools/capture/web
npm ci
npx playwright install chromium     # or pass --browser /usr/bin/google-chrome-stable
```

Node 20 or newer. The Playwright package is only used to locate its Chromium build; the
launcher speaks CDP itself.

## Run

```sh
~/Projects/zalor/tools/capture/web/zalor-web-capture --session web-qr-login          # redacted
~/Projects/zalor/tools/capture/web/zalor-web-capture --session web-kat-1 --raw       # secrets included
```

A browser window opens on `chat.zalo.me`, which redirects to the QR login on
`id.zalo.me`. The terminal prints one line per event (kind, then path, ws cmd or hook
name; never query strings or bodies). **Ctrl-C** or **closing the browser window** ends
the capture: pending response bodies are fetched, a final cookie snapshot is taken,
files are flushed, and a summary with per-kind counts, websocket decode results,
installed hooks and attached targets is printed. Ctrl-C twice forces exit.

Other options (`--help`): `--url`, `--profile`, `--browser`, `--out`, `--all-bodies`
(also store scripts, styles, images and fonts), `--exit-after SEC`, `--verbose` (print
static resources too), `--quiet`, `--headless` (tests only).

Put literals that must never appear in the output (your real name, phone number) in
`~/.local/share/zalor-capture/scrub.txt`, one per line, as for the desktop capture.

## Scenarios

Use a new `--session` per scenario if you want one flow per capture, or one session for
the whole list. Write down what you did and when (`notes.txt` next to the session).

**Next capture.** The first real run (`web-1`) lasted about 65 s logged in and missed most
of the list (`docs/re/web-api-catalog.md` §0, §10). Stay logged in for **at least 5
minutes**, at least 30 s per step, with times in `notes.txt`: 1-1 send and receive, react
(1-1 and group, both directions), recall, sticker, image and file upload (one image
> 1 MB), group scroll-back (twice), mark read, and **"sync messages from phone"** (Sync
V2: cmd 590/601/591 and one `transfersync` download per batch, as `body_bin`; use `--raw`
to keep the batch files). The numbered list below is the order to do them in.

1. **QR login.** Start the capture. Expect `jr/userinfo`, `getServerInfo`,
   `getLoginInfo` (`api.encrypt_param getlogininfo`) failing, the redirect to
   `id.zalo.me/account`, then `logininfo`, `authen/qr/generate` and a long-polling
   `authen/qr/waiting-scan` (all `login.step`). Scan the QR with the throwaway
   account's phone and confirm. Expect `waiting-confirm`, `checksession` with
   `Set-Cookie`, the return to `chat.zalo.me`, `getLoginInfo` succeeding, `ws.open`, and
   the AUTHEN frame (`ws.recv` cmd 1 with `decoded.has_key`).
2. **Wait about a minute after the chat list loads**: sync requests, pings (cmd 2),
   `/keepalive`, websocket pushes.
3. **1:1 messages.** Send a text to a second throwaway account (`session.encode_aes`, then
   `POST .../api/message/sms`), and have it send one back (`ws.recv` cmd 501 with
   `decoded.decoded_text`, and a `webcrypto.decrypt` with the same `iv_hex`).
4. **Group.** Send and receive a message in a throwaway group (`/api/group/sendmsg`,
   `ws.recv` cmd 521).
5. **Reaction.** React to a message and have the other account react to yours.
6. **Recall** one of your messages (`/api/message/undo`).
7. **Sticker** and **image** (upload, then the photo send call), a large image, and a
   **file**.
8. **Group scroll-back**: open a group and scroll up twice. **Mark read** a chat.
9. **Sync messages from phone** (Sync V2): start it, confirm on the phone, wait until it
   ends (`docs/re/sync-v2-flow.md` §6).
10. **Logout** from the menu (`/api/login/logOut`), then close the window.

After the run, log the throwaway account out on the phone too if you used `--raw`, so the
recorded `zpw_sek`/`zpw_enk` stop working.

## Check the output

```sh
S=~/.local/share/zalor-capture/<session>
jq -r .kind "$S"/*.jsonl | sort | uniq -c | sort -rn
jq -r 'select(.kind=="hook.installed") | "\(.ctx) \(.fn)"' "$S"/*.jsonl | sort | uniq -c
jq -c 'select(.kind=="ws.recv") | {cmd:.header.cmd, enc:.decoded.encrypt, ok:.decoded.ok, stage:.decoded.stage, codec:.decoded.codec}' "$S"/*.jsonl | sort | uniq -c
jq -c 'select(.kind=="login.step") | [.t, .step_source, .step]' "$S"/*.jsonl
```

Expect, after login: `ws.recv` records with `decoded.ok: true` and `stage` `decoded` (or
`inline`/`no-data` for unencrypted frames), never `key`, `decrypt` or `envelope`;
`hook.installed` with `api-class`, `session-cipher` and `di-container` on
`page:chat.zalo.me`; `http.request` records with `plain_seq` on session-encrypted calls.
A `ws.recv` with `stage: "decrypt"` or `"inflate"` means the documented scheme does not
match; the `webcrypto.decrypt` with the same `iv_hex` shows what the client did instead.

Files: `~/.local/share/zalor-capture/<session>/` (0700) holds `meta.json` (`source: "web"`),
`salt` (redact mode; never share it) and one 0600 file per target: `page-<id>.jsonl`,
`worker-<id>.jsonl`, `service_worker-<id>.jsonl`, `iframe-<id>.jsonl`,
`browser-<pid>.jsonl` (start, end, final cookie snapshot). Raw sessions also have
`bodies/<file>-<seq>.bin` (0700 dir, 0600 files).

### Binary bodies

A binary response body (for example a Sync V2 batch file from
`transfersync.zaloapp.com/api/<token>/download`, in the sync worker's file) is fetched
whole, up to 64 MB. **Raw** mode writes it to `bodies/<file>-<seq>.bin` and the record
keeps `body_bin: {file, len, stored, sha256[, truncated]}`. **Redact** mode writes no file;
the record keeps `len`, `duration_ms` and `body_bin: {$redacted: "bytes", len, hmac}`.
With `--all-bodies`, images and fonts are stored the same way.

## Leak scan and conversion

As for the desktop capture (`../README.md` §6-7):

```sh
python3 ~/Projects/zalor/tools/capture/to_fixtures scan "$S" \
    --needle '<your phone>' --needle '<your uid>' --needle '<your display name>'
python3 ~/Projects/zalor/tools/capture/to_fixtures convert "$S" --dry-run
python3 ~/Projects/zalor/tools/capture/to_fixtures convert "$S"     # raw sessions: --allow-secrets
```

Look at every `scan` finding and fix real gaps in `../lib/redact.js`. The rules added
after the `web-1` leak audit (ids as object keys, id lists, `chatUid`, profile `status`,
`sdob`/`dob`, `deviceName`, `webcrypto` IV/AAD, key material without `head`, avatar
paths, `act`/`act_type` kept) are listed in `../README.md` §5; `scan` checks for them
(§6). Re-redacting `web-1` with the current policy (`../re-redact.js` into a scratch
directory) gives 0 scan findings.

**Captured fixtures stay out of git until they have been reviewed** (scan, then read the
keys and strings as in `../README.md` §6). Raw captures and `bodies/` never go into git.

## Clean up

```sh
rm -rf ~/.local/share/zalor-capture-web-profile     # the throwaway account's cookies
rm -rf ~/.local/share/zalor-capture/<session>       # when done with a capture
```

## Limitations

- **Detectability.** The launcher enables `Runtime` (needed for the binding) and briefly
  `Debugger` in workers, and wraps `SubtleCrypto`, `WebAssembly` and `Worker`. It does
  not pass `--enable-automation`, so `navigator.webdriver` is false. A page that looks
  for DevTools can still tell.
- Workers that were already running when the launcher attached (only possible for
  targets that existed before the capture started) get the hooks late; a `capture.note`
  says so. Hooks are not injected into `chrome-extension://` targets.
- Webpack discovery cannot wrap module factories that ran in the same script that
  created the chunk array; those are found through the module cache (`req.c`) when the
  runtime exposes it. If `hook.status` reports `shapes: []` on `page:chat.zalo.me`, the
  bundle changed shape; the CDP side (HTTP, websocket, launcher decode) still works.
- Requests inside a worker are in that worker's file, while the plaintext hooks that
  produced them may sit in another file; `plain_seq` links only within one file (as on
  desktop).
- Response bodies are fetched after `loadingFinished`; Chrome may have evicted very large
  ones (`body_error`). Long polls still open at exit get `incomplete: true`.
- `session.decode_aes.response_id` is set only when the response body arrived before the
  decode record is written (the writer holds records for 1.5 s); the body fetch is one
  CDP round trip after `loadingFinished`, which comes before the page's `onload`.

## Development

```sh
cd ~/Projects/zalor/tools/capture/web && npm test
```

| File | Role |
|---|---|
| `launcher.js` | CLI, browser start, CDP target setup, hook injection, printing, summary |
| `zalor-web-capture` | wrapper (`umask 077`, `exec node launcher.js`) |
| `lib/cdp.js` | CDP client over `--remote-debugging-pipe` |
| `lib/cdp-map.js` | CDP Network/Page events to records |
| `lib/decoder.js` | websocket frame decoder |
| `lib/writer.js` | session dir, salt, per-target files, linking, redaction |
| `hooks/zalor-web-hooks.js` | page/worker hooks |
| `test/*.test.js` | decoder, CDP mapping, writer, hooks in a vm (webpack 4/5), and an end-to-end headless run against `test/site` served from a temp dir with a local Zalo-shaped websocket server (`test/helpers/server.js`) |

The end-to-end test needs a Chromium (it is skipped otherwise) and only talks to
127.0.0.1.
