# Prior art: unofficial Zalo clients

Survey date: 2026-12-06. All findings come from reading source only. No third-party code was
run and no Zalo server was contacted. Each repo was shallow-cloned at the commit listed below,
and `file:line` citations refer to that commit.

## 0. TL;DR for zalor stage 1

- **Zalo PC is the web client running inside Electron.** It uses the same `zpw_type=30`, the same
  ParamCipher v2 / `signkey` scheme, the same `zpw_enk` session AES, the same `zpw_service_map_v3`
  hosts and the same `zpw_ws` binary websocket as `chat.zalo.me`. Evidence:
  `ctdozlite/re-notes/01_login.md` §2.1, §4 and `ctdozlite/src/socket.rs:1-17`, all decoded from
  Zalo PC 26.10.11 `pc-dist/compact-app-pc-*.js`. "The web protocol" and "the desktop protocol"
  are therefore one protocol for login, chats, realtime and send.
- **The wasm modules are side features, not the transport.**
  - `libzproto_wasm` is used only for **Sync V2**, which transfers message history from the
    phone (`zca-js/src/sync/zproto.ts:6-11`, `zca-js/src/sync/session.ts`).
  - `trusted_device_protocol` is used only for the **trusted-device QR / companion linking**
    flow. Servers currently disable it (`qr_format_trust_device = 0`). Sources:
    `alolite/docs/adr/0001-trusted-device-protocol.md`, `ctdozlite/re-notes/01_login.md` §5.2.
    It may also gate some E2EE 1-1 chats (`error_code 10002`, per the alolite ADR).
- **Recommendation:** build stage-1 steps 4.x (`login`, `chats`, `tail`, `send`) on the
  zca-js-style protocol first. Every step is a documented AES/MD5 recipe plus JSON. Move the
  wasm mapping (step 2) to a later "history sync / trusted device" step. The one thing the
  web protocol cannot give you is **full 1-1 history**: the server only keeps a short offline
  queue, so full history needs Sync V2 from the phone, and that path needs libzproto. See §4.3.
- **Code that can be ported into BSD-3-Clause:** zca-js (MIT), zcago (MIT), Zalo.Net
  (Apache-2.0), ctdozlite and its forks zeplao / zalolite / zalo-swift (MIT OR Apache-2.0),
  ZaloRust (MIT), zalox (MIT OR Apache-2.0), zlapi (MIT, archived). Keep their copyright
  notices.
- **Do not port from:** ZepLaoSharp (AGPL-3.0), Za-go (no license), hz (no LICENSE file),
  alolite (source-available; its license explicitly forbids porting protocol and crypto code).
- **Ban risk is real but mostly tied to volume.** Reported cases involve mass messaging,
  phone-number lookups and many accounts behind proxies (§6.3). Use a throwaway account, as
  the roadmap already says.

## 1. Projects surveyed

