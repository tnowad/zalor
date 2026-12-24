# Zalo PC: network API surface (JS side)

Source: Zalo PC **26.11.20** (`package.json.bak`), extracted at
`~/Projects/zalo-for-linux/app/`. Desktop `zpw_ver = 698`. Every finding below comes
from reading the minified bundles. No traffic was captured and no request was sent.

Tags: **[C]** confirmed (read directly in code) · **[I]** inferred (from naming or
partial code, not verified on the wire).

> The first traffic capture, `capture-2026-12-06-qr-login.md`, corrects parts of this
> document. See [Corrections from capture](#corrections-from-capture) below; where they
> disagree, the capture wins.

## Corrections from capture

From `capture-2026-12-06-qr-login.md` (Zalo PC 26.11.20 via zalo-for-linux, QR login).
The sections below are left as written; these notes take precedence.

- **`zpw_type` is 25 on the wire** (§2.1): `type=25`, `zpw_type=25` and the UA
  `ZaloPC-linux-25v698`. zalo-for-linux's `patch-db-cross-v4.js` says the platform id
  may be switched to 23, but that rewrite was not in effect (main.js still has
  `case"LINUX":return 25;`).
- **Which calls carry `zpw_ver`/`zpw_type`** (§2.1, §4.1, Appendix A preamble): only
  post-login session calls (`keepalive`, `changefgtobg`) and the QoS upload (where
  `zpw_type` comes first). `getServerInfo`, `reqqr`, `getLoginInfo` and the QR polls send
  none; they use `type`/`client_version` in the signed fields. `getLoginInfo`'s query is
  exactly `zcid, zcid_ext, enc_ver, params, type, client_version, signkey, nretry`. No call
  has `imei` next to `zpw_ver`/`zpw_type`.
- **Field order**: `getServerInfo` sends `imei, type, client_version, computer_name,
  sp_mtn, bkt, signkey`. ParamCipher plaintexts are `JSON.stringify`ed in insertion order:
  reqqr `{language, client_time, imei, computer_name, logged_uids, self_g, qr_form}`,
  getLoginInfo `{imei, computer_name, language, ts}`. `sp_mtn`/`bkt` are -1 on a fresh
  profile and stored small integers afterwards (the getServerInfo answer has
  `setttings.features.dr_config.{supportMaintenance, bucketId}`).
- **Session cipher module id is build-specific** (§2.2): the bundle module is `z/wE` in
  the captured 26.11.20 build (previously read as `z0WU`); same shape, now also with
  `setDecryptKey` and `setUIN`. Search by `static encodeAES(e,t=0)`, not by module id.
- **getServerInfo answer** (§4.1 step 1): the settings key is spelled **`setttings`**
  (three t) there, but `settings` in getLoginInfo. getServerInfo has **no
  `zpw_service_map_new`**; it carries `zpw_service_map_v3` (lists of URLs, mostly with a
  trailing `/`), `zpw_ws`, `zpw_chts_new`, `zpw_ctrs_new`, `zpw_conf`.
- **QR polls** (§4.1 steps 4 and 5): scan "still waiting" is HTTP 408 with an empty body
  after a ~20 s server long-poll; a 408 uses up one of `qr_retry`, and running out
  rejects with -10. Confirm "still waiting" is HTTP 200 `{error:-10, errorMsg}` with no
  `error_code`; any non-success confirm answer is retried while `qr_retry` lasts, then
  rejected with `error`, else `error_code`. 18012 was not seen.
- **User agent** (§2.1 imei): the login and main windows use
  `ZaloPC-${process.platform}-${zpw_type}v${zpw_ver}`; the shared worker keeps Electron's
  default UA with a `Zalo/<ver>` token.
- **`aext` host** (§1.1): the hard-coded `aextra-wpa.chat.zalo.me` fallback is not the
  host in the captured `zpw_service_map_v3.aext`.

From `capture-2026-12-06-web-1-ws.md` §2 (Zalo Web, websocket):

- **Websocket payloads** (§3.1–3.2): compressed frames are **gzip** (`1f 8b`, 72 of 72),
  not zlib; encrypt 0 `data` is a JSON *string* holding an inner envelope; every decoded
  body is again `{error_code, error_message, data}`; the cmd 2 pong (`{eventId}`) and the
  cmd 4 reply (`{}`) have no envelope; cmd 4 goes out as **subCmd 1** `{at, reqId}`, not
  subCmd 2 (`KEEP_ACTIVE`); after AUTHEN the client pulls the queues listed in its `data`
  (`qCmds`/`ctrl_qCmds`: 510/1, 511/1, 515/0, 517/0, 518/0, 603/1, 610/1, 611/1).

## Where the code lives

| Short name | File (under `app/`) | Role |
|---|---|---|
| **DLMS** | `pc-dist/lazy/default-login-main-startup-shared-worker.459bb6df1994a71d701b.js` (17.5 MB) | Main renderer and worker logic: the API class, websocket, domain manager, config |
| **LS** | `pc-dist/lazy/login-startup.6f46af623c5aca11a149.js` | Login UI and QR flow, trusted-device hand-off |
| **MS** | `pc-dist/lazy/main-startup.37664a5491452dc8e034.js` | Post-login startup: trusted_device remote config, RenewSession module |
| **VLMS** | `pc-dist/lazy/vendors-login-main-startup-shared-worker.ba2f9f192d325eadbd6e.js` | Vendored code, including module `bhjE` (`zsecureSecrets`) and `5NUA` (hard-coded keys) |
| **TW** | `pc-dist/trust-worker.6ed8ac72dac5ca3df561.js` | Loads `libs/trusted_device_protocol_bg.*.wasm` |
| **SW** | `pc-dist/shared-worker.6ed8ac72dac5ca3df561.js` | Loads `libs/libzproto_wasm_bg.*.wasm` and `libzproto_backup_wasm_bg.*.wasm` |
| **main** | `main-dist/main.js` | Electron main: cookies, service-map bootstrap, client type/version |
| `compact-app-pc.*.js` | `pc-dist/` | The "compact" window. It holds a near-identical copy of the DLMS API class, so every DLMS finding also applies there. |

Offsets are **byte offsets** into the named file (`rg -ob`). They change with every
release, so each one comes with a unique search string. The patcher in
`zalo-for-linux/scripts/patches/` rewrites some bundles, but those edits do not touch
the code described here. To read context around an offset, print a window with
`dd if=FILE bs=1 skip=$((OFF-300)) count=900`.

---

## 1. Hosts and endpoints

### 1.1 How base URLs are chosen [C]

Hosts are **not** hard-coded per endpoint. Each endpoint has a *domain type*. A
domain manager resolves the type to the active host using the service map that the
server returns at login.

- Domain-type enum, module `pUq9` in DLMS @14664425, search `ALIAS:"alias",CHAT:"chat"`:
  `alias chat conversation file up_file(PHOTO) zcloud_up_file(PHOTO_ORIGINAL) friend friend_board group group_board group_poll label media_store media_store_send2me other_contact profile sp_contact sticker voice_call friendLan boards reaction auto_reply quick_message recent_search catalog group_cloud_message chat_e2e group_e2e qr_code sync_action push_act zcloud zfamily fallback_LP zimsg consent aext maintenance backuppcmobile emoji_stt ai_features banner`
- `mergeServicesMap_v3(map_new, map_v3)` @14671136. `map_v3[type]` is a **list of hosts**,
  and `map_new[type]` optionally picks the preferred one. One `r` object per type holds
  `domains[]`, `activeDomain` and `mainDomain`.
- Failover: `switchDomain(url)` runs on HTTP 4xx/5xx and rotates to the next host
  (at most once per 5 s). `getActiveDomain()` reverts to the main host after 300 s
  (`enable_swap_domain`).
- Hard-coded fallbacks inside the getters: `zcloud` → `https://zcld.chat.zalo.me`,
  `zfamily` → `https://zfml.chat.zalo.me`, `zimsg` → `https://zimsg.chat.zalo.me`,
  `consent` → `https://consent.zalo.me`, `aext` → `https://aextra-wpa.chat.zalo.me`,
  `maintenance` → `https://maint.chat.zalo.me`, `backuppcmobile` → `https://bkpc2mb.zaloapp.com`.
  Dev and staging hosts: `dev-wpa.chat.zalo.me`, `staging-pcweb-wpa.chat.zalo.me`,
  `stg-wpa.chat.zalo.me`, `dev-wpa.api.zalo.me`.
- Service-map sources (both from the `getLoginInfo` response; see §4):
  `zpw_service_map_v3`, `zpw_service_map_new`, `zpw_ws` (websocket URLs),
  `zpw_chts_new` (chat long-poll URLs), `zpw_ctrs_new` (control long-poll URLs),
  `zpw_conf` (`lp_msg_timeout`, `lp_ctl_timeout`). `setEndpoints(...)` at DLMS
  @11998979, search `c.default.setEndpoints(t.config.zpw_chts_new`.

### 1.2 Static default config [C]

DLMS @6986289, search `secretKey:"zpw_enk"`. Defaults are built from
`Ye = zdmapi || "zaloapp.com"`. The main process can pass `zdmapi` and `zauthdm` in
the renderer URL query.

- `authDomain = https://wpa.${Ye}`. Main's `DEFAULT_AUTH_DOMAIN:"https://wpa.zaloapp.com"`
  is in main.js, search `DEFAULT_AUTH_DOMAIN:`.
- Legacy per-service defaults, overridden by the service map:
  `chat-wpa.`, `sticker-wpa.`, `friend-wpa.`, `profile-wpa.`, `group-wpa.`, `files-wpa.`,
  `media-wpa.`, `voicecall-wpa.`, `convers-wpa.api.`, `groupboard-wpa.api.`, `label-wpa.api.`,
  `mediasend2me-wpa.api.`, `alias-wpa.api.`, `friendlan-wpa.api.`, `board-wpa.api.`,
  `spcontact-wpa.api.`, `group-cm.api.` (all `${Ye}`).
- `uinDomain = https://chat.${Ye}` (`GET /uin`), `cookieDomain = .${Ye}`,
  `apiLogout = https://id.${Ye}/account/logout`, `apiLoginOnAuth = https://id.${Ye}/account/login`.
- `apiType = 30` (web) / `31` (embed) and `apiVersion = 698` are the bundle defaults.
  The **desktop overrides them** from the URL query (`type`, `client_version`; see §2.1).

### 1.3 Endpoint ↔ commandId table [C]

DLMS module `675T` @~2804000, search `"commandId-manager"` (@2831646). This is the
authoritative map `commandId → {domainType, path}`, with **426 entries** (Appendix A).
The commandId is used for QoS/stat logging (`zcommandId` on the request config). **[I]**
It is not sent on the wire. Extra entries:
`12702 ZINGMP3 /zdl/service_map_pc.bin`, `12390 ZNOISE /api/znoise`
(`https://zwid.api.zalo.me/api/znoise`), `99100 CHATPOLLING /`, `99101 CTRLPOLLING /`.

The API class itself is DLMS module `fBUP` (≈12318000–12459000, search
`createZLogger("API")`). About 370 static methods name their endpoints.

### 1.4 Grouped by purpose (summary; full list in Appendix A)

| Purpose | Domain type | Key paths |
|---|---|---|
| Login, account, register | AUTH (`authDomain`) | `/api/login/{reqqr,getLoginInfo,getServerInfo,loginByPasswv2,getCaptcha,logOut,chkUpdate,setting,hasNewMsg,actlistv2,migrateSS,ssoSyncMp3}`, `/api/v2/login/logOut`, `/api/register/*`, `/api/update/{profile,password,setting/2FA,checkHasPassword}`, `/api/setting/{me,update,rating}`, `/api/feedback`, `/api/enterprise/login/emailPassword` |
| Session extras | `aext` | `/api/exta/rnw` (renew session), `/api/devices/linked`, `/api/session/kickout-info` |
| Maintenance | `maintenance` | `/api/chk` |
| 1:1 messaging | `chat` | `/api/message/{sms,link,contact,sticker,quote,delete,deleteconver,undo,multi_undo,typing,seen,seenv2,delivered,deliveredv2,fetchImportant,getStatusMsg}`, `/keepalive`, `/api/preloadconvers/get-last-seen` |
| Group messaging and admin | `group` | `/api/group/{sendmsg,sendlink,mention,quote,forward,mforward,sticker,typing,seen,delivered,deletemsg,undomsg,history,getmg,getmg-v2,getlg/v4,getgi,create/v2,invite/v2,kickout,leave,disperse,updateinfo,upavatar,setting/update,admins/*,blockedmems/*,link/*,pending-mems/*,inv-box/*,change-owner,upgrade/community}` |
| Files and media upload | `file` / `up_file` / `zcloud_up_file` | `/api/{message,group}/photo_original/{upload,send}`, `/api/{message,group}/upload/photo`, `/api/{message,group}/zcloud-upload/photo`, `/api/{message,group}/asyncfile/{upload,msg}`, `/api/{message,group}/video/{file,thumb}/upload`, `/api/{message,group}/voice/upload`, `/api/message/{photo,sharefile,gif,upthumb,pull_mobile_msg,get_crossdb}`, `/api/transfer-sync-v2/request-sync` |
| Profile | `profile` | `/api/social/profile/{me,me-v2,update,avatar,ping,deactive,lastOnline,getmute,setmute,status,extra,mode}`, `/api/social/friend/{getfriends,getprofiles/v2,getminiprofiles,onlines}`, `/api/pinconvers/*`, `/api/hiddenconvers/*` |
| Friends | `friend` | `/api/friend/{sendreq,accept,reject,undo,remove,block,unblock,blocklistv2,profile/get,profile/multiget,search/by-user-name,recommendsv2/*,requested/list,context/multiget,mget-qr}` |
| Conversations | `conversation` | `/api/conv/*`, `/api/preloadconvers/get-last-msgs`, `/api/pinconvers/*`, `/api/hiddenconvers/*`, `/api/suggestconvers/list`; `/api/archivedchat/*` goes to `label` |
| Stickers, GIF | `sticker` | `/api/message/sticker/*`, `/api/message/giphy/*`, `/api/message/guggy/*`, `/api/message/effect/get`. CDN URL template: `https://api.${Ye}/api/emoticon/sticker/webpc?size=130&eid=` |
| Reactions | `reaction` | `/api/{message,group}/{reaction,react_seen}`, `/api/react/gLastSn` |
| Boards, polls, notes | `boards`, `group_board`, `group_poll`, `friend_board` | `/api/board/*`, `/api/poll/*` |
| E2EE | `chat_e2e`, `group_e2e` | `/api/e2ee/pc/{message,group}/*`, `/api/e2ee/pc/t/{message,group}/{seen,delivered}` |
| Cloud messages | `group_cloud_message` | `/api/cm/{getoldv2,getrecentv2,rgetv2,getpath,mget,pc/dl}` |
| Calls | `voice_call` | `/api/voicecall/*` (1:1 and group signalling, 29 paths) |
| Misc | various | `alias`, `label` (`/api/convlabel/*`, `/api/archivedchat/*`), `quick_message`, `auto_reply`, `catalog` (`/api/prodcatalog/*`), `recent_search`, `friendLan` (`/api/lan/*`), `fallback_LP` (`/api/flp/sn`), `zimsg` (`/api/transfer/*`, payments), `emoji_stt` (`/api/v1/emoji-status/*`), `ai_features` (`/api/aifeatures/*`), `banner` (`/api/banner/v1/info`), `backuppcmobile` (`/api/backuppc2mb/upload`) |
| QoS, logs | `qos_setting.apiUrl` | `${apiUrl}/actionlog?zpw_type=&zpw_ver=&viewerkey=` (DLMS @4978255). Main also logs to `https://zlog.zingmp3.vn`, `https://zlog.zing.vn` (`/api/tr/nw`). Sentry: `https://sentrypc.api.zalo.me/api/` |

### 1.5 Non-API hosts seen [C]

- Service-map bootstrap (main.js @~2726394, search `service_map_pc.bin`): a GET of
  `<base>/service_map_pc.bin` over the mirror list `https://srv.mp3.zing.vn/zdl`,
  `https://zaloapp.com/zdl`, `https://mp3.zing.vn/zdl`, `https://n.zing.vn/zdl`,
  `https://srv.zaloapp.com/zdl`, `https://srv.zingmp3.vn/zdl`, `https://srv.zconf.me/zdl`,
  `https://srv.adtima.vn/zdl`, `https://srv.dlfl.info/zdl`, `https://srv.zmap.app`.
  It is saved as `userData/zsvm.bin`. **[I]** The payload is decrypted with
  `zsecureSecrets().getGenServicesDecode/DecryptAesKey` and supplies fallback auth/API
  domains (`zdmapi`, `wpa`) when the default domain is blocked. This is the
  anti-censorship path. Query params: `zpw_ver, zpw_type, imei, computer_name`.
- CDN and static: `stc-chat.zdn.vn` (static images), `res-zalo.zadn.vn`, `res.zalo.zdn.vn`,
  `res-zaloapp.zadn.vn`, `res-download-pc.zadn.vn`, `res-update-pc.zadn.vn` (updates),
  avatars `s120-ava-talk.zadn.vn` / `s120.avatar.talk.zdn.vn`, covers `cover(-)talk.*`,
  voice `cache.voice.talk.zdn.vn`, `f*-voice-*.zdn.vn`, files `f*-group-zf*.zdn.vn`,
  `f*-zpg-r.zdn.vn`, photos `f*-zpcloud.zdn.vn/jxl`, `link.photo.talk.zdn.vn/photolink`,
  zinstant `zinst-stc.zadn.vn`, `zalo-zinstant.zadn.vn`, QR logo `logo-mapps.zdn.vn`.
  The `*.zdn.vn` / `*.zadn.vn` hosts are download targets whose URLs arrive inside
  message payloads.

---

## 2. Request building

### 2.1 Common query params [C]

- `_getCommonParams()` returns `zpw_ver=<apiVersion>&zpw_type=<apiType>`. Source is `oe={zpw_ver,zpw_type}`;
  search `oe={zpw_ver:i.default.apiVersion,zpw_type:i.default.apiType}`. Nearly every
  call appends `?zpw_ver=..&zpw_type=..` and then `&params=<enc>`.
- **zpw_type (desktop)**: main.js module `iqBP`, search `case"LINUX":return 25`:
  DARWIN=23, WIN32=24, LINUX=25. **zpw_ver** = `getClientVersion(){return 698}`.
  The renderer receives them as URL query `type`/`client_version` and stores them in
  localStorage (`sh_zpw_type`, `sh_zpw_ver`). Note: zalo-for-linux's
  `patch-db-cross-v4.js` says it may rewrite LINUX→23 (pretends to be macOS), but the
  extracted main.js still reads 25, and the 2026-12-06 capture shows 25 on the wire.
- **imei** (client id): `getZaloClientID()` (DLMS @16754608) returns
  localStorage `z_uuid`. If it is missing, the client generates
  `generateUUID() + "-" + md5(navigator.userAgent)`, where the UUID is v4-ish and built
  from time plus `Math.random`. The main process passes it through as query `imei`, and
  the renderer then stores `z_uuid`. **[I]** It stays stable per install.
- `computer_name` = `os.hostname()` (`te=$znode.os.hostname()`).
- Long-poll and WS URLs also carry `&t=<ms>` or `&ts=<unix>`.
- Cookies: every request is `withCredentials:true`. The session cookie is **`zpw_sek`**
  (§5).
- POST bodies use `Content-Type: application/x-www-form-urlencoded` with the body
  `params=<urlenc(enc)>` (`_post`, search `static _post(e,t,n,a,s,i=!1,o=null)`).

### 2.2 Session encryption of `params` (post-login) [C]

`z0WU` utility class, DLMS @16702191, search `static encodeAES(e,t=0)`. It uses CryptoJS.
The module id is build-specific: the captured 26.11.20 build has it as `z/wE`.

```
key  = base64decode(zpw_enk)          // from getLoginInfo response (decryptKey)
enc  = base64( AES-CBC(key, iv=00*16, PKCS7, utf8(JSON.stringify(obj))) )
query/body: params=encodeURIComponent(enc)
```

Responses use the same scheme. JSON `{error_code, error_message, data}`; when
`error_code==0`, `data` is usually `base64(AES-CBC(zpw_enk, zero IV))` of a JSON string.
Decrypting is **left to each caller**: `JSON.parse(decodeAES(resp.data.data))`, with
`decodeURIComponent` applied first. About 23 call sites do this. `preParse(str, [keys])`
then quotes 64-bit ids (`uid`, `uidFrom`, …) before `JSON.parse`. Some endpoints
return plain JSON (`isJSONString` check). **[I]** Key length is 16 or 32 bytes,
depending on the server-issued `zpw_enk`. CryptoJS picks the AES variant from the key size.

Example (`sendZText`, DLMS @12371238):
`POST {chat}/api/message/sms?zpw_ver&zpw_type` with body
`params=enc({message, clientId, imei, toid, ...})`. The group variant uses
`{group}/api/group/sendmsg` with `grid`, `visibility`.
`getMe`: `GET {profile}/api/social/profile/me?zpw_ver&zpw_type&params=enc({avatar_size:160,imei})&os=<code>`.

### 2.3 Pre-login "ParamCipher" (encrypt_ver v2) [C]

Used for auth-domain calls made before a session exists (`reqqr`, `getLoginInfo`,
`loginByPasswv2`, `getCaptcha`, `loginEmailPassword`, register, Facebook…).
DLMS module `fBUP`, class `C` @12317715, search `ParamCipher error: not enough information`.
Primitive: `$znode.crypto.encrypt(data,"aes-256-cbc",key,iv=undefined,{key:"utf-8",…})`.
`iv` defaults to `Buffer.from("0"*32,"hex")`, a zero IV (see `main-dist/preload-sqlite.js`
@88431, search `i=Buffer.from("0".repeat(32),"hex")`).

```
PARAM_KEY  = "3FC4F0D2AB50057BCE0D90D9187A22B1"   // zsecureSecrets().getParamCipherKey(), VLMS module 5NUA, utf-8 → 32 B
zcid       = UPPER(hex(AES-256-CBC(PARAM_KEY, iv=0, "<zpw_type>,<imei>,<Date.now()>")))
zcid_ext   = random hex string, 6..12 chars (Math.random().toString(16))
h          = UPPER(md5_hex(zcid_ext))
even(s)/odd(s) = chars at even/odd indexes
encryptKey = even(h)[0:8] + even(zcid)[0:12] + reverse(odd(zcid))[0:12]   // 32 ASCII chars → AES-256 key
encrypted_data = base64(AES-256-CBC(encryptKey(utf-8), iv=0, JSON.stringify(params)))
```

The request then sends `zcid, zcid_ext, enc_ver="v2", params=encrypted_data, type=<zpw_type>,
client_version=<zpw_ver>, signkey`. These are added as GET query (`_get`) or as a
form-urlencoded POST body.

- It is only active when `config.enable_encrypt_param` is true; otherwise the plain
  params are sent. After the first `getServerInfo`, the value is cached in localStorage.
- Response: `data.data` is `decodeAES(enk, base64, iv=0)`. Error **19000** means the
  server refuses encryption: the client turns `enable_encrypt_param` off and retries
  without it. Error **18060** = `INVALID_ENCRYPTION_PROTOCOL` (`decryptResp`).

**signkey** (`getSignKey(apiName, params)`, DLMS @12329199, search `let a="zsecure"+e`):
```
signkey = md5_hex("zsecure" + apiName + concat(values of params sorted by key))
```
The `params` here is the object that is actually sent: for the encrypted path that is
`{zcid, zcid_ext, enc_ver, params, type, client_version}`. `apiName` is a lower-case
tag: `reqqr`, `getlogininfo`, `getserverinfo`, `loginbypasswv2`, `getcaptcha`,
`loginemailpassword`, `verifyphone`, `fbauth`, …

**Password login** (`PasswordCipher`, class `y` next to `C`): it derives
`enk = even(UPPER(sha256_hex("9fc5vEW3-<phone>-<imei>-<salt8>")))[0:16] + reverse(odd(...))[0:16]`
and sends `password = base64(AES-256-CBC(enk, iv0, salt + reverse(password)))` plus `salt`.

### 2.4 Other hard-coded secrets (VLMS module `5NUA`, search `ZPC_SECRET_VALUES`) [C]

`getPasswordCipherKey`="9fc5vEW3", `getZsafeStorageKey`, `getGenServicesDecodeAesKey`,
`getGenServicesDecryptAesKey`, `getCallV2TransportAesKey`, `getTimeOnAppXorKey`,
`getLegacyNativeMigrationAesKey`, `getSyncV2TestPrivateKeys`, `getZlogModuleKey`,
`getMapApiKey`. These are not needed for basic messaging. For their values, read
`5NUA` directly.

---

## 3. Realtime transport

### 3.1 Websocket [C]

Socket class: DLMS ≈1195000–1215000, search `this._socket=new WebSocket(this._config.url+`&t=${e}`)` (@1205269).

- **URL**: `getSocketUrl()` (DLMS @12387135) returns
  `zpw_ws[idx] + "?" + "zpw_ver=..&zpw_type=.."`, and the socket class appends `&t=<Date.now()>`.
  `zpw_ws` is a list of `wss://` URLs from `getLoginInfo`. The client rotates the index
  on failure and resets it to 0 (`_rotateEndpoint`). The client sends no explicit auth
  frame; **[I]** auth comes from the `zpw_sek` cookie on the handshake.
- `binaryType = "arraybuffer"`. Config (`syncConfig`) comes from server settings
  `settings.features.socket`: `ping_interval`, `establish_timeout`, `close_timeout`,
  `retries`, `retries_round_2`, `enable_chat_socket`, `disable_lp`, `close_and_retry_codes`.

**Frame layout** (`_send` @1207854 and `_getHeader` @1197652; `W=!0` means little-endian):

```
offset 0  u8      version   (1)
offset 1  u16 LE  cmd
offset 3  u8      subCmd    (default 1)
offset 4  ...     payload = UTF-8 JSON (may be empty)
```

Outgoing payload: `JSON.stringify(data)`. Incoming payload: UTF-8 JSON
`{error_code, error_message?, key?, encrypt, data}`.

**Incoming decode** (`_onRawData`, `_decrypt` @1203538, `_decompress` @1203350):

| `encrypt` | meaning |
|---|---|
| 0 | `data` is already a JSON value; used as-is |
| 1 | `data` = base64 → **inflate (pako `inflate`; the server sends gzip)** → UTF-8 JSON |
| 2 | `data` = urldecode → base64 → **AES-GCM** decrypt → **inflate (gzip)** → UTF-8 JSON |
| 3 | AES-GCM decrypt as in 2, **no inflate** → UTF-8 JSON |

AES-GCM (WebCrypto): key = `base64decode(cipherKey)` (raw import), `iv = buf[0:16]`,
`additionalData = buf[16:32]`, `ciphertext‖tag = buf[32:]`, tagLength 128. Inputs
shorter than 48 bytes are rejected.

**cipherKey**: the first frame after connect is `cmd=1 (AUTHEN)`. Its JSON carries
`key`, which is stored as `this._cipherKey`. The rest of that frame goes through
`_processAuthData`, which sets `_authenticated=true`, emits `SOCKET_CONNECTED` and
flushes the pending sends. Frames sent before authentication are queued; PING frames
are dropped instead.

**Keepalive**:
- WS ping: `{version:1, cmd:2 (PING), subCmd:1 (KEEP_CONNECTION), data:{eventId:Date.now()}}`
  every `socket.ping_interval`. If no pong with the same `eventId` arrives within
  5 s, the client raises `PING_TIMEOUT` (5011) and reconnects. Source: `ping(e=!0){` @1204410.
- `PING_ACTIVE` cmd 4 / subCmd 2 (`KEEP_ACTIVE`) is a "lightweight" command.
- HTTP keepalive: `GET {chat}/keepalive?zpw_ver&zpw_type&params=enc({imei})` (cmd 11770)
  every `settings.keepalive.keepalive_duration` (default **120 s**). The timer resets
  on every chat-domain request. The response field `config_vesion` (sic) triggers a
  server-info refetch. A separate path posts `/api/social/profile/ping|deactive`
  (`time_deactive` 300 s).

**Retry**: per-error backoff tables from config (`retries[key].times/max`), then a
round-2 Fibonacci backoff, both with noise (`retry_noise_factor`). Local error codes
start at 5000 (`WSS_ERROR` 5001, `UNZIP` 5002, `KEY_INVALID` 5008, `DECRYPT_FAILED` 5009,
`PING_TIMEOUT` 5011 …). Server close codes include 3000 `NOT_AUTHENTICATED`,
3001 `READ_MAX_CONNECTION`, 3003 `KICK_CONNECTION`. Full reconnect logic: §3.4.

### 3.2 cmd / subCmd constants [C]

DLMS module `Qtro` @7612870, search `KEEP_CONNECTION:1,KEEP_ACTIVE:2`.

| cmd | name | | cmd | name |
|---|---|---|---|---|
| 1 | AUTHEN | | 570 | GET_MSG |
| 2 | PING (sub 1 KEEP_CONNECTION) | | 571 | PRELOAD |
| 4 | PING_ACTIVE (sub 2 KEEP_ACTIVE) | | 575 / 576 | GET_STATUS_MSG / _GROUP |
| 501 | PUSH_MSG_1_1 | | 577 | GET_LAST_DELIVER_SEEN |
| 502 | PUSH_STATUS_1_1 | | 578 | GET_LAST_SEEN_CHAT_CONTAINER |
| 504 | CLEAR_UNREADS_1_1 | | 590 / 591 / 592 | SYNC_MESSAGE REQUEST / ACK_DELETE_SYNC_SESSION / REQUEST_MOBILE_WAKE_UP |
| 521 | PUSH_MSG_GROUP | | 600 | CTRL_TESTING (also ERR_KICKOUT) |
| 522 | PUSH_STATUS_GROUP | | 601 / 602 / 603 / 604 | CTRL_PUSH_CTRL / CTRL_ACTION / CTRL_PULL_CTRL / CTRL_PULL_VOIP |
| 524 | CLEAR_UNREADS_GROUP | | 610 / 611 | CTRL_PULL_REACT / _BIG_GR |
| 530 | PUSH_LIST_INTERACTIVE_FILE | | 612 / 613 / 614 | CTRL_PUSH_REACT / PUSH_CLEAR_REACT / GET_LAST_SEEN_REACT |
| 532 | VERIFY_MSG | | 620 / 621 / 623 | CLOUD PUSH / NEED_VERIFY / DONE_MIGRATE |
| 533 | HAS_MSG | | 630–634 | BACKUP_MSG INIT / CREATE_SESSION / GET_METADATA / SIGNAL_RESTORE / GET_CONFIGS |
| 534 | PUSH_MISS_MSG | | 701 | GET_IN_APP_PAYMENT_LINK |
| 536 / 537 | SUBMIT / PULL_LIST_INTERACTIVE_FILE | | 800 | GET_MEDIA_UPLOAD_URL |
| 3000 | MAX_CONNECTION | | | |

E2EE signal commands (DLMS @3397096, search `SignalCommands:{INIT:`):
INIT `SUBMIT_BUNDLE 540, GET_BUNDLE 541, SUBMIT_PREKEYS 542, INIT_SESSION 543, ACK_INIT_SESSION 544, INIT_SESSION_MOBILE 545, ACK_GROUP_SESSIONS_STALE 546, DELETE_KEY 547, NOTIFY_DELETE_KEY 548, REQUEST_PREKEYS 549, ACK_PROCESS_INIT_GROUP_FAILED 559, CHECK_COMPATIBLE 560, INIT_SESSION_GROUP 561, CHECK_COMPATIBLE_GROUP 562, GET_LIST_USER_E2EE 563, GET_KEY_ID 564, DISABLE_E2EE 580, ENABLE_E2EE 581, DOWNGRADE_E2EE_GROUP 582, SESSION_OFFLINE 516, SESSION_OFFLINE_WEB 517, OFFLINE_ACK_ONE_ONE 518, OFFLINE_ACK_GROUP 519`;
MSG `RECEIVE_ONEONE 551, RECEIVE_GROUP 552, PUSH_MISS 535`; MSG_OFFLINE `RECEIVE_GROUP_OFFLINE 514`;
ACK `DONE_PROCESS_SESSION 545, SUBDEVICE_UNSUPPORT 550, DELIVER_SEEN_ONEONE 553, DELIVER_SEEN_GROUP 554, DELETE_QUEUE_ACK_ONEONE 557, DELETE_QUEUE_ACK_GROUP 558`.
Request/response commands that use `reqId` correlation are listed in `g` / `E` in the same module.

### 3.3 Long-poll fallback [C]

When `socket.enable_chat_socket` is off, or as a fallback, the client long-polls:

- Chat: `GET zpw_chts_new[i] + "/?zpw_ver..&zpw_type..&params=<enc>&ts=<unix>"`, cmd 99100,
  timeout `lp_msg_timeout` (default 30 s).
- Control: the same against `zpw_ctrs_new[i]`, cmd 99101, timeout `lp_ctl_timeout`.
- `/api/flp/sn` on `fallback_LP` (cmd 16228) reports or requests fallback LP.

Long-poll responses are decrypted with `decodeAES` (session key), then `preParse`
(search `preProcessChatMsgs(e,t=!1,n=!1){`).

### 3.4 Reconnect

Read from `pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js` (**CA**, 26.11.20). The
socket is a base class (search `this.caches=[1,2],this.maxItem=2e3`, @≈1351000) and the
app's subclass (search `_shouldCloseAndReconnect(e){return!!l.default.socket.close_and_retry_codes`,
@≈3478000). The defaults for `settings.features.socket` are at CA @≈8466300 (search
`kickout_on_max:!0,skip_message_on_swap`); the server's `getLoginInfo` settings override them.
The constants are at CA @≈9339700 (search `NOT_AUTHENTICATED:3e3,READ_MAX_CONNECTION:3001`).

