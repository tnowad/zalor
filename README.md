<p align="center">
  <img src="packaging/icons/png/256x256.png" alt="zalor logo" width="128" height="128">
</p>

<h1 align="center">zalor</h1>

<p align="center"><strong>An unofficial Zalo client, written in Rust.</strong><br>Ứng dụng Zalo không chính thức.</p>

<p align="center">
  <a href="https://github.com/tnowad/zalor/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/tnowad/zalor/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/tnowad/zalor/releases"><img alt="Releases" src="https://img.shields.io/github/v/release/tnowad/zalor?include_prereleases&style=flat-square"></a>
  <a href="LICENSE"><img alt="License: BSD-3-Clause" src="https://img.shields.io/badge/license-BSD--3--Clause-green?style=flat-square"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="docs/guide/README.md">User guide / Hướng dẫn</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <img src="docs/screenshots/desktop-light-vi.png" alt="A group chat on a computer, light theme, in Vietnamese" width="100%">
</p>
<p align="center">
  <img src="docs/screenshots/desktop-dark-en.png" alt="The same kind of chat, dark theme, in English" width="100%">
</p>
<p align="center">
  <img src="docs/screenshots/phone-chats-light-vi.png" alt="Chat list on a phone" width="24%">
  <img src="docs/screenshots/phone-chat-dark-vi.png" alt="A chat on a phone, dark theme" width="24%">
  <img src="docs/screenshots/phone-chat-light-en.png" alt="A chat on a phone, light theme" width="24%">
  <img src="docs/screenshots/phone-chats-dark-en.png" alt="Chat list on a phone, dark theme" width="24%">
</p>

The pictures are drawn by the app itself from invented chats (`scripts/screenshots.sh`).

## What it is, and what it is not

zalor is a native app for Linux, Windows, macOS and Android that signs in to your Zalo account by
QR code (or phone number and password): chats, groups, photos, files, voice messages, calls,
encrypted chats, hidden chats and an app lock, in Vietnamese and English. It also has a command
line tool ([docs/cli.md](docs/cli.md)).

It is **not** made, approved or supported by Zalo or VNG, and it is not a finished replacement for
their apps.

> [!WARNING]
> **Use a Zalo account you can afford to lose, not your main one.**
> - Zalo can lock or ban accounts that use unofficial clients.
> - Zalo allows one web/PC session per account: zalor signs out Zalo PC or Zalo Web, and they
>   sign it out.
> - Setting up encrypted chats changes your account (it takes the Zalo PC's place).

**What has not been tried with live Zalo.** Signing in and listing chats have worked against a
real account. Most of the rest has only run against made-up data: sending in one-to-one chats,
reactions, recall, sending photos and files, calls (none yet), encrypted chats, group and contact
changes. Formats were taken from the official clients, so things can fail or behave differently.
The Android app has not been run on a real phone. Details:
[api-verification.md](docs/re/api-verification.md) and [live-checks.md](docs/live-checks.md).

A picture that a message keeps on a site that is not
Zalo's loads only when you press it, so that site does not learn your IP address by itself.
Settings > General > "Load pictures from other sites" turns that off.

## Install

Download from the [releases page](https://github.com/tnowad/zalor/releases). All releases so far
are pre-releases, so take the newest in the list; this table follows 0.1.1-nightly.20261225.2. A
release can be older than the guide. `SHA256SUMS` lets you check a download.

| System | What to do |
|---|---|
| Linux, any | Download the `.AppImage` (x86_64 or aarch64), then `chmod +x zalor-*.AppImage` and run it. |
| Debian, Ubuntu | `sudo apt install ./zalor_*.deb` |
| Fedora | `sudo dnf install ./zalor-*.rpm` |
| Arch (x86_64) | `sudo pacman -U zalor-*-x86_64.pkg.tar.zst`. So far only installed in a test container, not run from there. |
| Flatpak (x86_64) | `flatpak install --user zalor-*-x86_64.flatpak`. It has not been installed or run yet. |
| Windows (64-bit) | Run `...-windows-x86_64-setup.exe`, or unpack the `.zip`. It is not signed, so Windows warns: choose "More info", then "Run anyway". |
| macOS | Open the `.dmg` and drag zalor to Applications. It is not signed: after the first try, allow it in System Settings > Privacy & Security. |
| Android 8 or newer (arm64) | Install `...-android-arm64-v8a-debug.apk` and allow installing from your browser when asked. It is a test-signed build that has never run on a phone: it installs over the APK of 0.1.1-nightly.20261224.2 but not over an older one (uninstall that first), a later version may not install over it, and uninstalling erases zalor's data on the phone. |

The Linux builds need glibc 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40). A web page with
made-up data, to look around without an account: <https://tnowad.github.io/zalor/>.

## First start

1. Open zalor. A QR code appears.
2. In Zalo on your phone, tap the QR icon, scan it and confirm.
3. To get your older messages, open Settings > Sync & backup and press
   "Sync messages from phone".

More, step by step: [the user guide](docs/guide/README.md) (English and Tiếng Việt).

## Help

- [Problems](docs/guide/en/problems.md) / [Khi gặp trục trặc](docs/guide/vi/problems.md)
- [Open an issue](https://github.com/tnowad/zalor/issues). Never post login files, backup files or
  other people's messages.

## For developers

Build, test, layout of the code and capture tools: [CONTRIBUTING.md](CONTRIBUTING.md).
Direction: [docs/ROADMAP.md](docs/ROADMAP.md); what is missing: [docs/parity.md](docs/parity.md). Packages: [docs/packaging.md](docs/packaging.md).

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

The Flatpak also ships, and zalor runs as a separate program to read the text in photos,
[Tesseract](https://github.com/tesseract-ocr/tesseract) (Apache-2.0) with
[Leptonica](https://github.com/DanBloomberg/leptonica) (BSD-2-Clause, Copyright (C) 2001-2020
Leptonica) and the Vietnamese and English models of
[tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) (Apache-2.0). Their licence texts
are in the package, under `/app/share/licenses/io.github.tnowad.Zalor`. The other packages do not
contain them.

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
