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
