# zalor roadmap

A native, cross-platform Zalo client in Rust, built the craft-anything way: study the official
client, then rebuild it cleanly rather than repackage it. This page gives the direction; what is
missing is listed in [parity.md](parity.md), and how the app is put together in
[architecture.md](architecture.md).

## Decisions

- zalor is an independent codebase. Protocol logic is ported, with attribution, from permissively
  licensed prior art (zca-js MIT, ctdozlite MIT/Apache, zcago MIT) and zalo-for-linux
  (BSD-3-Clause); [re/prior-art.md](re/prior-art.md) has the licence table. Zalo's own JavaScript
  and wasm files are never vendored.
- Zalo PC speaks the web client's protocol (re/pc-network.md), so no wasm is needed for it.
- One web/PC realtime session per account: zalor signs out Zalo Web and PC (cmd 3000). Use a
  throwaway account; the bans reported so far follow volume.

## Direction

1. Parity with Zalo PC: the daily features are built; next, confirm on the wire what is only
   read from the official bundle.
2. Trustworthy with real accounts: nothing lost, nothing sent twice, encrypted chats never leak.
3. Desktop first (Linux, Windows, macOS), then Android from the same crates; the web build stays
   a demo on the scripted backend.
