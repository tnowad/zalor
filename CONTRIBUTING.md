# Contributing to zalor

zalor is an unofficial Zalo client. It is not affiliated with Zalo or VNG.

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
scripts/check.sh          # only what you changed
scripts/check.sh --full   # everything CI runs that this machine has the tools for
```

Without arguments it takes the crates changed against `origin/main` (committed or not) and the
crates that depend on them, runs `cargo fmt --check`, clippy and their tests, and runs several
test binaries at a time. It prints failures only; full logs are in `target/check-logs/`.
`--base REF` compares with another branch, `--list` shows which crates it would check, and
`CHECK_JOBS` sets how many test binaries run at once. It needs `python3`; `--full` names what it
skipped because a tool or target is missing. It does not require sccache or any linker.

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
