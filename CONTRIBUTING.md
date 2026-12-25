# Contributing to zalor

zalor is an unofficial Zalo client. It is not affiliated with Zalo or VNG.

## Build from source and run

Rust 1.95 or newer (`rust-version` in `Cargo.toml`). On Linux, `zalo-client`'s keyring backend
needs the D-Bus headers (`libdbus-1-dev` / `dbus-devel`) and `pkg-config`; calls need the ALSA
headers (`libasound2-dev` / `alsa-lib`). The full list is in
[docs/packaging.md](docs/packaging.md).

egui, eframe and winit come from the storytold fork (Vietnamese IME patches), fetched by git.
`.cargo/config.toml` sets `net.git-fetch-with-cli`, so a git config that rewrites GitHub URLs
to ssh works too.

```sh
cargo run -p zalor              # desktop app: QR login, chats, realtime
cargo run -p zalor -- --fake    # scripted fake backend, no account (or ZALOR_FAKE=1)
cargo run -p zalor-cli -- login # CLI, see docs/cli.md
cargo build --release
packaging/linux/install-files.sh target/release ~/.local   # per-user install on Linux
```

The web build (the UI on the fake backend) is described in [docs/web.md](docs/web.md).

## Layout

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

## Screenshots and the user guide

`scripts/screenshots.sh` draws the pictures in `docs/screenshots` again (headless, invented
chats). The guide is in `docs/guide`; a test checks the on-screen words it quotes against the
language files (see [docs/guide/README.md](docs/guide/README.md)).

## Capture tools

`tools/capture` records what the official Zalo PC client (through zalo-for-linux) or Zalo Web
sends and receives, redacts it, and converts it into test fixtures under
`crates/*/tests/fixtures/captured/`. Those fixtures stay out of git until reviewed, and the
tests skip without them. See [tools/capture/README.md](tools/capture/README.md) and
[tools/capture/web/README.md](tools/capture/web/README.md). The capture tools also need a
throwaway account.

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

## Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check          # cargo install --locked cargo-deny
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

On Linux the build needs `libdbus-1-dev` and `pkg-config` (keyring). The capture
tools have their own tests; see "Development" in `tools/capture/README.md`.

CI runs all of these, plus a build on the minimum supported Rust version
(`rust-version` in the root `Cargo.toml`). Keep the workspace lints; do not add
`unsafe` code.

## Check before you push

```sh
scripts/check.sh             # fmt, clippy and tests of what you changed
scripts/check.sh --changed   # and the other CI checks that your change can affect
scripts/check.sh --full      # everything CI runs that this machine has the tools for
```

It takes the crates changed against `origin/main` (committed or not), the crates that depend on
them, and the crates whose tests read the changed files (the source-scanning guard tests run for
any source change). Test binaries run several at a time, the slowest of the last run first; what
needs no cargo build runs beside the cargo steps. It prints failures only; full logs are in
`target/check-logs/`. `--changed` adds the wasm and Android checks, the feature sets, rustdoc,
cargo-deny, the capture tools and the packaging linters, each only when the change can affect it.

`--base REF` compares with another branch, `--list` shows which crates it would check, `--plan`
which CI jobs the change can affect (CI asks this on branches), and `CHECK_JOBS` sets how many
test binaries run at once. It needs `python3`, uses CI's Rust version when rustup has it, and
names what it skipped because a tool or target is missing. It does not require sccache or any
linker.

Tests wait for what should happen with a generous limit (a minute), which costs nothing when they
pass; a short fixed time is only for showing that something does *not* happen. A test must not
depend on how fast or how busy the machine is.

While editing, `cargo check -p <crate>` and `cargo test -p <crate> <filter>` are quicker still.

## Fast builds

The dev profile (root `Cargo.toml`) keeps debug info to line tables for the workspace, drops it
for dependencies, and optimizes dependencies (`opt-level = 1`). The workspace crates are not
optimized, so an edit compiles as fast as before; the tests spend their time in egui, the image
codecs and the hashes and run several times faster. The first build of the dependencies takes
longer, once. Beyond that:

- **Linker.** Rust 1.90+ on x86_64 Linux already links with `rust-lld`. mold is a
  bit faster still: `sudo pacman -S mold clang`, then put this in your own
  `~/.cargo/config.toml` (not in the repo, so CI and other platforms are
  unaffected):

  ```toml
  [target.x86_64-unknown-linux-gnu]
  linker = "clang"
  rustflags = ["-C", "link-arg=-fuse-ld=mold"]
  ```

- **sccache** caches dependency builds across clones and `cargo clean`:
  `sudo pacman -S sccache`, then `export RUSTC_WRAPPER=sccache` (shell profile).
  Do not combine it with `CARGO_INCREMENTAL=1` for the workspace crates (cargo
  skips sccache for incremental ones anyway); dependencies are what it caches.
- **Lean run.** `cargo dev` is `cargo run -p zalor --no-default-features`: no real
  call audio (cpal/ALSA) or camera capture (nokhwa), saving about 20 s on a clean
  build. `cargo dev-check` is the matching `cargo check`. The default build, CI and
  releases keep both features (`call-audio`, `call-camera`).
- **Debugging with locals.** Line tables give backtraces and breakpoints but not
  variable values. Use `CARGO_PROFILE_DEV_DEBUG=2 cargo build` when you need them.
- Do not set `CARGO_INCREMENTAL=0` in your shell; CI does, the dev loop should not: it makes the
  rebuild after a one-line change several times slower.
- **Disk.** `target/debug/incremental` grows with every edit, to gigabytes. It is safe to delete
  when no build is running; the next rebuild of each workspace crate is then a full one.
- **Perf tests.** `perf_frame_times_with_a_big_state` is `#[ignore]`d (about 160 s in
  debug). Run it in release:
  `cargo test -p zalor-ui --release perf_ -- --include-ignored --nocapture`.
  CI runs it with `--ignored`.

## Keep contents out of logs

A type that holds message text, a name, a phone number or a secret does not derive `Debug`; it
lists what may be printed with `zalo_redact::redacted_debug!`. Do not format such a string into
a log, error or panic message, and run serde errors over such data through `zalo_redact::scrub`.

## Ported code needs attribution

Code ported from another project keeps its origin visible:

- Say what it was ported from (project, path and, where known, commit) in the
  module or crate doc comment, and add the original authors to the crate's
  `authors` field.
- Keep the upstream copyright notice. For BSD/MIT code, add the copyright line
  to `LICENSE` (or a `THIRD_PARTY` notice); for Apache-2.0 code, keep its NOTICE
  and state what changed.
- Only port from permissively licensed sources. Check the licence table in
  `docs/re/prior-art.md` first; projects marked "learn only" there must not be
  copied.

## Never vendor Zalo's files

Do not commit Zalo's own JavaScript bundles, `.wasm` binaries, installers,
assets or other artefacts, in full or in part. Protocol facts (endpoints, command
numbers, key derivation recipes) may be reimplemented from the notes in
`docs/re/`. Backups (`*.zbak`), captures and session files stay out of the
repository too.

## Use a throwaway account

Test against a throwaway Zalo account, never your main one. A web/PC realtime
session from zalor kicks the official Zalo Web/PC session, and accounts can be
locked or banned, mostly for high request volume. Scrub tokens, cookies, phone
numbers and user IDs from logs and fixtures before you commit them.
