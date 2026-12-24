# Capture 2026-12-06: QR login (first real traffic)

Source: `~/.local/share/zalor-capture/qr-login/` (redact mode, throwaway account,
Zalo PC 26.11.20 bundle via zalo-for-linux, `capture_version` 1). This document holds
structure, key names, paths, numeric codes and placeholder categories only. No captured
value is reproduced here. Do not copy values out of the capture into this file.

Files analysed:

| File | Lines | Page / run |
|---|---|---|
| `login-119716.jsonl` | 54 | `login.html`, run 1 (QR flow) |
| `index-119716.jsonl` | 116 | `index.html` (ctx `render`), run 1, same renderer pid as login (window navigated), page loaded twice 0.2 s apart |
| `shared-worker-119633.jsonl` | 6 | `shared-worker.html`, run 1 |
| `index-124407.jsonl` | 95 at time of writing, **still growing** (client was still running, about 12 min) | `index.html`, run 2 (restart while logged in) |
| `shared-worker-124413.jsonl` | 6 | `shared-worker.html`, run 2 |
| `meta.json`, `salt` | | `salt` was not opened |

Run 2 (`*-124407`, `*-124413`) was not in the original brief. It is a restart with the
session cookie (`getServerInfo` then `getLoginInfo`, no QR) and shows the same post-login
failure as run 1, so it is included.

---

## 1. Redaction audit

Tools: `to_fixtures scan` (44 findings, all in categories below or false positives) plus
a structural pass (every leaf string, also inside JSON-in-string, checked for: phone,
email, IPv4, JWT, uid-like digit runs, hex >= 32, base64 decoding to 16/24/32 bytes or
longer, URLs with a query, non-placeholder values under sensitive keys).

Not found anywhere: e-mail addresses, JWT-like strings, base64 strings decoding to exactly
16/24/32 bytes, unredacted `zpw_enk` / `zpw_sek` / `zpw_kt` / `dkey` / `imei` / `zcid` /
`signkey` / `token_id` / `base64_qr` / cookies / `uid` / `phone_number` / `display_name` /
`computer_name` / `logged_uids`. All QR long-poll URLs have `src` and `code` redacted.
`capture.error` events: none.

### Real leaks (unredacted)

| # | Category | File:line | JSON path |
|---|---|---|---|
| L1 | secret-like token (`viewer_key`) | `login-119716.jsonl:11` | `body_text<json>.data.zcloud.viewer_key`, `.data.zfamily.viewer_key` |
| | | `index-119716.jsonl:17` | same two paths (getServerInfo response) |
| | | `index-124407.jsonl:15` | same two paths |
| | | `index-119716.jsonl:23` | `plain.data.zcloud.viewer_key`, `plain.data.zfamily.viewer_key`, `plain.data.auth_ext_info.viewer_key` (decrypted getLoginInfo) |
| | | `index-124407.jsonl:21` | same three paths |
| L2 | IP address (`public_ip`, IPv4) | `index-119716.jsonl:23`, `index-124407.jsonl:21` | `plain.data.public_ip` |
| L3 | account avatar URL (user-specific hashed path, hex >= 32) | `login-119716.jsonl:36` | `body_text<json>.data.avatar` (wait_scan answer) |
| | | `login-119716.jsonl:50` | `body_text<json>.data.profile.avatar` (wait_confirm answer) |
| L4 | ParamCipher key-derivation input (`zcid_ext`, hex 7 to 11 chars) | `login-119716.jsonl:16,17,18,25`; `index-119716.jsonl:18,19,20,22`; `index-124407.jsonl:16,17,18,20` | `sent.zcid_ext`; `query[]` pair `zcid_ext`; `url`, `response_url` query |
| L5 | local OS user name in file paths | `*-*.jsonl:2` (every file), `index-119716.jsonl:6,25`, `index-124407.jsonl:14`, `login-119716.jsonl:24` | `href` of `capture.start` (source `page`), `url` of `wasm.instantiate` |
| L6 | low: per-account timestamp | `login-119716.jsonl:50` | `body_text<json>.data.profile.time` (int) |

Counts: 12 `viewer_key` leaves (L1) in 5 events; 2 IPs (L2); 2 avatar URLs (L3);
`zcid_ext` in 12 events (L4); local home path in 10 events (L5); 1 timestamp (L6).
L4 is low risk on its own (the matching `zcid` is redacted). L1 is not: `viewerkey`
(lowercase, at `plain.data.viewerkey`) **is** redacted, but `viewer_key` is not.

