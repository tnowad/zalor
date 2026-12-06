# zalor

Native, cross-platform Zalo client written in Rust. Unofficial; not affiliated with Zalo/VNG.

Status: the protocol core (stage 1) and the CLI work; the egui desktop app (stage 2) runs on the
real backend but has not been tested live yet. See [docs/ROADMAP.md](docs/ROADMAP.md).

> **Use a throwaway Zalo account.** zalor speaks the Zalo Web/PC protocol. Zalo allows one
> web/PC realtime session per account, so `zalor tail` and the desktop app kick the official
> Zalo Web/PC session (and vice versa), and accounts can be locked or banned, mostly for high
> request volume. Never point zalor at your main account.

## Workspace

| Path | What it is |
|---|---|
| `crates/zalo-proto` | Wire formats: TLV/BinNet, pre-login `ParamCipher`, session cipher, websocket frames |
| `crates/zalo-client` | HTTP transport, host map, QR login, persisted session, typed API calls |
| `crates/zalo-realtime` | Realtime websocket client: handshake, keepalive, reconnect, typed events |
| `crates/zalo-sync` | Sync V2 session crypto, chunk decoding and trusted-device linking (pure; `zalo-client` drives it) |
| `crates/zalo-backup` | Zalo PC `ZDB4.0` backup decryption |
| `crates/zalo-call` | Call engine wire formats: RTP/RTCP, SRTP, ZRTP framing (pure, stage 3) |
| `crates/zalor-model` | Desktop app state and reducer (no egui, no async runtime) |
| `crates/zalor-ui` | egui screens and widgets, the only crate that uses egui/eframe |
| `apps/zalor-cli` | `zalor` command-line binary |
| `apps/zalor` | `zalor-desktop` egui desktop app |
| `tools/capture` | Capture tools for the official client and Zalo Web, and the fixture converter |

## Build and run

Rust 1.95 or newer (`rust-version` in `Cargo.toml`). On Linux, `zalo-client`'s keyring
backend needs the D-Bus headers (`libdbus-1-dev` / `dbus-devel`) and `pkg-config` at build
time; the desktop crates need no other system packages to build.

egui, eframe and winit come from the storytold fork (Vietnamese IME patches), fetched by git.
`.cargo/config.toml` sets `net.git-fetch-with-cli`, so a git config that rewrites GitHub URLs
to ssh works too.

```sh
cargo build --release

# CLI (binary `zalor`)
cargo run -p zalor-cli -- login            # QR login, saves the session
cargo run -p zalor-cli -- whoami           # stored session, no network
cargo run -p zalor-cli -- chats            # also: me, friends, groups, history
cargo run -p zalor-cli -- sync             # copy history (1-1 too) from the phone; confirm there
cargo run -p zalor-cli -- history --user ID   # 1-1 history from the synced copy (--group ID: server)
cargo run -p zalor-cli -- tail             # follow realtime events (takes over Web/PC)
cargo run -p zalor-cli -- logout           # delete the local session
ZALOR_BACKUP_KEY=... ./target/release/zalor backup decrypt backup.zbak out/

# Desktop app (package `zalor`, binary `zalor-desktop`)
cargo run -p zalor                         # real backend: QR login, chats, realtime
cargo run -p zalor -- --fake               # scripted fake backend, no account (or ZALOR_FAKE=1)
```

`zalor --help` and `zalor <command> --help` list every option (`login --dry-run` prints the
first request without touching the network).

Commands that change state (each takes `--user ID` for a 1-1 chat or `--group ID`). The 1-1,
receipt, reaction and recall calls follow the official PC client but have not been confirmed on
the wire yet ([docs/re/api-verification.md](docs/re/api-verification.md)); on failure they print
the server's `error_code` and message. End-to-end encrypted chats are not supported.

```sh
zalor send --user ID hello there           # prints the msgId and cliMsgId of the sent message
zalor typing --user ID                     # "typing..."
zalor read --user ID                       # read receipts for the newest synced messages
zalor react --user ID --msg MSG_ID --icon heart   # type from the stored message, or --type
zalor recall --user ID --msg MSG_ID        # your own message; error 211 = refused/too old
```

Settings (language, theme, notifications, start at login, keyboard shortcuts, backup and
restore): see [docs/settings.md](docs/settings.md).

Packages and releases (AppImage, Flatpak, Arch, Windows, macOS): see
[docs/packaging.md](docs/packaging.md).

Development checks (`CONTRIBUTING.md` has the full list):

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
- [Phosphor Icons](https://phosphoricons.com), regular weight (`assets/fonts/Phosphor.ttf`, as
  shipped in the egui-phosphor 0.15 crate). MIT
  ([Phosphor-LICENSE.txt](crates/zalor-ui/assets/fonts/Phosphor-LICENSE.txt)). Copyright (c)
  2020-2021 Phosphor Icons.

Emoji render with egui's bundled monochrome emoji fonts (Noto Emoji, SIL OFL 1.1, and
emoji-icon-font, MIT), which come with the `epaint_default_fonts` crate. The zalor app icon
(`packaging/icons`) is original artwork under the project licence. Third-party Rust dependencies
keep their own licences; `deny.toml` lists the accepted ones.
