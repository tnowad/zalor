# Reverse-engineering notes

What the official clients do and send, and how zalor uses it. Each note says what was captured on
the wire and what was only read from a bundle; [api-verification.md](api-verification.md) sums it up.

| Note | What it covers |
|---|---|
| **Network and protocol** | |
| [pc-network.md](pc-network.md) | Zalo PC's HTTP and websocket surface, hosts and endpoints |
| [web-api-catalog.md](web-api-catalog.md) | The HTTP calls seen in the web capture |
| [capture-2026-12-06-qr-login.md](capture-2026-12-06-qr-login.md) | First real traffic: the QR login |
| [capture-2026-12-06-web-1-ws.md](capture-2026-12-06-web-1-ws.md) | Websocket frames, realtime events and ciphers as captured |
| [api-verification.md](api-verification.md) | Which calls are verified, call by call |
| [delivery.md](delivery.md) | Queues, and when a cursor is saved |
| [cache-system.md](cache-system.md) | What the PC client keeps on disk and in memory |
| **Login, sync and encryption** | |
| [trusted_device_protocol.md](trusted_device_protocol.md) | QR linking, device-list trust, identity keys |
| [sync-v2-flow.md](sync-v2-flow.md) | Sync messages from the phone |
| [libzproto_wasm.md](libzproto_wasm.md) | The sync crypto module |
| [libzproto_backup_wasm.md](libzproto_backup_wasm.md) | The backup crypto module |
| [e2ee.md](e2ee.md) | End-to-end encrypted chats |
| [app-lock.md](app-lock.md) | App lock and the two-factor setting |
| **Messages and composer** | |
| [message-types.md](message-types.md) | Every message type: wire shape and zalor's mapping |
| [message-actions.md](message-actions.md) | Forward, delete, search, widget cards |
| [reactions-and-pins.md](reactions-and-pins.md) | Reactions and pinned messages |
| [rich-text.md](rich-text.md) | Formatting, mentions, replies, quick messages |
| [attachments.md](attachments.md) | Photos, files, contact and bank cards, screenshots |
| [sticker.md](sticker.md), [emoji.md](emoji.md), [gif.md](gif.md) | The pickers, their art and their sends |
| [link-preview.md](link-preview.md) | The preview sent with a link |
| [media-viewer-downloads.md](media-viewer-downloads.md) | Image viewer and download progress |
| [vanish.md](vanish.md) | Disappearing messages |
| [presence.md](presence.md) | Typing, read receipts, last online |
| **Chats, people and the rest** | |
| [chat-list-actions.md](chat-list-actions.md) | Chat-list menu, labels, search |
| [contacts.md](contacts.md) | Friend requests, find by phone, block, birthdays |
| [group-create.md](group-create.md), [group-admin.md](group-admin.md), [group-tools.md](group-tools.md) | Making groups; running them; polls, reminders and notes |
| [calls.md](calls.md) | Call signalling and media |
| [todo.md](todo.md) | The To-do board |
| [my-profile.md](my-profile.md) | Editing one's own profile, busy mode |
| [oa-templates.md](oa-templates.md) | Official Accounts, templates, My Cloud, system lines |
| [product-catalog.md](product-catalog.md) | zBusiness catalogs |
| [storage-management.md](storage-management.md) | Data, auto-download, saving files |
| [social-feed.md](social-feed.md) | Timeline and stories (Android) |
| [android-endpoints.md](android-endpoints.md) | Android requests behind the Android gap list |
| [prior-art.md](prior-art.md) | Other unofficial clients and their licences |

## The wasm modules and the login

The first map, from which the protocol work started.

Interoperability research on the user's own copy of the official Zalo Linux client, to enable
a clean-room Rust implementation of **QR login / device trust** and **message encode/decode**.
These notes are derived from WAT disassemblies and the (minified) JS glue; they distinguish
**[confirmed]** evidence from **[inferred]** reconstruction. No Zalo servers were contacted.

| Doc | wasm module | Purpose |
|-----|-------------|---------|
| [`trusted_device_protocol.md`](./trusted_device_protocol.md) | `trusted_device_protocol_bg` | QR linking, device-list trust, Ed25519 identity keys |
| [`libzproto_wasm.md`](./libzproto_wasm.md) | `libzproto_wasm_bg` | multi-device message/metadata crypto ("sync2") |
| [`libzproto_backup_wasm.md`](./libzproto_backup_wasm.md) | `libzproto_backup_wasm_bg` | backup chunk encryption |
| [`e2ee.md`](./e2ee.md) | (JS: `libs/libsignal-protocol.static.js`) | end-to-end encrypted chats: Signal protocol with Zalo's HKDF infos, ws 540–564, `/api/e2ee/pc/*` |
| [`product-catalog.md`](./product-catalog.md) | (JS only) | product catalogs: create, edit, delete, photo upload |