### False positives (checked, not personal)

`config_pages.zalo_page`, `config_pages.popup_pages[]`, `support_page`, `support_pages`,
`setttings.features.cloud_tool_config.oa_support_id`, `extra_ver.*` (public OA ids and
version counters in server config); `send2me_id` (18 digits, the "My documents" pseudo
account; probably global, confirm in a second account's capture before sharing);
`z_banner_config.*.data_url`, `zinstant_dynamic_banner.*.bundle_data` icons (public CDN
paths); `zfamily.viewer_key` "phone-like" hit (a digit run inside the L1 token);
`operation_config.gender[]` (config enum); `login-119716.jsonl:36 error_message` (generic
"scanned, confirm on phone" sentence, no name inside).

Over-redaction: `login-119716.jsonl:12` `methods[]` of `hook.installed fn=di:key_sync` has two
method names replaced by `<redacted:blob:len=26:…>` and `<redacted:blob:len=38:…>`
(camelCase identifiers mistaken for base64).

### Policy fixes for `lib/redact.js` (not applied)

Add `viewer_key` (secret), `public_ip` (new `ip` category, or secret), `avatar` and
`profile.avatar` (media; the digit-segment hashing did not fire for the avatar path), and
`zcid_ext` (secret) to `KEY_RULES`. Strip the home directory from `href` / `url` values that
start with `file://`. Exempt `hook.installed.methods`.

---

## 2. Login flow as observed

### 2.1 Order (run 1; seconds from the first event)

| t | Page | Step | Request | cmd_id | Answer |
|---|---|---|---|---|---|
| 1 | login | getServerInfo | `GET {auth}/api/login/getServerInfo` | 11323 | 200, plain envelope, `data` object |
| 1 | login | `key_sync.mergeServerConfig({self_g, qr_format_trust_device, logo_qr})` | | | all three `false` |
| 1 | login | connectivity probe | `GET https://www.google.com/?_=` | | 200 HTML |
| 1 | login | reqqr | `GET {auth'}/api/login/reqqr` (ParamCipher) | 11133 | 200, `data` = ParamCipher ciphertext |
| 2 | login | `key_sync.genFirstQR` | | | returns a `data:image/png;base64,…` string |
| 2 | login | wait_scan #1 | `GET <chk_wait_scan>&lang=vi` | 0 | **HTTP 408, empty body**, after about 20 s |
| 22 | login | wait_scan #2 | same | 0 | 200 `{error_message, data{avatar, display_name}, error_code:0}` |
| 38 | login | `verifyDataWaitingScan`, `isLinkingTrustDevice` (false), `genUrlWaitingConfirm` (URL unchanged, same length) | | | |
| 38 | login | wait_confirm #1 | `GET <chk_wait_cfirm>` | 0 | **200 `{error:-10, errorMsg}`** (no `error_code`), after about 20 s |
| 58 | login | wait_confirm #2 | same | 0 | 200 `{error_message:"", data{…}, error_code:0}` |
| 61 | login | `isLinkingTrustDevice` (false); QoS upload `POST qos…/api/qos/uploadpc` | | | |
| 64 | render | getServerInfo (again) | `GET {auth'}/api/login/getServerInfo` | 11323 | 200 |
| 64 | render | getLoginInfo | `GET {auth'}/api/login/getLoginInfo` (ParamCipher) + `nretry=0` | 11134 | 200, ciphertext `data`; decrypted inner envelope `{error_code:0, error_message, data{…}}` |
| 68 to 113 | render | `changefgtobg` (window focus) ×13 | `POST {profile}/api/social/profile/changefgtobg?zpw_ver&zpw_type`, **no body** | 12135 | 200 `text/javascript`, `data` = session ciphertext |

`{auth}` is the code's `DEFAULT_AUTH_HOST`. `{auth'}` is `FALLBACK_AUTH_HOST`: the login page
switched `authDomain` between getServerInfo and reqqr. Both calls read `authDomain`
(`static getServerInfo` builds `authDomain+"/api/login/getServerInfo"`). What changed it is
not visible: getServerInfo `data` holds no auth-domain key, and main-process traffic
(`service_map_pc.bin`, `zauthdm`) is not captured. Every auth call afterwards, in both
runs, went to `{auth'}`.

The QR poll host is the one inside `chk_wait_scan` / `chk_wait_cfirm`. It is not a
service-map key (`qr_code` is absent from both maps). The poll paths are
`/polling/qr/waiting` (query `src`, `code`, plus `lang` added by the client) and
`/polling/qr/pc-status` (query `src`, `code`). `api.request` reports `cmd_id 0` for them.

Not observed (classic QR, `qr_format_trust_device:false`, `isLinkingTrustDevice` false):
`createCompanionLinkingProof`, `completeLinkingDevice`, `generateLinkingQR`, any
`di.call` on `trust-protocol` or `linking-trust-service`, `link_data` in the scan answer.
The only trust-worker RPC was `initWasm`.

### 2.2 Query parameter names and ciphers

| Call | Query keys, in wire order | Cipher | Carries `zpw_ver`/`zpw_type`? |
|---|---|---|---|
| getServerInfo | `imei, type, client_version, computer_name, sp_mtn, bkt, signkey` | signed plain (`signkey`) | **no** (`type`, `client_version` instead) |
| reqqr | `zcid, zcid_ext, enc_ver, params, type, client_version, signkey` | ParamCipher `enc_ver=v2` | **no** |
| getLoginInfo | `zcid, zcid_ext, enc_ver, params, type, client_version, signkey, nretry` | ParamCipher `enc_ver=v2` | **no** |
| wait_scan | `src, code, lang` | none (absolute URL) | no |
| wait_confirm | `src, code` | none | no |
| keepalive | `zpw_ver, zpw_type, params` | session | yes |
| changefgtobg | `zpw_ver, zpw_type` (POST, null body) | session (response only) | yes |
| qos uploadpc | `zpw_type, zpw_ver, data_version, log_type, requestId` (type before ver) | none | yes |

Values seen (allowlisted codes): `type` = `zpw_type` = **25** everywhere, `client_version` =
`zpw_ver` = **698**, `enc_ver=v2`, `nretry=0`, `lang=vi`. getServerInfo sends
`sp_mtn=-1, bkt=-1` on a fresh profile, and other small integers on the logged-in restart
(stored values). `imei` never appears next to `zpw_ver`/`zpw_type`.

ParamCipher plaintexts (JSON.stringify order):
- reqqr: `{language, client_time, imei, computer_name, logged_uids, self_g, qr_form}` with
  `self_g:0`, `qr_form:0`. `client_time` has 10 digits and matches the event time in
  seconds.
- getLoginInfo: `{imei, computer_name, language, ts}`. `ts` has 13 digits and is within
  1 ms of the event time. No `localIP/width/height/info/source_install` on this build and
  profile.

### 2.3 Envelopes

- getServerInfo: `{error_code:0, error_message, data:{…object…}}`, plain.
- reqqr / getLoginInfo outer: `{error_code:0, error_message, data:"<ciphertext>"}`. The
  client also attaches `__zdelayData{delayId, subCommandId, commandId, cost, requestStartTime}`
  to its parsed copy, which is not a wire field. Decrypted: **a second envelope**
  `{error_code, error_message, data:{…}}`.
- reqqr `data`: `{qr_timeout:180, token_id, qr_retry:3, chk_wait_cfirm, base64_qr, chk_wait_scan}`.
  No `qr_cnt`, `ntk`, `uid`, `master_id`, `regen_qr` on this flow.
- wait_scan success: `{error_message:<non-empty text>, data:{avatar, display_name}, error_code:0}`,
  `Content-Type: text/json`. Waiting: **HTTP 408, empty body, no Content-Type**.
- wait_confirm success: `{error_message:"", data:{is_pcweb, uid, dkey, zpw_kt,
  profile{iden_hash, avatar, phonenum, time, display_name}, zpw_sek, lang, cptch_cert,
  needSyncMsg}, error_code:0}`. No `devices` and no `sync_msg_info`.
  Waiting: **HTTP 200 `{error:-10, errorMsg}`**, a different envelope with no `error_code`.
- keepalive: `{error_code:0, error_message, data:{config_vesion}}`, plain object (sic
  `vesion`), `Content-Type: application/json`.
- changefgtobg: `{error_code:0, error_message, data:"<session ciphertext>"}`, `text/javascript`.

Official poll semantics (bundle `awaitQRScan` / `awaitQRConfirm`):
- scan: success iff `status==200 && data && error_code==0`. Any other 200 rejects at once
  with the body. A 408 or timeout retries while the `qr_retry` budget lasts, then rejects
  with `-10`.
- confirm: success iff `data && error_code===0`. **Any other answer retries while
  `qr_retry` lasts**, then rejects with `error` if present, else `error_code`. A timeout
  retries, then rejects with `-10`.
- Each server long-poll lasted about 20 s, so `qr_retry:3` gives about 80 s per phase.

### 2.4 Service maps (ambiguity 12)

getServerInfo `data` (plain) top-level keys: `server_time, setttings (sic, three t),
banners, banners_v2, sematic_tagging, auto_updater, zpw_ctrs_new, zpw_service_map_v3,
zpw_chts_new, zpw_ws, zpw_conf, config_pages, zcloud{enk,viewer_key},
zfamily{enk,viewer_key}, qos_setting, extra_ver, my_document_new_icon, send2me_name,
abuse_config, send2me_legacyName`. **No `zpw_service_map_new`.** Bundle handler:
`setEndpoints(zpw_chts_new, zpw_ctrs_new, null, zpw_conf, zpw_ws)` and
`mergeServicesMap_v3(null, zpw_service_map_v3)`.

getLoginInfo decrypted `data` top-level keys: `my_document_new_icon, haspcclient,
public_ip, language, zpw_ws, zpw_chts_new, session_to_web, qos_url, zfamily, support_page,
uid, qos_setting, auth_ext_info{enk,viewer_key}, dkey, zpw_service_map, cslper,
need_update_account, send2me_id, qos_interval, zpw_service_map_v3, viewerkey,
current_time, zalo_tracking, send2me_legacyName, zpw_conf, settings (two t), zpw_chts,
zpw_cht, zpw_ctrs_new, support_pages, zalo_cloud, zpw_wpsk, zpw_service_map_new,
config_pages, user_mode, zcloud, zpw_ctrs, zpw_ctr, send2me_name, zpw_enk, default_covers,
gmap_url, phone_number, extra_ver`.

| Map | Shape | Keys |
|---|---|---|
| `zpw_service_map_v3` | `{key: [url, …]}`, 1 to 4 urls each, **most urls end with `/`** (46) | 45 keys: `aext ai_features alias auto_reply backuppcmobile banner boards catalog chat chat_e2e consent conversation downloadStickerUrl emoji_stt fallback_LP file friend friendLan friend_board group group_board group_cloud_message group_e2e group_poll label media_store media_store_send2me other_contact profile push_act quick_message reaction recent_search sp_contact sticker sync_action todoUrl up_file voice_call workspace zavi zcloud zcloud_up_file zfamily zimsg` (getServerInfo: the same minus `todoUrl`) |
| `zpw_service_map_new` | `{key: url}` (string) | 18 keys: `alias chat conversation file friend friendLan group group_board group_cloud_message group_poll label media_store media_store_send2me other_contact profile sp_contact sticker voice_call`. Every value is in `v3[key]` and equals `v3[key][0]` |
| `zpw_service_map` (legacy) | `{key: url}` | `chat_lp chat_photo chat_sticker chat_text file friend profile voicecall_api` |
| `zpw_ws` | `[wss url]` | 6 in getServerInfo, 7 in getLoginInfo, no query string |
| `zpw_conf` | object | `http_retry http_timeout idle_time interval_update_all interval_update_list_status interval_update_profile lp_ctl_timeout lp_login_timeout lp_msg_timeout lp_timeout min_interval_update_status` |

Keys in v3 that zalor's `DomainType` lacks (kept as unknown keys by `HostMap`, which is
fine): `downloadStickerUrl todoUrl workspace zavi`. `DomainType`s absent from the capture:
`qr_code maintenance`. `zalo_dev*` (bundle enum) is also absent.

