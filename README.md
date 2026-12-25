<p align="center">
  <img src="packaging/icons/png/256x256.png" alt="zalor logo" width="128" height="128">
</p>

<h1 align="center">zalor</h1>

<p align="center"><strong>A native Zalo client for Linux, written in Rust.</strong></p>

<p align="center">
  <a href="https://github.com/tnowad/zalor/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/tnowad/zalor/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/tnowad/zalor/releases"><img alt="Release" src="https://img.shields.io/badge/release-0.1.0-blue?style=flat-square"></a>
  <a href="LICENSE"><img alt="License: BSD-3-Clause" src="https://img.shields.io/badge/license-BSD--3--Clause-green?style=flat-square"></a>
  <img alt="Rust 1.95+" src="https://img.shields.io/badge/rust-1.95%2B-orange?style=flat-square&logo=rust">
</p>

<p align="center">
  <a href="https://github.com/tnowad/zalor/releases">Download</a> ·
  <a href="#install">Install</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="docs/ROADMAP.md">Roadmap</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<!-- TODO: add a desktop app screenshot or demo GIF here (none exists in the repo yet). -->

zalor is an unofficial, native Zalo client: an egui desktop app plus a `zalor` command-line tool,
both built on a from-scratch Rust implementation of the Zalo Web/PC protocol. No Electron, no
embedded browser.

> [!WARNING]
> **Unofficial, not affiliated with Zalo or VNG. Use a throwaway Zalo account.** zalor speaks the
> Zalo Web/PC protocol. Zalo allows one web/PC realtime session per account, so `zalor tail` and
> the desktop app kick the official Zalo Web/PC session (and vice versa), and accounts can be
> locked or banned, mostly for high request volume. Never point zalor at your main account.
> The desktop app has not been tested live at length.

## Features

- **Messaging.** Chat list with unread markers, mute, labels, filters and global search. Renders
  text, photos, videos, files, stickers, cards, links, polls, notices and quotes. Send text,
  replies, mentions and styled text; reactions, recall, forward, delete for me. Typing and
  presence, delivered and read receipts, realtime sync with reconnect. Group paths are captured;
  1-1 send, read/delivered receipts, reactions and recall are **unverified** on the wire.
- **Media.** Send photos, files, contact and bank cards; download files; play video messages in
  the app; Zalo emoji sprites; light and dark themes. Photo, file and card sends are
  **unverified** on the wire.
- **Calls.** 1-1 and group voice and video calls (Opus audio, OpenH264 video), camera preview,
  screen sharing, adaptive video quality. Implemented, but no call has been captured yet and
  group calls have not been placed live.
- **End-to-end encryption.** Signal-protocol E2EE chats (1-1 and group) with text, photos,
  files, stickers and replies; keys are kept in the system keyring. The shapes come from the
  official PC bundle (**unverified**). Settings > Privacy > Set up encrypted chats registers
  this device's keys, after asking (experimental).
- **Groups and contacts.** Create groups, roles, settings, invite links, join requests, polls,
  reminders, notes and pinned messages; find people by phone, friend requests, blocking,
  birthdays, nicknames. Group creation, administration, tools and contact changes are
  **unverified** on the wire.
- **Settings.** English and Vietnamese, themes, notifications, start at login, keyboard
  shortcuts, backup and restore of settings, hidden-chat PIN
  ([docs/settings.md](docs/settings.md)).
- **CLI.** QR login, chats, friends, groups, history, sync from the phone, realtime `tail`,
  `send`, `typing`, `read`, `react`, `recall`, and Zalo PC backup decryption.

