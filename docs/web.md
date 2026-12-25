# Web build

zalor ships a WebAssembly build of the desktop app: the full egui UI driven by the **scripted
fake backend** (`--fake`), compiled to `wasm32-unknown-unknown` and served as a static site on
GitHub Pages at <https://tnowad.github.io/zalor/>.

It is a **chat-only demo**. You get the real UI — chat list, message view, themes, search — but
the "backend" is the fake, scripted data used for screenshots and tests, not a live Zalo
session. There is no login, no network, and no account.

## What the web build can and cannot do

The browser gives a page no raw sockets, no threads here (no cross-origin isolation on GitHub
Pages), no file system and no way to set the headers Zalo's servers want on a request, and
Zalo's servers do not allow another site to read their answers (CORS). A real session in the
browser would therefore need a proxy that sees the account's traffic, which zalor does not run.

| Area | On the web | Why, where it is less than the desktop |
|---|---|---|
| Chats, messages, search, settings, themes, English and Vietnamese | yes, on the fake backend | |
| Sign-in, realtime, sync, sending anything | no | see above; the fake backend replaces it |
| Calls, voice and video messages | no | the media crates are native (OpenH264, audio devices) |
| Screenshots, sticker maker, export, backup | no | no screen capture or file system |
| Sending files and videos | no | the send path takes file paths |
| Pictures: paste, drop, "open with" | yes, into the message box | |
| Copying text and pictures | yes | the browser may ask |
| Keeping settings or history between visits | no | nothing is stored (see "Safety") |
| Desktop notifications, tray | no | the fake backend has nothing to notify of after the page closes; the unread count goes to the title and the installed app's badge |
| App lock | works for the visit | nothing is stored, so a reload removes it |

## Start-up

The page shows the app as soon as the wasm module is compiled (the browser compiles it while it
downloads). Release builds use the `web` profile (root `Cargo.toml`: size first, fat LTO) and
binaryen, which also drops the name section. The colour emoji font (2.4 MB, already compressed)
is not in the module: `page.js` fetches it after the first picture and egui's one-colour emoji
stand in until then.

Measured with headless Chromium on the build machine (software GL), median of five cold starts,
"first picture" being the first frame after WebGL first draws:

| | before | after |
|---|---|---|
| wasm | 22,148,462 bytes | 12,578,954 bytes (-43%) |
| wasm, gzip (what GitHub Pages sends) | 8,622,259 bytes | 5,098,735 bytes (-41%) |
| first picture, localhost | 1.04 s | 0.78 s |
| first picture, 20 Mbit/s and 40 ms | 6.08 s | 3.86 s |

The times were taken on an otherwise quiet machine. What is left is mostly code (egui, the UI)
and egui's own default fonts.

## Installing and offline

`manifest.webmanifest` and `web/sw.js` make the site installable and start it without a network.
While there is a network it wins (only trunk's hashed files are taken from the cache first), so
a page cannot be stuck on an old version. The cache holds exactly one build, taken whole when its
worker installs; a new worker takes over at once, removes the old cache and the open page offers
a reload. `packaging/web/postbuild.py` (a trunk hook) writes the worker's version and file list.

Where the browser supports it (Chromium), the installed app also:

- takes shared text and links (`share_target`) and asks which chat to send them to;
- opens PNG, JPEG, WebP and GIF files (`file_handlers`): they wait for the message box;
- shows the unread count on its icon.

Shared files are not taken: the "Send to..." picker works on file paths, which the web has not.

## Input

- Touch, long press, swipes and pinch are the app's (`touch-action: none`; the page itself does
  not scroll or zoom under them). The browser's own zoom (Ctrl +/-, accessibility settings) is
  left to the browser; egui's zoom keys are off.
- The on-screen keyboard shrinks the app (`visualViewport`), notches are kept clear
  (`safe-area-inset-*`), and the layout works from 320 px wide.
- Input methods (Vietnamese Telex and VNI included) compose in a hidden text field that eframe
  keeps at the caret.
- A picture pasted, dropped or opened becomes a chip in the message box, and waits until that box
  has the keyboard: nothing is sent by the gesture alone.
- Right click opens the app's menus.

## Accessibility

egui's accessibility tree is mirrored into DOM elements under the canvas (`web/a11y.js`,
`platform/web_a11y.rs`): roles, names, states, values and live regions, placed where they are
drawn, so that a screen reader can read the app, explore it by touch and act on it (click, focus,
adjust). Password fields' contents are left out, and what a lock or hidden chat keeps off the
screen is not in the tree. The mirror is out of the Tab order: the keyboard stays the app's.

The browser's colour scheme, `prefers-contrast` or forced colours, `prefers-reduced-motion` and
language are followed, unless the app's own settings say otherwise.

## Safety

- Content security policy (release builds): scripts only from the site and trunk's inline start
  script by hash, `wasm-unsafe-eval` and nothing else of eval, styles only from the site, no
  requests to anywhere else. A `<meta>` policy cannot forbid framing (`frame-ancestors`), and
  GitHub Pages sends no headers of ours.
- Nothing of an account is stored: no `localStorage`, `sessionStorage`, IndexedDB or cookies.
  The only cache holds the site's own files. A reload or sign-out leaves nothing behind.
- Tabs do not share anything but that cache; each runs its own demo.

## Testing

```sh
(cd apps/zalor-web && trunk build --release)
node packaging/web/browser-test.mjs    # node 22 and docker (a headless Chromium image)
python3 packaging/web/postbuild.py --check
cargo test -p zalor-ui --lib web_
```

Not verified: real phones and iOS Safari, Firefox, real screen readers, the system's share sheet
and "open with" (they need an installed app), and the icon badge.

## Back

The browser's Back (button, gesture or Android key) closes one thing at a time, as the Android
app does, topmost first: a menu, each dialog, the photo or video viewer, a call's full-window
stage (the call goes on), the details drawer, the mention, command or sticker suggestions,
"Select text" or multi-select, in-chat search, the chat list's search and chat selection, the
conversation (a voice recording asks before it is discarded), the notification list, then it
returns to the Messages tab. On the chat list it leaves the site. Where the conversation does
not cover the chat list, the list's search and selection close before it. The list is `Layer` in
`crates/zalor-ui/src/app/back.rs`.

A page cannot cancel Back, so `web/page.js` keeps one history entry for each level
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