### 2.5 User agent

- `login.html` and `index.html` windows: `navigator.userAgent` is exactly
  `ZaloPC-${process.platform}-${zpw_type}v${zpw_ver}`, the main.js template, here
  `ZaloPC-linux-25v698`. No Mozilla, Chrome or Electron tokens.
- `shared-worker.html` window: Electron's default
  `Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/… (KHTML, like Gecko) Zalo/<app ver> Chrome/<…> Electron/<…> Safari/…`.
  The token is `Zalo/`, not `ZaloPC/`. The version differs from `26.11.20`, and the Chrome
  and Electron versions differ from zalor's constant.
- The HTTP `User-Agent` header is not in the capture (XHR cannot set it, and non
  Content-Type headers are redacted). Renderer XHRs use the window UA, so the login and
  API calls were almost certainly sent with `ZaloPC-linux-25v698`.
- The imei is redacted, so whether its md5 suffix is `md5("ZaloPC-linux-25v698")` is
  **unknown**. Check it in a raw capture.

### 2.6 Hosts after login

The changefgtobg host equals `zpw_service_map_new.profile`, which is also v3[0], so the
maps agree. The keepalive host equals getServerInfo's `v3.chat[0]`, but **not**
getLoginInfo's `zpw_service_map_new.chat` nor its `v3.chat[0]`. So the getLoginInfo
`mergeServicesMap_v3(new, v3)` never ran (see §4). zalor's hard-coded `aext` default
(`hosts.rs:118`) is **not** the host in the captured `v3.aext` (1 entry, the same in both
responses).

