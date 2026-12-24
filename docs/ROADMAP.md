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
| `crates/zalo-client` | Transport, host map, QR login, persisted session, typed API calls, compositions, Sync V2 (`src/sync2`) | 238 |
| `crates/zalo-realtime` | Realtime websocket client and typed events | 24 |
| `crates/zalo-sync` | Sync V2 session crypto, chunk/history codecs and trusted-device linking (pure) | 24 |
| `crates/zalo-backup` | ZDB4.0 backup decryption | 12 |
| `crates/zalo-e2ee` | Signal-style E2EE protocol (X3DH, Double Ratchet, sender keys), wire shapes, key and attachment storage (pure) | 50 |
| `crates/zalo-call` | Call wire formats and state machines: RTP/RTCP, SRTP, ZRTP/relay/SFU framing, call-v2 IPC, 1-1 and group calls | 150 |
| `crates/zalo-call-media` | Call media: Opus 16 kHz mono (jitter buffer, PLC/FEC, APM), H.264 via OpenH264, cpal devices, camera | 30 |
| `crates/zalor-audio` | Voice message playback: format detection, decoding, player and cpal output | 20 |
| `crates/zalor-video` | Video message playback: MP4 demux, H.264/AAC decoding, A/V sync | 16 |
| `crates/zalor-model` | Desktop app state and reducer (no egui, no tokio) | 179 |
| `crates/zalor-ui` | egui screens and widgets (only egui user) | 383 |
| `apps/zalor-cli` | `zalor` CLI | 17 |
| `apps/zalor` | `zalor-desktop` egui app (real and fake backends) | 195 |
| `tools/capture` | Desktop and web capture, redaction, `to_fixtures` | 75 + 32 node, 22 Python |

Counts are approximate `#[test]` / `#[tokio::test]` counts on 2026-12-07 (including
integration tests), with the captured `web-1` fixtures present where a test needs them.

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
  `history`, `sync`, `tail`, `send` (group and, unverified, 1-1), `typing`, `read`,
  `react`, `recall`, `backup decrypt`.
- `zalo-sync`: Sync V2 metadata and message ciphers, chunk/history codecs and
  trusted-device linking; pinned by known-answer vectors from the original wasm.
  `zalo-client::sync2` drives the 590/591/592 flow and the 601 controls, and both
  `zalor sync` and the desktop app use it (store under `<data_dir>/history/`). The
  trusted-device linking is wired into QR login (`zalo-client::login::trust`), untested live.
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
  (`zalo-realtime/src/event.rs`, `event/types.rs`).
- Ciphers (`ParamCipher`, session cipher, ws key) are checked against JS vectors
  from zca-js/the official bundle; raw-capture known-answer vectors are still to do.

Unverified (from zca-js and the endpoints table, not seen on the wire by zalor):
- `zalo-client` `unverified-api` feature (off by default; both apps enable it): 1-1 text
  and typing, 1-1 `seenv2`/`deliveredv2`, stickers, reactions, recall, E2EE sends, group
  creation, pins, and the bundle-derived chat-list/message/row actions.
- Attachments (`api::upload`): photo, file, contact-card and bank-card sends are implemented
  (multipart transport included), but not behind `unverified-api` and not captured.
- `group_admin`, `group_tools` and `contacts` compile by default; their reads are partly
  captured or were checked live (`docs/re/*.md`), but no state-changing call has been sent
  by zalor.
- Calls: there is no call capture. `zalo-call` and `zalo-call-media` follow zcall and the PC
  bundle, and no group call has been placed live.
- E2EE: shapes come from the PC bundle, not a capture; registering a device's keys (Settings >
  Privacy) has never been tried live.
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
- Keyring session, start on login (`apps/zalor/src/startup/autostart.rs`), local chat cache
  and settings backup/restore.
- Media and rich text: photo/file/contact/bank-card sends, voice and video message
  playback, emoji, styled text, mentions and replies.
- Calls (1-1 and group), E2EE, and Sync V2 ("sync messages from phone") in the app.
- Window placement (saved and restored) and the crash start guard (`--safe-mode`); colour emoji
  (Noto Color Emoji COLRv1).

Not done: craft-ui (and the rest of craft-libs; the app keeps its own settings and
single-instance modules).

## Next steps
1. Live testing with a throwaway account: CLI (`login`, `chats`, `tail`, `send`) and
   the desktop app on the real backend, including a 1-1 call and a group call.
2. Trusted-device login is wired into QR login (flags, linking QR, second-layer QR,
   proof on the confirm URL, device-list check, `trust.json`), from the 26.12.10 bundle
   and behind `unverified-api`; it needs a live check with an account whose server turns
   `qr_format_trust_device` on. Then finish the Sync V2 live matrix (S1-S5 in
   `docs/re/sync-v2-flow.md`).
3. Captures for 1-1 send, receipts, reactions, recall, image/file upload and calls,
   then move those calls and events out of "unverified".
4. The Vietnamese IME matrix (`docs/stage2-ui.md` §3.1) on Wayland, X11, Windows
   and macOS.
5. Packaging: Windows MSI, and a signed apt/rpm repository for the `.deb`/`.rpm` packages.

Housekeeping found during the 2026-12-06 cleanup: `deny.toml` ignores two advisories
that need real fixes, `chrono` unmaintained (move zalor-ui/zalor-cli to jiff or time)
and `curve25519-dalek` 4.1.3 (move zalo-sync to curve25519-dalek 5 / x25519-dalek 3).

## Stage 3 — calls — implemented, unverified live
What is done (ported from `zalo-for-linux/native/engines/zcall` and the PC bundle):
- `zalo-call`: RTP/RTCP, SRTP AES-CM, ZRTP packet framing and `InitZRTP` relay setup,
  call-v2 IPC, typed `/api/voicecall/*` signalling and `voip` controls, the 1-1 call
  state machine, the relay media session (audio and video, NACK/PLI, transport-cc,
  rate control), and the group call state machine and SFU media session.
- `zalo-call-media`: Opus 16 kHz mono (jitter buffer, FEC/PLC), AEC/AGC and RNNoise
  suppression, H.264 through OpenH264, cpal capture/playback and camera capture.
- `apps/zalor`: one call driver for 1-1 and group calls, camera preview, screen
  sharing and the video feed. See `docs/re/calls.md` §7 and §10.

There is no separate ZRTP key agreement to port: the relay uses the session id
(`sessId`) and the group SFU uses `zrtcConfig.srtpKey`; there is no in-band exchange.

Still open:
- P2P media is not implemented (relay/SFU only).
- No call has been captured by zalor, and no group call has been placed live; the
  group join-later path (`12043 group/join`, a late 12436) and screen sharing on the
  wire are inferred.
