# `libzproto_backup_wasm` — backup encryption

Smallest of the three modules. A single `BackupCryptoSession` that streams
encrypt/decrypt over backup data chunks.

Evidence sources:

- WASM (WAT): `~/Projects/zalo-for-linux/wasm-wat/libzproto_backup_wasm_bg.042497d03f0f504b6b1444e25a7db0d9.wat`
- WASM binary: `~/Projects/zalo-for-linux/app/pc-dist/libs/libzproto_backup_wasm_bg.042497d03f0f504b6b1444e25a7db0d9.wasm`
- JS glue + API: `~/Projects/zalo-for-linux/app/pc-dist/shared-worker.6ed8ac72dac5ca3df561.js`

---

## 1. Exports

Export table at WAT lines 57150–57160.

| JS export | wasm func | wasm sig | Role |
|-----------|-----------|----------|------|
| `zprotoLoggerInitialize` | 134 | — | init |
| `zprotobackupcryptosession_new` | 89 | `(param i32 i32 i32 i32 i32 i32)` | construct session (id + key + nonce/salt) |
| `zprotobackupcryptosession_encryptMessage` | 40 | `(param i32 i32 i32 i32)` | encrypt one chunk |
| `zprotobackupcryptosession_decryptMessage` | 43 | `(param i32 i32 i32 i32)` | decrypt one chunk |
| `__wbg_zprotobackupcryptosession_free` | 49 | — | drop |

### High-level JS (`shared-worker.js`)

```
class BackupCryptoSession {
  start(backupId, keyB64, nonceB64)   // keyB64/nonceB64 base64-decoded, then proto.start()
  encryptData(data) -> proto.encryptMessage(backupId, data)
  decryptData(data) -> proto.decryptMessage(backupId, data)
}
```
(`start(e,t,s)` → `fromBase64(t)`, `fromBase64(s)` then `this.proto.start(e, key, nonce)`.)

---

## 2. Imports

40 `wbg` imports, standard wasm-bindgen. Capability: **RNG only** (`getRandomValues`,
`crypto`, `msCrypto`, `randomFillSync`, Node `require`/`process`). No fetch/Date.

---

## 3. Crates & algorithms

| Crate | Version | Evidence |
|-------|---------|----------|
| `cipher` | 0.4.4 | `.../cipher-0.4.4/src/stream.rs` + `StreamCipherError` |
| `generic-array` | 0.14.7 | path |
| `zeroize` | 1.8.2 | `.../zeroize-1.8.2` (key wiping) |
| `rand_core` | 0.6.4 | path |
| `once_cell` | 1.20.2 | path |
| `serde-wasm-bindgen` | 0.6.5 | path |
| `console_error_panic_hook` / `log-panics` / `backtrace` | 0.1.7 / 2.1.0 / 0.3.74 | paths |

**Cipher: ChaCha20 (stream).** Literal `expand 32-byte k` sigma constant + `cipher 0.4.4`
`StreamCipher` + `StreamCipherError`, no AES/GHASH. Keys are zeroized (`zeroize 1.8.2`).

Internal workspace path: `interfaces/backup/wasm/src/logger.rs`. Domain/version string:
**`zproto_backup_encryption_v1`**.

No protobuf: no prost decoder error strings here (unlike the other two modules). Backup
plaintext/ciphertext are raw byte chunks.

---

## 4. Data formats / strings

Confirmed strings: `zproto_backup_encryption_v1`, `"Ciphertext too short"`,
`"Crypto error: "`, `"Encryption error: "`, `"Decryption error: "`, `"Invalid Input: "`,
`"invalid key size: ... with size <...>"`, `"Encryption failed: "`, `"Decryption failed: "`,
`StreamCipherError`, `expand 32-byte k`.

Session is keyed by `(backupId, key, nonce/salt)`; `encryptMessage`/`decryptMessage` process
successive chunks under the stream cipher state.

---

## 5. Flow

**[C]** = code/strings, **[I]** = inferred.

1. **[C]** JS obtains a base64 `key` and `nonce/salt` for a `backupId` (source of these keys
   not in this module — comes from the account/backup-setup flow).
2. **[C]** `BackupCryptoSession.start(backupId, key, nonce)` → `zprotobackupcryptosession_new`
   initialises a ChaCha20 keystream tagged with `zproto_backup_encryption_v1`.
3. **[C]** Each chunk: `encryptData(bytes)` / `decryptData(bytes)` → ChaCha20 over the chunk;
   keys zeroized on drop.

---

## 6. Open questions / next steps

- Whether the two `new` byte args are (key, nonce) or (key, salt-for-KDF); and the nonce
  counter/chunking rule across `encryptMessage` calls. Instrument `start()` args to confirm.
- Integrity: no MAC/signature/AEAD tag is present in-module — confirm whether integrity is
  handled elsewhere (e.g. a signed manifest) or absent.
- Where the backup key is derived (likely from the account; capture backup-setup).
- Rust build order: ChaCha20 via `chacha20` crate keyed from the provided key, with the
  `zproto_backup_encryption_v1` domain tag; then the chunked encrypt/decrypt wrappers.

---

## Resolved (2026-12-06) — partial

Method as in `libzproto_wasm.md` "Resolved" (original wasm in Node, glue taken at
runtime from `shared-worker.js` module `dGpS`, memory scans). Not ported yet.

- **Constructor**: `new(server_key: string, salt: bytes, extra: JsValue|undefined)`;
  errors `server_key cannot be empty` / `salt cannot be empty`. Any key length is
  accepted, so the bytes are KDF input, not the cipher key. **[C]**
- **Cipher**: ChaCha20-Poly1305 (Poly1305 clamp masks in func 40), chunk =
  `nonce(12) || ct || tag(16)`, a fresh random nonce per chunk, the same key for every
  chunk of a session. **Integrity exists** (the §6 question). **[C]**
- **`zproto_backup_encryption_v1` is the AEAD associated data**, not a KDF label
  (fed to Poly1305 at WAT 3930; a chunk decrypts with exactly this AAD). **[C]**
- **Key**: `HKDF-SHA256-Expand(PRK, info = "zproto_backup_key_server_base_v1", 32)`
  (PRK found in memory; expand verified). **[C]** The extract step was not solved: PRK
  is not `HMAC(salt, server_key)` or any simple combination of `server_key`, `salt`
  and the embedded constant `ZPROTO_BACKUP_INTERNAL_SECRET_v1_9a8b7c6d` (func 51 calls
  the HKDF routine, func 42, twice). **Open.**