---

## 3. Post-login traffic and the session cipher

API calls after login (both runs, all from `render`):

| cmd_id | Path | Method | Count | Notes |
|---|---|---|---|---|
| 12135 | `/api/social/profile/changefgtobg` | POST, null body | 13 + 3 | `?zpw_ver&zpw_type` only. Bundle: `this._post(url,null,null,12135)` |
| 11770 | `/keepalive` | GET | 0 + 7 (every 120 s) | `params` placeholder `len=4`, i.e. the literal **`null`** |

Nothing else ran: no contacts, groups, conversation sync, `getMe`, websocket or
`libzproto` wasm. A healthy client calls dozens of APIs here.

The 52 + 12 `session.decode_aes` events and 28 `session.encode_aes` events all have
`key: null` and a null result. Each failed call appears 4 times because the bundle's
`decodeAES(e,t=0)` / `encodeAES(e,t=0)` retry themselves up to 3 times on exception.
`getSecretKey()` returned nothing because `setDecryptKey` had not run (see §4). So no
plaintext was recovered. What the capture still shows:

- **Algorithm** (bundle module `z/wE`, which the docs call `z0WU`; this build renamed it):
  `key = CryptoJS.enc.Base64.parse(getSecretKey())`, AES-CBC, **IV = 16 zero bytes**,
  PKCS7, input passed through `decodeURIComponent` and then base64. Matches
  `zalo-proto/src/session.rs`.