Not implemented yet: trusted-device login (the second-layer QR) and P2P call media (calls use
Zalo's relay). See [CHANGELOG.md](CHANGELOG.md) for the release notes and
[docs/re/api-verification.md](docs/re/api-verification.md) for the evidence behind each
**unverified** mark.

## Install

Release builds are published on the [GitHub releases](https://github.com/tnowad/zalor/releases)
page when a `v*` tag is pushed (draft release, with checksums):

| Platform | Artifact |
|---|---|
| Linux (x86_64, aarch64) | AppImage, `.deb`, `.rpm`, tarball with both binaries |
| Linux (x86_64) | Flatpak |
| Windows (x86_64) | NSIS installer, portable zip |
| macOS (universal) | `.dmg`, CLI tarball |

Arch Linux: build and install the package from a checkout.

```sh
packaging/arch/build-local.sh -si
```

Per-user install from a release build (binaries, desktop file, icons under `~/.local`):

```sh
cargo build --release --locked -p zalor -p zalor-cli
packaging/linux/install-files.sh target/release ~/.local
```

Recipes, dependencies and release details: [docs/packaging.md](docs/packaging.md).

## Quick start

```sh
cargo run -p zalor                  # desktop app: QR login, chats, realtime
cargo run -p zalor -- --fake        # scripted fake backend, no account (or ZALOR_FAKE=1)
cargo run -p zalor-cli -- login     # CLI: QR login, saves the session
cargo run -p zalor-cli -- chats --online
```

- **Web.** Try the UI in the browser — a WebAssembly build of the egui app on its scripted fake
  backend (chat-only, no account): <https://tnowad.github.io/zalor/> ([docs/web.md](docs/web.md)).

## Zalo's icons (optional)

zalor ships [Phosphor](https://phosphoricons.com) icons. If you have Zalo PC, you can have zalor
draw its icons instead. They are VNG's artwork: they are copied from your own install to your own
data directory and are never part of zalor.

```sh
zalor icons extract /path/to/zalo   # the directory holding pc-dist (unpack app.asar first)
# from a source tree: cargo run --release -p zalor-cli -- icons extract /path/to/zalo
```

Restart zalor afterwards. Delete `zalo-icons` in zalor's data directory
(`~/.local/share/zalor/zalo-icons` on Linux) to go back.

## Build from source

Rust 1.95 or newer (`rust-version` in `Cargo.toml`). On Linux, `zalo-client`'s keyring
backend needs the D-Bus headers (`libdbus-1-dev` / `dbus-devel`) and `pkg-config` at build
time; calls need the ALSA headers (`libasound2-dev` / `alsa-lib`). See
[docs/packaging.md](docs/packaging.md) for the full dependency list.

egui, eframe and winit come from the storytold fork (Vietnamese IME patches), fetched by git.
`.cargo/config.toml` sets `net.git-fetch-with-cli`, so a git config that rewrites GitHub URLs
to ssh works too.

```sh
cargo build --release
```

### CLI

```sh
cargo run -p zalor-cli -- login            # QR login, saves the session
cargo run -p zalor-cli -- whoami           # stored session, no network
cargo run -p zalor-cli -- chats --unread   # from this device; --online asks Zalo
cargo run -p zalor-cli -- history --user ID --since 2026-01-01 --contains invoice
cargo run -p zalor-cli -- search invoice   # every chat on this device
cargo run -p zalor-cli -- export --group ID -o export.zip   # ZALOR_EXPORT_PASSWORD encrypts
cargo run -p zalor-cli -- sync             # copy history (1-1 too) from the phone; confirm there
cargo run -p zalor-cli -- tail             # follow realtime events (takes over Web/PC)
cargo run -p zalor-cli -- logout           # delete the local session
ZALOR_BACKUP_KEY=... ./target/release/zalor backup decrypt backup.zbak out/
```

`zalor --help` and `zalor <command> --help` list every option (`login --dry-run` prints the
first request without touching the network).

**Reading is offline.** `chats`, `history`, `search` and `export` read the app's chat cache,
the synced history and the downloaded files, and connect only with `--online`. `me`, `friends`,
`groups`, `labels` and the commands below always connect. Hidden chats are left out unless
their PIN is given (`--hidden-pin` or `ZALOR_HIDDEN_PIN`, with `--online`); while it is not
known which chats are hidden, none is shown.

**Scripts.** `--json` documents are versioned ([docs/export.md](docs/export.md)). Exit codes:
0 done, 1 failed, 2 wrong arguments, 3 session expired, 4 not logged in, 5 nothing matched,
6 nothing on this device (`--online` would ask Zalo), 7 hidden chat, 130 cancelled.

A build writes man pages and bash, zsh, fish and PowerShell completions to
`target/<profile>/share`; `packaging/linux/install-files.sh` installs them.

Commands that change state (each takes `--user ID` for a 1-1 chat or `--group ID`). The 1-1,
receipt, reaction and recall calls follow the official PC client but have not been confirmed on
the wire yet ([docs/re/api-verification.md](docs/re/api-verification.md)); on failure they print
the server's `error_code` and message.

```sh
zalor send --user ID hello there           # prints the msgId and cliMsgId of the sent message
                                           # --without-timer-check: if the disappearing times cannot be read
zalor typing --user ID                     # "typing..."
zalor read --user ID                       # read receipts for the newest synced messages
zalor react --user ID --msg MSG_ID --icon heart   # type from the stored message, or --type
zalor recall --user ID --msg MSG_ID        # your own message; error 211 = refused/too old
```

## Architecture

| Path | What it is |
|---|---|
| `crates/zalo-proto` | Wire formats: TLV/BinNet, pre-login `ParamCipher`, session cipher, websocket frames |
| `crates/zalo-redact` | Scrubs secrets, ids and message content from text before it is logged |
| `crates/zalo-client` | HTTP transport, host map, QR login, persisted session, typed API calls, Sync V2 (`src/sync2`) |
| `crates/zalo-realtime` | Realtime websocket client: handshake, keepalive, reconnect, typed events |
| `crates/zalo-sync` | Sync V2 session crypto, chunk and history codecs, trusted-device linking (pure; `zalo-client` drives it) |
| `crates/zalo-backup` | Zalo PC `ZDB4.0` backup decryption |
| `crates/zalo-call` | 1-1 and group call wire formats and state machines: RTP/RTCP, SRTP, relay/SFU media, ZRTP framing (pure) |
| `crates/zalo-call-media` | Call audio and video media (Opus, OpenH264) |
| `crates/zalo-e2ee` | End-to-end encrypted chats |
| `crates/zalor-audio`, `crates/zalor-video` | Voice message and video message decoding and playback |
| `crates/zalor-model` | Desktop app state and reducer (no egui, no async runtime) |
| `crates/zalor-backend` | The live backend between the UI's commands and the protocol crates, shared by the desktop and Android apps |
| `crates/zalor-fake` | Scripted fake backend (no network), for `--fake`, the web build and the Android demo |
| `crates/zalor-ui` | egui screens and widgets, the only library crate that uses egui/eframe |
| `apps/zalor-cli` | `zalor` command-line binary |
| `apps/zalor` | `zalor-desktop` egui desktop app |
| `apps/zalor-web` | WebAssembly build of the UI on the fake backend ([docs/web.md](docs/web.md)) |
| `apps/zalor-android` | Android app ([docs/android-build.md](docs/android-build.md)) |
| `tools/capture` | Capture tools for the official client and Zalo Web, and the fixture converter |

## Roadmap

zalor is built in stages: protocol core and CLI (stage 1), the egui desktop app (stage 2) and
calls (stage 3). Status and plans are in [docs/ROADMAP.md](docs/ROADMAP.md); the UI design is in
[docs/stage2-ui.md](docs/stage2-ui.md).

## Contributing

Issues and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers build and test,
fast builds, attribution for ported code, and the rule never to vendor Zalo's own files. Before
sending a change:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
```

## Capture tools

`tools/capture` records what the official Zalo PC client (through zalo-for-linux) or Zalo Web
sends and receives, redacts it, and converts it into test fixtures under
`crates/*/tests/fixtures/captured/`. Those fixtures stay out of git until reviewed, and the
tests skip without them. See [tools/capture/README.md](tools/capture/README.md) and
[tools/capture/web/README.md](tools/capture/web/README.md). The capture tools also need a
throwaway account.

## License

zalor is released under the BSD-3-Clause license ([LICENSE](LICENSE)).

## Third-party notices

zalor is BSD-3-Clause ([LICENSE](LICENSE)). `crates/zalo-backup`, `crates/zalo-proto` and
`crates/zalo-call` contain code ported from
[zalo-for-linux](https://github.com/VN-Linux-Family/zalo-for-linux) (BSD-3-Clause); its copyright
holders are listed in `LICENSE`.

Parts of `crates/zalo-proto` (`auth`, `session`, `ws`), `crates/zalo-client` (`imei`, `http`,
`login::qr`, `api::unverified`), `crates/zalo-realtime` (`client`, `event`) and
`crates/zalo-sync` (`chunks`) are ported from, or follow, the projects below, as noted in each
module's doc comment. Both are used under the MIT License, whose text follows the list.

- [zca-js](https://github.com/RFS-ADRENO/zca-js) @ `7d514b9c1b761521d5763a391858efe64b291430`
  (`src/utils.ts`, `src/apis/login.ts`, `src/apis/listen.ts`, `src/sync/session.ts`,
  `src/models/*.ts`, and `src/apis/{sendMessage,sendTypingEvent,sendSticker,addReaction,undo}.ts`
  for the unverified calls). MIT.
  Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, JustKemForFun
- [ctdozlite](https://github.com/ctdoteam1110/ctdozlite) @ `67fda61ecee3e02009c70bc9716c8a2736b1a7ae`
  (`src/socket.rs`, `src/qr.rs`). MIT OR Apache-2.0, used under MIT.
  Copyright (c) 2026 ctdoteam1110 / thanhdo1110

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

`crates/zalo-call-media` compiles in Cisco's [OpenH264](https://github.com/cisco/openh264) (H.264
for video calls), built from source by the `openh264-sys2` crate. BSD-2-Clause. Copyright (c)
2013, Cisco Systems. All rights reserved. Redistribution and use in source and binary forms, with
or without modification, are permitted provided that the following conditions are met: (1)
redistributions of source code must retain the above copyright notice, this list of conditions
and the following disclaimer; (2) redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer in the documentation
and/or other materials provided with the distribution. THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT
HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES ARE DISCLAIMED; IN NO EVENT
SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DAMAGES ARISING IN ANY WAY OUT OF THE
USE OF THIS SOFTWARE. (Full text: `upstream/LICENSE` in the `openh264-sys2` crate.) H.264 is
covered by patents; Cisco's royalty-free licence covers only the binaries Cisco itself
distributes, not this source build (see docs/packaging.md).

With its default `audio-processing` feature, `crates/zalo-call-media` also compiles in the
[nnnoiseless](https://github.com/jneem/nnnoiseless) port of RNNoise (noise suppression in calls),
with its trained model. BSD-3-Clause. Copyright (c) 2017 Mozilla, 2007-2017 Jean-Marc Valin,
2005-2017 Xiph.Org Foundation, Skype Limited, and the nnnoiseless authors. The same conditions
and disclaimer as above apply (full text: `LICENSE` in the `nnnoiseless` crate).

`crates/zalor-audio` decodes AAC with [Symphonia](https://github.com/pdeljanov/Symphonia)
(`symphonia-core`, `symphonia-codec-aac`, `symphonia-common`, `symphonia-metadata`, version 0.6),
which is MPL-2.0: a file-level copyleft licence, so zalor uses these crates unmodified from
crates.io and their source stays under the MPL (<https://mozilla.org/MPL/2.0/>). Copyright (c)
2019-2026 The Project Symphonia Developers. `deny.toml` allows MPL-2.0 for exactly those crates.
M4A and video files are read by the [`mp4`](https://github.com/alfg/mp4-rust) crate (MIT) and Ogg
Opus voice messages by the [`ogg`](https://github.com/RustAudio/ogg) crate (BSD-3-Clause) with
`opus-pure` (BSD-3-Clause). `crates/zalor-video` plays video messages with OpenH264 (see above)
and these.

`crates/zalor-ui` bundles these fonts:

- [Inter](https://github.com/rsms/inter) Regular and SemiBold
  (`assets/fonts/Inter-Regular.ttf`, `assets/fonts/Inter-SemiBold.ttf`; SemiBold is subset to the
  Regular file's characters). SIL Open Font License 1.1
  ([OFL.txt](crates/zalor-ui/assets/fonts/OFL.txt)). Copyright (c) 2016 The Inter Project Authors.
- [Phosphor Icons](https://phosphoricons.com), regular weight (`assets/fonts/Phosphor.ttf.br`,
  Brotli-compressed from the `Phosphor.ttf` shipped in the egui-phosphor 0.15 crate). MIT
  ([Phosphor-LICENSE.txt](crates/zalor-ui/assets/fonts/Phosphor-LICENSE.txt)). Copyright (c)
  2020-2021 Phosphor Icons.
- [Noto Color Emoji](https://github.com/googlefonts/noto-emoji) 2.057 (Unicode 18.0), COLRv1
  (`assets/fonts/Noto-COLRv1.ttf.br`, Brotli-compressed from `Noto-COLRv1.ttf`;
  `assets/fonts/NotoColorEmoji-OFL.txt`). SIL Open Font License 1.1. Copyright (c) Google LLC.

The two large fonts are Brotli-compressed in the executable and decoded once at startup. UI-text
emoji render in colour with the bundled Noto Color Emoji (epaint's `color_fonts`), with egui's
bundled monochrome emoji fonts (Noto Emoji, SIL OFL 1.1, and emoji-icon-font, MIT) as fallbacks;
message emoji use Zalo's runtime sprite sheet. The zalor app icon (`packaging/icons`) is
original artwork under the project licence. Third-party Rust dependencies keep their own licences;
`deny.toml` lists the accepted ones.