**Default socket settings [C]**: `ping_interval` 60000 (the server sends 180000, capture web-1),
`establish_timeout` 15000, `timeout_authen` 15000 (open → AUTHEN), `close_timeout` 5000,
`ping_max_timeout` 300000, `retry_noise_factor` 0.2, `rotate_error_codes [5011, 5012, 4001]`,
`close_and_retry_codes [5008, 5007, 3003, 3000, 5014, 4002, 5015, 5016, 5017]`,
`reset_endpoint` 300000, `kickout_on_max` true, `logout_on_err_kick` true,
`enable_fallback_lp` true, `swap_back_socket_time` 900000.

**Retry tables [C]**: `retries` is keyed by retry key:

| Key | Delays | Max |
|---|---|---|
| `internal`, `cannot_reach_server`, `4001`, `3000`, `5001`, `5007`, `5008`, `5014`, `5015`, `5017` | 2, 3, 5, 8 s (the last step repeats) | 8 |
| `5011` (ping timeout) | 2, 3, 5, 8 s | 5 |
| `3002`, `no_network` | 2, 3, 5, 8 s / 3, 5, 8 s | none |
| `5012` (establish timeout) | 3 s | 5 |
| `5013` (missed pong, re-ping) | 1 s | 5 |
| `manual`, `interval_check`, `swap_endpoint`, `4002`, `5016` | 1 s | none |
| `system_resume` | 3 s | none |
| any key not in the table (e.g. `3003`) | 60 s (last of the built-in `[1e3,1e4,3e4,6e4]`) | none |

