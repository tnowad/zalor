# zalor roadmap

A native, cross-platform Zalo client in Rust, built the craft-anything way:
study the official client, then rebuild it cleanly rather than repackage it.

Decision (2026-12-06): zalor stays an independent codebase. Protocol logic is
ported, with attribution, from permissively licensed prior art (zca-js MIT,
ctdozlite MIT/Apache, zcago MIT) and zalo-for-linux (BSD-3-Clause); see
`docs/re/prior-art.md` for the licence table. Never vendor Zalo's own JS/wasm files.

Caveats: one web/PC realtime session per account (zalor kicks Zalo Web/PC,
cmd 3000). Use a throwaway account; bans reported so far are volume-driven.

## Workspace

| Path | Role | Tests |
|---|---|---|
| `crates/zalo-proto` | Wire formats: TLV/BinNet, `ParamCipher`/`signkey`, session cipher, websocket frames | 69 |
| `crates/zalo-client` | Transport, host map, QR login, persisted session, typed API calls, compositions | 88 (91 with `unverified-api`) |
| `crates/zalo-realtime` | Realtime websocket client and typed events | 34 |
| `crates/zalo-sync` | Sync V2 session crypto and trusted-device linking (pure) | 21 |
| `crates/zalo-backup` | ZDB4.0 backup decryption | 5 |
| `crates/zalo-call` | Call engine wire formats (RTP/RTCP, SRTP, ZRTP, call-v2 IPC) | 61 |
| `crates/zalor-model` | Desktop app state and reducer (no egui, no tokio) | 26 |
| `crates/zalor-ui` | egui screens and widgets (only egui user) | 36 |
| `apps/zalor-cli` | `zalor` CLI | 12 |
| `apps/zalor` | `zalor-desktop` egui app (real and fake backends) | 32 |
| `tools/capture` | Desktop and web capture, redaction, `to_fixtures` | 75 + 32 node, 22 Python |

Test counts are from `cargo test -p <crate>` on 2026-12-06, with the captured `web-1`
fixtures present.

## Stage 0 — foundations ✅
- Workspace, lints, CI (fmt, clippy, test on Linux/macOS/Windows, MSRV, cargo-deny,
  rustdoc, capture tools)
- `zalor backup decrypt` working end-to-end
- BinNet/TLV parser ported into `zalo-proto`

## Stage 1 — protocol core (CLI) — largely done
Zalo PC uses the web-client protocol (`docs/re/pc-network.md`), so stage 1 needs no wasm.

Done:
- `zalo-proto`: pre-login `ParamCipher` (`zcid`, `signkey`), session cipher
  (`zpw_enk` AES-CBC), websocket frame codec (4-byte header, `encrypt` 0–3).
- `zalo-client`: host map with failover, QR login (`getServerInfo` → `reqqr` →
  scan/confirm polling → `getLoginInfo`), persisted session (OS keyring by default,
  0600 file otherwise), typed API calls, multi-call compositions (chat list, names,
  group history).
- `zalo-realtime`: handshake (cmd 1 AUTHEN), keepalive, queue pulls with persisted
  cursors, reconnect with backoff and host rotation, cmd 3000 takeover, typed events.
- CLI: `zalor login`, `logout`, `whoami`, `me`, `friends`, `groups`, `chats`,
  `history`, `send` (group), `tail`, `backup decrypt`.
- `zalo-sync`: Sync V2 metadata and message ciphers, trusted-device linking, chunk
  framing; pinned by known-answer vectors from the original wasm. Not wired into
  the client yet.
- `tools/capture`: desktop (zalo-for-linux) and Zalo Web capture with a redaction
  policy, `re-redact.js`, and `to_fixtures convert`/`scan`.

What is verified against captures (session `web-1`, redacted; fixtures under
`crates/*/tests/fixtures/captured/web-1`, kept out of git until reviewed):
- Websocket frame headers, payload envelopes and `encrypt` handling (`zalo-proto`
  `tests/captured.rs`), and a replay of the captured session against
  `zalo-realtime` (`tests/fake_server.rs`).
- Request query/form keys and response parsing of all 18 default `zalo-client` API
  calls (`src/api/tests.rs`). The QR login flow follows
  `docs/re/capture-2026-12-06-qr-login.md`; `login_flow.json` is not test-driven yet.
- Realtime event shapes: the queue container, group messages, delivery receipts,
  clear-unread, E2EE session items, controls, 537 actions, 621
  (`zalo-realtime/src/event.rs`).
- Ciphers (`ParamCipher`, session cipher, ws key) are checked against JS vectors
  from zca-js/the official bundle; raw-capture known-answer vectors are still to do.

Unverified (from zca-js and the endpoints table, not seen on the wire by zalor):
- `zalo-client` `unverified-api` feature (off by default): 1-1 text, 1-1 typing,
  stickers, reactions, recall. Image upload is not implemented.
- `zalo-realtime` events: 1-1 messages, recalls, seen receipts, typing, reactions.
- Control `act`/`act_type` routing strings (taken from the official bundle).

## Stage 2 — desktop UI — in progress
See `docs/stage2-ui.md` (§5 is the current status). egui on storytold's egui/winit
fork (Vietnamese IME on Wayland), `rust-version` 1.95; craft-ui is not adopted yet.

Done:
- `zalor-model` (pure state and reducer), `zalor-ui` (QR login, chat list,
  conversation, message log, composer), `apps/zalor` with the real backend wired
  (`src/real`: zalo-client + zalo-realtime) and the scripted `--fake` backend.
- Desktop integration: single instance, settings, tray (ksni / tray-icon),
  notifications, close to tray with a windowless root, read tracking.

Not done: keyring session in the app, window placement, start on login, media and
rich text, craft-ui.

## Next steps
1. Live testing with a throwaway account: CLI (`login`, `chats`, `tail`, `send`) and
   the desktop app on the real backend.
2. Sync V2 integration: wire `zalo-sync` into the client (590/591/592 flow,
   `docs/re/sync-v2-flow.md`) for history from the phone, and trusted-device login.
3. Captures for 1-1 send, reactions, recall and image upload, then move those calls
   and events out of "unverified".
4. The Vietnamese IME matrix (`docs/stage2-ui.md` §3.1) on Wayland, X11, Windows
   and macOS.
5. Packaging: AppImage/deb/rpm, MSI, DMG.

Housekeeping found during the 2026-12-06 cleanup: `deny.toml` ignores two advisories
that need real fixes, `chrono` unmaintained (move zalor-ui/zalor-cli to jiff or time)
and `curve25519-dalek` 4.1.3 (move zalo-sync to curve25519-dalek 5 / x25519-dalek 3).

## Stage 3 — calls
- `zalo-call` already has the wire formats (RTP/RTCP, SRTP AES-CM, ZRTP relay
  framing, call-v2 IPC), ported from `zalo-for-linux/native/engines/zcall`
- Still to port: ZRTP key agreement, the call state machine, Opus and H.264
- Audio via `zcall-audio` (Linux) and cpal for macOS/Windows