- **Deterministic, zero IV supported:** all 16 changefgtobg response ciphertexts are the
  same placeholder across both runs (88 base64 chars = 64 bytes, a whole number of
  16-byte blocks).
- **`zpw_enk` is stable across restarts:** the same placeholder in both getLoginInfo
  answers.
- **Key length:** unknown. The `secret` placeholders carry no `len=`. Needs a raw capture.
- **Envelope nesting:** the outer `{error_code, error_message, data:"<cipher>"}` is
  confirmed. The inner JSON is not observed here (decrypt failed), but for ParamCipher it
  is a full inner envelope.
- Keepalive plaintext shape (from `encode_aes.plain`): `{"imei": <placeholder>}`.

---

## 4. Why there is no websocket

**Neither a hook failure nor an early quit.** The socket was never constructed, because
the client's post-login bootstrap stalled before it configured the endpoints and the
session key.

Evidence:
1. `hook.installed` per page matches the README in every page: `webpack-require`,
   `di-container`, `session-cipher`, `api-class` in login (plus `di:key_sync`), render
   and shared-worker. No `capture.error` anywhere, so `install:websocket` did not throw.
   (`hookWebSocket` emits nothing on success, so there is no positive signal; see the
   fix below.)
2. The socket is `new WebSocket(this._config.url+"&t="+Date.now())` through the global
   constructor, in chunk `default-login-main-startup-shared-worker`. The hook wraps that
   global in every page. No subclassing of `WebSocket` or `Worker` exists in the bundles.
3. The shared-worker page did **nothing** after its hooks were in place (about 1.3 s): no
   HTTP request, no API call and no `libzproto_wasm` instantiate, in either run.
4. The render page finished getLoginInfo (`error_code 0`, `zpw_enk` present), but
   afterwards `getSecretKey()` stayed empty for the rest of the run (decode/encode fail,
   keepalive sends `params=null`), and the chat host stayed on getServerInfo's map. In
   the bundle, `setEndpoints(…, zpw_ws)`, `setDecryptKey(zpw_enk)` and
   `mergeServicesMap_v3(new, v3)` sit in one block in `authenticate()`, **after**
   `fetchLoginInfo → _checkNeedResetBeforeStartDb → waitForDBMigrate(…) → Ge.start(migrate_db_sf); await Ge.wait()`
   and an IndexedDB re-encryption pass. That block never ran, so `zpw_ws` was never
   handed to the socket.