Each delay becomes `delay * (1 + noise * random + anomaly)`. The noise is
`retry_noise_factor * Math.random()`, so it only stretches the delay (by up to +20 %). The
anomaly term is a per-device error-rate heuristic, which zalor leaves out. Once a key
reaches its max, round 2 starts (`retries_round_2`, `_retryV2`): `fib(n) * multiple`,
where fib runs 1, 2, 3, 5, 8, … and the result is capped at `max`. `multiple` is 2 s for
most keys and 3 s for `default` and `5012`; `max` is 60 s. With `disable_lp` false (the
default), `_retry` stops instead and falls back to HTTP long polling (§3.3), then swaps
back to the socket after 15 min. Each counter resets when its error recovers:
`onErrorRecovery([...])` on open, on AUTHEN, and on a pong.

**Close codes [C]** (`_onClose`):
- 1006 (abnormal): if `pingGlobal()` (an internet check) succeeds, retry with key 4001.
  Otherwise mark the network down and run `startIntervalCheck` (every 10 s: if the
  socket is closed and `pingGlobal` succeeds, retry with `interval_check`).
- 1000: no retry ("receive normal close"). The client only closes with 1000 itself, and it
  sets `_retryAfterClose` first when it wants a reconnect.
- 1001–1015: retry with `internal`.
- Anything else goes to `_handleError(code)`. A code in `close_and_retry_codes` (**3000
  `NOT_AUTHENTICATED`, 3003 `KICK_CONNECTION`**, 4002, and the local 5007/5008/5014–5017)
  closes and retries with that code as the key. **So close 3000 and 3003 are retried, not
  terminal.** 3001 `READ_MAX_CONNECTION` is not in the list and has no case, so the
  socket class does not retry it. 3002 `NOT_FOUND_WORKER` retries with key 3002.

