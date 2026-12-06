# Test fixtures

`captured/<session>/` holds fixtures generated from real Zalo traffic by
`tools/capture/to_fixtures convert` (see `tools/capture/README.md`, §7), plus the
hand-derived `captured/web-1/ws_shapes.jsonl` (payload key names and type tags only).

**Captured fixtures stay out of git until they have been reviewed.** The directory is
ignored by the root `.gitignore`. Before adding a set (`git add -f`, in a commit of its
own), run `python3 tools/capture/to_fixtures scan` on it (0 findings) and review the keys
and strings as in `tools/capture/README.md` §6. Raw fixtures (`--allow-secrets`) never
go into git.

The tests that read them (`tests/captured.rs` here, and `tests/fake_server.rs` in
`zalo-realtime`) print a `skipping:` message and pass when the fixtures are absent.