| Project | Lang | License | Commit (date) | Status | Notes |
|---|---|---|---|---|---|
| [RFS-ADRENO/zca-js](https://github.com/RFS-ADRENO/zca-js) | TS | MIT | `7d514b9c` (2026-11-27) | Very active. v2.4.0 released 2026-11-23, 769★ | Reference implementation. ~170 APIs, QR login, listener, Sync V2 via Zalo's own wasm. |
| [Its-VrxxDev/zlapi](https://github.com/Its-VrxxDev/zlapi) | Python | MIT | `ac2a1c9e` (2024-11-24) | **Archived** | Cookie login only, hardcoded `zpw_ver=645`, hardcoded hosts. Historical value only. |
| [amrakk/zcago](https://github.com/amrakk/zcago) | Go | MIT (© Amrakk, RFS-ADRENO) | `d4ff65b4` (2026-09-08) | Active | Port of zca-js. `DefaultAPIVersion=665`. |
| [tranhaonguyendev/Za-go](https://github.com/tranhaonguyendev/Za-go) | Go | **none** | `439832fb` (2026-05-03) | Semi-active | Learn only. |
| [ppn-systems/Zalo.Net](https://github.com/ppn-systems/Zalo.Net) | C# | Apache-2.0 | `269d8cfe` (2026-11-16) | Active | Has a ParamsEncryptor with unit tests (`tests/Zalo.Net.Cryptography.Tests/ParamsEncryptorTests.cs`). `ApiVersion=694`. |
| [ElectroHeavenVN/ZepLaoSharp](https://github.com/ElectroHeavenVN/ZepLaoSharp) | C# | **AGPL-3.0** | `7ad83a90` (2025-06-09) | Stale | README shows `apiType 24` for credentials taken from the PC app. Learn only. |
| [mquand/ZL-API-Debugger](https://github.com/mquand/ZL-API-Debugger) | Python | MIT | `2dd62b0e` (2026-06-11) | Tool | Gets the secret key via QR so encrypted web params can be decrypted (`zpw_ver 669`). Useful as a debugging idea. |
| [ctdoteam1110/ctdozlite](https://github.com/ctdoteam1110/ctdozlite) | **Rust** | MIT OR Apache-2.0 | `67fda61e` (2026-12-05) | Very active, 437★ | Native Rust client (egui/ratatui). RE notes are taken from the **Zalo PC Electron bundle**. Includes QR via `wpa.zaloapp.com/api/login/reqqr`, websocket, Sync V2 (runs `libzproto_wasm` in wasmtime), Android Sync V1 (RSA+AES+LZMA2) and calls. `ZPW_VER=697`. **Vendors Zalo JS bundles** in `web-bundle/`: do not copy those. |
| [tuancris/zeplao](https://github.com/tuancris/zeplao) | Rust | MIT | `cb727f8` (2026-12-05) | Active | Fork of ctdozlite (identical `param_cipher.rs`). |
| [lebad280324/zalolite](https://github.com/lebad280324/zalolite), [vuluonganh/zalo-swift](https://github.com/vuluonganh/zalo-swift) | Rust + Swift | MIT OR Apache-2.0 | `fa5cdf3`, `a8cf139` | Active | Derived from ctdozlite (`ZPW_VER=694`). Ship the same `re-notes/`. |
| [phamduchieu3112/hz](https://github.com/phamduchieu3112/hz) | Rust | README claims MIT/Apache, **no LICENSE file** | `ed71630` | Active | Derived from ctdozlite. Treat as learn-only until a license file is added. |
| [PhamTriHien/ZaloRust](https://github.com/PhamTriHien/ZaloRust) | Rust | MIT | `a49ffc8` (2026-12-04) | New, 0★ | Pure Rust, includes Signal E2EE (X3DH, Double Ratchet, Sender Keys) and zCloud. Large (~280k LOC, likely heavily generated). Verify before trusting it. |
| [kelvin9899-is/zalox](https://github.com/kelvin9899-is/zalox) | Rust | MIT OR Apache-2.0 | `fcf7a69` (2026-11-25) | v0.1 experimental | Small async SDK with QR, realtime and send. |
| [ngxccc/alolite](https://github.com/ngxccc/alolite) | Rust + Tauri | **Source-available, non-commercial, porting prohibited** | `e481b8e` (2026-12-06) | Active | Has a clean-room Rust trusted-device protocol (Curve25519/XEdDSA/protobuf/basE91). **Do not copy.** Use the ADR only for facts. |
| RAprogramm/zalo-rs, SanseLGUH/Zalossant | Rust | MIT / none | – | – | zalo-rs targets the *Official Account* OpenAPI, which is not relevant. Zalossant is a toy. |

zca-js is the protocol ground truth: it tracks the live web client closely, is MIT and is
small. ctdozlite is the most useful Rust reference, and it comes with RE notes that cite
the PC bundle.

## 2. Login

### 2.1 Persisted credentials (cookie login)

Fields of `Credentials` in `zca-js/src/zalo.ts:34-45`:

| Item | Source | Notes |
|---|---|---|
| `imei` | Zalo Web `localStorage.z_uuid` | The client generates it as `crypto.randomUUID() + "-" + md5(userAgent)` (`zca-js/src/utils.ts:734-736`). It must stay stable per device, and it is bound to the UA through the md5. |
| `cookie` | Cookie jar for `chat.zalo.me`, `id.zalo.me`, `*.zalo.me` | Key cookies are `zpw_sek` (session) and `zpsid`. See the comment at `zca-js/src/utils.ts:315-318`. ctdozlite also sends `_zlang=vi` (`docs/GIAO_THUC_ZALO.md` §5). |
| `userAgent` | Browser UA | Must match the UA used when the imei was created. ctdozlite uses a `ZaloPC/26.10.11 … Electron/29.0.0` UA (`src/session.rs:621`). |
| `language` | default `"vi"` | |
| `viewerKey` (optional) | `loginInfo.viewerkey` from a previous login | Sent with the pre-session `getServerInfo`. |

After login the client keeps (never on disk in zca-js, but a client can persist it):
`zpw_enk` (session AES key, called `secretKey`), `uid`, `zpw_ws` (array of websocket URLs),
`zpw_service_map_v3` (service host lists), `settings` (from getServerInfo, including socket
retry/ping config and sharefile limits) and `extra_ver`.

### 2.2 Cookie/IMEI/UA login sequence

From `zca-js/src/zalo.ts:95-162` (`loginCookie`):

1. **Detect the API version** (optional): `GET https://chat.zalo.me/`, read `__ZaBUNDLENAME__`,
   fetch the `zalo-chat-static.*` scripts (`default-embed-render.<hash>.js` first), then regex
   `apiVersion:(\d+)` and `apiType:"embed"===__ZaBUNDLENAME__?31:30`. Source:
   `zca-js/src/apiVersion.ts:60-130`. The fallback is `type=30, ver=695`
   (`zca-js/src/context.ts:205-206`).
2. **Pre-session getServerInfo**:
   `GET https://wpa.chat.zalo.me/api/login/getServerInfo?imei&type&client_version&computer_name=Web&sp_mtn=-1&bkt=-1[&viewerKey]&signkey=md5("zsecure"+"getserverinfo"+sorted values)`.
   This request is not encrypted and has no `zpw_ver`/`zpw_type`. Read
   `settings.features.dr_config.{supportMaintenance,bucketId}` from the response. Source:
   `zca-js/src/apis/login.ts:42-62`.
   - Note the typo `setttings` in the server response (3 t's). zca-js and ctdozlite both
     accept either spelling.
3. **getLoginInfo** (encrypted):
   `GET https://wpa.chat.zalo.me/api/login/getLoginInfo?zcid&zcid_ext&enc_ver=v2&params=<AES>&type&client_version&signkey&nretry=0&zpw_ver&zpw_type`.
   - The inner JSON is `{computer_name:"Web", imei, language, ts:Date.now()}`.
   - The response `data` is decrypted with the per-request encrypt key (§3.1).
   - The response contains `uid`, `zpw_enk`, `zpw_ws`, `zpw_service_map_v3`, `viewerkey`,
     `phone_number`, `send2me_id` and others.
   - Source: `zca-js/src/apis/login.ts:5-29,64-116`.
4. **Post-login getServerInfo** with `sp_mtn`/`bkt` from step 2 and `floatMenuPos="null"`.
   The response gives `settings` and `extra_ver`. Source: `zca-js/src/zalo.ts:141-155`.

zlapi shows the older, unencrypted variant:
`getLoginInfo?imei&type=30&client_version=645&computer_name=Web&ts` (`zlapi/_state.py:69`).
ctdozlite observed live that the server now answers plain params with
**`18060 Invalid encryption protocol`**. ParamCipher v2 is mandatory
(`ctdozlite/re-notes/01_login.md` §5).

### 2.3 QR login, web flavour (zca-js)

From `zca-js/src/apis/loginQR.ts`. Every POST is `application/x-www-form-urlencoded` and
carries `continue=https://chat.zalo.me/`, `v=<loginVersion>`, Referer `id.zalo.me/account?...`
and a fresh cookie jar.

1. `GET https://id.zalo.me/account?continue=https%3A%2F%2Fchat.zalo.me%2F`. Regex
   `stc-zlogin.zdn.vn/main-([\d.]+).js` to get `loginVersion` (`:77-103`).
2. `POST https://id.zalo.me/account/logininfo` (`:106-127`).
3. `POST https://id.zalo.me/account/authen/qr/generate` with `cliGenQR=0`. The response is
   `data:{code, token, image:"data:image/png;base64,..."}` (`:133-175`). The QR expires
   after about 100 s (zca-js timer at `:450`).
4. `POST https://id.zalo.me/account/authen/qr/waiting-scan` with `code`. This is a long poll:
   HTTP 502/504 or `error_code 8` means poll again.
   - `data.status == 4` means a **second scan is required**, and the response carries a new
     `code/token/image`.
   - `status == 5` means failure.
   - Otherwise the response is scanned info (`display_name`, `avatar`).
   - Source: `:181-238, 451-466`.
5. `POST https://id.zalo.me/account/authen/qr/waiting-confirm` with `code`. Also a long poll.
   `error_code -13` means declined, `-14` means expired, and `0` returns `data.url`
   (`:240-290, 486-508`).
6. `GET data.url`, or by default `https://id.zalo.me/account/checksession?continue=https%3A%2F%2Fchat.zalo.me%2Findex.html`.
   This follows redirects and collects `Set-Cookie` (`zpw_sek`, `zpsid`, …) (`:292-315`).
   The redirect handler in `zca-js/src/utils.ts:335-345` re-requests with Referer `id.zalo.me`.
7. `GET https://jr.chat.zalo.me/jr/userinfo`. Check `data.logged` (`:317-350`).
8. Generate `imei = uuid + "-" + md5(UA)`, then run the cookie login from §2.2
   (`zca-js/src/zalo.ts:164-204`).

### 2.4 QR login, PC flavour (ctdozlite, from Zalo PC 26.10.11)

From `ctdozlite/re-notes/01_login.md` §5.2 and `ctdozlite/src/qr.rs:92-305`:

1. `GET https://wpa.zaloapp.com/api/login/reqqr` with
   `{language, client_time, imei, computer_name, logged_uids, self_g, qr_form:0, type:30, client_version, signkey=md5("zsecure"+"reqqr"+sorted values)}`.
   Plain params are accepted for this call.
2. The response contains `token_id` (`zaloqr:v2_…`), `qr_timeout` (180), `qr_retry`,
   `base64_qr` (when `self_g=0`) or `qr_cnt` URL (when `self_g=1`), plus the poll URLs
   `chk_wait_scan` (`https://qr-id.zaloapp.com/polling/qr/waiting?src=pc&code=…`) and
   `chk_wait_cfirm` (`…/polling/qr/pc-status?src=pc&code=…`).
3. Long-poll `chk_wait_scan&lang=vi`. HTTP 408 means still waiting.
4. Poll `chk_wait_cfirm`. Before the scan it returns `18012`. Once confirmed it yields the
   session (`zpw_sek` is extracted in `media/qr.rs:354`), then the client calls `getLoginInfo`.
5. The trusted-device variant appends `enc_link_data`/`enc_link_hmac` proofs, which the
   trusted_device wasm computes. It is only used when
   `setttings.authen.trusted_device.qr_format_trust_device=1`. That flag was 0 on all hosts
   as of 2026-11.

The PC flavour also has password login (`/api/login/loginByPasswv2`, PasswordCipher, §3.4).
WS/API cmd ids seen in the bundle: reqqr=11133, getLoginInfo=11134, getServerInfo=11323,
loginByPasswv2=11176.

**For zalor:** either flavour works. The PC flavour has fewer cookie-domain hops and matches
the official desktop client's fingerprint better. If zalor presents itself as PC, use the PC
QR flow together with a ZaloPC UA and a `computer_name` set to the real hostname.

## 3. Request encryption and signing

### 3.1 ParamCipher v2 (pre-session: getLoginInfo, loginByPasswv2, …)

Source: `zca-js/src/utils.ts:74-183` (`ParamsEncryptor`). Same algorithm in
`ctdozlite/src/param_cipher.rs:13-160`, `zcago/internal/httpx/encryption.go:54-170` and
`Zalo.Net/src/Zalo.Net.Cryptography/ParamsEncryptor.cs`.

```
K0          = b"3FC4F0D2AB50057BCE0D90D9187A22B1"        # 32 ASCII bytes used directly → AES-256 key
AESenc(k,m) = AES-CBC(key=k, IV=16×0x00, PKCS7)
zcid        = HEX_UPPER( AESenc(K0, f"{type},{imei},{firstLaunchTime}") )   # firstLaunchTime = ms timestamp
zcid_ext    = random hex string, 6..12 chars                 # Math.random().toString(16); ctdozlite uses 10
n           = MD5_HEX(zcid_ext).upper()
even(s)/odd(s) = chars at even / odd indices
encryptKey  = even(n)[0:8] + even(zcid)[0:12] + reverse(odd(zcid))[0:12]     # 32 ASCII chars → AES-256 key
params      = BASE64( AESenc(encryptKey, JSON.stringify(payload)) )
query       = {zcid, zcid_ext, enc_ver:"v2", params, type, client_version}
signkey     = MD5_HEX("zsecure" + tag + concat(query[k] for k in sorted(keys(query))))
then append (NOT signed): nretry=0, ref, zpw_ver, zpw_type
```

- `tag` is the endpoint name in lowercase with dashes removed (`getlogininfo`, `getserverinfo`,
  `reqqr`, `loginbypasswv2`). Source: `zca-js/src/utils.ts:31-43`; signed field set confirmed
  in `ctdozlite/src/param_cipher.rs:133-160`.
- Response: `{error_code, error_message, data}`, where `data` is
  `urldecode → base64 → AES-CBC-decrypt(encryptKey as UTF-8, zero IV)`, then JSON. Source:
  `zca-js/src/utils.ts:185-215`.
- The `zcid` plaintext uses the **API type** (30), not the version.
- ctdozlite reports that its first live attempt failed with `18022 Invalid Signature` because
  a field added after encryption was included in the signature (`re-notes/01_login.md` §5).
  Fields appended after `encryptParam` must stay out of `signkey`.

### 3.2 Session encryption (every API after login)

Sources: `zca-js/src/utils.ts:243-274` (`encodeAES`/`decodeAES`), `zlapi/_util.py:106-140`
and `ctdozlite/src/crypto.rs:15-67`.

```
key    = BASE64_DECODE(zpw_enk)       # 16 bytes in practice → AES-128; ctdozlite accepts 16 or 32
params = BASE64( AES-CBC(key, IV=0, PKCS7, JSON.stringify(payload)) )
GET:  <svc>/<path>?params=<urlencoded>&zpw_ver=..&zpw_type=..[&nretry=0]
POST: body x-www-form-urlencoded  params=<b64>; zpw_ver/zpw_type in the query
resp: {error_code, error_message, data:"<b64>"}  → urldecode → AES-CBC-decrypt(key) → JSON {error_code, error_message, data}
```

- There are two error layers, outer and inner (`zca-js/src/utils.ts:627-678`).
- A few endpoints return plaintext, for example `keepalive` (`resolve(..., false)` in
  `zca-js/src/apis/keepAlive.ts`).
- Headers on every request: `Origin: https://chat.zalo.me`, `Referer: https://chat.zalo.me/`,
  `User-Agent`, `Cookie`, and `content-type: application/x-www-form-urlencoded`
  (`zca-js/src/utils.ts:276-290`).
- ctdozlite's `get_last_msgs` falls back to plain params when no session key is available
  (`src/chat.rs:6722-6729`). zalor should not copy that fallback; it makes the client easier
  to fingerprint.

### 3.3 Websocket payload decryption

See §4.2.

### 3.4 PasswordCipher (PC password login only)

From `ctdozlite/re-notes/01_login.md` §2.2 and `ctdozlite/src/login.rs:17-45`:

```
salt     = randomString(8)
src      = SHA256_HEX(f"9fc5vEW3-{phone}-{imei}-{salt}").upper()
enk      = even(src)[0:16] + reverse(odd(src))[0:16]     # 32 chars → AES-256
password = BASE64( AES-CBC(enk, IV=0, salt + reverse(pwd)) )
```

The same notes list other hardcoded keys from the PC bundle module `5NUA` (`ZPC_SECRET_VALUES`),
including Sync V2 test keys and the call transport key. These are Zalo's constants. Record them
as interoperability facts and do not copy any surrounding code.

## 4. Realtime websocket

### 4.1 Connection

Sources: `zca-js/src/apis/listen.ts:106-245` and `ctdozlite/src/socket.rs:1-17,360-372`.

- **URL:** `loginInfo.zpw_ws[i] + "?zpw_ver=..&zpw_type=..&t=<ms>"`. Hosts look like
  `wss://ws{1..8}-msg.chat.zalo.me`.
  - Rotate to the next URL when the close code is in `settings.features.socket.rotate_error_codes`.
  - Retry with the delays in `settings.features.socket.retries[code].times`.
  - zca-js does this at `listen.ts:170-195`.
- **Handshake headers:** `Origin: https://chat.zalo.me`, `User-Agent`, `Cookie` (the
  `chat.zalo.me` jar) and `permessage-deflate`.
- **Close codes:** 1000 manual, 1006 abnormal, 3000 duplicate connection, 3003 kick
  (`listen.ts:51-56`).
- **Server cmd 3000:** "another connection is opened". Only **one web/PC realtime session
  per account** is allowed. Opening zalor will kick an open `chat.zalo.me` tab, or be kicked
  by one (`listen.ts:494-499`).

### 4.2 Framing

Header layout from `zca-js/src/apis/listen.ts:514-531` and `647-653`:

```
byte 0     : version (u8) = 1
bytes 1..2 : cmd     (u16 little-endian)
byte 3     : subCmd  (u8)
bytes 4..  : UTF-8 JSON
```

- zca-js writes the header with `setInt32(1,cmd,LE)` and then overwrites byte 3 with
  `subCmd`. The effective layout is u16 LE `cmd` followed by u8 `subCmd`.
- Outgoing request JSON is `{...data, req_id:"req_N"}`, or `{data, reqId}` for the
  `sendRequest` style.
- The **first server frame** is `(1, cmd=1, sub=1)` with JSON `{key, encrypt, data}`. `key` is
  a base64 AES-GCM key (`cipherKey`), and ping starts after it arrives (`listen.ts:261-280`).
  The auth payload also lists `ctrl_qCmds`, the queues to pull (`ctdozlite/src/socket.rs:13-14`).
- **Ping:** `(1, cmd=2, sub=1, {eventId: Date.now()})` every
  `settings.features.socket.ping_interval` ms (zca-js). ctdozlite uses 15 s and also has
  `cmd 4 / sub 2` "keep active" (`socket.rs:41-45,149`). The HTTP `GET {chat}/keepalive?params=enc({imei})`
  also exists (`zca-js/src/apis/keepAlive.ts`). zlapi just reconnects every 50 min
  (`zlapi/_client.py:4107-4111`).
- **Event payloads:** each is JSON `{encrypt, data}`, decoded as follows
  (`zca-js/src/utils.ts:394-435`, `ctdozlite/src/socket.rs:225-310`).

  | `encrypt` | Decoding |
  |---|---|
  | 0 | `data` is plain JSON |
  | 1 | `base64(data)` → inflate |
  | 2 | `base64(urldecode(data))` = `iv[0:16] ‖ aad[16:32] ‖ ciphertext‖tag[32:]` → AES-GCM(key=b64dec(cipherKey), 16-byte IV, 128-bit tag, AAD) → inflate |
  | 3 | Same as 2 but **without** inflate |

  - For "inflate", zca-js uses `pako.inflate`, which auto-detects zlib. ctdozlite found the
    data is now **gzip** (`1f 8b`) and sniffs gzip first, then zlib.
  - The result is JSON with 64-bit ids (zca-js uses `json-bigint`). Rust should parse ids as
    strings or `i64`/`u64`.

### 4.3 cmd table

Combined from `zca-js/src/apis/listen.ts:284-499` and `ctdozlite/src/socket.rs:40-120`:

| cmd / sub | Direction | Meaning | Payload key |
|---|---|---|---|
| 1/1 | S→C | AUTHEN: cipher key | `key` |
| 2/1 | C→S | ping (keep connection) | `{eventId}` |
| 4/2 | C→S | keep active | |
| 501/0, 551/0 | S→C | new 1-1 message(s) | `data.msgs[]`. If `content.deleteMsg` is present it is an **undo/recall**. |
| 521/0 | S→C | new group message(s) | `data.groupMsgs[]`, with undo detected the same way |
| 502/0 | S→C | 1-1 delivered / seen receipts | `data.delivereds[]`, `data.seens[]` |
| 522/0 | S→C | group delivered / seen | `data.delivereds[]`, `data.groupSeens[]` |
| 504, 524 | S→C | more receipt variants (zlapi handles these with 502/522) | |
| 510/1, 511/1 | C→S then S→C | pull old / offline 1-1 or group messages | request `{first:true, lastId, preIds:[]}`, reply `msgs` / `groupMsgs` |
| 513–518, 533 (HAS_MSG), 534 (PUSH_MISS_MSG), 570 (GET_MSG) | | other message queues (ctdozlite constants) | |
| 590 / 591 / 592 | C→S | Sync V2: request, dispose session, wake up mobile | `zca-js/src/sync/session.ts` |
| 601/0 | S→C | control events | `data.controls[].content.act_type`: `file_done` (upload finished, gives the URL), `group` (group events), `fr` (friend events), `transfer_sync2` (Sync V2 progress) |
| 602/0 | S→C | actions | `act_type:"typing"`, `act` is `typing` or `gtyping` |
| 603 / 604 | | pull control / pull VoIP | |
| 610/1, 611/1 | C→S then S→C | old reactions, 1-1 or group | |
| 612 | S→C | new reactions | `data.reacts[]`, `data.reactGroups[]`. `content` is a JSON string. |
| 3000/0 | S→C | duplicate connection, close | |

**Group events** use the `act` strings at `zca-js/src/utils.ts:571-597`: `join_request`,
`join`, `leave`, `remove_member`, `block_member`, `update_setting`, `update_avatar`, `update`,
`new_link`, `add_admin`, `remove_admin`, `new_pin_topic`, `update_pin_topic`, `update_topic`,
`update_board`, `remove_board`, `reorder_pin_topic`, `unpin_topic`, `remove_topic`,
`accept_remind`, `reject_remind`, `remind_topic`.

**Friend events** use the `act` strings at `utils.ts:599-617`: `add`, `remove`, `block`,
`unblock`, `block_call`, `unblock_call`, `req_v2`, `reject`, `undo_req`, `seen_fr_req`,
`pin_unpin`, `pin_create`.

**HTTP long-poll fallback:** `lp_chat` / `getChatFromPolling` (cmd 99100). This is the
`fallback_LP` service in the service map. It carries only durable actions (no live VoIP
invites). Source: `ctdozlite/src/chat.rs:7494-7740`.

### 4.4 Sync V2: phone-to-desktop history (where the wasm comes in)

Source: `zca-js/src/sync/session.ts:120-277` and `zca-js/src/sync/zproto.ts`.

1. Load `libzproto_wasm_bg.<hash>.wasm` (found via `chat.zalo.me` → `sync-v2-worker.<hash>.js`,
   `zproto.ts:327-341`). Exports used:
   - `zprotoEd25519GenerateKeyPair`
   - `zprotoSync2DecryptMetadata(ct, identityKP, ephemeralPriv) → {sessionId, plaintext, senderIdentity, sessionRecord}`
   - `zprotoSync2DecryptMessage(ct, sessionRecord) → {sessionId, plaintext}`
2. Over the websocket, send cmd 590 `{syncId: 32 alnum, syncType:0, ek:b64(ephemeral pub), ik:b64(identity pub), toDevice:0, tempKey:"", deviceName, req:{type:"conversation"|"message", priority, queries:[{partition,from,to,limit}], batchSize:2000}, ver:1, ussidx}`.
3. The phone reports progress through 601 `transfer_sync2` events:
   - `transfer_status`, where `status` is 1..10: 3 = waiting for confirm on the phone,
     2 = idle (the client then sends cmd 592 wake-up), 6–10 are errors.
   - `upload_batch {idx, isLast, msgUrl, batchType 1=msg | 2=metadata}`.
4. Download each `msgUrl`. The file is a series of `[u32 LE len][chunk]` records. Decrypt
   metadata batches first, which yields the `sessionRecord`, then the message batches. After
   that, **zstd-decompress** each chunk and decode protobuf `proto.Sync2.{Conversation,Message}.SyncChunk`
   (`zca-js/src/sync/proto.ts`).
5. Send cmd 591 `{syncId, toDevice:0, reason:0|1|2(|3 outdated)}`. `reason` must be an
   integer, otherwise the phone hangs (`ctdozlite/src/socket.rs`, around the
   `SYNC_DISPOSE_*` constants).

This is the only path to **full 1-1 history**. Groups also have server-side history
(§5.2). ctdozlite also implements an Android "Sync V1" path (RSA-2048 + AES-256 + LZMA2;
README and `src/history_sync.rs`) and endpoints `/api/message/pull_mobile_msg` (cmd 12000)
and `/api/transfer-sync-v2/request-sync` (cmd 12888) (`history_sync.rs:1-9`). This is where
zalor's existing libzproto mapping plan pays off.

## 5. Core APIs

Hosts come from `loginInfo.zpw_service_map_v3.<svc>[0]`. The keys are listed at
`zca-js/src/context.ts:67-111` and include chat, group, file, reaction, conversation, profile,
group_cloud_message, label, sticker, fallback_LP, chat_e2e and others. Default hosts observed
by ctdozlite are listed in `docs/GIAO_THUC_ZALO.md` §2, e.g. `tt-chat3-wpa.api.zaloapp.com`,
`tt-group-wpa.zaloapp.com` and `tt-convers-wpa.api.zaloapp.com`. **Always use the service map
rather than hardcoded hosts.** zlapi hardcoded hosts and broke.

All bodies below are the plaintext JSON, which is then encrypted with §3.2 and sent as `params`.

### 5.1 Conversations

| Purpose | Endpoint | Payload | Source |
|---|---|---|---|
| Recent conversation previews | `GET {conversation}/api/preloadconvers/get-last-msgs` | `{threadIdLocalMsgId: JSON.stringify({"<uid>_0"\|"<grid>_1": "1", ...}) or "{}" for all, imei}` | `ctdozlite/src/chat.rs:6699-6739` |
| Pinned conversations | `GET {conversation}/api/pinconvers/list` | | `zca-js/src/apis/getPinConversations.ts` |
| Archived conversations | `{label}/api/archivedchat/list` | | `zca-js/src/apis/getArchivedChatList.ts` |
| Groups list | `GET {group_poll}/api/group/getlg/v4` | returns `gridVerMap` | `getAllGroups.ts` |
| Group info | `{group}/api/group/getmg-v2` | | `getGroupInfo.ts` |
| Friends | `{profile}/api/social/friend/getfriends` | | `getAllFriends.ts` |
| Profiles | `{profile}/api/social/friend/getprofiles/v2` | `{"<uid>_0": …}` | `getUserInfo.ts` |

zca-js has no "list conversations" API. Its users rely on the listener's
`requestOldMessages`, or on Sync V2.

### 5.2 History

| Purpose | Endpoint | Notes |
|---|---|---|
| Group history | `GET {group}/api/group/history?params=enc({grid, count})` | Reported **404 since 2026-07** (zca-js issue #367). |
| Group / "My Cloud" history | `{group_cloud_message}/api/cm/getrecentv2`, `/api/cm/getoldv2` | Pages backwards 50 at a time. Sources: `zca-js/src/apis/getCloudMessage.ts:68-69`, `ctdozlite/src/history_sync.rs:3-5`. |
| 1-1 recent / offline | websocket cmd 510/1 (`{first, lastId, preIds}`) | Short server queue only. |
| Full 1-1 | Sync V2 | §4.4 |

### 5.3 Send

| Kind | Endpoint (1-1 / group) | Payload |
|---|---|---|
| Text | `POST {chat}/api/message/sms?nretry=0` / `{group}/api/group/sendmsg` (`/mention` when mentions are present) | 1-1 `{message, clientId: Date.now(), imei, ttl:0, toid}`. Group `{message, clientId, visibility:0, ttl, grid, mentionInfo?: JSON[{pos,uid,len,type}]}`. Optional `textProperties: JSON{styles,ver:0}` and `metaData:{urgency}`. Source: `zca-js/src/apis/sendMessage.ts:185-394`. |
| Quote reply | `…/api/message/quote` / `…/api/group/quote` | adds `qmsgOwner, qmsgId, qmsgCliId, qmsgType, qmsgTs, qmsg, qmsgAttach?, qmsgTTL` |
| Image upload | `POST {file}/api/{message\|group}/photo_original/upload?type=2\|11&params=enc({toid\|grid, totalChunk, fileName, clientId, totalSize, imei, isE2EE:0, jxl:0, chunkId})` as multipart `chunkContent` | Chunk size is `settings.features.sharefile.chunk_size_file`. Returns `photoId, normalUrl, hdUrl, thumbUrl`. Source: `uploadAttachment.ts:123-345`. |
| Image send | `POST {file}/api/{message\|group}/photo_original/send?` | `{photoId, clientId, desc, width, height, toid\|grid, rawUrl, hdUrl, thumbUrl, normalUrl\|oriUrl, hdSize, zsource:-1, ttl, jcp:'{"convertible":"jxl"}', groupLayoutId?...}` (`sendMessage.ts:428-458`) |
| File / video | upload to `asyncfile/upload`, wait for websocket 601 `file_done` (gives `fileUrl`), then `POST …/asyncfile/msg?` | `{fileId, checksum: md5 of file in 2 MB chunks, checksumSha:"", extention, totalSize, fileName, clientId, fType:1, fileCount:0, fdata:"{}", toid\|grid, fileUrl, zsource:-1, ttl}` (`sendMessage.ts:461-505`, `listen.ts:322-332`) |
| GIF | `upthumb` then `…/gif?` | `sendMessage.ts:37-42,521+` |
| Sticker | `POST {chat}/api/message/sticker` / `{group}/api/group/sticker` | `{stickerId, cateId, type, clientId, imei, zsource:101, toid\|grid}` (`sendSticker.ts`) |
| Undo (recall) | `{chat}/api/message/undo` / `{group}/api/group/undomsg` | `{msgId, clientId, cliMsgIdUndo, toid}` or `{…, grid, visibility:0, imei}` |
| Delete for me | `{chat}/api/message/delete` / `{group}/api/group/deletemsg` | |
| Typing | `{chat}/api/message/typing` / `{group}/api/group/typing` | |

### 5.4 Reactions, seen and delivered

**Reaction:** `POST {reaction}/api/message/reaction` or `/api/group/reaction`. Source:
`zca-js/src/apis/addReaction.ts`.

```json
{"react_list":[{"message": "{\"rMsg\":[{\"gMsgID\":<msgId>,\"cMsgID\":<cliMsgId>,\"msgType\":1}],\"rIcon\":\"/-heart\",\"rType\":5,\"source\":6}", "clientId": <ms>}],
 "toid": "<uid>"}            // group variant: "grid": "<grid>", "imei": "<imei>"
```

`rType` values:

| Reaction | rType |
|---|---|
| HAHA | 0 |
| CRY | 2 |
| LIKE | 3 |
| HEART | 5 |
| TEARS_OF_JOY | 7 |
| KISS | 8 |
| ANGRY | 20 |
| WOW | 32 |
| SHIT | 66 |

`source` is 6 for all of them; unlisted reactions use `rType -1`.

**Seen / delivered:** `POST {chat}/api/message/seenv2|deliveredv2` or
`{group}/api/group/seenv2|deliveredv2`, with `?nretry=0`. Sources: `sendSeenEvent.ts`,
`sendDeliveredEvent.ts`.

```json
{"msgInfos": "{\"data\":[{\"cmi\":cliMsgId,\"gmi\":msgId,\"si\":uidFrom,\"di\":idTo|\"0\",\"mt\":msgType,\"st\":0,\"at\":0,\"cmd\":0,\"ts\":0}],\"senderId\"|\"grid\":threadId}",
 "imei": "<group only>"}
```

The batch limit is 1..50 messages, all from the same thread.

## 6. API version, licenses and risk

### 6.1 `zpw_ver` / `zpw_type`

- `zpw_type`:
  - `30` is the web bundle and also Zalo PC (the PC renderer is the same app).
  - `31` is the `embed` bundle (`apiVersion.ts:84`, `ctdozlite/re-notes/01_login.md` §4).
  - ZepLaoSharp's README uses `24` with PC-app credentials. This is unverified; treat it as a
    possible native-PC type.
- **Where they are sent:**
  - As `zpw_ver` & `zpw_type` query params on every post-login request and on the websocket
    URL (`zca-js/src/utils.ts:53-72`).
  - As `type` & `client_version` inside signed login/server-info requests.
- **How fast it moves:** the value changes often.

  | Version | Seen in | Date |
  |---|---|---|
  | 645 | zlapi | 2024-11 |
  | 658 | ZepLaoSharp | 2025-06 |
  | 665 | zcago | 2026-09 |
  | 669 | ZL-API-Debugger | 2026-06 |
  | 693 | Zalo PC 26.10.11 | 2026-10 |
  | 694 | Zalo.Net, zalolite | 2026-11 |
  | 695 | zca-js default | 2026-11 |
  | 697 | ctdozlite | 2026-12 |

  That is roughly 50 bumps in 2 years.
- **How zca-js keeps up:** since 2026-11-15 (commit `1e1c503b`) it scrapes the live value
  from the `chat.zalo.me` bundle at login (`apiVersion.ts`) and falls back to a constant if
  that fails.
- **For zalor:** take the version from the installed Zalo PC bundle's config, which a
  zalo-for-linux extraction can provide, with a constant as fallback. Old versions still
  worked in practice for long periods (zlapi on 645 ran for months), but a stale version is
  an obvious fingerprint.

### 6.2 Licenses and what zalor (BSD-3-Clause) may do

| Project | License | Port code into BSD-3? |
|---|---|---|
| zca-js, zcago, zlapi, ZaloRust, ZL-API-Debugger, zeplao | MIT | **Yes.** Keep the MIT copyright notice, e.g. in a `THIRD_PARTY` / NOTICE file. |
| ctdozlite, zalolite, zalo-swift, zalox | MIT OR Apache-2.0 | **Yes.** Choose MIT, or use Apache-2.0 and keep NOTICE plus a changes statement. |
| Zalo.Net | Apache-2.0 | Yes, with notice, NOTICE file and a statement of changes. |
| ZepLaoSharp | AGPL-3.0 | **No.** Learn only. |
| Za-go, hz (no LICENSE file), Zalossant | none | **No.** All rights reserved; learn only. |
| alolite | Source-available, non-commercial, explicitly forbids porting protocol and crypto code | **No.** Avoid reading its code. Facts from its ADR are fine. |

Facts are not copyrightable: endpoints, cmd numbers, the AES/MD5 recipe and the hardcoded
`3FC4…` key are needed for interoperability. Implementing them from this document is safe
regardless of license. Do not copy **Zalo's own artifacts**: `ctdozlite/web-bundle/*.js`, or
the `.wasm` binaries. zca-js loads the wasm at runtime rather than bundling it, which is the
pattern to follow if zalor ever runs libzproto.

### 6.3 Maintenance, ban and detection reports

**Warnings in the projects themselves:**

- zca-js README: "Using this API could get your account locked or banned".
- zlapi README: "may not comply with Zalo's Terms Of Service".
- ZepLaoSharp, ctdozlite and zeplao carry similar disclaimers.

**Reports in zca-js issues:**

| Issue | Report |
|---|---|
| #291 | **Entire friend list wiped.** The user ran 30 accounts, each with about 1000 friends, over 5 proxies, with auto-reply and auto friend requests. The maintainer attributes it to Zalo detecting abnormal behaviour. |
| #394 | Intermittent send rejection "Không thể nhận tin nhắn từ bạn" ("cannot receive messages from you"). Commenters call it a temporary spam limit. |
| #405 | Bulk messaging: there is a per-day request limit, and an account can be temporarily blocked from `sendMessage` until it completes **eKYC**. Unverified (non-eKYC) accounts are at higher risk. |
| #351 | Phone-number lookup is rate-limited ("too many times in 1 hour = abnormal activity"). One user reports pacing at about 5 min per send, with 70–100 numbers per day per account. |
| #173 | `getUserInfo` returns "exceeded allowed request count". |
| #333 | Frequent 1006 disconnects across about 100 accounts after upgrading. Reconnecting was the only workaround. |
| #367 | `/api/group/history` started returning 404, so endpoints do drift. |

**ctdozlite issues** contain no ban reports, only sync and UX bugs. Issue #236 notes that
Sync V2 needs the zproto wasm from an installed Zalo PC.

**Detection surface to mimic carefully:**

- A consistent `imei` / UA / `computer_name` triple.
- A current `zpw_ver`.
- Always sending ParamCipher-encrypted login calls. Plain params return 18060.
- Ping cadence taken from server settings.
- Exactly one realtime socket per account (cmd 3000 / close 3003).
- Not hammering lookup endpoints.

No report attributes a ban purely to *using* an unofficial client at human-scale volume.

## 7. Suggested stage-1 plan delta

1. Port to `zalo-proto` (MIT-attributed from zca-js / ctdozlite):
   - ParamCipher v2, `signkey`, and session AES-CBC encode/decode.
   - The websocket frame codec: 4-byte header plus `encrypt` 0–3 decode (AES-GCM + gzip/zlib
     sniff).
   - All of these are pure functions, so known-answer tests are easy: Zalo.Net ships
     ParamsEncryptor tests.
2. Add to `zalo-client`:
   - QR login, either the PC `reqqr` flavour or the web `id.zalo.me` flavour.
   - getServerInfo → getLoginInfo, with the session persisted as {cookies, imei, UA, zpw_enk,
     uid, service map, zpw_ws}.
   - The listener: ping plus cmds 501/521/502/522/601/602/612.
   - `get-last-msgs` for `zalor chats`.
   - `sms` / `sendmsg` for `zalor send`.
3. Defer the libzproto wasm mapping and BinNet/TLV until a "history" step: Sync V2 for 1-1
   history, plus backup import. Defer trusted_device until the server enables
   `qr_format_trust_device` or E2EE chats need it.