**cmd 3000 frame [C]** (`MAX_CONNECTION`, chat handler, search `receive cmd max connection, kickout!`):
the client logs "kickout" and, with `kickout_on_max` on, emits `shouldLogout: true`, so the
official app **logs out**. This is the "another session took over" case and is distinct
from close code 3000. A `600` `ERR_KICKOUT` `error_code` in a response also logs out
(`logout_on_err_kick`).

**Keepalive and health check [C]**: `startPingWss` pings right after AUTHEN, then every
`ping_interval`. `ping()` sends only when no ping is outstanding (`!this._pingTimer`) and
the socket is authenticated and OPEN. It arms a 5 s timer. A pong counts only if its
`eventId === _lastPing`. A missed pong raises 5011 `PING_TIMEOUT`, which first re-pings
through key 5013 (1 s apart, up to 5 times). Only when those run out does it close and
retry with 5011 (one of the rotate codes). The subclass's `ping()` also checks
`Date.now() - _lastPong > ping_max_timeout` (300 s, **wall clock**) while the socket is OPEN.
If so, it raises 5016 `ABNORMAL_STOP_PING`, which closes and retries after 1 s. After a
suspend, this check catches a socket that still looks open but is dead.

**Endpoint rotation [C]**: `getSocketUrl(rotate, reset)` keeps a module-level index into
`zpw_ws`: `rotate` advances it modulo the list length, and `reset` sets it to 0. The client
rotates only when a key in `rotate_error_codes` (5011 ping, 5012 establish, 4001 cannot
reach) has used up its round-one retries, and at most `total - 1` times. It then resets that
key's count. `reset_endpoint` (300 s) later, it goes back to index 0 and forces a reconnect
through key 4002 `SWAP_ENDPOINT_NUM`.

**Auth failures [C]**: AUTHEN with `error_code != 0`, or unparsable, gives 5007
`INVALID_AUTH_DATA`. A missing key gives 5008 `KEY_INVALID`. No AUTHEN within
`timeout_authen` gives 5015. All three close and retry with the 2/3/5/8 s table.
**The socket code never calls `getLoginInfo` or renews the session** [C, absence in the
socket class and subclass]. [I] An expired session therefore shows up through the HTTP
side (API error codes, kickout) or the long-poll fallback, not through the socket (§4.4).

**Queue resume [C, wire: capture web-1 §2.4]**: after every AUTHEN, the chat and control
handlers (`onAuthenticated`) pull the AUTHEN queues with the stored `lastId`. Pending
sends queued while closed are flushed (`_executePending`), but pings are dropped, not
queued.

When zalor saves that `lastId`, and what Zalo PC does, is in [`delivery.md`](./delivery.md).

**Network change and resume [C]** (`onNetworkChanged`, `onUserActiveChanged`):
- Network back from DISCONNECT: if the socket is closed, start at once (or, within 3 s of a
  resume, retry with `system_resume`). If it is open, ping.
- Network lost: `ping(false)`, which pings without arming the timeout.
- System UNLOCK_SCREEN/RESUME: if the socket is closed and the network is up, retry with
  `system_resume` (3 s). If it is open, ping as a health check.
- While SLEEP, retries are skipped.

**Live observation (zalor tail, 2026-12-06)**: twice, `tail` connected, pulled its queues,
and received cmd 3000 about 9 s after AUTHEN. [I] Another Web/PC session of the account was
online. Its close 3000 or 3003 is retried after 2–8 s (+ noise), and its new connection
takes the slot back. This matches the user's "disconnected without reconnect" report: a
desktop that treats close 3000/3003 as terminal, or that gets the cmd 3000 kick, stays
offline.