5. Not an early quit: run 1 stayed up about 50 s after getLoginInfo, and run 2 more than
   12 minutes (7 keepalives) with no `ws.*` event. A healthy client connects within
   seconds.

Most likely cause: the DB bootstrap (`waitForDBMigrate` / `Ge.start` / `Ge.wait`) hangs or
rejects. A zalo-for-linux suspect: `scripts/patches/patch-db-cross-v4.js` says the
platform id must be switched away from 25 "to make the patch's features work", but the
installed `main-dist/main.js` still has `case"LINUX":return 25;`, and the wire shows
`zpw_type=25`. Hook involvement is not excluded.

Next steps:
1. Run once without capture (`npm start` without `ZALOR_CAPTURE`) on the same profile. If
   the conversation list or new messages still do not load, the problem is zalo-for-linux
   or the profile, not the hooks.
2. Otherwise bisect the hooks (webpack/DI wrapping off, xhr and websocket only).
3. Add the milestone events below, so the next capture shows where the bootstrap stops.

Proposed hook change (`tools/capture/hooks/zalor-capture.js`, **not applied**):

```diff
@@ function hookWebSocket(cap, subtle) {
     var WS = root.WebSocket;
-    if (!WS || WS.__zalorHooked) return;
+    if (!WS) { cap.emit('hook.installed', { fn: 'websocket', ok: false, reason: 'no WebSocket' }); return; }
+    if (WS.__zalorHooked) return;
     var nextSock = 0;
@@
     var Z = function (url, protocols) {
-      var ws = protocols === undefined ? new WS(url) : new WS(url, protocols);
       var sock = 's' + (++nextSock);
+      cap.emit('ws.connect', { sock: sock, url: String(url) });
+      var ws;
+      try {
+        ws = protocols === undefined ? new WS(url) : new WS(url, protocols);
+      } catch (e) {
+        cap.emit('ws.error', { sock: sock, stage: 'ctor', error: String(e) });
+        throw e;
+      }
       var state = { key: null, frame: 0 };
       try {
         Object.defineProperty(ws, '__zc', { value: { sock: sock, state: state } });
         cap.emit('ws.open', { sock: sock, url: String(url) });
+        ws.addEventListener('open', function () { cap.emit('ws.connected', { sock: sock, protocol: ws.protocol }); });
@@
     Z.__zalorHooked = true;
     root.WebSocket = Z;
+    cap.emit('hook.installed', { fn: 'websocket' });
   }
@@ function patchSessionCipher(cap, links, z) {
+    // Bootstrap milestone: getLoginInfo's consumer calls setDecryptKey(zpw_enk)
+    // right after setEndpoints(..., zpw_ws). Absent = bootstrap stalled earlier.
+    wrapMethod(z, 'setDecryptKey', function (orig) {
+      return function (k) {
+        try { cap.emit('session.set_key', { has_key: !!k, key: k }); } catch (e) { cap.error('session.set_key', e); }
+        return orig.apply(this, arguments);
+      };
+    });
     wrapMethod(z, 'decodeAES', function (orig) {
-      return function (cipher) {
+      return function (cipher, attempt) {
         var r = orig.apply(this, arguments);
+        if (attempt) return r;              // internal retry; the outer call reports
         try {
-          var f = { cipher: cipher, plain: r, key: key(this) };
+          var f = { cipher: cipher, plain: r, key: key(this), ok: r !== null && r !== undefined };
@@ (same `attempt` guard for encodeAES)
@@ function onModule(id, module) {
           else if (isFn(c.encodeAES) && isFn(c.decodeAES) && isFn(c.getSecretKey) && !seen(c)) patchSessionCipher(cap, links, c);
+          else if (isFn(c.mergeServicesMap_v3) && !seen(c)) wrapMethod(c, 'mergeServicesMap_v3', function (orig) {
+            return function (mapNew, mapV3) {
+              try { cap.emit('config.service_map', { has_new: !!mapNew, v3_keys: mapV3 ? Object.keys(mapV3) : null }); } catch (_) { /* ignore */ }
+              return orig.apply(this, arguments);
+            };
+          });
@@ function mainPage() {
     steps.forEach(function (s) {
-      try { s[1](); } catch (e) { cap.error('install:' + s[0], e); }
+      try { s[1](); cap.emit('hook.installed', { fn: 'step:' + s[0] }); } catch (e) { cap.error('install:' + s[0], e); }
     });
```

