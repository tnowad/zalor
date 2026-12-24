# Web build

zalor ships a WebAssembly build of the desktop app: the full egui UI driven by the **scripted
fake backend** (`--fake`), compiled to `wasm32-unknown-unknown` and served as a static site on
GitHub Pages at <https://tnowad.github.io/zalor/>.

It is a **chat-only demo**. You get the real UI — chat list, message view, themes, search — but
the "backend" is the fake, scripted data used for screenshots and tests, not a live Zalo
session. There is no login, no network, and no account.

## What is gated out

The web build is the UI without the native-only or network-only parts. Gated out (or otherwise
unavailable) on the web:

- **Calls** (voice and video) and their audio/video media.
- **Voice/video message playback** and the audio/video decoding crates.
- **Screenshots / screen capture** and the screen-share stack.
- **Native file dialogs** and filesystem access.
- **System tray, desktop notifications, and single-instance** behaviour.
- **Login, realtime sync and any network** — the fake backend replaces all of it.

## Back

The browser's Back (button, gesture or Android key) closes one thing at a time, as the Android
app does, topmost first: a menu, each dialog, the photo or video viewer, a call's full-window
stage (the call goes on), the details drawer, the mention, command or sticker suggestions,
"Select text" or multi-select, in-chat search, the chat list's search and chat selection, the
conversation (a voice recording asks before it is discarded), the notification list, then it
returns to the Messages tab. On the chat list it leaves the site. Where the conversation does
not cover the chat list, the list's search and selection close before it. The list is `Layer` in
`crates/zalor-ui/src/app/back.rs`.

A page cannot cancel Back, so the script in `index.html` keeps one history entry for each level
the app can go back. `WebBack` (given to `launch_web`) reports that depth, which the script matches
with `pushState` or `history.go`, and takes a request for each level Back went up (`zalor_back`,
exported by `apps/zalor-web`). Limits:

- Forward cannot reopen what Back closed; it does nothing visible, and the Back after it may too.
- A dialog that Escape does not close (an incoming call) does not get its history entry back, so
  a further Back leaves the site.
- A reload starts the demo over and drops the extra entries.

## Building and running locally

The web crate is `apps/zalor-web`, built with [trunk](https://trunkrs.dev) 0.22.2. You need the
`wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`), `trunk`, and a
`wasm-bindgen-cli` matching the crate.

```sh
# install the tools (the versions the build is known to work with)
cargo install trunk --version 0.22.2 --locked
cargo install wasm-bindgen-cli --version 0.2.130 --locked

# serve with hot-reload (dev), at http://127.0.0.1:8080/zalor/
cd apps/zalor-web
trunk serve

# build the static site (release) into apps/zalor-web/dist/
trunk build --release
```

`trunk serve` starts a local dev server with automatic rebuild. It serves the app under `/zalor/`
(see below), so open <http://127.0.0.1:8080/zalor/>. `trunk build` emits a static site under
`apps/zalor-web/dist/` (trunk's default output dir).

## The `/zalor/` base path

The site is a GitHub **project** page, so it is served under the repository subpath, not at the
domain root: <https://tnowad.github.io/zalor/>. Asset and script URLs must resolve relative to
`/zalor/`, otherwise the page loads nothing. Trunk 0.22 supports this with `--public-url`:

```sh
trunk build --release --public-url /zalor/
```

(The same value is set as `public_url` in `apps/zalor-web/Trunk.toml`, so a plain `trunk build
--release` and `trunk serve` are also correct.) Keep it in sync with the repository name if the
site ever moves.

## Deployment

The site is published **from a branch, built on the machine doing the deploy** — there is no
GitHub Actions workflow for it:

```sh
# builds apps/zalor-web/dist/ and force-pushes it to the gh-pages branch
packaging/web/deploy.sh
```

The script runs `trunk build --release`, adds `.nojekyll`, copies the output into a `gh-pages`
worktree and pushes it. GitHub Pages serves that branch at <https://tnowad.github.io/zalor/>.
The branch is generated output: never edit it by hand, and do not merge it into `main`.

Repository Settings → Pages must use **Source: Deploy from a branch**, branch `gh-pages`, folder
`/ (root)`. Because the branch holds a full static site, a deploy is independent of GitHub
Actions (and of CI minutes).

Each deploy also needs the native build to stay green; before publishing, the usual checks still
apply:

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo check -p zalor-web --target wasm32-unknown-unknown
```