**zalor's implementation** (`crates/zalo-realtime`, `RetryPolicy`; `crates/zalor-backend/src/real/session/connection.rs`):

| Official | zalor | |
|---|---|---|
| 2/3/5/8 s, max 8, then round 2 fib × 2 s ≤ 60 s, noise +0–20 % | same, with one counter across keys that resets on AUTHEN | [C] → ported |
| close 3000/3003 close-and-retry; 3003 at 60 s | same; 3001 treated like 3003 (60 s) instead of never retrying | [C] / [I] for 3001 |
| close 1000 from the server: no retry | retried (the server should not send it; staying offline is worse) | deviation |
| cmd 3000 frame → logout | the client stops (`TakenOver`); the desktop keeps the account signed in and offers **Reconnect** | [C], softened |
| missed pong: 5 re-pings 1 s apart, then reconnect | same (`pong_retries`, `reping_delay`) | [C] → ported |
| `ping_max_timeout` 300 s by wall clock → reconnect | same (`StalePong`, immediate) | [C] → ported |
| rotate after round one of 5011/5012/4001 | rotate after `rotate_after` (2) consecutive endpoint failures (connect, refused upgrade, establish timeout, ping timeout, drop) | deviation, faster |
| back to endpoint 0 after 300 s with a forced reconnect | back to endpoint 0 on the next connect after 300 s; a working socket is not dropped | deviation |
| resume → retry after 3 s or ping | the desktop checks every 5 s for a wall-clock jump over 20 s beyond monotonic time, and then reconnects at once (`reconnect_now`) | [I] equivalent; Linux `CLOCK_MONOTONIC` stops in suspend |
| network-change events | none (no network monitor); the ping health check and the resume check cover it | gap |
| auth failure: retry, no session refresh | retry on the schedule, no refresh | [C] |
| fallback to long polling after max retries | not implemented; keeps retrying in round 2 | gap |

---

## 4. Login / QR flow (JS side)

### 4.1 Sequence [C unless marked]

1. **getServerInfo** (pre-login and after login): `GET {authDomain}/api/login/getServerInfo?imei&type&client_version&computer_name&sp_mtn&bkt[&theme_index][&viewerKey]&signkey`,
   with signkey name `getserverinfo` (plaintext, not ParamCipher). The response feeds
   server config: `settings` (features.socket, keepalive, authentication.trusted_device{self_g,qr_format_trust_device,logo_qr}, …), `qos_setting`, `zpw_service_map_v3`, `zpw_ws`, `zpw_chts_new`, `zpw_ctrs_new`, `zpw_conf`.
   DLMS @12331492. **[I]** The config-merging code at DLMS @6901229 (`zpw_service_map_v3:t.zpw_service_map_v3`) handles this response.
2. **reqqr**: `GET {authDomain}/api/login/reqqr` with ParamCipher params
   `{language, client_time, imei, computer_name, logged_uids, self_g, qr_form}` and
   signkey `reqqr`. Source: `static async getQRCode(` in DLMS. Response `data`
   (field mapper `Qe` in LS, search `chkWaitCfirm:null!==`):
   `base64_qr, chk_wait_scan, chk_wait_cfirm, qr_timeout, qr_retry, token_id, ntk, qr_cnt, uid, master_id, regen_qr`.
   Error `REQUEST_RATE_LIMIT_EXCEEDED` comes with `data.time_left`.
3. **Render QR**: `key_sync.genFirstQR(tokenId|qrCnt, base64_qr, self_g)`.
   - Old format: display `data:image/png;base64,<base64_qr>`, or self-render `qr_cnt`.
   - New trusted-device format (`qr_format_trust_device`): call
     `LinkingTrustService.createLinkingState()` and then
     `state.generateQr(token_id, uuid)`. **This is the wasm hand-off** (trust-worker).
4. **Wait for scan**: long-poll loop `gr(url, qr_timeout, qr_retry)`, where `url` is
   **`chk_wait_scan` (a full URL given by the server) + `&lang=vi|en`**.
   `getStatusQRCode(url, t)` is a plain `GET` with `timeout = qr_timeout*1000`, cookies
   on, and no extra params (DLMS @12388291). Results:
   - `error_code 0` with `data {avatar, display_name, link_data{enc_link_data, enc_link_hmac}}`:
     the phone has scanned. Then `key_sync.verifyDataWaitingScan(link_data)` calls
     `state.createCompanionLinkingProof(enc_link_data, enc_link_hmac)` (wasm) and
     stores `{encLinkingMetaData, encAccountSign, encDeviceSign, encPK = publicIdentityKey}`.
   - `-20`: a second-layer QR is needed. `genSecondQR(ntk|qr_cnt, base64_qr, regen_qr, uid, master_id, …)` either reuses or recreates the linking state.
   - `-21`: re-link failed, so `triggerClearRecordAfterQR2RelinkFailed()` runs.
   - `18010`, `408`: QR timeout.
5. **Wait for confirm**: the same loop on `key_sync.genUrlWaitingConfirm(chk_wait_cfirm)`.
   That function appends `&encLinkingMetaData=&encAccountSign=&encDeviceSign=&encPK=`
   (URL-encoded) when the trusted-device step finished. The success `data` holds
   `uid, dkey, zpw_sek, zpw_kt, profile{phonenum,…}, devices, needSyncMsg|sync_msg_info, cptch_cert`.
6. **Persist and hand-off** (LS, search `await $zelectron.setAppCookie(null!==(a=null==e?void 0:e.zpw_sek)`):
   - `SecureLocalStorage.init(uid, dkey)` (§5).
   - `$zelectron.setAppCookie(zpw_sek)` sets the cookie (§5).
   - `nr(e)`: if linking a trusted device, `completeLinkingDevice(devices, uid)` (wasm);
     otherwise it marks the TrustedIdentity `DORMANT`. Then `zpw_kt` is saved as the
     refresh token (`Core.RefreshToken` table, `{uid, encK:"", refreshToken}`).
7. **getLoginInfo** (on every app start with a cookie):
   `GET {authDomain}/api/login/getLoginInfo` with ParamCipher
   `{imei, computer_name, language, ts, [localIP,width,height], [info=pcinfo JSON], [source_install], …}`
   and signkey `getlogininfo` (DLMS @12332744). The response `data` provides **`zpw_enk`
   (session AES key)**, **`dkey`** (UIN, also the local-storage cipher key),
   `uid`, `phone_number`, `current_time`, `zpw_service_map_new`, `zpw_service_map_v3`,
   `zpw_ws`, `zpw_chts_new`, `zpw_ctrs_new`, `zpw_conf`, `settings`, `auth_ext_info`.
   Consumer: DLMS @10037983, search `decryptKey:e.data.data.zpw_enk`, then
   `setUIN`, `setDecryptKey`, `setEndpoints`, `mergeServicesMap_v3` (@11998979).

### 4.2 Session renewal and kickout [C]

- `renewSession(token)`: `POST {aext}/api/exta/rnw?zpw_ver&zpw_type` with body
  `params=enc({token: refreshToken, imei, computer_name})` (cmd 15301). The response
  `data` is session-decrypted into `{zpw_sek, token}`. The client then sets the cookie
  and saves the new refresh token. This runs at most once per 24 h and only near
  `authentication.end_ts` (search `Have been renew session in 24 hours`).
- `getDevicesList`: `GET {aext}/api/devices/linked?…&params=enc({imei})` (15302).
  `getKickoutInfo`: `/api/session/kickout-info` (15300).
- Logout: `{authDomain}/api/login/logOut` and `/api/v2/login/logOut`.

### 4.3 Where wasm is called (JS side only)

- LS module registering `"key_sync"` (search `registerSingleton(Object(n.define)("key_sync")`,
  LS @~32867): `genFirstQR`, `genSecondQR`, `verifyDataWaitingScan`, `genUrlWaitingConfirm`,
  `isLinkingTrustDevice`, `completeLinkingDevice`, `triggerClearRecordAfterQR2RelinkFailed`.
  It reaches the wasm through `B.c.LinkingTrustService`, `B.b.TrustProtocol.init()/terminate()`
  and `B.b.TrustStorage` (`setEncryptionAlgorithm`: 1 SAFE_STORAGE, 2 AES_256_GCM, 3 NOISE_BITWISE).
- TW loads `libs/trusted_device_protocol_bg.97af2bf5….wasm` (search `module_or_path:"libs/trusted_device_protocol_bg`).
  The exported getters, which use the wasm-bindgen naming, include
  `zprototrustcompanionlinkingdata_{linkingMetadata,accountSignature,deviceSignature,companionId,masterId,primaryPublicIdentityKey,linkingTimestamp}`,
  `zprototrustdevicelist_*`, `zprototrustcompaniondevice_*` and `zprotoed25519keypair_*`.
- **Resolved (2026-12-06):** `link_data.enc_link_data` is a base64 `LinkingDataProto`
  (plain protobuf, not encrypted) and `enc_link_hmac = HMAC-SHA256(linkingSecret,
  enc_link_data || primary_ik)`. `encLinkingMetaData`/`encAccountSign`/`encDeviceSign`
  are the proof's `linkingMetadata`/`accountSignature`/`deviceSignature`, and the QR
  text is `Z1@` + basE91. Details: `trusted_device_protocol.md` "Resolved"; port:
  `crates/zalo-sync::trust`. Sync V2 (§4.4) crypto is in `libzproto_wasm.md`
  "Resolved" and `crates/zalo-sync::sync`, so no wasm runtime is needed.
- MS: the `trusted_device` remote config (`force_trusted_device`, `disable_keychain_enc`,
  `enc_algorithm`, `time_window_keep_alive_on_expired` = 180000) drives the
  untrusted-device kickout (search `kickout by feature trusted device`).
- SW loads `libzproto_wasm_bg` and `libzproto_backup_wasm_bg`. **[I]** These handle
  sync-v2 and backup protos and are out of scope here.

### 4.4 Session expiry

How the official client finds out that the stored session is no longer valid, and what it
does. Read from CA `compact-app-pc.6ed8ac72dac5ca3df561.js` (26.11.20). Tags: **[C]** read in
the bundle, **[I]** inferred or a zalor design choice, **[?]** not found.

**Codes [C]** (constants at CA @≈1723739, search `xi=-69,Ui=600,Fi=102,Bi=112`):