### Getting the bundle

The official app is the macOS DMG (`zalo-for-linux/scripts/download.ts` does the same). Nothing
needs root; everything lives outside the repo, and Zalo's files must never be copied into it.

```bash
# version: the redirect of the download page names the DMG
curl -sI -A "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/120.0.0.0 Safari/537.36" \
  "https://zalo.me/download/zalo-pc?utm=90000" | grep -i location
# -> https://res-download-pc.zadn.vn/mac/ZaloSetup-universal-<ver>.dmg
mkdir -p ~/zalo-dl ~/zalo-tools/7z ~/zalo-tools/node && cd ~/zalo-dl && curl -LO <that URL>
# user-level 7-Zip and Node (no package manager)
curl -sSL https://www.7-zip.org/a/7z2501-linux-x64.tar.xz | tar -xJ -C ~/zalo-tools/7z
curl -sSL https://nodejs.org/dist/latest-v22.x/node-v22.24.0-linux-x64.tar.xz | tar -xJ -C ~/zalo-tools/node --strip-components=1
mkdir dmg && cd dmg && ~/zalo-tools/7z/7zz x -y ../ZaloSetup-universal-<ver>.dmg 'Zalo*/Zalo.app/Contents/Resources/*'
PATH=~/zalo-tools/node/bin:$PATH npx --yes @electron/asar extract \
  "Zalo <ver>-universal/Zalo.app/Contents/Resources/app.asar" ~/zalo-bundle
# a greppable copy (prettier rewrites in place: run it on a copy)
cp -r ~/zalo-bundle/pc-dist ~/zalo-bundle/main-dist ~/zalo-bundle/pretty/ \
  && cd ~/zalo-bundle/pretty && PATH=~/zalo-tools/node/bin:$PATH npx prettier@3 --write --no-config \
     --print-width=100 $(find pc-dist main-dist -name '*.js' -not -path '*/libs/*' -size -3000k)
```

`pc-dist/` holds the renderer (`lazy/*.js`, workers) and `libs/*.wasm`; `main-dist/main.js` is
the Electron main process. Cite findings as `PC@<file>:<line>` of the prettified copy plus a
search string.

### Artifacts

- WAT: `~/Projects/zalo-for-linux/wasm-wat/*.wat`
- WASM: `~/Projects/zalo-for-linux/app/pc-dist/libs/*.wasm`
- JS glue: `app/pc-dist/trust-worker.6ed8ac72dac5ca3df561.js` (trust),
  `app/pc-dist/shared-worker.6ed8ac72dac5ca3df561.js` (sync + backup)
- Flow / callers: `app/pc-dist/lazy/login-startup.6f46af623c5aca11a149.js`

All three are **wasm-bindgen** modules built from a Rust workspace (toolchain
`1.83.0-aarch64-apple-darwin`, build user `lap16674`; internal crates under
`rust/bridge/wasm`, `interfaces/{sync,backup}/wasm`, `protocols/sync`).

## Crates & crypto identified (common thread)

Confirmed from `~/.cargo/registry` paths and panic/location strings in the data segments:

| Area | Finding | Confidence |
|------|---------|-----------|
| Asymmetric | **curve25519-dalek 4.1.3** → Ed25519 sign/verify + X25519 agreement | confirmed (dalek source paths, `ed25519`/`curve25519` tags) |
| Symmetric | **ChaCha20** stream cipher via **cipher 0.4.4** `StreamCipher` | confirmed (`expand 32-byte k` sigma, `StreamCipherError`; no AES/GHASH) in sync + backup |
| AEAD/MAC | **none** — authenticity via Ed25519 signatures (encrypt-then-sign) | inferred (no Poly1305/HMAC/GCM strings) |
| KDF | HKDF-style with labels `ZaloSyncKey`, `ZaloSyncMsgSecure`, `ZaloTrustedSync`, `zproto_backup_encryption_v1` | labels confirmed; HKDF+hash inferred |
| Serialization | **prost** protobuf (`bytes 1.11.1`) + **serde-wasm-bindgen 0.6.5** | confirmed (prost decoder error strings) |
| Encoding | **base64 0.22.1**; **base91 0.1.0** (QR body, trust module only) | confirmed (paths) |
| Keys | type-tagged key blobs `<type><bytes>`; `ed25519` is one tag | confirmed (`no key type identifier`, `bad key type`) |
| Misc | `zeroize 1.8.2` (backup), `once_cell`, `rand_core 0.6.4`/`0.9.3`, `log-panics`, `console_error_panic_hook`, `backtrace` | confirmed (paths) |

**Host capability required:** randomness only — `crypto.getRandomValues` / Node
`randomFillSync` (the `rand_core`/`getrandom` backend). No module imports `fetch`, `Date`, or
timers; timestamps are passed in from JS, and all networking is done in JS.

