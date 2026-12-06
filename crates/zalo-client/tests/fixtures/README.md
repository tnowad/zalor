# Test fixtures

`captured/<session>/` holds fixtures generated from real Zalo traffic by
`tools/capture/to_fixtures convert` (see `tools/capture/README.md`, §7):
`http_exchanges.jsonl`, `login_flow.json` and `manifest.json`.

**Captured fixtures stay out of git until they have been reviewed.** The directory is
ignored by the root `.gitignore`. Before adding a set (`git add -f`, in a commit of its
own), run `python3 tools/capture/to_fixtures scan` on it (0 findings) and review the keys
and strings as in `tools/capture/README.md` §6. Raw fixtures (`--allow-secrets`) never
go into git.

The tests that read them (the captured-exchange checks in `src/api/tests.rs`) skip when
the fixtures are absent.
