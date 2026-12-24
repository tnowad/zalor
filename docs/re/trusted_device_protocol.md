# `trusted_device_protocol` — QR login & device trust

Reverse-engineering notes for the native Zalo Linux client (interoperability research on
the user's own copy). This module implements companion-device **QR linking**, **device-list
trust verification**, and the **Ed25519 identity keys** used by the login flow.

Evidence sources:

- WASM (WAT disasm): `~/Projects/zalo-for-linux/wasm-wat/trusted_device_protocol_bg.97af2bf51fb002cefc5a888e932bcab2.wat`
- WASM binary: `~/Projects/zalo-for-linux/app/pc-dist/libs/trusted_device_protocol_bg.97af2bf51fb002cefc5a888e932bcab2.wasm`
- JS glue + high-level API: `~/Projects/zalo-for-linux/app/pc-dist/trust-worker.6ed8ac72dac5ca3df561.js`
- Callers / flow: `~/Projects/zalo-for-linux/app/pc-dist/lazy/login-startup.6f46af623c5aca11a149.js`

Line numbers for the WAT refer to the file above (one data segment is a single long line,
so offsets inside it are quoted by the surrounding token rather than a column).

---

## 1. Exports (wasm-bindgen)

Export table is at WAT lines 139009–139068. Signatures below are the *lowered* wasm
signatures (wasm-bindgen turns a `&str`/`&[u8]` into a `ptr,len` pair, a return struct into a
leading ret-pointer, and a `u64`/`i64` timestamp into an `i64`). The high-level JS signatures
come from `trust-worker.js`.

### Free functions

| JS export | wasm func | wasm sig | Notes |
|-----------|-----------|----------|-------|
| `zprotoLoggerInitialize` | 269 | — | init `log`/`console_error_panic_hook` |
| `zprotoEd25519GenerateKeyPair` | 85 (`func 85`) | `(param i32)` → ret struct | returns `{publicKey, privateKey}` |
| `zprotoTrustGenerateLinkingSecretKey` | 249 | `(param i32)` → `ZprotoTrustLinkingSecretKey` | random linking secret |
| `zprotoTrustGenerateLinkingQr` | 72 | `(param i32 i32 i32 i32 i32 i32 i32 i64 i32 i32 i32)` | builds the QR string |
| `zprotoTrustGetRelinkId` | 75 | `(param i32 i32 i32 i32 i32 i32 i32 i64)` | derive relink id |
| `zprotoTrustCreateCompanionLinkingProof` | 70 | `(param i32 ×12)` | companion → primary proof |
| `zprotoTrustVerifyDeviceListFromStruct` | 67 | `(param i32 i32 i32 i32 i64 i32 i32)` | verify a JS device-list object |
| `zprotoTrustVerifyDeviceListFromBytes` | 77 | `(param i32 i32 i32 i32 i32 i64 i32 i32)` | verify serialized device list |
| `zprotoTrustVerifyTrustedIdentity` | 87 | `(param i32 i32 i32 i32 i32 i64)` | verify a companion identity |
| `zprotoTrustCheckExpiryTime` | 92 | `(param i32 i32 i32 i32 i32 i64)` | expiry check |

### Returned objects (opaque wasm-bindgen classes, with getters)

- `ZprotoEd25519KeyPair` → `publicKey`, `privateKey` (exports 139056–139057)
- `ZprotoTrustLinkingSecretKey` → `key`, `keySize` (139011, 139058)
- `ZprotoTrustCompanionLinkingData` → `masterId`, `companionId`, `linkingTimestamp`,
  `primaryPublicIdentityKey`, `linkingMetadata`, `accountSignature`, `deviceSignature`,
  `linkId` (139013–139019, 139060)
- `ZprotoTrustDeviceList` → `masterId`, `primaryPublicIdentityKey`, `data`, `timestamp`,
  `signature`, `isTrusted`, `verificationError` (139021–139027)
- `ZprotoTrustCompanionDevice` → `companionId`, `linkId`, `publicIdentityKey`, `platform`,
  `status`, `expiration`, `accountSignature`, `deviceSignature` (139029–139036)
- `ZprotoTrustDeviceListBytes` → `deviceListBytes`, `isTrusted`, `verificationError` (139038–139040)
- `ZprotoTrustVerifiedIdentityResult` → `companionIdentityKey`, `isTrusted`, `error` (139041, 139059, 139063)
- `ZprotoTrustCheckedExpirationResult` → `isExpired`, `remainingTime`, `companionDeviceStatus` (139043–139045)

### High-level JS API (`trust-worker.js`, the `TrustProtocol` singleton)

All methods are `async` and wrap a wasm call via `callWasmSafe` (traps disable WASM until
worker restart). Arg names reconstructed from the caller `login-startup.js`.

```
generateIdentityKeyPairAndLinkingSecret()
    -> { identityKeyPair:{publicKey,privateKey}, linkingSecretKey }

generateLinkingQR(publicIK, linkingSecretKey|undef, arg3, timestamp, platform, relinkId|undef)
    -> QR string                        // wasm export s.k = zprotoTrustGenerateLinkingQr
getRelinkId(primaryKey, publicIK, linkingSecret, linkingTimestamp)
    -> relinkId
createCompanionLinkingProof(publicIK, privateIK, linkingSecretKey, primaryLinkingData, arg5, platform)
    -> { linkId, masterId, companionId, linkingTimestamp, primaryPublicIdentityKey,
         linkingMetadata, accountSignature, deviceSignature }
verifyDeviceList(nativeDeviceList, primaryPublicIK, now, selfPublicIK)
    -> { data, isTrusted, verificationError }
verifyDeviceListBytes(bytes, primaryPublicIK, now, selfPublicIK)
    -> { masterId, primaryPublicIdentityKey, data:[CompanionDevice...], timestamp,
         signature, isTrusted, verificationError }
verifyIdentity(a, b, now)       -> { data:companionIdentityKey, isTrusted, verificationError }
checkExpiryTime(a, b, now)      -> { isExpired, remainingTime, companionDeviceStatus }
```

Confirmed call sites (`login-startup.js`):
- `generateQr(e,r)` → `TrustProtocol.generateLinkingQR(this.identityKeyPair.publicKey,
  this.relinkId?void 0:this.linkingSecretKey, e, r, this.currentPlatform,
  this.relinkId?this.relinkId:void 0)` (≈ offset 16829). `r` is `Date.now()`; QR string is
  then rendered with `serverConfig.logo_qr`.
- `createCompanionLinkingProof(e,r)` → `TrustProtocol.createCompanionLinkingProof(
  identityKeyPair.publicKey, identityKeyPair.privateKey, linkingSecretKey,
  wrap(decode(e)), wrap(decode(r)), currentPlatform)` (≈ 17257). `e`/`r` are base-decoded
  byte blobs received from the primary device.
- `getRelinkId(primaryKey, pubKey, linkingSecret, linkingTimestamp)` (≈ 24660, re-link path).
- `verifyDeviceList(qualifiedDeviceList, companionLinkingProof.primaryPublicIdentityKey,
  Date.now(), identityKeyPair.publicKey)` (≈ 19102); on `isTrusted` it saves to `TrustStorage`.

---

## 2. Imports (host functions)

66 `wbg` imports, all standard wasm-bindgen glue (WAT import table). The only *capability*
the host must provide beyond JS value plumbing is **randomness**:

- `__wbg_getRandomValues_b8f5dbd5f3995a9e`, `__wbg_crypto_574e78ad8b13b65f`,
  `__wbg_msCrypto_a61aeb35a24c1329`, `__wbg_randomFillSync_ac0988aba3254290`,
  `__wbg_require_60cc747a6bc5215a`, `__wbg_process_dc0fbacc7c1c06f7`,
  `__wbg_versions_c01dfd4722a88165`, `__wbg_node_905d3e251edff8a2`
  → this is the `rand_core`/`getrandom` backend: browser `crypto.getRandomValues`,
    IE `msCrypto`, or Node `require("crypto").randomFillSync`.

There are **no** `fetch`, `Date`, or timer imports — timestamps are passed in from JS as the
`i64` argument, and all networking happens in JS. The module is pure compute + RNG.

---

## 3. Crates & algorithms

From `/Users/lap16674/.cargo/registry/...` paths and panic strings in the data segments
(toolchain `1.83.0-aarch64-apple-darwin`, user `lap16674`):

| Crate | Version | Evidence | Role |
|-------|---------|----------|------|
| `curve25519-dalek` | 4.1.3 | `.../curve25519-dalek-4.1.3/src/{edwards,scalar,window}.rs` | Ed25519 signing + X25519 agreement |
| `base64` | 0.22.1 | `.../base64-0.22.1/src/...` | data encoding |
| `base91` | 0.1.0 | `.../base91-0.1.0` | **QR payload encoding (distinctive — only in this module)** |
| `bytes` | 1.11.1 | `.../bytes-1.11.1/src/bytes.rs` | prost buffer backing |
| `once_cell` | 1.21.3 | `.../once_cell-1.21.3/src/lib.rs` | lazy statics |
| `rand_core` | 0.6.4 | `.../rand_core-0.6.4/src/os.rs` | RNG |
| `serde-wasm-bindgen` | 0.6.5 | `.../serde-wasm-bindgen-0.6.5/src/lib.rs` | JS↔Rust struct marshalling |
| `console_error_panic_hook` | 0.1.7 | path | panic routing |
| `log-panics` | 2.1.0 | path | panic logging |
| `backtrace` | 0.3.74 | path | panic backtraces |

**Protobuf**: prost (not pulling its own path, but the decoder error strings are prost's:
`"invalid tag value: 0"`, `"invalid key value: "`, `"delimited length exceeded"`,
`"recursion limit reached"`, `"unexpected end group tag"`, `"invalid wire type: "`,
`VarintSixtyFourBitLengthDelimitedStartGroupEndGroupThirtyTwoBit`). `bytes 1.11.1` is prost's
runtime dependency.

**Crypto** (inferred from dalek + string evidence; no AEAD/stream-cipher strings here):
- **Ed25519** signatures — literal `ed25519` and `@ed25519` key-type tag, `curve25519-dalek`
  edwards/scalar modules, errors `"invalid account signature"`, `"invalid device signature"`,
  `"invalid signature detected"`.
- **X25519** agreement is present in the sibling messaging module; this module is
  sign/verify + MAC only (`"invalid linking MAC"`).
- Internal source path `rust/bridge/wasm/src/logger.rs` (Zalo's own workspace).

Keys are serialized with a **type prefix** (errors `"no key type identifier"`,
`"bad key type <...>"`, `"bad key length <...> for key with type <...>"`), i.e. a key blob is
`<type-tag><raw-bytes>` and `ed25519` is one tag.

---

## 4. Data formats

### Protobuf schema (field names from the data segment — see the `LinkingDataProto...`
run near the `ZaloTrusted`/`once_cell` strings)

```proto
message LinkingDataProto {
  bytes  linking_metadata   = ?;   // serialized LinkingMetadataProto
  bytes  account_signature  = ?;
  // linking_timestamp
}
message LinkingMetadataProto {
  ?      master_id          = ?;
  bytes  primary_ik_public  = ?;
  bytes  companion_ik_public= ?;
  ?      companion_id       = ?;
  ?      link_id            = ?;
  ?      platform           = ?;
}
message DeviceListProto {
  bytes  identity_key       = ?;
  repeated CompanionDataProto companion_list = ?;
  ?      timestamp          = ?;
  bytes  signature          = ?;
}
message CompanionDataProto { bytes data = ?; }   // data = serialized CompanionDeviceProto
message CompanionDeviceProto {
  ?      id                 = ?;
  ?      status             = ?;
  bytes  account_sig        = ?;
  bytes  device_sig         = ?;
  ?      expiration         = ?;
}
```

(Field numbers are not recoverable from strings alone — capture a real device-list blob to
assign tags; names/order above are confirmed from the literal data segment.)

### serde field paths (serde-wasm-bindgen deserialization context strings)

`linking_secret_key`, `linking_device_metadata.platform`, `primary_linking_data`,
`primary_linking_data.metadata`, `device_list`, `device_list.data`,
`companion_device.{device_type,device_status,platform,status}`.

### QR string format (confirmed strings, structure inferred)

Errors: `"invalid QR prefix"`, `"invalid QR format"`, `"unsuppored QR version <...>"` (sic),
`"invalid UTF8 string"`, `"invalid <...> data encoding"`. ⇒ QR text is
`<prefix><version-marker><base91-or-base64(LinkingDataProto)>`. `base91` is pulled only by
this module, so the QR body is most likely base91. The concrete prefix/version bytes are not
in the strings — capture one generated QR to confirm.

### Enums (confirmed from JS glue, `trust-worker.js`)

- **Platform**: `Mobile=0, Web=1, Pc=2`.
- **DeviceStatus**: `Null=-1, Stale=0, Active=1, Deactivated=2`.
- **Verification error codes** (`Object.freeze` table): `None=0, ParseIntError=7,
  TimeOverflow=8, InternalError=10, TrustInvalidKeySize=101, TrustInvalidKeyType=102,
  TrustUnknownAlgorithm=103, TrustInvalidQrUtf8Token=104, TrustInvalidQrPrefix=105,
  TrustInvalidQrFormat=106, TrustUnsupportedQrVersion=107, TrustInvalidDataEncoding=109,
  TrustInvalidLinkingMAC=111, TrustInvalidAccountSignature=112,
  TrustInvalidDeviceSignature=113, TrustInvalidDeviceStatus=114, TrustInvalidDeviceType=116,
  TrustInvalidInputDeviceListStruct=117, LinkingBridgeInvalidPrivateKeySign=201,
  LinkingBridgeBuildSessionFail=202, LinkingBridgeInvalidDataEncoding=203,
  LinkingBridgeInvalidSessionSignature=204, LinkingBridgeWrongSessionId=205,
  LinkingBridgeInvalidPublicKeySign=206, ...`. The `LinkingBridge*` series (201+) belongs to a
  session-handshake bridge between companion and primary (see `linkingbridge*` error run in
  the data segment: `invalidprivatekeysign / buildsessionfail / invaliddataencoding /
  invalidsessionsignature / wrongsessionid / invalidpublickeysign / encryptfail / decryptfail
  / sessionnotfound`).

---

## 5. Login / device-trust flow (companion = this Linux client)

Ordered reconstruction. **[C]** = confirmed by code/strings, **[I]** = inferred.

1. **[C]** On startup the client ensures an identity key:
   `generateIdentityKeyPairAndLinkingSecret()` → Ed25519 `{publicKey, privateKey}` +
   a random `linkingSecretKey`. Persisted in `TrustStorage`.
2. **[C]** For a fresh link the client builds a QR:
   `generateLinkingQR(publicIK, linkingSecretKey, arg3, Date.now(), Pc, undefined)` and
   renders it ("Gen QR1 new format"). The QR encodes a `LinkingDataProto`/metadata
   (base91) carrying the companion public IK + platform + timestamp.
   For a **re-link** (`relinkId` known) the QR carries `relinkId` instead of the secret, and
   `getRelinkId(primaryKey, pubKey, linkingSecret, linkingTimestamp)` is used.
3. **[I/server]** The **primary** (phone) scans the QR, talks to the Zalo server, and returns
   `primaryLinkingData` (the primary's identity + master/link ids) back to the companion via
   the server channel. (Transport unknown — needs capture.)
4. **[C]** Companion calls
   `createCompanionLinkingProof(pubIK, privIK, linkingSecretKey, primaryLinkingData, arg5, Pc)`
   → a signed `ZprotoTrustCompanionLinkingData` with `linkId, masterId, companionId,
   linkingTimestamp, primaryPublicIdentityKey, linkingMetadata, accountSignature,
   deviceSignature`. This proves the companion wants to join `masterId` and signs it.
5. **[I/server]** Companion uploads the proof; server registers the device and later pushes a
   signed **DeviceList** ("finalizing new DeviceList from server").
6. **[C]** Companion verifies the list:
   `verifyDeviceList(deviceList, primaryPublicIdentityKey, Date.now(), selfPublicIK)`.
   If `isTrusted`, the device list bytes are saved to the DB ("verify new DeviceList success.
   saving to DB..."). Verification checks the list `signature` against
   `primary_ik_public`, each `CompanionDeviceProto.{account_sig,device_sig}`, device
   `status`, and `expiration` (via `checkExpiryTime`).
7. **[C]** Thereafter, trusting a peer's identity is `verifyIdentity(...)`, and expiry is
   re-checked with `checkExpiryTime(...)` (returns `{isExpired, remainingTime,
   companionDeviceStatus}`).

---

## 6. Open questions / what to capture next

- **Protobuf field numbers** for all six messages — capture a real QR payload and a real
  device-list blob from the official client; decode with `protoc --decode_raw`.
- **QR prefix + version bytes** and whether the body is base91 vs base64.
- **`arg3` of `generateLinkingQR`** and **`arg5` of `createCompanionLinkingProof`** — likely a
  QR TTL/nonce and the primary's public key / session material; confirm by logging the JS
  args or by diffing two generated QRs.
- **Server transport**: how `primaryLinkingData` reaches the companion and how the proof is
  uploaded (websocket command vs HTTPS endpoint). The `LinkingBridge*` error codes (201–206+)
  suggest an encrypted companion↔primary **session** step that is not yet mapped — capture the
  network/websocket traffic during a real link.
- Suggested build order in Rust: (1) key-blob type-tag codec + Ed25519 via
  `ed25519-dalek`/`curve25519-dalek`; (2) the six prost messages; (3) QR encode/decode;
  (4) `createCompanionLinkingProof` signing; (5) device-list verification.

---

## Resolved (2026-12-06)

Method as in `libzproto_wasm.md` "Resolved": the original
`trusted_device_protocol_bg.97af2bf5….wasm` run in Node with the glue taken at runtime
from `trust-worker.js` (webpack module `Wxr4`), crafted inputs, memory scans, and
re-derivation. Port: `crates/zalo-sync` (`trust`, `proto`, `keys`); vectors in
`crates/zalo-sync/tests/vectors.json`. **[C]** confirmed, **[I]** inferred.

### Keys and signatures **[C]**

Same key format and signature scheme as the sync module: `0x05 || u` Curve25519 keys,
XEdDSA (libsignal variant, sign bit in byte 63). SHA-256 (func 71) for HMACs, SHA-512
(func 68) for signatures. The module has no cipher at all (no ChaCha/AES/Poly1305
constants): `enc_link_data` is plain protobuf, "enc" only means base64 on the wire.

### JS arguments **[C]**

- `generateLinkingQR(publicIK, linkingSecret|undefined, token, timestamp, platform, relinkId|undefined)`:
  `token` is the server's `token_id`/`qrCnt` string (`generateQr(e, now())` in
  `login-startup.js`), not a nonce; `timestamp` is an i64 (BigInt) in ms.
- `createCompanionLinkingProof(pubIK, privIK, linkingSecret, enc_link_data, enc_link_hmac, platform)`:
  arg4/arg5 are the base64-decoded `link_data.enc_link_data` / `enc_link_hmac` from
  `chk_wait_scan`.
- `getRelinkId(primaryIK, companionIK, linkingSecret, linkingTimestamp)`.

### QR **[C]**

`"Z" + "1" + "@" + basE91(LinkingQrProto)`. Func 72 formats four `Display` arguments:
a heap string `"Z"` (`i32.const 90`, WAT 43859), the static `u32` 1 at `0x10de14`, the
static `&str` `"@"` at `0x10de0c`, and the body. basE91 is the standard alphabet
(decode/re-encode of wasm output is byte-identical). The QR proto is encode-only in
the wasm (no field-name strings), so names below are ours; numbers are **[C]**:

```proto
message LinkingQrProto {
  string token          = 1;  // omitted when empty
  bytes  identity_key   = 2;  // companion IK (33)
  bytes  linking_secret = 3;  // 32 bytes; omitted for re-link
  uint64 timestamp      = 4;  // ms
  int32  device_type    = 5;  // wire 0 = Web, 1 = Pc (JS Platform minus 1)
  bytes  relink_id      = 6;  // re-link only
}
```

### Protobuf field numbers **[C]**

From the merge functions (LinkingDataProto/LinkingMetadataProto in func 70: dispatch
WAT 28389 and 28718; DeviceListProto/CompanionDeviceProto in func 69) and confirmed by
feeding crafted blobs to `VerifyDeviceListFromBytes`/`CreateCompanionLinkingProof`:

```proto
message LinkingDataProto {               // enc_link_data
  LinkingMetadataProto linking_metadata = 1;  // embedded message
  bytes   account_signature = 2;
  fixed64 linking_timestamp = 3;
}
message LinkingMetadataProto {
  string master_id           = 1;
  bytes  primary_ik_public   = 2;
  bytes  companion_ik_public = 3;
  uint32 companion_id        = 4;
  uint64 link_id             = 5;
  int32  platform            = 6;  // not decoded by the wasm; written by the companion
}
message DeviceListProto {
  string master_id = 1;
  bytes  identity_key = 2;               // primary IK
  repeated CompanionDataProto companion_list = 3;
  fixed64 timestamp = 4;
  bytes  signature = 5;
}
message CompanionDataProto { bytes data = 1; }  // serialised CompanionDeviceProto
message CompanionDeviceProto {
  uint32 id = 1;            // the wasm keeps only the low 8 bits (4000000001 -> 1)
  bytes  identity_key = 2;
  uint64 link_id = 3;
  int32  platform = 4;      // 0 Web, 1 Pc; anything else -> "invalid companion_device.device_type"
  int32  status = 5;        // 0 Stale, 1 Active; anything else -> "invalid companion_device.device_status"
  bytes  account_sig = 6;
  bytes  device_sig = 7;
  uint64 expiration = 8;    // ms
}
```

The §4 sketch was wrong in places: `LinkingDataProto` carries the metadata as a nested
message, the timestamps are `fixed64`, `platform` is in `LinkingMetadataProto` field 6
and in `CompanionDeviceProto` field 4, and `CompanionDeviceProto` also has
`identity_key`, `link_id` and `platform`.

### MAC, signatures, relink id **[C]**

All keys below are the tagged 33-byte form; protobuf parts are the canonical
re-encoding of the decoded message.

```text
enc_link_hmac  = HMAC-SHA256(linking_secret, enc_link_data || primary_ik)
account sig    = XEdDSA_primary("A1" || LinkingMetadataProto || companion_ik)        (WAT 31843)
device sig     = XEdDSA_companion("D2" || LinkingMetadataProto{.., platform} || companion_ik || primary_ik)  (func 82)
list sig       = XEdDSA_primary("L3" || master_id || primary_ik || le64(timestamp)
                                || CompanionDataProto_1 || CompanionDataProto_2 || ...)                       (func 102, WAT 83017)
relink_id      = HMAC-SHA256(linking_secret, le64(linking_timestamp) || companion_ik || primary_ik)
```

`companion_ik` in the account and device signatures is the caller's own key, not the
one inside the metadata (the wasm does not compare them). `linkingMetadata` returned
by the proof is the received metadata with `platform` set (Pc = 1). The device list
check reconstructs the metadata from the list (`master_id`, list `identity_key`, and
the entry's `identity_key`, `id`, `link_id`, `platform`) and verifies `device_sig`;
`account_sig` of list entries is not checked (garbage is accepted). Verification error
codes observed: 1 list signature, 4 companion device signature.

### Still open

- **LinkingBridge 201–206 handshake**: none of the exported functions reaches the
  `linkingbridge*` errors in this build; the strings and JS enum exist, but there is no
  entry point to observe. Unmapped.
- Device-list policy: when `DeviceListHasExpired` (2), `StaleCompanionDeviceHasExpired`
  (5) and `CompanionDeviceDoesNotExist` (6) fire (expiry windows, self-presence) was not
  derived; the Rust port returns the timestamps and leaves the policy to the caller.
- `verifyIdentity` / `checkExpiryTime` / `VerifyDeviceListFromStruct` were not analysed.
- Server transport (unchanged): `chk_wait_scan` returns `link_data{enc_link_data,
  enc_link_hmac}` (see `pc-network.md` §4.1); the proof goes back as
  `encLinkingMetaData/encAccountSign/encDeviceSign/encPK` on the confirm URL.

---

## Login flow in the QR login (bundle 26.12.10, 2026-12-18)

Read from the extracted Zalo PC 26.12.10 app (`app.asar` of the official macOS DMG; the
extraction steps are in `docs/re/README.md`, "Getting the bundle"). Offsets are line numbers
of the prettified file (`PC@<file>:<line>`, `prettier --print-width=100`); search strings are
given because the build hash changes with every release. **[B]** = read in the bundle, **[I]** =
inferred. None of this was seen on the wire: the captured servers had the three flags off.

Files: `LS` = `pc-dist/lazy/login-startup.*.js`, `DLS` = `pc-dist/lazy/default-login-startup-main-startup.*.js`,
`TW` = `pc-dist/trust-worker.*.js`.

### Switches **[B]**

`getServerInfo` `settings.authentication.trusted_device` (the web catalog spells the block
`authen`; zalor reads both) feeds `key_sync.mergeServerConfig` (`PC@LS:6778`, search
`qr_format_trust_device:`): `self_g`, `qr_format_trust_device`, `logo_qr` (each `== 1`), and
`Q(...)` takes `disable_keychain_enc` and `enc_algorithm` (1 safe storage, 2 AES-256-GCM,
3 noise bitwise: how the key store encrypts the private key, not on the wire). `reqqr` sends
`self_g = serverConfig.self_g ? 1 : 0` and `qr_form = qr_format_trust_device ? 1 : 0`
(`PC@LS:2400`, `getQRCode(...)` call in `g()`), so these are not constants.

### First QR (`genFirstQR`, `PC@LS:1370`) **[B]**

1. `!self_g`: the server's picture (`base64_qr`) is shown.
2. `self_g && !qr_format_trust_device`: the client draws `qr_cnt` itself (old format).
3. both on: `createLinkingState()` (no master id) then `generateQr(token_id, Date.now())` and
   the QR text is `Z1@` + basE91 (see "QR" above). The token is `token_id` here and `qr_cnt`
   in case 2. `logo_qr` only decides whether Zalo's logo is drawn in the middle.

`createLinkingState(masterId?)` (`PC@LS:1100`, search `async createLinkingState`): loads the
`LinkHistory` row by `masterId`, or the one with the newest `linkingTimestamp`; with a row it
loads the `TrustedIdentity` of that row's uid and, if its primary key and public key equal the
row's, makes a **re-link** state (stored key pair and linking secret, `relinkId =
getRelinkId(primaryKey, pubKey, secret, linkingTimestamp)`); on a mismatch it deletes both and
falls through to a **new** state (`generateIdentityKeyPairAndLinkingSecret`). `generateQr`
passes the linking secret only for a new link and `relinkId` only for a re-link
(`PC@LS:812`).

zalor differs in one point (`LinkingState::create`): without a `masterId` it takes the newest
link of the account known to be signing in only (its session expired, or is still stored), and
makes a new state when no account is known, such as after a sign-out. `trust.json` is kept for
every account of the computer, and a re-link QR names its link. What the server answers to a
new-link QR for an account it still has a link for is not verified: whether the old companion
entry stays in the account's device list, is replaced, or counts towards a limit is unknown.
zalor sends no call that removes a device. The switches that turn linking on were off in the
captures, and a second QR whose answer names a `master_id` still re-links from the stored link.
The device id (`device.json`) does not depend on any of this.

### Scan poll (`gr`, `PC@LS:2160`; `chk_wait_scan` + `&lang=`) **[B]**

| Answer | Action |
|---|---|
| `error_code 0` + `data{avatar, display_name, link_data{enc_link_data, enc_link_hmac}}` | `verifyDataWaitingScan`: only when both `link_data` strings are non-empty, `createCompanionLinkingProof(enc_link_data, enc_link_hmac)` (no state: throws "device linking state is corrupt"); the result is kept as `encLinkingMetaData` (base64 metadata), `encAccountSign`, `encDeviceSign`, `encPK` (our tagged public key), all standard base64 (`btoa`) |
| **-20** + `data` | second layer: `genSecondQR(ntk or qr_cnt, base64_qr, regen_qr, uid, master_id, forceSelf = qr_cnt && !ntk)`; the new `data` replaces the whole ticket (`chk_wait_scan`, `chk_wait_cfirm`, `qr_timeout`, `qr_retry`, `token_id`) and the scan poll restarts as "QR2" |
| **-21** | re-link refused: `triggerClearRecordAfterQR2RelinkFailed` deletes the `LinkHistory` of `_noiseIdOfQr2` (if any) and the page shows an error with "press to reload" |
| 18010, HTTP 408 | timeout (`STR_LOGIN_QR_PAGE_QR_TIMEOUT_ERROR`, "QR is timeout") |

A -20 with the data above is *not* a failure: the page shows the new code in place of the old
one, with no extra text (there is no `STR_TRUSTED_*` string for it; `STR_LOGIN_QR_PAGE_*` is
all the page has; the only `STR_TRUSTED_DEVICE_*` strings are the post-login "session will
expire in N hours, open Zalo on your phone" banner texts).

`genSecondQR` (`PC@LS:1431`): `forceSelf` -> draw `ntk`/`qr_cnt` (old format); else
`base64_qr` -> picture; else new format: clear the submitted proof, `qr2uid = qr1uid`; if the
answer's `uid` equals QR1's state uid and `master_id` equals the state's master id (known only
after a proof) then `regen_qr == 1` reuses the state for a fresh code, otherwise the history of
`uid` is deleted; then `createLinkingState(master_id)` and `generateQr(ntk || qr_cnt, now)`.

### Confirm poll and completion **[B]**

`genUrlWaitingConfirm(chk_wait_cfirm)` appends
`&encLinkingMetaData=&encAccountSign=&encDeviceSign=&encPK=` (each `encodeURIComponent`, i.e.
`+ / =` percent-encoded) when a proof was made. The success `data` then also has
`devices{masterId, encIdentity, lastUpdateTs, encSignature, companions[]}` with `companions[]
{id, linkId, encIdentity, platform, status, expireTs, encAccSign, encDeviceSign}` (`DLS`
`toQualifiedDeviceList`, search `lastUpdateTs`). `nr()` (`PC@LS:2105`): with a linking state it
requires `devices` ("Received device list NULL" otherwise) and calls
`completeLinkingDevice(devices, uid)`; a re-link whose `uid` differs from the stored uid throws
("do not match uid from server and uid relink"). `completeDeviceLink` (`PC@LS:891`) runs
`verifyDeviceList(list, primaryIK, now, selfPublicIK)` (the *struct* export, `TW`
`verifyDeviceList`) and on success `saveNewDeviceLink` stores the key pair, linking secret,
primary key (encrypted with the algorithm above), a `LinkHistory` row `{masterId, uid,
companionId, linkingSecret, identity, primaryIdentity, linkId, linkingTimestamp}` and the list
as an ACTIVE `TrustedIdentity`. Without a linking state (password or old QR login) the stored
identity of the uid is set DORMANT. Failure at any step ends the login. `getLoginInfo` is
unchanged. The `zpw_kt` refresh token is stored as for every login.

### Corrections to the sections above

- The "Server transport (unchanged)" line is right, and now complete: the proof goes on the
  confirm URL, the list comes back in the confirm `data.devices`; there is no other call.
- The struct export's `platform` follows the JS enum (`Mobile 0, Web 1, Pc 2`; wire = minus one
  for the two companion kinds), `status` is `0 Stale / 1 Active / 2 Deactivated` **[I]**: the
  struct path of the wasm was not run here. zalor builds the `DeviceListProto` from `devices`
  and verifies it with the existing byte-level code, trying the JS numbering first and the raw
  numbers second.
- A new link's QR1 is the key pair the confirm saves: the identity of QR2 is a different key
  pair unless QR1 was a re-link (`createLinkingState(master_id)` makes a new state). The proof
  and the list always belong to the state of the last QR shown.

### zalor

`zalo-client/src/login/trust.rs` (state, confirm params, list check, `TrustStore` =
`<data_dir>/trust.json`, 0600) and `login/qr.rs` (`QrEvent::SecondQr`, flags from
`getServerInfo`). The flow runs only with the `unverified-api` feature (both apps have it) and
only when the server turns the flags on; with them off, or without the feature, the classic
flow is unchanged and -20 is an error. Tests with answers shaped after the bundle:
`login/trust_flow_tests.rs`. Open: a live check with an account whose server enables
`qr_format_trust_device`; the struct numbering above; `logo_qr` is ignored; the stored private
key is not wrapped by the keyring (unlike the official `enc_algorithm`).