| `error_code` | Official name | Meaning for the session |
|---|---|---|
| **600** | `ERR_KICKOUT` / `ERR_KICK_OUT` | Server ended the session ("force logout from server"). The response `data` may carry a kick-out object (`kickoutSrc`: 1 `OFFLINE_14D`, 2 `CHANGE_DEVICE`, 0 unknown; `need_delete_db`). |
| **102** | `ERR_SESSION_TIMEOUT` | Session no longer valid. From `getLoginInfo` it goes to the login screen; `checkauth` treats it like 600 (wait, then retry the auth, then give up). |
| -69 | `ERR_STOP_RETRY` | Not expiry in `checkauth` ("stop retrying", manual retry) and in the request retry timers (own schedule, jitter up to 10 min). The two polling fallbacks do send `shouldLogout` for it (see Websocket). |
| 112 | `ERR_SERVER_STOP` | Not expiry: server pausing. One retry after 5 s. |

`-1316` and other 4xx values do not appear in the bundle [?]: the official client has no code
for them, and HTTP status codes are not used to detect expiry (a status >= 400 is a network
failure for its retry logic).

**HTTP [C].**
- `getServerInfo` and `getLoginInfo` (the two "authenticate" calls) log `Server forced logout`
  and call `onKickoutSession(false, commandId, parseDataKickout(data))` when `error_code`
  is 600 (two copies: @8388210 and @17373565).
- The start-up path (@15074714): when `getLoginInfo` fails with `error_code` 600 **or 102**
  (and the error is not `ERR_NO_NETWORK` / `ERR_CONNECTION_TIMED_OUT`) it logs
  `core:getLoginInfo failed --> to login screen` and calls `onKickoutSession(true, -4, ...)`.
  A success whose body is unusable calls `onKickoutSession(true, -3)`.
- `checkauth` (module `hgAS`): on `ERR_STOP_RETRY` it stops retrying (manual retry); on
  `error_message` it shows a toast; on a nested `data.error_code` of 600 or 102 it waits and
  retries the auth. Network errors retry at 5 s, 30 s, 60 s.
- Other API calls have no per-call handling. [I] An expired session simply makes the next
  `getLoginInfo` fail, which is where the official client notices.

**Websocket [C].**
- **cmd 3000** frame (`MAX_CONNECTION`): "receive cmd max connection, kickout!"; with
  `kickout_on_max` the client logs out. This is the "another web/PC session took over" case
  and zalor keeps it separate: the banner "another Zalo Web/PC session took over" with
  "Reconnect" (§3.4). zalor does not log out on it.
- **Data error 600** on a socket frame (`_onDataError`, `logout_on_err_kick`): "force logout
  from server", `_handleKickout` sends `shouldLogout: true`. The long-poll and control-poll
  fallbacks do the same for 600, and for -69 they also send `shouldLogout`.
- **Close codes 3000 `NOT_AUTHENTICATED` and 3003 `KICK_CONNECTION` are retried** (§3.4), not
  treated as expiry. AUTHEN failures (5007, 5008, 5015) are retried on the 2/3/5/8 s table.
  The socket class never calls `getLoginInfo` and never reads the reason for a rejected
  AUTHEN, so the websocket alone cannot say "expired".