Also update the README's "What to check" list: expect `websocket` (and the `step:*`
events) in every page, and `session.set_key` once per login in the page that runs
`authenticate()`.

---

## 5. Diff against zalor (`crates/zalo-client`, `crates/zalo-proto`)

| # | Where | Code assumes | Capture shows | Severity |
|---|---|---|---|---|
| M1 | `login/qr/steps.rs` `wait_confirm` + `poll_code` (l. 365-456) | "not confirmed yet" = `error_code 18012`; reads only `error_code` | HTTP 200 `{error:-10, errorMsg}` with **no** `error_code` after each ~20 s long-poll. zalor reads code 0, goes to the "other" branch, counts a poll error, and after `qr_retry` such answers (about 80 s) fails with `Api(0)` | **high**: a confirm slower than about 60 to 80 s fails |
| M2 | `login/qr.rs` `login_info` (`login_call(..., common=true)`, l. 466-473) and test l. 729 | getLoginInfo query starts `zpw_ver=698&zpw_type=25&` | No `zpw_ver`/`zpw_type`. Query is exactly the ParamCipher fields + `nretry` | medium (server accepted the official form; unknown whether it rejects extra keys) |
| M3 | `imei.rs:25-26` `DEFAULT_USER_AGENT` | `Mozilla/5.0 (X11; Linux x86_64) … ZaloPC/26.11.20 Chrome/108… Electron/22…` | API-calling windows use `ZaloPC-${platform}-${zpw_type}v${zpw_ver}`. The browser-style UA (shared-worker) has `Zalo/` with other versions. Changing the UA changes the imei suffix: migrate stored identities (`matches_user_agent`) | medium |
| M4 | `hosts.rs:118` `Aext` default | `aextra-wpa` host | `v3.aext` holds a different host. The default is only a fallback, so fine once a map is loaded; update the default or drop it | low |
| M5 | `codec.rs` `json_object_fields` / `json!` (serde_json without `preserve_order`) | alphabetical field order | Official order: getServerInfo `imei, type, client_version, computer_name, sp_mtn, bkt, signkey`. ParamCipher plaintexts in insertion order (§2.2). signkey sorts keys, so this is cosmetic or fingerprinting only | low |
| M6 | `login/qr/steps.rs` `wait_scan` | 408 never consumes retries; non-zero `error_code` goes through `poll_code` retries | Official: 408 consumes `qr_retry`. Any non-success 200 rejects at once. zalor is more lenient; the deadline still bounds it | low |
| M7 | `zalo-proto/src/consts.rs:27-28`, `pc-network.md §2.1` | zalo-for-linux rewrites LINUX to 23 | This install still has 25 in main.js and on the wire. Reword the note ("may") | doc |
| M8 | `pc-network.md §2.2`, hook docs | session cipher module `z0WU` | This build: `z/wE` (same shape, now also `setDecryptKey`, `setUIN`) | doc |
| M9 | `pc-network.md §4.1` step 1 | getServerInfo response feeds `zpw_service_map_v3, zpw_ws, …` | Confirmed, and `settings` is spelled `setttings` there (but `settings` in getLoginInfo). getServerInfo has no `zpw_service_map_new` | doc |
| M10 | `login/qr.rs` `server_info` | always `sp_mtn=-1, bkt=-1` | Fresh profile: -1/-1. Logged-in restart: stored small integers | low |

Confirmed as implemented: ParamCipher query order `zcid, zcid_ext, enc_ver, params, type,
client_version, signkey` (and `nretry` appended); `enc_ver=v2`; reqqr and getServerInfo
without common query; `&lang=` only on the scan URL; confirm URL used as given; 408 =
waiting on scan; reqqr defaults `qr_timeout 180`, `qr_retry 3` (both sent by the server);
`zpw_sek` arrives in the confirm `data`; nested envelope handling in `parse_envelope`;
`HostMap` normalising trailing `/`; `ZPW_VER 698`, `ZpwType::Linux 25`; the command ids and
paths 11323, 11133, 11134, 12135, 11770 in `endpoints_table.rs`; `zcid_ext` hex of 7 to 11
chars (zalor uses 10).

### The 12 ambiguities

