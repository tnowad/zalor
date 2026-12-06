# `libzproto_wasm` — messaging / "sync2" protocol

Message encrypt/decrypt and the Ed25519 / X25519 primitives for the Zalo multi-device **sync**
channel (encrypting messages & metadata between the user's own linked devices).

Evidence sources:

- WASM (WAT): `~/Projects/zalo-for-linux/wasm-wat/libzproto_wasm_bg.5ea0fb2c9af4a45bc7882b71307b6f83.wat`
- WASM binary: `~/Projects/zalo-for-linux/app/pc-dist/libs/libzproto_wasm_bg.5ea0fb2c9af4a45bc7882b71307b6f83.wasm`
- JS glue + API: `~/Projects/zalo-for-linux/app/pc-dist/shared-worker.6ed8ac72dac5ca3df561.js`

---

## 1. Exports

Export table at WAT lines 112750–112790.

| JS export | wasm func | wasm sig | Role |
|-----------|-----------|----------|------|
| `zprotoLoggerInitialize` | 207 | — | init |
| `zprotoSync2GetSessionId` | 68 | `(param i32 ×7)` | 3 byte-array args → sessionId |
| `zprotoSync2CreateMetadataCipher` | 41 | `(param i32 ×13)` | build metadata cipher (encrypt side) |
| `zprotoSync2DecryptMetadata` | 43 | `(param i32 ×11)` | decrypt metadata |
| `zprotoSync2EncryptMessage` | 51 | `(param i32 ×5)` | 2 byte-array args → encrypted |
| `zprotoSync2DecryptMessage` | 57 | `(param i32 ×5)` | 2 byte-array args → decrypted |
| `zprotoEd25519GenerateKeyPair` | 82 | `(param i32)` | `{publicKey, privateKey}` |
| `zprotoEd25519DerivePublicKey` | 88 | `(param i32 i32 i32)` | priv → pub |
| `zprotoEd25519CalculateAgreement` | 83 | `(param i32 i32 i32 i32 i32)` | **X25519 DH** (priv, pub) → shared |
| `zprotoEd25519CalculateSignature` | 46 | `(param i32 i32 i32 i32 i32)` | sign(priv, msg) |
| `zprotoEd25519VerifySignature` | 92 | `(param i32 ×7)` | verify(pub, msg, sig) |

Opaque result classes with getters:

- `ZprotoSyncMessageEncrypted` → `sessionId`, `ciphertext`
- `ZprotoSyncMessageDecrypted` → `sessionId`, `plaintext`
- `ZprotoSyncMetadataEncrypted` → `sessionId`, `ciphertext`, `receiverIdentity`, `sessionRecord`
- `ZprotoSyncMetadataDecrypted` → `sessionId`, `plaintext`, `senderIdentity`, `sessionRecord`
- `ZprotoEd25519KeyPair` → `publicKey`, `privateKey`

### High-level JS (`shared-worker.js`)

`Sync2EncryptMessage(a,b)`/`Sync2DecryptMessage(a,b)` each take two byte arrays (e.g. session
key/record + payload) and return the opaque result; `Sync2GetSessionId(a,b,c)` takes three
byte arrays; `Sync2CreateMetadataCipher`/`Sync2DecryptMetadata` take many (identity keys,
session material, aad, payload). `Ed25519CalculateAgreement(priv,pub)` and
`Ed25519CalculateSignature(priv,msg)` return a sliced `Uint8Array`.

---

## 2. Imports

39 `wbg` imports, standard wasm-bindgen. Capability beyond value plumbing is **RNG only**:
`__wbg_getRandomValues_bcb4912f16000dc4`, `__wbg_crypto_ed58b8e10a292839`,
`__wbg_msCrypto_0a36e2ec3a343d26`, `__wbg_randomFillSync_ab2cfe79ebbf2740`,
`__wbg_require_79b1e9274cde3c87`, `__wbg_process_5c1d670bc53614b8`. No fetch/Date/timers.

---

## 3. Crates & algorithms

| Crate | Version | Evidence |
|-------|---------|----------|
| `curve25519-dalek` | 4.1.3 | `.../curve25519-dalek-4.1.3/src/{edwards,scalar,window}.rs` |
| `cipher` | 0.4.4 | `.../cipher-0.4.4/src/stream.rs` (StreamCipher trait) |
| `generic-array` | 0.14.7 | path |
| `base64` | 0.22.1 | path |
| `bytes` | 1.11.1 | path (prost runtime) |
| `rand_core` | 0.6.4 **and** 0.9.3 | `.../rand_core-0.6.4/src/os.rs`, `.../rand_core-0.9.3/src/block.rs` |
| `once_cell` | 1.20.2 | path |
| `serde-wasm-bindgen` | 0.6.5 | path |
| `console_error_panic_hook` / `log-panics` / `backtrace` | 0.1.7 / 2.1.0 / 0.3.74 | paths |

**Symmetric cipher: ChaCha20.** The data segment contains the literal
`expand 32-byte k` (the ChaCha/Salsa "sigma" constant) and uses
`cipher-0.4.4/src/stream.rs` (`StreamCipher`), with no `aes`/`ghash` markers. ⇒ a **ChaCha20
stream cipher**, keyed per session; message authenticity comes from the **Ed25519 signature**
carried in the metadata proto (there is no Poly1305/HMAC string), i.e. encrypt-then-sign
rather than an AEAD tag.

**Asymmetric: curve25519-dalek 4.1.3** — Ed25519 sign/verify (`zprotoEd25519*`) and X25519
`CalculateAgreement`. Keys carry the same `<type-tag>` prefix as the trust module
(`CurveError: no key type identifier`, `CurveError: bad key type <...>`, `ed25519`,
`curve25519`).

**KDF (inferred):** domain-separation labels `ZaloSyncKey`, `ZaloSyncMsgSecure`,
`ZaloTrustedSync` in the data segment are HKDF-style info strings. The hash crate does not
emit a path string (RustCrypto hash crates panic-free), so SHA-256/512 + HKDF is **inferred**,
not proven. curve25519-dalek's Ed25519 path implies SHA-512 is linked.

Internal workspace paths: `interfaces/sync/wasm/src/logger.rs`,
`protocols/sync/src/session/session_cipher.rs`.

---

## 4. Data formats

Protobuf messages (field names from the data segment):

```proto
message SessionProto {
  bytes session_id  = ?;
  bytes session_key = ?;
  bytes session_aad = ?;
}
message MetadataCipherProto {
  bytes ssk            = ?;   // "ssk too short" — a per-message/session signing/secret key
  bytes signature      = ?;   // Ed25519 signature over the payload
  bytes identity_key   = ?;
  bytes encrypted_data = ?;
  ?     version        = ?;
}
```

Error strings: `"Invalid version"`, `"Encrypted data too short"`, `"metadata ciphertext"`,
`"encrypted metadata too short"`, `"ssk too short"`, `"message ciphertext too short"`,
`"session record"`, `"invalid signature detected"`, `"invalid key size: ... with size <...>"`,
`"CryptoError: unknown <...> algorithm <...>"`, `"Encryption failed: "`,
`"Decryption failed: "`. prost decoder error strings are present
(`VarintSixtyFourBitLengthDelimited...`, `"invalid tag value: 0"`, etc).

---

## 5. Flow (message/metadata crypto)

**[C]** = from code/strings, **[I]** = inferred.

1. **[C]** Each linked device has an Ed25519 identity key (`zprotoEd25519GenerateKeyPair`).
2. **[I]** A pairwise **session** is established: X25519 `CalculateAgreement(ourPriv,
   theirPub)` → shared secret → HKDF with info `ZaloSyncKey`/`ZaloSyncMsgSecure` → ChaCha20
   key + aad. Session state is a `SessionProto {session_id, session_key, session_aad}` and is
   persisted ("session record").
3. **[C]** `Sync2GetSessionId(...)` derives/looks up the `session_id` from key material.
4. **[C]** Metadata encrypt: `Sync2CreateMetadataCipher(...)` → `MetadataCipherProto`
   containing `ssk`, Ed25519 `signature`, sender `identity_key`, `encrypted_data`, `version`;
   decrypt via `Sync2DecryptMetadata(...)`.
5. **[C]** Message body: `Sync2EncryptMessage(sessionMaterial, plaintext)` → `{sessionId,
   ciphertext}` (ChaCha20); `Sync2DecryptMessage(...)` reverses it and returns `{sessionId,
   plaintext}`.

---

## 6. Open questions / next steps

- Exact byte layout of each `Sync2*` argument (what each of the 3/13/11 lowered params maps to
  at the JS level). Confirm by logging the `shared-worker.js` call arguments at runtime.
- Confirm the **KDF** (hash + HKDF labels) and the ChaCha20 **nonce** derivation — not visible
  in strings; capture or instrument.
- Protobuf field numbers for `SessionProto` / `MetadataCipherProto`.
- Whether `ssk` is an ephemeral per-message key or a long-term sender key.
- Rust build order: (1) Ed25519/X25519 via dalek; (2) HKDF(SHA-?) with the Zalo labels;
  (3) ChaCha20 session cipher; (4) the two prost messages; (5) the `Sync2*` entry points.

---

## Resolved (2026-12-06)

Method: the original `libzproto_wasm_bg.5ea0fb2c….wasm` was run in Node with the
wasm-bindgen glue taken at runtime from the local `shared-worker.js` (webpack module
`Vox7`), with a logging/deterministic `crypto.getRandomValues`. Hypotheses were checked
by (a) decoding its outputs, (b) scanning its linear memory for keys after a call and
(c) re-deriving every value in Python/Rust. Static evidence is from the WAT (line
numbers below). Nothing from Zalo is committed; the Rust port is `crates/zalo-sync`
and its known-answer vectors (`tests/vectors.json`) come from the wasm.
**[C]** = confirmed by output equality or by the wasm accepting our output,
**[I]** = inferred.

### Corrections to §1–§5

- **The cipher is an AEAD.** `aead::Error` is the decrypt error text, and funcs 60
  (open) / 64 (seal) contain the Poly1305 clamp masks `0x3ffff03 / 0x3ffc0ff /
  0x3f03fff / 0x00fffff` (WAT 58311–58325, 62205–62219) and generate a 32-byte
  one-time key from block 0 before encrypting from block 1. It is RustCrypto
  `chacha20poly1305` (IETF ChaCha20-Poly1305, 12-byte nonce, 16-byte tag). **[C]**
  Signatures exist on top of it (metadata only).
- **"Ed25519" keys are Curve25519 (libsignal layout).** Public key = `0x05 || u`
  (33 bytes; only type `0x05`, named `Djb` in the error text, is accepted; bytes past
  the 33rd are ignored); private key = 32-byte clamped X25519 scalar.
  `CalculateAgreement(priv, pub)` is plain X25519 (matches Node's X25519). **[C]**
- **Signatures are XEdDSA, libsignal variant**: Ed25519 equation with the Edwards form
  of `u`, SHA-512, and the Edwards key's sign bit carried in bit 7 of byte 63. Every
  wasm signature verifies only under that rule, and the wasm accepts ours (16/16,
  both sign-bit values). **[C]**
- **Hash/KDF**: HKDF-**SHA-256** (func 53 = extract, func 61 = expand; func 42 is the
  SHA-256 core). SHA-512 (func 40) is used only by the signatures. **[C]**
- JS argument order (from `shared-worker.js` `sync2-proto` singleton):
  `CreateMetadataCipher(plaintext, ourIK.pub, ourIK.priv, theirIK.pub, theirEK.pub, opt)`,
  `DecryptMetadata(ct, ourIK.pub, ourIK.priv, ourEK.priv, opt)`,
  `EncryptMessage(plaintext, sessionRecord)`, `DecryptMessage(ct, sessionRecord)`,
  `GetSessionId(senderIK, receiverIK, receiverEK)`. **[C]**

### Protobuf field numbers **[C]**

From the `br_table` on `tag-1` and the `DecodeError::push` name order in the merge
functions (SessionProto: func 80, WAT ≈74800–75011; MetadataCipherProto: func 43,
WAT 27114 and 27370–27592), confirmed by decoding wasm output:

```proto
message SessionProto {          // = sessionRecord
  bytes  session_id  = 1;       // 32 bytes
  bytes  session_key = 2;       // 32 bytes
  uint64 session_aad = 3;       // random u64
}
message MetadataCipherProto {
  bytes  session_id     = 1;
  bytes  ssk            = 2;    // salt(32) || 0x01 || E.u(32) || nonce(12) || ct(32) || tag(16) = 125 bytes
  bytes  signature      = 3;    // XEdDSA, 64 bytes
  bytes  identity_key   = 4;    // sender IK, 0x05 || u
  bytes  encrypted_data = 5;    // nonce(12) || ct || tag(16)
  uint32 version        = 6;    // 1 on output, ignored on input
  uint64 session_aad    = 7;    // same as SessionProto.session_aad
}
```

### Constructions **[C]**

Notation: `A` sender (phone) identity, `B`/`EB` requester identity/ephemeral (the
`ik`/`ek` of cmd 590), `E` sender ephemeral, `X.u` = key without the `0x05` tag,
`le64` = 8-byte little endian.

```text
session_id  = SHA-256(A.u || B.u || EB.u)               (also GetSessionId; API returns base64)
session_aad = random u64;  w0, w1 = ChaCha20Rng::seed_from_u64(session_aad).next_u64() x2
R1, R2      = 32 random bytes each
ikm         = SHA-256(DH(A,EB) || DH(A,B) || DH(E,EB))   (receiver: DH(EB,A) || DH(B,A) || DH(EB,E))
k_ssk       = HKDF-SHA256(salt = 0^32, ikm, info = 0x01 || A.u || B.u || EB.u || E.u || le64(w0))
ssk         = R2 || 0x01 || E.u || n1 || ChaCha20Poly1305(k_ssk, n1, R1, aad = 0x01 || "ZaloTrustedSync")
session_key = HKDF-SHA256(salt = R2, ikm = R1, info = "ZaloSyncKey")
encrypted_data = n2 || ChaCha20Poly1305(session_key, n2, plaintext, aad = session_id || le64(w1) || 0x01)
signature   = XEdDSA_A(0x06 || 0x03 || le64(session_aad) || ssk)

message ct  = salt(32) || n(12) || ChaCha20Poly1305(HKDF-SHA256(salt, session_key, "ZaloSyncMsgSecure"),
                                                    n, plaintext, aad = session_id || le64(session_aad) || 0x01 || salt)
```

Evidence: signature input built at WAT 28400–28470 (`i32.const 774` = bytes `06 03`,
then `session_aad`, then `ssk`); key-transport info/AAD at 28640–29215
(`1101436` = `ZaloTrustedSync`); session key/metadata AAD at 29619–29778; message
AAD at 46264–46440 (func 51). `w0`/`w1`: the PCG32 multiply/rotate constants of
`rand_core::SeedableRng::seed_from_u64` (`6364136223846793005`, shifts 45/27/59) seed
the ChaCha block RNG (func 45, 10 double rounds) and `call 226` reads `next_u64`
twice. That it is specifically `rand_chacha::ChaCha20Rng` is **[I]**; the two values
(first 16 keystream bytes of ChaCha20 keyed by the PCG seed, zero nonce) are **[C]**.

Nonces, salts, `R1`, `R2`, `E` and `session_aad` are all random (no derivation).
`DecryptMetadata` order: signature check, `ssk` length (`< 32` → `ssk too short`),
inner length (`<= 44` → `Encrypted data too short`), inner byte 0 `== 1` (else
`Invalid version`), key transport, session key, data. Message decrypt fails with
`aead::Error` below 60 bytes or on any change.

Cross-check: Rust-created metadata, messages and signatures are accepted by the wasm,
and wasm-created ones by the Rust code (`cargo test -p zalo-sync`).

### Still open

- The optional 6th/5th string argument of `CreateMetadataCipher`/`DecryptMetadata`:
  when present it is copied into the 32-byte HKDF salt of `k_ssk` instead of zeros
  (WAT 15990–16035, 28500–28560). Zalo's JS never passes it (zca-js neither); its
  encoding (raw bytes, zero-padded?) is **[I]** and not ported.
- The meaning of the constant `0x06 0x03` signature prefix and of the `0x01` bytes
  (named "version" here) is **[I]**; their values are **[C]**.