**What the app does [C].** `onKickoutSession` (class around @12347506): cancels a running sync
(`KICK_OUT_SESSION`), looks up the kick-out config for `kickoutSrc` and, when the platform
supports it, opens the `KICK_OUT` modal ("You have been logout" / "Phiên đăng nhập đã kết
thúc"); dismissing it, or having no config, runs `redirectToLogin`. `redirectToLogin` ends
any call, tracks the kick-out, deletes the local database when `need_delete_db` is set (else
only logs the user out: `LOG_OUT`), clears the session, and shows the login screen
(`$zlogin.login(...)`), which on PC is the QR login. For `OFFLINE_14D` it also sets
`z_session_expired_14days`.

**What zalor does [I].** The official client retries 5007/5008 and never looks at why,
so zalor adds a check on top, because it has no HTTP-side `getLoginInfo` poll that would notice:
1. `error_code` 600 and 102 in any envelope (outer or decrypted inner) become
   `zalo_client::Error::SessionExpired`. No other code does.
2. After 3 consecutive rejected realtime connections (AUTHEN with an error, HTTP 401/403 on
   the upgrade, close 3000), the realtime client makes one authenticated call (`me-v2`).
   Success means a transient glitch: it keeps retrying (and asks again after 3 more
   rejections). `SessionExpired` ends the client with `TerminalReason::SessionExpired`; any
   other failure (offline, 5xx) is inconclusive and retrying goes on. [I] 401/403 on the
   upgrade are guesses; the bundle does not say what an expired cookie gets there.
3. Any HTTP call of the signed-in account that fails with 600/102 stops the realtime client
   and the background tasks the same way (the official client would notice at the next
   `getLoginInfo`).
4. Desktop: a modal "Your session has expired. Please log in again." with a "Log in" button.
   The button forgets the stored session and shows the QR login; the chat cache is kept, and
   dropped only if a different account signs in. A takeover (cmd 3000) stays a separate
   banner with "Reconnect", and the account stays signed in.
5. CLI: `Session expired — run \`zalor login\`` on stderr and exit code 3 (1 for other
   failures, 2 for bad arguments).

Not verified against the live service: no session was invalidated for this. What an expired
`zpw_sek` returns from `getLoginInfo`, `getServerInfo` or the websocket upgrade is [I]
(600 or 102 from the official code paths above); to check, remove the device under "Linked
devices" in the phone's Zalo app and watch zalor's log.

---

## 5. Local storage

`userData` is `~/.config/ZaloData` on Linux. The layout below was observed on disk,
names only.

| What | Where | Notes |
|---|---|---|
| **Session cookie `zpw_sek`** | Electron partition `persist:zalo` → `ZaloData/Partitions/zalo/Cookies` (Chromium SQLite) | Set by main `setAppCookie` (main.js @554695, search `setAppCookie:async(e,t)=>`): `httpOnly, secure, sameSite=no_restriction`, expiry now + 7 d, written for domains **`zaloapp.com`, `zalo.me`, `chat.zalo.me`**. Main checks for a `zpw_sek` cookie at boot and loads either the main window or the login window (search `cookie found, load main`). [C] |
| Session AES key `zpw_enk` | **in memory only** | [I] Fetched again through `getLoginInfo` on every start, using the cookie. |
| Renderer localStorage | `Partitions/zalo/Local Storage/leveldb` | `SecureLocalStorage` (module `igA5`, search `SecureLocalStorage initialization failed`): shared keys are stored as `sh_<key>`, per-user keys as `<userScopedPrefix>_<key>`. Values marked "secure" are prefixed `z_ecrp_` and obfuscated with **`dkey`** as the key (the `init(uid, dkey)` step). Keys seen: `z_uuid` (imei, stored plain), `sh_zpw_type`, `sh_zpw_ver`, `sh_app_ver`, `z_recentp`, `z_recoun`, `z_reclogtype`, `quest_cert`, `captcha_cert`, `z_needSyncMsg`, `language`, `qos_url`, `viewerkey`, `LAST_TIME_RENEW_SESSION` (per user). [C] |
| Refresh token (`zpw_kt` / renew `token`) | `Core.RefreshToken` table `refresh_token {uid, encK, refreshToken}` | Field-level encryption is configured (`setAddEncryptFieldConfig`). [I] It lives in `Database/_production/Storage.db` or the IndexedDB fallback; the exact file is unconfirmed. |
| SQLite DBs | `ZaloData/Database/_production/` | Shared: `Storage.db`, `SecureLocalstorage.db` (async store of SecureLocalStorage), `Trust.db` (trusted-device identity/keys), `Qos.db`, `Encrypt/DBState.db`, `Migrate/Subjects.db`. Per user `<uid>/`: `MsgInfo.db`, `Meta.db`, `Media.db`, `Reaction.db`, `Res.db`, `Sync.db`, `E2ee.db`. Full-text search: `ZaloData/ftsm_<uid>.db`. Encryption state is tracked in `database-config.json` (`db-enc.*`). [C names / I contents] |
| IndexedDB (legacy/fallback) | `Partitions/zalo/IndexedDB` | Main references the `getIndexedDBFolder()` / backup dirs. [C] |
| electron-store style JSON | `ZaloData/config.json` (window size, theme, `major_version`, `db_version`, `zsvm_update_ts`, …), `database-config.json`, `migrate-config.json`, `sentry-config.json`, `zcall-config.json` | Contain no session secrets (key names only were checked). [C] |
| Service map cache | `ZaloData/zsvm.bin` | Encrypted text blob written by main `writeData` (search `"zsvm.bin"`). [C] |
| Trust paths | `ZaloData/trust_path/` | [I] Used by the TrustPath/TrustStore module in main (search `TrustPathRefLog`). |
| Legacy native-client import | `lastSession`, `device` files | `getIMEIFromNativeVersion` / `getSessionKeyFromNativeVersion` (main.js, search `getIMEIFromNativeVersion:function`). Migration only. [C] |

---

## 6. Minimal recipe for zalor [I]

1. Pick an imei (`uuid4 + "-" + md5(UA)`), `zpw_type` (24 or 25) and `zpw_ver=698`.
2. `getServerInfo` (signkey only).
3. `reqqr` (ParamCipher). Show `base64_qr` (old format; skip the trusted device by
   keeping `self_g=0`, `qr_form=0`). Long-poll `chk_wait_scan`, then `chk_wait_cfirm`.
   Keep `zpw_sek`, `dkey`, `zpw_kt`. The trusted-device path needs the wasm port.
4. `getLoginInfo` (ParamCipher, with the cookie `zpw_sek` sent to the auth/chat domains).
   Keep `zpw_enk` and the service maps.
5. Open `zpw_ws[0]?zpw_ver&zpw_type&t=`, read the cmd 1 key, ping cmd 2 every
   `ping_interval`, and decode frames as in §3.1.
6. Every other call: `{domain(type)}{path}?zpw_ver&zpw_type&params=AES-CBC(zpw_enk)`.
   Decrypt `data.data` the same way.

---

## Appendix A: commandId → path, by domain type

Extracted from DLMS module `675T` (search `"commandId-manager"`). The format is
`commandId \`path\``. Paths are relative to the active host of the domain type
(§1.1). Queries always carry `zpw_ver`/`zpw_type`, usually with `params`.

**AUTH (`config.authDomain`, default https://wpa.zaloapp.com, overridable by `zauthdm`)** (38)

11133 `/api/login/reqqr`, 11325 `/api/login/getCaptcha`, 11176 `/api/login/loginByPasswv2`, 11177 `/api/enterprise/login/emailPassword`, 11323 `/api/login/getServerInfo`, 12113 `/api/setting/me`, 12033 `/api/setting/update`, 12066 `/api/update/setting/2FA`, 11160 `/api/login/chkUpdate`, 11134 `/api/login/getLoginInfo`, 11135 `/api/login/logOut`, 11172 `/api/feedback`, 11322 `/api/login/getSupportCountry`, 11329 `/api/login/setting`, 11343 `/api/login/getFbAuthInfo`, 11341 `/api/login/fbAuth`, 11336 `/api/login/loginByFacebook`, 12601 `/api/login/loginByFacebookWithSecure`, 11330 `/api/register/verifyPhone`, 11347 `/api/register/verifyExt`, 11331 `/api/register/getActiveCodeBySms`, 11332 `/api/register/getActiveCodeByVoice`, 11337 `/api/login/getActiveCodeByZalo`, 11333 `/api/register/validateActiveCode`, 11338 `/api/login/linkFacebook`, 11334 `/api/update/profile`, 11335 `/api/update/password`, 12021 `/api/login/loginByResetPwd`, 12018 `/api/register/signUpWithPwd`, 11339 `/api/login/fblogout`, 11327 `/api/login/popup`, 11346 `/api/login/actlistv2`, 12110 `/api/setting/rating`, 12111 `/api/syncmsg/confirm`, 12600 `/api/login/ssoSyncMp3`, 12382 `/api/login/hasNewMsg`, 12019 `/api/update/checkHasPassword`, 11179 `/api/login/completeRemoveData`

**ZINSTANT_MSG (`zimsg`, default https://zimsg.chat.zalo.me)** (6)

15220 `/api/transfer/card`, 15306 `/api/transfer/create`, 15307 `/api/transfer/update`, 15308 `/api/transfer/delete`, 15309 `/api/transfer/conf`, 15298 `/api/transfer/list`

**`ALIAS`** (4)

12200 `/api/alias/list`, 12201 `/api/alias/update`, 12202 `/api/alias/remove`, 12205 `/api/alias/list/v2`

**`AUTO_REPLY`** (4)

12048 `/api/autoreply/list`, 12049 `/api/autoreply/create`, 12050 `/api/autoreply/update`, 12051 `/api/autoreply/delete`

**`BOARD`** (9)

12413 `/api/board/personal/todo/create`, 12414 `/api/board/personal/todo/update`, 12415 `/api/board/personal/delete`, 12416 `/api/board/personal/list`, 12418 `/api/board/personal/todo/status`, 12417 `/api/board/personal/get`, 12426 `/api/board/personal/todo/ding`, 12427 `/api/board/personal/todo/dingack`, 12603 `/api/board/personal/todo/verify`

**`CATALOG`** (11)

12040 `/api/prodcatalog/product/create`, 12041 `/api/prodcatalog/product/update`, 12042 `/api/prodcatalog/product/delete`, 12127 `/api/prodcatalog/product/mdelete`, 12039 `/api/prodcatalog/product/list`, 12057 `/api/prodcatalog/product/view`, 12073 `/api/prodcatalog/catalog/create`, 12078 `/api/prodcatalog/catalog/update`, 12079 `/api/prodcatalog/catalog/delete`, 12031 `/api/prodcatalog/catalog/register`, 12038 `/api/prodcatalog/catalog/list`

**`CHAT`** (18)

11153 `/api/message/delivered`, 12117 `/api/message/deliveredv2`, 11150 `/api/message/seen`, 12118 `/api/message/seenv2`, 12114 `/api/message/fetchImportant`, 11144 `/api/message/typing`, 11770 `/keepalive`, 11151 `/api/message/sms`, 11286 `/api/message/link`, 11774 `/api/message/contact`, 11154 `/api/message/sticker`, 11771 `/api/message/quote`, 11779 `/api/message/delete`, 11778 `/api/message/deleteconver`, 11281 `/api/message/undo`, 12115 `/api/message/multi_undo`, 12009 `/api/preloadconvers/get-last-seen`, 12016 `/api/message/getStatusMsg`

**`CHAT_E2EE`** (15)

16200 `/api/e2ee/pc/t/message/delivered`, 16201 `/api/e2ee/pc/t/message/seen`, 16009 `/api/e2ee/pc/message/delete`, 16010 `/api/e2ee/pc/message/deleteconver`, 16007 `/api/e2ee/pc/message/undo`, 16008 `/api/e2ee/pc/message/multi_undo`, 16000 `/api/e2ee/pc/message/sms`, 16003 `/api/e2ee/pc/message/quote`, 16002 `/api/e2ee/pc/message/link`, 16011 `/api/e2ee/pc/message/gif`, 16001 `/api/e2ee/pc/message/sticker`, 16004 `/api/e2ee/pc/message/photo`, 16005 `/api/e2ee/pc/message/file`, 16006 `/api/e2ee/pc/message/contact`, 16012 `/api/e2ee/pc/message/forward`

**`CHAT_E2EE_GROUP`** (16)

16203 `/api/e2ee/pc/t/group/delivered`, 16204 `/api/e2ee/pc/t/group/seen`, 16109 `/api/e2ee/pc/group/deleteMsg`, 16110 `/api/e2ee/pc/group/deleteConv`, 16107 `/api/e2ee/pc/group/undoMsg`, 16108 `/api/e2ee/pc/group/multiUndoMsg`, 16111 `/api/e2ee/pc/group/mention`, 16100 `/api/e2ee/pc/group/sms`, 16103 `/api/e2ee/pc/group/quote`, 16102 `/api/e2ee/pc/group/link`, 16113 `/api/e2ee/pc/group/gif`, 16101 `/api/e2ee/pc/group/sticker`, 16104 `/api/e2ee/pc/group/photo`, 16105 `/api/e2ee/pc/group/file`, 16106 `/api/e2ee/pc/group/contact`, 16112 `/api/e2ee/pc/group/forward`

**`CONVERSATION`** (15)

12011 `/api/conv/getUnreadMark`, 12013 `/api/conv/addUnreadMark`, 12014 `/api/conv/removeUnreadMark`, 12120 `/api/pinconvers/list`, 12121 `/api/pinconvers/update`, 12122 `/api/pinconvers/updatev2`, 11233 `/api/suggestconvers/list`, 10048 `/api/hiddenconvers/get-all`, 10049 `/api/hiddenconvers/add-remove`, 10050 `/api/hiddenconvers/update-pin`, 10051 `/api/hiddenconvers/reset`, 10053 `/api/preloadconvers/get-last-msgs`, 12022 `/api/conv/autodelete/getConvers`, 12023 `/api/conv/autodelete/updateConvers`, 12300 `/api/conv/cm/grOfl`

**`FILE`** (43)

11285 `/api/message/parselink`, 11293 `/api/message/upthumb`, 11818 `/api/group/forward`, 11199 `/api/message/forward`, 12442 `/api/group/mforward`, 11164 `/api/group/sendpt`, 11152 `/api/message/photo`, 11830 `/api/group/photo_url`, 11775 `/api/message/photo_url`, 12440 `/api/message/mforward`, 11292 `/api/message/gif`, 12094 `/api/message/renewlink`, 11194 `/api/group/gif`, 11148 `/api/message/voicemp3`, 11169 `/api/group/sendmp3`, 11146 `/api/message/sharefile_full`, 11191 `/api/group/sharefile_full`, 11145 `/api/message/sharefile`, 11190 `/api/group/sharefile`, 11819 `/api/profile/upavatar`, 11195 `/api/group/upavatar`, 13001 `/api/group/asyncfile/msg`, 11777 `/api/message/asyncfile/msg`, 11826 `/api/group/photo_original/send`, 11773 `/api/message/photo_original/send`, 12412 `/api/message/get_crossdb`, 12000 `/api/message/pull_mobile_msg`, 12700 `/api/message/cancel_pull_mobile_msg`, 12003 `/api/message/delete_snapshot_mobile_msg`, 12096 `/api/message/get_backupmsginfo`, 12400 `/api/message/scanurl`, 11820 `/api/group/photo_original/upload`, 11772 `/api/message/photo_original/upload`, 12036 `/api/product/upload/photo`, 13000 `/api/group/asyncfile/upload`, 11776 `/api/message/asyncfile/upload`, 12061 `/api/group/video/file/upload`, 12058 `/api/message/video/file/upload`, 12062 `/api/group/video/thumb/upload`, 12059 `/api/message/video/thumb/upload`, 12063 `/api/group/voice/upload`, 12060 `/api/message/voice/upload`, 12888 `/api/transfer-sync-v2/request-sync`

**`FRIEND`** (24)

11442 `/api/friend/context/multiget`, 11424 `/api/friend/sendreq`, 11423 `/api/friend/remove`, 11427 `/api/friend/accept`, 11428 `/api/friend/reject`, 11441 `/api/friend/undo`, 11430 `/api/friend/reqstatus`, 11439 `/api/friend/group/related`, 11432 `/api/friend/recommends/remove`, 11437 `/api/friend/recommendsv2/list`, 11438 `/api/friend/recommendsv2/remove`, 11422 `/api/friend/block`, 11433 `/api/friend/unblock`, 11429 `/api/friend/blocklistv2`, 11420 `/api/friend/profile/get`, 10004 `/api/friend/search/by-user-name`, 11440 `/api/friend/profile/multiget`, 11421 `/api/friend/closefr/update`, 12128 `/api/friend/mget-qr`, 12203 `/api/friend/requested/list`, 12204 `/api/friend/feed/block`, 12230 `/api/friend/last-read-contact-tab`, 12231 `/api/friend/read-contact-tab`, 12232 `/api/friend/recommendsv2/read-requests`

**`FRIEND_BOARD`** (4)

12067 `/api/friendboard/create`, 12065 `/api/friendboard/list`, 12068 `/api/friendboard/reorder`, 12069 `/api/friendboard/multi_unpin`

**`FRIEND_LAN`** (5)

12264 `/api/lan/status`, 12260 `/api/lan/friends`, 12263 `/api/lan/submit`, 12262 `/api/lan/leave`, 12261 `/api/lan/samemacs`

**`GROUP`** (57)

11161 `/api/group/getlg/v3`, 12027 `/api/group/getlg/v4`, 12028 `/api/group/getmg-v2`, 11162 `/api/group/getgi/v2`, 12607 `/api/group/userctx/multiget`, 11816 `/api/group/setting/update`, 11814 `/api/group/admins/add`, 11815 `/api/group/admins/remove`, 11811 `/api/group/blockedmems/list`, 11812 `/api/group/blockedmems/add`, 11813 `/api/group/blockedmems/remove`, 11189 `/api/group/leave`, 11185 `/api/group/create`, 12443 `/api/group/create/v2`, 11166 `/api/group/delivered`, 12119 `/api/group/deliveredv2`, 11167 `/api/group/seen`, 12124 `/api/group/seenv2`, 11188 `/api/group/updateinfo`, 11187 `/api/group/kickout`, 11186 `/api/group/invite`, 12444 `/api/group/invite/v2`, 11832 `/api/group/disperse`, 11163 `/api/group/sendmsg`, 11193 `/api/group/sendlink`, 11197 `/api/group/quote`, 11198 `/api/group/mention`, 11827 `/api/group/contact`, 11165 `/api/group/sticker`, 11829 `/api/group/topic/remove`, 11821 `/api/group/link/detail`, 11822 `/api/group/link/new`, 11823 `/api/group/link/disable`, 11824 `/api/group/link/ginfo`, 11825 `/api/group/link/join`, 10064 `/api/group/pending-mems/list`, 10065 `/api/group/pending-mems/review`, 11196 `/api/group/typing`, 11240 `/api/group/history`, 12407 `/api/group/analyse`, 11834 `/api/group/deletemsg`, 11835 `/api/group/deleteconver`, 11192 `/api/group/undomsg`, 12116 `/api/group/multi_undomsg`, 12604 `/api/group/getmg`, 12605 `/api/group/invite/multi`, 12606 `/api/group/kickout/multi`, 12017 `/api/group/getStatusMsg`, 10063 `/api/group/change-owner`, 12146 `/api/group/getlg/e2ee`, 12170 `/api/group/inv-box/list`, 12171 `/api/group/inv-box/mdel-inv`, 12172 `/api/group/inv-box/join`, 12173 `/api/group/inv-box/inv-info`, 12180 `/api/group/upgrade/community`, 12181 `/api/group/quota/community`, 12182 `/api/group/quota/members-comm`

**`GROUP_BOARD`** (22)

12140 `/api/board/list`, 12001 `/api/board/pin/list`, 12002 `/api/board/pin/update`, 12007 `/api/board/topic/createv2`, 12141 `/api/board/topic/create`, 12008 `/api/board/topic/updatev2`, 12142 `/api/board/topic/update`, 12143 `/api/board/topic/remove`, 12004 `/api/board/pinv2`, 12144 `/api/board/pin`, 12005 `/api/board/unpinv2`, 12145 `/api/board/unpin`, 12010 `/api/board/multi_unpin`, 12160 `/api/convlabel/update`, 12429 `/api/board/oneone/create`, 12430 `/api/board/oneone/update`, 12431 `/api/board/oneone/remove`, 12432 `/api/board/oneone/list`, 12425 `/api/board/listReminder`, 12087 `/api/board/topic/updateEventResponse`, 12086 `/api/board/topic/listResponseEvent`, 12088 `/api/board/topic/getReminder`

**`GROUP_CLOUD`** (6)

12507 `/api/cm/getoldv2`, 12506 `/api/cm/getrecentv2`, 12508 `/api/cm/rgetv2`, 12504 `/api/cm/getpath`, 12503 `/api/cm/mget`, 12509 `/api/cm/pc/dl`

**`GROUP_POLL`** (6)

12080 `/api/poll/create`, 12081 `/api/poll/detail`, 12083 `/api/poll/option/add`, 12084 `/api/poll/vote`, 12085 `/api/poll/share`, 12089 `/api/poll/end`

**`LABEL`** (4)

12160 `/api/convlabel/update`, 12161 `/api/convlabel/get`, 12076 `/api/archivedchat/list`, 12077 `/api/archivedchat/update`

The commandId table lists 12076/12077 under `CONVERSATION`, but the calls that use them
(`getListArchivedChat` / `updateListArchivedChat`, `PC@15617478`) build the URL from
`getLabelDomain()`, and the web sent `archivedchat/list` to the `label` host; they are listed
here so the generated table routes them there.

**`MEDIA_STORE`** (3)

11841 `/api/mediastore/list`, 11843 `/api/mediastore/preview`, 11842 `/api/mediastore/remove`

**`MEDIA_STORE_SEND2ME`** (3)

12220 `/api/media/oneone/list`, 12221 `/api/media/oneone/preview`, 12222 `/api/media/oneone/remove`

**`PHOTO`** (2)

12651 `/api/message/upload/photo`, 12652 `/api/group/upload/photo`

**`PHOTO_ORIGINAL`** (2)

12671 `/api/message/zcloud-upload/photo`, 12672 `/api/group/zcloud-upload/photo`

**`PROFILE`** (43)

11138 `/api/social/friend/verify`, 11137 `/api/social/friend/getfriends`, 12053 `/api/gid/encrypt`, 12054 `/api/gid/decrypt`, 12030 `/api/social/group/members`, 11141 `/api/social/friend/getclosedfriends`, 31582 `/api/social/profile/reportabuse`, 15295 `/api/report/abuse-v2`, 11140 `/api/social/friend/getprofiles/v2`, 11860 `/api/social/profile/avatar`, 12153 `/api/social/profile/avatar-url`, 11288 `/api/social/profile/setmute`, 11280 `/api/social/profile/getmute`, 11291 `/api/social/profile/status`, 12150 `/api/social/profile/verification/status`, 12151 `/api/social/ekyc/push-oa`, 12152 `/api/social/profile/biz-register-trial-v2`, 12390 `/api/znoise`, 11290 `/api/social/friend/onlines`, 11862 `/api/social/friend/phonebook`, 12428 `/api/social/friend/phonebook/v2`, 11289 `/api/social/profile/updatelang`, 11863 `/api/social/oa/convertid`, 11864 `/api/social/profile/extra`, 11865 `/api/social/profile/mode`, 11142 `/api/social/profile/ping`, 11143 `/api/social/profile/deactive`, 12090 `/api/social/profile/lastOnline`, 12012 `/api/social/profile/getrank`, 12074 `/api/social/friend/get-bizacc`, 12193 `/api/enterprise/profiles`, 11139 `/api/social/profile/me-v2`, 12075 `/api/social/profile/update`, 12072 `/api/social/friend/active-pcweb`, 12135 `/api/social/profile/changefgtobg`, 12130 `/api/social/profile/biz-register-trial`, 12131 `/api/social/profile/biz-off-remind`, 12134 `/api/social/friend/getminiprofiles`, 12451 `/api/social/avatar-list`, 12452 `/api/social/del-avatars`, 12453 `/api/social/reuse-avatar`, 12681 `/api/social/oa/block`, 12682 `/api/social/oa/unblock`

**`QUICK_MESSAGE`** (4)

12025 `/api/quickmessage/list`, 12029 `/api/quickmessage/create`, 12026 `/api/quickmessage/update`, 12032 `/api/quickmessage/delete`

**`REACTION`** (7)

12423 `/api/message/react_delivered`, 12424 `/api/group/react_delivered`, 12449 `/api/group/react_seen`, 12448 `/api/message/react_seen`, 12411 `/api/group/reaction`, 12410 `/api/message/reaction`, 12450 `/api/react/gLastSn`

**`RECENT_SEARCH`** (2)

12125 `/api/recentsearch/list`, 12126 `/api/recentsearch/update`

**`STICKER`** (24)

11742 `/api/message/effects`, 11155 `/api/message/sticker/category/list`, 12020 `/api/message/sticker/category/list/v2`, 11156 `/api/message/sticker/category/detail`, 11279 `/api/message/sticker/sticker_detail`, 11284 `/api/message/sticker/category/sticker_detail`, 11740 `/api/message/sticker/suggest/keywords`, 11741 `/api/message/sticker/suggest/stickers`, 12015 `/api/message/sticker/tenor/mapping`, 11743 `/api/message/effect/get`, 11747 `/api/message/sticker/search`, 11748 `/api/message/sticker/recommended`, 12190 `/api/message/sticker/ai/list`, 11745 `/api/message/sticker/personalized/list`, 11746 `/api/message/sticker/personalized/update`, 11749 `/api/message/guggy/default`, 11750 `/api/message/guggy/search`, 11751 `/api/message/sticker/suggestion`, 11294 `/api/message/giphy/cates`, 11295 `/api/message/giphy/gifs`, 11296 `/api/message/giphy/trending`, 11297 `/api/message/giphy/search`, 11298 `/api/message/giphy/dicts`, 11299 `/api/message/giphy/gifsbydict`

**`VOICE_CALL`** (29)

11300 `/api/voicecall/requestcall`, 11301 `/api/voicecall/request`, 11302 `/api/voicecall/ringring`, 11303 `/api/voicecall/answer`, 11304 `/api/voicecall/answerack`, 11305 `/api/voicecall/cancel`, 11306 `/api/voicecall/endcall`, 11307 `/api/voicecall/holdreq`, 11308 `/api/voicecall/holdresp`, 11309 `/api/voicecall/unholdreq`, 11310 `/api/voicecall/unholdresp`, 11311 `/api/voicecall/logendcall`, 12433 `/api/voicecall/group/requestcall`, 12434 `/api/voicecall/group/request`, 12435 `/api/voicecall/group/adduser`, 12436 `/api/voicecall/group/answer`, 12437 `/api/voicecall/group/cancel`, 12438 `/api/voicecall/group/endcall`, 12439 `/api/voicecall/group/ringring`, 12445 `/api/voicecall/group/state`, 12446 `/api/voicecall/group/finish`, 12447 `/api/voicecall/group/notify`, 12097 `/api/voicecall/group/ping`, 12098 `/api/voicecall/group/broadcast`, 12006 `/api/voicecall/conf`, 12056 `/api/voicecall/requestaudio2video`, 12064 `/api/voicecall/requestsharescreen`, 12043 `/api/voicecall/group/join`, 12044 `/api/voicecall/group/sharescreen`