| # | Question | Verdict | What the capture / bundle shows |
|---|---|---|---|
| 1 | Appendix A parsing | **confirmed** (spot check) | All 5 observed ids map to the Appendix A path and domain: 11323, 11133, 11134 → AUTH; 12135 → PROFILE; 11770 → CHAT. QR polls use absolute URLs (`cmd_id 0`). The other 421 rows are untested |
| 2 | `BOARD→boards`, `GROUP_CLOUD→group_cloud_message`, `CHAT_E2EE→chat_e2e`, `CHAT_E2EE_GROUP→group_e2e`, `ZINSTANT_MSG→zimsg` | **confirmed** | Bundle enum (`…BOARD="boards"…GROUP_CLOUD:"group_cloud_message",CHAT_E2EE:"chat_e2e",CHAT_E2EE_GROUP:"group_e2e"…ZINSTANT_MSG:"zimsg"`), and all five keys are present in captured `zpw_service_map_v3` (getServerInfo and getLoginInfo) |
| 3 | aext endpoints | **partly confirmed / unknown** | `aext` key confirmed in both maps (1 host, not the hard-coded default). No call to 15300/15301/15302 was made, so the paths stay unverified |
| 4 | imei in the common query | **refuted** | No call has `imei` next to `zpw_ver`/`zpw_type`. `imei` is a signed param (getServerInfo) or inside encrypted params (ParamCipher, keepalive `{imei}`). `CommonQuery::VersionAndImei` is unused, so keep it unused |
| 5 | which calls carry `zpw_ver`/`zpw_type` | **resolved** | Not: getServerInfo, reqqr, getLoginInfo (all use `type`/`client_version`), QR polls. Yes: post-login session calls (keepalive, changefgtobg), qos upload. zalor's getLoginInfo is wrong (M2) |
| 6 | reqqr ParamCipher or plain | **confirmed ParamCipher** | `enc_ver=v2`, `zcid`, `zcid_ext`, `params`, `type`, `client_version`, `signkey`. The 19000 signed-plain fallback was not exercised |
| 7 | `client_time` seconds vs `ts` ms | **confirmed** | `client_time` 10 digits = event time in s; `ts` 13 digits = event time in ms (±1) |
| 8 | meaning of 18012 | **still unknown**; waiting signal **refuted** for this build | Confirm "still waiting" is HTTP 200 `{error:-10, errorMsg}` after a ~20 s server long-poll. 18012 never appeared |
| 9 | declined / expired codes | **still unknown** (partly) | Not exercised. Scan waiting = HTTP 408, empty body. The official client turns an exhausted 408/timeout budget into `-10`, and confirm failures reject with `error` before `error_code`, so decline/expire likely come back in the `{error, errorMsg}` shape. Needs a decline and an expiry capture |
| 10 | `zpw_type` value | **confirmed 25** | `type=25` (signed and ParamCipher), `zpw_type=25` (common query, qos), UA `…-25v698`. The zalo-for-linux 23 rewrite is not in effect |
| 11 | user agent | **refuted** | `ZaloPC-linux-25v698` in the login and main windows. Shared-worker: Electron default with `Zalo/<ver>`. The imei's md5 basis is unverified (needs raw) |
| 12 | getServerInfo `data` / `zpw_service_map_new` shape | **resolved** | getServerInfo: plain object, `setttings`, `zpw_service_map_v3` lists, no `_new`. getLoginInfo: `zpw_service_map_new` is `{key: string}` (18 keys, each `== v3[key][0]`); `zpw_service_map_v3` is `{key: [string]}` (45 keys); legacy `zpw_service_map` (8 keys) too. See §2.4 |

---

## 6. Next capture

- Decline on the phone, and let one QR expire, to settle ambiguity 9.
- One **raw** session (local only) for the key length, the imei md5 basis and
  known-answer vectors.
- Fix the bootstrap stall first (§4); otherwise no PC capture will contain websocket
  frames.
- Alternative for websocket frames: the web client `https://chat.zalo.me/` in a headed
  browser (Playwright Chromium, persistent throwaway profile). Load
  `hooks/zalor-capture.js` with `addInitScript`. Provide `window.__zalorCaptureSink` with
  `exposeBinding`, piping through `lib/redact.js` in Node into the same session layout
  with 0600 files. Caveats: the web bundle uses `zpw_type 30` and a different login
  (`id.zalo.me`, cookie-based), so it validates ws framing and the session cipher, not the
  PC QR/ParamCipher path. Its webpack jsonp array name and module shapes must be checked.
  It needs network access and a phone scan, so it is a separate task.