## Login / device-trust flow (summary)

The Linux client is the **companion** (secondary) device; the phone is the **primary**.
Detail and evidence in `trusted_device_protocol.md §5`.

1. **[C]** Client creates an Ed25519 identity key + random `linkingSecretKey`
   (`generateIdentityKeyPairAndLinkingSecret`).
2. **[C]** Client renders a QR (`generateLinkingQR(publicIK, linkingSecret, …, now, Pc, …)`);
   body is a base91-encoded `LinkingDataProto` carrying companion pubkey + platform + ts.
   Re-link path substitutes a `relinkId` (`getRelinkId`).
3. **[server, inferred]** Primary scans the QR, contacts the Zalo server, and the server
   returns `primaryLinkingData` to the companion. Transport not yet mapped.
4. **[C]** Companion signs a join request:
   `createCompanionLinkingProof(pubIK, privIK, linkingSecret, primaryLinkingData, …, Pc)` →
   `{linkId, masterId, companionId, linkingTimestamp, primaryPublicIdentityKey,
   linkingMetadata, accountSignature, deviceSignature}`.
5. **[server, inferred]** Proof uploaded; server pushes a signed **DeviceList**.
6. **[C]** Companion verifies it:
   `verifyDeviceList(list, primaryPublicIdentityKey, now, selfPublicIK)`; on `isTrusted` the
   list is persisted. Peer identities are later checked with `verifyIdentity` and
   `checkExpiryTime`.

Message/backup crypto is independent of login: once devices are trusted, `libzproto_wasm`
does X25519+ChaCha20 session crypto for sync messages, and `libzproto_backup_wasm` does
ChaCha20 for backups.

## Biggest unknowns (ranked for capture next)

1. **Protobuf field numbers** for all messages (`LinkingDataProto`, `LinkingMetadataProto`,
   `DeviceListProto`, `CompanionDeviceProto`, `SessionProto`, `MetadataCipherProto`). Field
   *names* are confirmed; tags need a real blob + `protoc --decode_raw`.
2. **QR prefix/version bytes** and base91-vs-base64 of the body.
3. **Server transport for linking** — how `primaryLinkingData` reaches the companion and how
   the proof is uploaded. The `LinkingBridge*` error codes (201–206+) hint at an encrypted
   companion↔primary **session handshake** that is unmapped.
4. **KDF details** (hash choice, HKDF salt/info bytes) and **ChaCha20 nonce derivation** for
   sync and backup — not visible in strings.
5. **Meaning of the extra args**: `generateLinkingQR` arg3, `createCompanionLinkingProof`
   arg5, the `Sync2*` byte-array parameters, and the backup `new(key, nonce|salt)` pair.

**Suggested capture plan:** DevTools/network (or websocket) traces of a real device-link from
the official client — QR string, the primary↔server↔companion exchange, the uploaded proof,
and the returned DeviceList. Plus runtime logging of the worker call arguments
(`trust-worker.js` / `shared-worker.js`) to pin down the remaining byte layouts.

**Suggested implement order:** key-blob type-tag codec + Ed25519/X25519 (dalek) → prost
messages → base91 QR codec → companion-proof signing → device-list verification → sync session
(HKDF + ChaCha20) → backup. See each module doc's §6.

## Resolved (2026-12-06)

The unknowns above were closed by running the original wasm in Node (glue taken at
runtime from the installed bundles, nothing copied) and checking each construction
against its outputs, with WAT references for the static side. Details and evidence
are in the "Resolved" section of each module doc; the port is `crates/zalo-sync`.

1. **Protobuf field numbers**: all messages, see `libzproto_wasm.md` and
   `trusted_device_protocol.md`. **[C]**
2. **QR**: `"Z1@" + basE91(LinkingQrProto)`, prefix `Z`, version `1`, separator `@`. **[C]**
3. **Server transport**: unchanged; `enc_link_data` is a plain `LinkingDataProto`
   (base64), `enc_link_hmac = HMAC-SHA256(secret, data || primary_ik)`. The
   LinkingBridge 201–206 handshake has no reachable entry point and stays open.
4. **KDF and nonces**: HKDF-SHA256 everywhere; nonces are random 12-byte values carried
   in the ciphertext. The symmetric primitive is ChaCha20-Poly1305 (AEAD), not bare
   ChaCha20. **[C]**
5. **Extra args**: `generateLinkingQR` arg3 is the server token;
   `createCompanionLinkingProof` arg4/arg5 are `enc_link_data`/`enc_link_hmac`. **[C]**

Corrections to the table above: AEAD/MAC is ChaCha20-Poly1305 plus HMAC-SHA256 (not
"none"); the "Ed25519" keys are `0x05`-tagged Curve25519 keys with libsignal-style
XEdDSA signatures.
