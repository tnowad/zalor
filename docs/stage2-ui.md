# Stage 2 plan: the zalor desktop UI

Stage 2 adds the `apps/zalor` egui desktop app on top of `zalo-client` (see [ROADMAP.md](ROADMAP.md)).
This plan covers what storytold/craft-libs provides, what storytold/craft-anything actually does, what a
chat client still needs, and a proposed architecture with a build order.

Sources were read on 2026-12-06 at these commits. Citations use `repo:path@commit`.

| Repo | Commit | Date |
|---|---|---|
| storytold/craft-libs (`main`) | `80a65f84` (80a65f843756bef7dc15e7ebbdce9b6a86321730) | 2026-12-05 |
| storytold/craft-anything (`main`) | `bb3209f6` (bb3209f684b1c46c7bb03a7786a9bef06c02738a) | 2026-12-04 |
| storytold/egui (fork pinned by craft-libs) | `399fc6e0` | n/a |
| storytold/winit (fork pinned by craft-libs) | `3fd7ae64` | n/a |

## 0. Summary

- **craft-anything does not use craft-ui.** It is a plain **egui/eframe 0.36** app (crates.io egui
  with two vendored patches). Its UI is its own crate, `crates/ui-egui`, and it uses craft-libs only
  for parsers, `craft-update` and `craft-nightly`. None of its craft-libs dependencies are
  `craft-ui`, `craft-settings` or `craft-ipc`
  (`craft-anything:Cargo.toml@bb3209f6` lines 13-56 and 67-70; `craft-anything:crates/ui-egui/Cargo.toml@bb3209f6`).
  "The craft-anything way" therefore means its structure: a thin `main.rs`, a UI crate, an engine
  crate without egui, workers on threads that call `request_repaint`, and packaging scripts. It does
  not mean a craft-ui app. The craft-ui framework is newer, and PhotoCraft is the app being ported to
  it (`craft-libs:docs/craft-framework.md@80a65f84` §9.9).
- **craft-ui runs on egui 0.37 from a storytold fork**, not crates.io egui. Every egui crate and
  winit are patched to `storytold/egui@399fc6e0` and `storytold/winit@3fd7ae64`. A consumer **must
  copy the same `[patch.crates-io]` block** into its own root `Cargo.toml`, because `[patch]` only
  applies at the workspace root (`craft-libs:Cargo.toml@80a65f84` lines 336-348;
  `craft-libs:docs/craft-framework.md@80a65f84` §3.7).
- **Pin craft-libs by `rev`.** The README describes a `v0.1.0` tag, but no tag or release exists on
  GitHub today (`git ls-remote --tags` returns nothing). Pin every craft-libs crate to one full
  commit SHA, as craft-anything does (`rev = "cdee9b8a…"`).
- **MSRV:** craft-libs needs Rust **1.95** and craft-anything uses 1.97. zalor's `rust-version = "1.88"`
  must go up to at least 1.95. The local toolchain is 1.97.1.
- **Licence:** craft-libs is `MIT OR Apache-2.0`, which works with zalor's BSD-3-Clause. Code copied
  from craft-anything's packaging scripts keeps its notice.
- **The most important gap is Vietnamese IME on Linux.** The storytold egui/winit fork is ahead of
  upstream here. It has Wayland `text-input-v3` surrounding text and `DeleteSurroundingBytes`, which
  surrounding-text Telex engines need. That is a strong reason to build on the fork, and therefore on
  craft-ui, rather than plain egui 0.36. The X11/XIM path is still weak, and the app has to be tested
  against fcitx5 and ibus engines (§3.1).
- **Not in craft-libs:** system tray, desktop notifications, a bottom-anchored chat-log list and
  rich-text message rendering.

## 1. craft-libs

### 1.1 Shape

- 250 crates in one workspace (`crates/*`), edition 2024, resolver 3, licence `MIT OR Apache-2.0`,
  `rust-version = "1.95"`, `unsafe_code = "forbid"` (`craft-libs:Cargo.toml@80a65f84`). The full
  list with one line per crate is in [Appendix A](#appendix-a-every-craft-libs-crate).
- Most crates are bounded file-format readers for the Craft creative apps, such as PSD, AEP, DOCX
  and DWG. The ones a chat client can use are listed in §1.3-1.6.
- There is a facade crate, `craft` (`crates/craft`), with one feature per crate: `ui` (the egui
  side), `ui-app` (the eframe entry point), `settings`, `ipc`, `platform-clipboard-system`,
  `image-codecs-*`, `webp-*`, `gif-frames`, `video-h264-decode`, `media-isobmff` and others
  (`craft-libs:crates/craft/Cargo.toml@80a65f84`). `craft::egui_fork::{GIT, REV}` names the fork,
  and `craft::egui_fork::check_lockfile` checks an app's `Cargo.lock` for a stray egui. An app's
  xtask calls it (`craft-libs:crates/craft/src/egui_fork.rs@80a65f84`).

### 1.2 How a consumer depends on it

```toml
# root Cargo.toml (zalor)
[workspace.package]
rust-version = "1.95"

[workspace.dependencies]
craft = { git = "https://github.com/storytold/craft-libs", rev = "80a65f843756bef7dc15e7ebbdce9b6a86321730", features = [
  "ui-app", "settings", "ipc", "platform-clipboard-system", "quit", "window", "dialogs",
  "image-codecs", "image-codecs-webp", "gif-frames", "webp-frames",
] }
eframe = { version = "0.37", default-features = false }
egui = "0.37"

# Copy this block exactly from craft-libs' root Cargo.toml at the pinned rev.
[patch.crates-io]
ecolor = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
emath = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
epaint = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
epaint_default_fonts = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui-winit = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui-wgpu = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui_glow = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui_extras = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui_kittest = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
egui_system_font_provider = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
eframe = { git = "https://github.com/storytold/egui.git", rev = "399fc6e0ea65059e37de680f11ebbd177bf7d4ff" }
# craft-libs also patches egui_demo_lib and egui_inspection; add them only if they appear in Cargo.lock.
winit = { git = "https://github.com/storytold/winit.git", rev = "3fd7ae64762f82a73b78bd24f453f82c4291067d" }
```

You can also depend on individual crates, such as `craft-ui`, `craft-settings` and `craft-ipc`, by
`git` and `rev`. Use the same `rev` for every craft-libs crate
(`craft-libs:README.md@80a65f84` "Use a released version"). Commit `Cargo.lock` and build with
`--locked`. A rev bump is its own PR, as in `craft-anything:AGENTS.md@bb3209f6` rule 10.

### 1.3 The UI stack (`craft-ui` and its sub-crates)

`craft-ui` is a facade that re-exports six crates under one root
(`craft-libs:crates/ui/src/lib.rs@80a65f84`):

| Crate | Layer | Contents |
|---|---|---|
| `craft-theme` | 0 | Token model: colour, scale, semantic and component tokens, ten built-in themes. No egui. |
| `craft-behavior` | 1 | Pure UI behaviour: press lifecycle, drags, navigation, item layout (`SpanLayout`, `SizeHint::{Auto,Height,Aspect}`), edit events. Depends on emath, not egui. |
| `craft-ui-contract` | 2-3 | Runtime (`install`, `InstallSpec`, frame input/output, focus, keys, IME engine), style, fonts (Inter bundled, script-aware fallback stack, optional `color_fonts` and `system_fonts` via fontique), primitives (`ImeSurface`, `TextInput`, textures: `TextureStore`, `TextureLoader`, `Thumbnails`), component contract, test kit. |
| `craft-ui-widgets` | 4 | Buttons, choices, fields (`TextField`, single and multi-line), `List` (virtualised), `TileGrid`, menus, pickers, tabs, tables, `notices` (toasts, notice centre). |
| `craft-ui-panels` | 5 | Sections, dialogs (`DialogHost`), docking, rails. |
| `craft-ui-canvas` / `craft-ui-patterns` | 6 | Canvas and tools, plus ready-made dialogs, preferences window and command palette. |
| `craft-ui-shell` | 7 | App shell, title bar, caption buttons, start screen, document windows. With feature `app`, also `shell::app::run`, the eframe entry point. |

**Window bootstrap** (`craft-libs:crates/ui-shell/src/shell/app.rs@80a65f84`):

- Path A, used by apps without their own eframe `App`: implement `ShellApp` (`frame_input`, `ui`,
  `logic`, `tick`, `close_requested`, `output`). Then call
  `craft_ui::shell::app::run(AppSpec::new(app_id, title, defaults).frame(decision), |ctx| app)`. This
  builds `eframe::NativeOptions` from the saved window placement and runs `eframe::run_native` with
  the runtime installed. eframe is built with `wgpu`, `x11`, `wayland` and `default_fonts`
  (`craft-libs:crates/ui-shell/Cargo.toml@80a65f84`).
- Path B, used by apps with their own eframe `App`: call the hooks in `craft_ui::shell::embed`.
  These are `install` at creation, `before_input` in `raw_input_hook`, `logic` in `logic`, and
  `before_ui` in `ui`. The hook table, including what the runtime takes over (Tab, F6, Escape, IME
  while a framework editor owns it, Ctrl+Q, the close path), is in
  `craft-libs:docs/craft-framework.md@80a65f84` §2.2.
- **Recommendation for zalor: Path B.** It keeps zalor's own `eframe::App`, as craft-anything does,
  and adopts craft-ui widgets one at a time.

**Theming:** `craft-theme` tokens with built-in themes. `craft-theme-store` adds user and suite
theme selection. `craft-platform` (`appearance`) follows the desktop's light/dark, contrast and
reduced-motion settings through the XDG portal on Linux. The fork's `Event::SystemTheme` reports OS
theme changes (`craft-libs:crates/platform/README.md@80a65f84`; `storytold/egui:PATCHES.md@399fc6e0` E33).
`craft-design-lint` ships a clippy.toml that blocks stock egui widgets and raw colours, for apps
that want to enforce the design system.

**Window frame:** `craft-window::policy::decide_for` decides whether the app draws its own title
bar or uses the system frame, for each desktop: GNOME, KDE, tiling compositors, Windows and macOS
(`craft-libs:crates/window/README.md@80a65f84`).

### 1.4 `craft-settings`

`SettingsStore::<T: Settings>::open(Location::Auto)` never fails. It returns a `LoadReport` and
writes `config.toml` atomically, 500 ms after the last change, with a `.bak` copy, a broken file
moved aside, and `migrate(from, &mut DocumentMut)` for schema versions. The API is `get`, `update`,
`tick(now)` once per frame (use its `next_deadline` with `request_repaint_after`) and `flush` on
exit.

Location rules, in order: an explicit dir, `<APP>_CONFIG_DIR` (empty means in-memory), a `portable`
marker, then `$XDG_CONFIG_HOME/<app>`, `~/Library/Application Support/<app>` or `%APPDATA%\<app>`.
`craft_settings::paths::{cache_dir, data_dir}` cover app paths
(`craft-libs:crates/settings/README.md@80a65f84`; `crates/settings/src/paths.rs`).

It is for preferences only. Session keys, cookies and the IMEI/device id belong in the OS keychain
through the `keyring` crate, which `craft-suite-account` already uses. Message caches belong in
`data_dir`.

### 1.5 `craft-ipc`, single instance, quit and dialogs

- `craft-ipc` covers local sockets and named pipes through `interprocess`, token auth, per-user
  instance **discovery** (a JSON record plus a lock file held for the app's lifetime), **launch on
  demand** and **focus hand-off** (`activate`). On Wayland, focus hand-off uses an
  xdg-activation token, which the winit fork can apply through `WindowExtWayland::activate_with_token`.
  It has no async runtime and is native only
  (`craft-libs:crates/ipc/README.md@80a65f84`; `crates/ipc/src/activate.rs`;
  `storytold/winit` commit `53388f93`).
  - **Single instance for zalor:** at start, look for a live instance record. If one exists, send
    `activate` (plus any `zalo:` URL or file) and exit. Otherwise publish a record and serve.
    `craft-platform::open::FileIntake` is the queue that receives the second instance's hand-over.
- `craft-platform`: app log with rotation and a crash hook (`logs::crash`), `clipboard` /
  `clipboard-system` (arboard, which reads text, HTML and **one bitmap as RGBA8**, including on
  Wayland), `open::open_external`, `reveal`, `temp`, `owner_only` (0600 files), `pacing`
  (frame cap, `WindowVisibility`), and `appearance`
  (`craft-libs:crates/platform/README.md@80a65f84`).
- `craft-dialogs`: native file dialogs that never block the event loop. `craft-quit`: quit the
  platform's way, including a macOS app menu. `craft-update`: release check and self-update, for
  later. `craft-host`: per-app services (`AppInfo`, i18n, settings sections, `Jobs`) installed on
  the egui context. `craft-i18n`: catalogs and collation, which matters for sorting contacts with
  Vietnamese diacritics.

### 1.6 Image and media decoding

| Need | craft-libs crate |
|---|---|
| JPEG / PNG / GIF / WebP / BMP decode | `craft-image-codecs` (`decode(&bytes)`, bounded `Limits`; JPEG via `craft-jpeg`, WebP via `image-webp`) (`craft-libs:crates/image-codecs/README.md@80a65f84`) |
| Animated GIF / WebP stickers | `craft-gif` (`frames`), `craft-webp` (`frames`, `vp8`) |
| JPEG XL (Zalo uses JXL; see `zjxl` in the roadmap) | `craft-jxl` (`decode`, jxl-oxide, pure Rust) |
| HEIC from phones | `craft-heif` (`decode`) |
| MP4 thumbnails | `craft-media` (`isobmff` demux) + `craft-video` (`h264-decode`, pure Rust). This replaces a native `mp4thumb`. |
| GPU upload and thumbnail cache | `craft-ui-contract` `TextureStore` / `TextureLoader` / `Thumbnails` (keyed, budgeted, background lanes, cancel) |

craft-anything instead uses `egui_extras::install_image_loaders` plus resvg for SVG icons
(`craft-anything:crates/ui-egui/src/lib.rs@bb3209f6` `setup_context`).

### 1.7 Versions

| Item | craft-libs `main` | craft-anything |
|---|---|---|
| egui / eframe | **0.37**, storytold fork `399fc6e0` | **0.36**, crates.io + `vendor/egui-wgpu` |
| winit | storytold fork `3fd7ae64` (craft/0.30.13 + Wayland and IME patches) | `vendor/winit` (Windows DPI fix) |
| wgpu | 30 | via eframe 0.36 |
| accesskit | 0.25 | via eframe |
| MSRV | 1.95 | 1.97 |

Sources: `craft-libs:Cargo.toml@80a65f84`, `craft-anything:Cargo.toml@bb3209f6` lines 9, 67-70 and 132-139.

## 2. How craft-anything is built

### 2.1 Crates and layering

`craft-anything:AGENTS.md@bb3209f6` (Repository map) describes the layering: `crates/` from L0
(evidence, formats) up to L6 `ui-egui`, which is **the only crate that uses egui, eframe, winit or
rfd**. `cargo xtask layers` enforces this (`craft-anything:xtask/src/main.rs@bb3209f6`). Every UI
action also has a row in a headless-parity table
(`crates/ui-egui/tests/headless_parity.rs`), so the engine can do everything without a window.
zalor should copy this rule: `zalo-client` and the app model must never depend on egui.

### 2.2 `apps/craft-anything/src/main.rs@bb3209f6`

1. Parses launch arguments, handles `--version`, and finishes a pending self-update helper
   (`craft_anything_ui_egui::updates::finish_helper`).
2. Sends logs to `desktop.log` beside the settings, because the window app has no console.
3. **Start guard** (`startup/mod.rs`): writes a locked marker file before the window opens and
   removes it after the first frames. If a marker is found at the next start, the GPU driver
   crashed, and the app picks another renderer (`renderer.rs`, Windows DX12 → Vulkan → GL → WARP).
4. Builds the engine (`Engine::shared_with`) and AI hub as `Arc`s **before** the window, and runs
   startup sweeps on a named `std::thread`.
5. Builds the `ViewportBuilder` with app id `ai.storyteller.craft-anything`, size and min size,
   drag-and-drop, and its own title bar (`with_decorations(false)`; macOS uses a full-size content
   view instead). It sets the icon from PNG and `persistence_path` for eframe storage.
6. Adjusts wgpu: raises `max_texture_dimension_2d` to the adapter's limit (#1639). On Linux,
   `linux_gpu::pick_adapter` picks the GPU that drives the screen, not the discrete one (#571).
7. Runs `eframe::run_native` inside `catch_unwind`, because eframe 0.36 wgpu panics without a GPU.
   On failure it shows an `rfd::MessageDialog` with the log path.

### 2.3 App state and background work

- `CraftApp` (`crates/ui-egui/src/lib.rs@bb3209f6`, line ~518) is one large struct owned by the UI
  thread. It holds `Arc<Engine>`, `UiState`, the settings copy, `jobs: Jobs<Done>` and view
  snapshots. `impl eframe::App for CraftApp` is at line ~2795. Preferences are serde JSON in eframe
  `Storage`.
- **No async runtime.** There is no tokio anywhere in the workspace. `jobs.rs` runs each job on a
  named `std::thread`, catches panics (a panic becomes an `Err`), sends `Finished<T>` over
  `std::sync::mpsc`, and calls `ctx.request_repaint()`. The UI drains results with `try_recv` once
  per frame (`Jobs::poll`). Progress goes through `Arc<Mutex<Option<Progress>>>`, with
  `request_repaint` on each report, and cancellation through a `CancelToken`. Polling views use
  `request_repaint_after`.
- Clipboard images come from `arboard` (`image-data`, `wayland-data-control`). File dialogs come
  from `rfd` on a worker thread. The macOS menu bar uses `muda`.

### 2.4 Packaging and CI

| Target | File | Tooling |
|---|---|---|
| Linux AppImage (+ .zsync), .deb, .rpm, .tar.gz | `packaging/linux/package.sh`, `nfpm.yaml`, `AppRun`, `*.desktop`, `*.metainfo.xml.in`, `postinst.sh` | `appimagetool` (pinned, downloaded) and `nfpm`. Built on Ubuntu 22.04 (glibc 2.35). The dlopen'd X11, Wayland, xkbcommon, Vulkan and EGL libraries are listed as package dependencies by hand. |
| Flatpak | `packaging/linux/flatpak/*.yml`, `flatpak-bundle.sh`, `flatpak-oci.sh` | flatpak-builder |
| Windows MSI + portable zip | `packaging/windows/package.ps1`, `craft-anything.wxs`, `.wxl` | WiX v5, `+crt-static`, `winresource` in `apps/craft-anything/build.rs` for the icon and VERSIONINFO |
| Windows signing | `packaging/windows/sign.ps1` | signtool with a .pfx (`WINDOWS_CERTIFICATE`), or **Azure Trusted Signing** (`AZURE_*`). Unsigned with a warning if neither is set. |
| macOS DMG | `packaging/macos/package.sh`, `Info.plist.in`, `entitlements.plist`, `dmg/generate.py`, `import-cert.sh`, `verify.sh` | codesign (ad hoc `-` by default), notarisation with `APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID`, universal binary |
| FreeBSD, web | `packaging/freebsd/`, `packaging/web/` | n/a |
| Icons | `packaging/icons.sh`, `xtask ico` | n/a |

CI (`.github/workflows/*.yml@bb3209f6`) consists of thin callers of reusable workflows in
**storytold/craft-common-actions** at `@main`: `gate.yml` (runs `cargo xtask ci`), `release.yml`
(on a push to the `release` branch, with Apple, Windows/Azure and `LINUX_SIGNING_KEY` secrets),
`nightly*.yml`, `packaging-lint.yml` and `freebsd.yml`. zalor cannot inherit those secrets, so it
should copy the scripts and write its own small workflows. The gate installs
`libxkbcommon-dev libwayland-dev libx11-dev libxrandr-dev libxi-dev libgl1-mesa-dev libgtk-3-dev`.

`xtask` (`xtask/src/main.rs`) handles `layers`, `locks`, `fmt`, `licenses` (cargo-about with
`about.toml`/`about.hbs`), `version`, `secrets`, `ico` and `ci`. `deny.toml` is for cargo-deny.

## 3. Fit for a chat app

| Need | Status in craft-libs | Approach for zalor |
|---|---|---|
| Window, title bar, theming, HiDPI | Yes. eframe/winit handle per-monitor scale. The fork fits surfaces to `max_texture_dimension_2d` (E2/E3). `craft-window` decides the frame. The runtime has its own `RootEnv::scale`. | Use as is. Copy craft-anything's Linux adapter picker and its texture-limit fix if they are not already in the fork. Test at 1.25, 1.5 and 2.0 on Wayland, where fractional scale comes from `wp_fractional_scale` in winit 0.30. |
| Fonts with Vietnamese diacritics | Partial. craft-ui bundles **Inter** and a script-aware fallback chain. Its comment notes that egui's default Ubuntu-Light lacks Vietnamese `ổ` and `ạ` (`craft-libs:crates/ui-contract/src/fonts/stack/chain.rs@80a65f84` ~L315). | Use craft-ui fonts. With plain egui, zalor would have to bundle Inter or Noto Sans itself. |
| Colour emoji | Opt-in. `craft-ui-contract` feature `color_fonts` turns on epaint COLR/sbix/CBDT glyphs. | Enable `color_fonts` and bundle **Noto Color Emoji** (COLRv1) or Twemoji COLR. Map Zalo's text emoticons like `:)` and `/-heart` to Unicode or sticker images in the app model. |
| Rich text in messages (bold, italic, underline, strike, colour, size ranges; mentions; links) | Not for chat. `craft-flow` and `craft-markdown` are document models. | Parse Zalo's style ranges (where the message carries them is still to be confirmed in stage 1 RE) into spans and build an `egui::text::LayoutJob` per message. Links and mentions are hit-tested with `Galley::cursor_from_pos`. Cache the galley by (msg id, width, theme generation). |
| Virtualised message list | Partial. `craft-ui-widgets::List` is virtualised with variable heights (`SizeHint::Auto`) but is a selection list, not a reversed, bottom-pinned log. | Write a `MessageLog` widget on `egui::ScrollArea::vertical().stick_to_bottom(true).show_viewport(...)` with a prefix-sum height cache. It keeps the scroll anchor when older history is prepended, groups messages by day and sender, and loads more when near the top. The chat list (~1k rows, fixed height) can use `List` or `show_rows`. |
| Image and video thumbnails | Yes. See §1.6 and `Thumbnails`/`TextureStore`. | Decode on worker lanes, downscale to the bubble size × `pixels_per_point`, and keep an LRU texture budget. Animated stickers advance by `request_repaint_after(frame_delay)` only while visible. |
| Clipboard images (paste to send, copy image) | Yes. `craft-platform` `clipboard-system` (arboard; RGBA8 read, PNG through the app's decoder; Wayland `data-control`). | Use it. Encode pasted RGBA to JPEG/PNG with `craft-image-codecs` before upload. |
| Drag and drop files | eframe `with_drag_and_drop(true)` + `craft-platform::open::DroppedFile`. | Use it. |
| **System tray** | **None** (the only "tray" match is the Windows taskbar geometry in `craft-window`). | Linux: **`ksni`** (pure-Rust StatusNotifierItem over zbus, no GTK). Windows and macOS: **`tray-icon`** (its Linux backend needs GTK, so do not use it there). Hide on close to tray, and show an unread badge. |
| **Desktop notifications** | **None** (`craft-cloud` has only a notifications *contract*). | **`notify-rust`** (zbus `org.freedesktop.Notifications` on Linux, `UNUserNotificationCenter` on macOS, WinRT toasts on Windows). On Linux, handle the `ActionInvoked` reply to open the conversation. Flash or request attention with `ViewportCommand::RequestUserAttention`. |
| Single instance and focus | Yes. `craft-ipc` discovery + `activate` (§1.5). | Use it. Alternative: the `single-instance` crate plus a socket. |
| App paths, settings, logs | Yes. `craft-settings` (`paths::{cache_dir,data_dir}`) and `craft-platform` logs/crash. | Use them. Put secrets in `keyring`. |
| Local message store | None. | `rusqlite` (`bundled`) in a new `zalo-store` crate, or in `zalo-client` behind a trait. |
| Async networking | None. craft-libs and craft-anything are thread-based. | tokio inside `zalo-client`. See §4.2. |
| **Vietnamese IME** | **Best-in-class among egui options, still needs testing.** See §3.1. | Build on the fork and test the matrix in §3.1 before the conversation screen is called done. |

### 3.1 Vietnamese input (Telex/VNI) in detail

Vietnamese input methods use one of three mechanisms. The app has to handle all three.

1. **Pre-edit (marked text).** The engine shows `vie^t` underlined and commits `việt`. Used by
   fcitx5-unikey and fcitx5-bamboo (default), ibus-unikey, ibus-bamboo "preedit" mode, and the
   macOS built-in Vietnamese Telex/VNI. winit delivers `Ime::Preedit` and `Ime::Commit`, and egui's
   `TextEdit` renders both. The fork adds `TextEditState::preedit` and ends a stale composition when
   focus changes (E6, E22 in `storytold/egui:PATCHES.md@399fc6e0`).
2. **Surrounding text.** The engine reads the text before the caret and replaces it, using
   delete-surrounding plus commit. Used by ibus-bamboo's surrounding-text mode, fcitx5-unikey with its
   surrounding-text option, and macOS press-and-hold or dictation. Upstream egui and winit do not
   implement this. **The fork does:** `ImeEvent::DeleteSurroundingBytes` (E21) and outgoing
   surrounding text through Wayland `text-input-v3` (section "Local P7b" in PATCHES.md).
3. **Backspace emulation.** The engine sends synthetic BackSpace key events and then new
   characters. Used by Windows Unikey and EVKey, and by X11 ibus-bamboo "XTestFakeKeyEvent". This
   is plain key input, and it works when key events and text arrive in order, which egui does.

Linux specifics:

- winit on **X11 uses XIM only**, with no ibus or fcitx D-Bus frontend. fcitx5 over XIM works.
  ibus over XIM works less well; expect pre-edit window placement and focus issues.
  `XMODIFIERS=@im=fcitx` or `@im=ibus` must be set by the desktop.
- **On Wayland, winit uses `zwp_text_input_v3`.** GNOME (ibus), KDE Plasma (fcitx5, ibus), Sway and Hyprland (fcitx5) support it. Prefer native Wayland: do
  not force `WINIT_UNIX_BACKEND=x11` in the AppImage `AppRun` or the .desktop file.
- egui only turns IME on while a `TextEdit` (or a craft-ui `ImeSurface`) has focus, and it reports
  the caret rectangle for the candidate window. The composer must be one persistent widget id, so
  that refocusing does not reset composition (fork E6).
- Fonts: see the table above. Without a face that covers Latin Extended Additional, composed
  letters render as tofu.

**Acceptance matrix (gate for the conversation screen):** type
`Tiếng Việt có dấu: ươ, Ư, ỗ, ặ, đ` and edit in the middle of a word, on:
GNOME Wayland + ibus-bamboo (preedit and surrounding modes), KDE Wayland + fcitx5-unikey and
fcitx5-bamboo, X11 (i3 or Xfce) + fcitx5-unikey over XIM, Windows 11 + Unikey and EVKey, and macOS
+ Vietnamese Telex. Record the results in `docs/`. If X11/XIM is not good enough, the fallback is to
document "use Wayland".

## 4. Recommended architecture

### 4.1 Workspace layout

```
crates/
  zalo-proto/        (exists) wire formats, no I/O
  zalo-client/       (exists) tokio: login, session, sync, realtime, media up/download.
                     Public API: ClientHandle (commands) + event stream. No egui.
  zalo-store/        (new, optional) rusqlite cache: conversations, messages, media index
  zalor-model/       (new) app model: AppState, Event -> state reducer, view selectors,
                     rich-text span parsing, emoji/sticker mapping. No egui, no tokio. Tested headless.
  zalor-ui/          (new) egui + craft-ui: screens and widgets (QrLogin, ChatList,
                     Conversation, MessageLog, Composer, MediaViewer). The only crate using egui.
apps/
  zalor-cli/         (exists)
  zalor/             (new) main.rs: logging, single instance (craft-ipc), settings, keyring,
                     tokio runtime thread, tray/notifications, eframe/craft-ui bootstrap
packaging/           (new) linux/ windows/ macos/ adapted from craft-anything
xtask/               (new) layers check, craft::egui_fork::check_lockfile, licences, package
```

Layering rule: `zalor-ui` is the only crate allowed to depend on egui, eframe, winit or craft-ui.
`zalor-model` must build and test without a display. This is the same rule craft-anything enforces
(`craft-anything:AGENTS.md@bb3209f6`).

### 4.2 Boundary between async and UI

craft-anything has no async runtime. zalor needs one, because it holds a long-lived websocket,
HTTP requests, retries and parallel media downloads. The plan:

- `apps/zalor` starts a **tokio multi-thread runtime on its own thread** before `run_native`. The UI
  thread stays the eframe/winit main thread and never runs `block_on`.
- **UI → client:** `tokio::sync::mpsc::UnboundedSender<Command>`. Examples: `StartQrLogin`,
  `LoadConversations`, `LoadHistory { conv, before }`, `Send { conv, local_id, body }`,
  `FetchMedia { url, size }`, `MarkRead`. Sending never blocks the frame.
- **Client → UI:** `std::sync::mpsc` (or `crossbeam-channel`) of `Event`, wrapped by a small `Waker`
  that calls `egui::Context::request_repaint()` after each send. This is the same mechanism as
  `craft-anything:crates/ui-egui/src/jobs.rs@bb3209f6`. The UI drains events once per frame at the
  top of `update`, with a cap per frame so a large sync does not stall a frame.
- `zalo-client` stays independent of the UI. It takes a `Box<dyn Fn() + Send + Sync>` "wake"
  callback, or the app wraps its stream. Use the same API from `zalor-cli`.
- Heavy CPU work (image decode, thumbnails, galley prebuild for long history) runs on craft-ui
  `TextureLoader` lanes or `tokio::task::spawn_blocking`, never in `update`.
- Shutdown: `close_requested` sends `Command::Shutdown`, flushes `SettingsStore`, and joins the
  runtime with a timeout.

### 4.3 State model

- One `AppState` in `zalor-model`, owned by the UI thread and changed **only** by
  `fn apply(&mut self, Event)`. The UI emits `Command`s (and local UI-only state changes). Keep
  plain data so that `apply` is unit-testable from captured fixtures.
- Normalised data: `conversations: HashMap<ConvId, Conversation>`, plus an ordered
  `conv_order: Vec<ConvId>` sorted by last activity, re-sorted only when it changes.
  `messages: HashMap<ConvId, MessageWindow>`, where `MessageWindow` is a `BTreeMap<(ts, MsgId),
  Message>` holding a loaded window, with flags for older and newer pages.
  `users: HashMap<UserId, Profile>`.
- Optimistic send: insert with a `local_id` and status `Pending`. The server ack sets the real
  `MsgId` and status `Sent`; failure sets `Failed` and offers a retry button.
- Each conversation has a `rev: u64` bumped on change, the same idea as `craft-tracked`. The UI
  caches galleys and row heights per `(MsgId, rev, width)`.
- Media state: `HashMap<MediaKey, MediaState { Remote, Loading, Ready(TextureHandle), Failed }>`,
  with an LRU byte budget.
- Settings (`craft-settings`): theme, notification preferences, download folder, window placement.
  The session secret lives in `keyring`. The cache lives under `craft_settings::paths::data_dir("zalor")`.

### 4.4 Screens, in build order

1. **Bootstrap.** `apps/zalor` opens a window with the craft-ui runtime installed (Path B), a theme,
   settings, logging and single instance. Add the start guard from craft-anything.
2. **QR login.** `Command::StartQrLogin` returns a QR PNG, which is decoded and shown as a texture.
   The screen shows the states scanned (with the avatar and name Zalo returns), confirmed, expired
   (offer refresh) and device-trust prompts. The session goes to keyring. On the next start,
   resume the session and skip this screen.
3. **Chat list.** Show avatar, name, last message preview with an emoji-safe ellipsis, time and
   unread badge, with search using `craft-i18n` collation for diacritic-insensitive matching.
   Group chats and pinned conversations. A realtime event moves a row to the top.
4. **Conversation (text).** `MessageLog` with sender grouping, day separators, status ticks,
   replies and quotes, and links. The composer is multi-line, Enter sends, Shift+Enter adds a new
   line, with emoji and mentions. Pass the **IME matrix in §3.1 here**. Add a typing indicator and
   read receipts.
5. **Media.** Image bubbles, a full-size viewer, stickers (animated WebP/GIF), file
   attachments (download to the chosen folder), video thumbnails (`craft-media` + `craft-video`),
   paste or drag an image to send, and JXL/HEIC decode.
6. **Desktop integration.** Notifications (`notify-rust`), tray (`ksni` / `tray-icon`) with an
   unread count, close to tray, and start on login (optional).
7. **Packaging.** Adapt `packaging/linux/package.sh` (AppImage, deb and rpm through nfpm),
   `packaging/windows/package.ps1` + `.wxs` + `sign.ps1` (MSI) and `packaging/macos/package.sh` +
   `dmg/generate.py` (DMG). Change the app id to e.g. `io.github.<owner>.zalor`. Write GitHub
   workflows that call these scripts directly.

### 4.5 Risks and decisions to make first

- **Fork churn.** craft-ui is moving fast (PhotoCraft is still porting, and docs mention a `next`
  branch). Pin one rev, bump on purpose, and run `craft::egui_fork::check_lockfile` in the xtask.
  If craft-ui proves too heavy, the fallback is plain egui 0.37 **on the same fork**, which keeps
  the IME patches, with `craft-settings`, `craft-ipc` and `craft-platform`. Those crates do not
  depend on craft-ui.
- **Build cost.** `craft-ui-patterns` pulls in `craft-pdf`, and the facade's `ui` feature pulls in
  more. Depend on the narrow crates (`craft-ui` with `app`, `craft-settings`, `craft-ipc`,
  `craft-platform`) if the facade grows compile times too much.
- **MSRV bump** to 1.95 or later affects the whole workspace. Coordinate it with the agents working
  in `crates/`.
- **Account safety.** The UI makes requests continuously. Rate-limit history paging and media
  prefetch in `zalo-client`, as the roadmap warns about account flags.

## 5. Current status (2026-12-07)

What exists now, and where it departs from §4.

- **Dependency route: the fork, without craft-ui yet.** egui/eframe **0.37** resolve to
  `storytold/egui@399fc6e0` and winit to `storytold/winit@3fd7ae64` through the root
  `[patch.crates-io]` block, copied from `craft-libs:Cargo.toml@80a65f84`. That keeps the IME
  patches (§3.1). `rust-version` is now 1.95, and `deny.toml` allows `github.com/storytold`.
  - Patch entries for crates that are not in `Cargo.lock` (`egui_extras`, `egui_kittest`,
    `egui_system_font_provider`, `egui_demo_lib`, `egui_inspection`) are left out, because cargo
    warns about unused patches on every build. Add them back from craft-libs when they appear.
  - craft-ui (Path B) is **not adopted yet**. This is the fallback that §4.5 names ("plain egui on
    the same fork"). `craft-ui` pulls in `craft-ui-patterns` and `craft-cloud-ui` (pdf and more),
    and craft-libs builds those with path patches (`vendor/krilla`, `vendor/hayro*`,
    `vendor/kurbo`, …) that a consumer cannot copy. Depending on it is a separate step: try
    `craft-ui-contract` and `craft-ui-widgets` first.
  - With git's `url.<ssh>.insteadOf https://github.com/` set, cargo's built-in git cannot fetch
    the fork. Fetch once with `CARGO_NET_GIT_FETCH_WITH_CLI=true` (or set
    `net.git-fetch-with-cli`). After that the locked rev builds offline.
- **Fonts.** `zalor-ui` bundles Inter Regular (`crates/zalor-ui/assets/fonts`, OFL 1.1, the same
  file craft-ui ships) first in the proportional family. egui's faces stay as fallbacks.
  `fonts::tests::inter_alone_covers_vietnamese` checks that Inter alone has every glyph of
  `Tiếng Việt ổ ạ ữ ươ Ư ỗ ặ đ Đ`. Inter SemiBold (subset to the same characters) is the
  `inter-semibold` family for names and titles, Phosphor Icons (MIT) is the last proportional
  fallback for icons, and Noto Color Emoji (COLRv1, bundled) renders UI-text emoji in colour
  (epaint's `color_fonts`), with egui's `monochrome_emoji_fonts` as the fallback.
- **Crates.** `zalor-model` (state, `ClientEvent`, `Command`, reducer, no egui or tokio),
  `zalor-ui` (`UiApp`, QR login, chat list, conversation, `MessageLog`, composer) and
  `apps/zalor` (bootstrap, tokio thread, `RealBackend` on zalo-client/zalo-realtime in
  `src/real`, and the scripted `FakeBackend`, selected with `--fake` or `ZALOR_FAKE=1`).
  `zalor-model` does not depend on `zalo-client`; the mapping lives in `crates/zalor-backend/src/real`
  (the command/event table is in `real/mod.rs`). The app also uses `zalo-client::sync2` (Sync V2),
  `zalo-e2ee`, `zalo-call`, `zalo-call-media`, `zalor-audio` and `zalor-video`.
- **Async boundary** as in §4.2, with two differences. `zalor-ui` defines a `CommandSink` trait
  instead of taking a tokio sender, so the UI crate does not depend on tokio. And events are not
  drained per frame: a **model thread** (`zalor_ui::ModelThread`) blocks on the client's event
  channel, applies events to the `State` inside a `SharedModel` (`Arc<Mutex<ModelCore>>`) in
  batches of at most 256, dispatches follow-up commands, hands new-message notices to a
  `NoticeSink` (the notifier) and then wakes the UI's root viewport. The UI locks the same model to
  draw and to run intents. So event application never depends on a window or a frame (§4.3's
  "owned by the UI thread" no longer holds). Lock order: the UI may call egui while holding the
  model lock; the model thread never holds it while it wakes the UI or calls the notifier.
- **Binary name.** The package is `zalor` (`cargo run -p zalor`), but the binary is
  `zalor-desktop` for now, because `apps/zalor-cli` already builds a binary named `zalor`.
- **IME risk still open.** The composer has one persistent id and does not treat Enter as send
  while `TextEditState::preedit()` is active. The §3.1 matrix has not been run, because no window
  could be opened while this was built.
- **Desktop integration (§4.4 step 6), without craft-libs.** All in `apps/zalor`, with one hook
  module in `zalor-ui` (`shell/mod.rs`: `DesktopHooks`, `ShellRequest`, `ShellStatus`,
  `MessageNotice`), so the app crate still has no egui dependency.
  - Single instance (`startup/single_instance.rs`): an exclusive lock file (`File::try_lock`) plus an
    `interprocess` local socket (Unix socket in `$XDG_RUNTIME_DIR/zalor`, named pipe on Windows).
    A second launch sends one `activate` line and exits; the first opens (or raises) its window,
    creating it if it was closed to the tray. The first launch's own Wayland activation token is
    applied by eframe to the first window; a second launch's token is passed along but not applied
    (egui has no API for it; sway and most tiling compositors focus a new window anyway).
  - Settings (`settings/`): `settings.json` in the `directories` config dir
    (`ZALOR_CONFIG_DIR` overrides): close-to-tray, notifications, show preview. Stand-in for
    `craft-settings`.
  - Tray (`tray/`): `ksni` (zbus, no GTK) on Linux, `tray-icon` on Windows and macOS. Show/Hide,
    unread count from `State::total_unread`, the three settings as checkmarks, Quit. Without a
    tray host (GNOME without AppIndicator) the app logs it and close-to-tray turns itself off; a host that
    appears later (a panel still starting at login) gets the icon, and a window hidden in a tray that goes
    away is shown again.
  - Notifications (`notify/`): `notify-rust` 4.18 (the last release on zbus 5, shared with
    accesskit and ksni) on a worker thread, only while the window is unfocused or hidden, with
    per-conversation coalescing and a burst limit. Clicking opens the conversation on Linux only.
  - **Window lifecycle (close to tray).** Closing the window with close-to-tray on (and a tray
    icon shown) really closes or unmaps the native window; the process, tray, notifier, model
    thread and client keep running. Show (tray), a notification click and a second launch bring
    it back with the same `State` (conversations, the open chat) and the same `UiApp` (composer
    draft, message log position), which live as long as the process. egui's context, fonts and
    GPU device are not rebuilt.
    - **Windowless root** (Wayland, including sway, Hyprland, river and niri; Windows; macOS).
      `zalor_ui::launch` runs eframe with `RootViewportMode::Windowless`, a fork feature: the root
      viewport has no window but keeps the event loop and `App::logic`/`App::ui` running. The UI
      is an immediate document viewport (`try_show_viewport_immediate`) declared only while the
      window is open. Close to tray stops declaring it, and eframe destroys the window; Show
      declares it again, and eframe creates a new `xdg_toplevel` at the last size. Nothing relies
      on minimize, which tiling compositors ignore.
    - **Windowed root** (X11 and `XWayland`, where the fork has no windowless root, and a fallback
      if the windowless root fails to start, e.g. a GPU that cannot start without a surface). The
      root viewport is the window; close to tray sends `CancelClose` + `Visible(false)`, which
      unmaps it on X11. A windowed root on Wayland cannot be hidden, so there closing quits
      (logged). The old minimize-based `HideMode` is gone.
    - The rejected alternative was `run_and_return` (leave `run_native` on close, call it again on
      Show). eframe reuses its thread-local event loop through `run_app_on_demand`, so it would
      work on Linux, but between runs nothing pumps the main thread, and `tray-icon` on Windows and
      macOS lives on that thread; the egui context, fonts and GPU device would also be rebuilt on
      every Show.
    - The state machine is `Lifecycle` in `crates/zalor-ui/src/app/lifecycle.rs` (pure, unit-tested): `Show`, `Hide`,
      `ToggleVisible`, `OpenConversation` and `Quit` requests, the window's close, a failed window
      open (stay in the tray if there is one, else quit), and focus/minimize reports. Quit from the
      tray closes the root viewport (with or without a window); `on_exit` sends
      `Command::Shutdown`, and `main` joins the client thread, then the model thread.
    - **Read tracking.** `State::set_attended` (in `zalor-model`): the open conversation counts as
      read only while the window exists, is shown and has focus. A message arriving there while
      the window is closed, minimized or unfocused counts as unread, is not read-receipted and is
      notified; coming back clears it and sends one `MarkRead`. The UI reports visibility and focus
      through `ModelCore::set_presence` on every pass.
- **Not done yet:** craft-ipc/craft-settings adoption and craft-ui.
  Since the scaffold, the app has gained the keyring session, start on login (autostart), the local
  chat cache, settings backup/restore, media and rich text, calls (1-1 and group), E2EE and Sync V2,
  colour emoji, window placement (saved and restored) and the crash start guard (`--safe-mode`);
  `RealBackend` is the live path.

## Appendix A. Every craft-libs crate

From each `crates/*/Cargo.toml` `description` at `craft-libs@80a65f84` (250 packages, including the
two internal ones, `feature-root` and `story-render`). Long descriptions are shortened.

| Crate | Purpose |
|---|---|
| `craft-aaf` | Clean-room AAF (Edit Protocol, structured storage) and OMF Interchange 2.0 (Bento) readers and writers over one mob-style… |
| `craft-aep` | After Effects projects: the .aep (RIFX 'Egg!') and .aepx container as a lossless chunk tree with a typed, read-only view… |
| `craft-affinity` | Bounded reader for native Affinity documents (.af, .afdesign, .afphoto, .afpub): archive, object stream and a neutral document… |
| `craft-ai` | AI provider abstraction for the Craft suite — BYO API keys and one-click local models |
| `craft-ai-core` | Shared data model for AI connections, roles, requests and jobs across the Craft apps |
| `craft-android-res` | Bounded readers for compiled Android binary XML and resource tables |
| `craft-anicraft-format` | Versioned JSON envelope codec for AniCraft native documents |
| `craft-appkit` | The macOS menu-tracking observers, Save panel calls and Core Graphics display calls that need `unsafe`, behind a safe API, so no… |
| `craft-assuan` | An Assuan client and gpg-agent's operations over any Read + Write stream, with a bounded canonical S-expression reader; no… |
| `craft-atomic` | Crash-safe atomic file writing and replacement for the Craft suite |
| `craft-audio` | Audio file I/O and codecs: WAV/AIFF read and write, FLAC encoder, AAC and ALAC decoders and encoders, AC-3/E-AC-3 decoder and… |
| `craft-audio-dsp` | Real-time and offline audio DSP for the Craft apps: BS.1770 / EBU R128 loudness metering, audio effects with a common effect… |
| `craft-automation` | Drive a running Craft app from tests, agents and the CLI (control channel, screenshot queue and synthetic input on every target;… |
| `craft-behavior` | Pure UI behaviours for craft-ui: press lifecycle, drags, navigation, layout rules and edit events, with no egui |
| `craft-ber` | ASN.1 BER and DER (X.690): reading TLVs, BER to DER, and what an opaque signed CMS holds |
| `craft-browse` | Browsing for Craft apps: places and folder listings, linked files, file thumbnails, and (`ui`) the tile grid, media bin, places… |
| `craft-captions` | Caption and subtitle files behind one neutral model: SubRip, WebVTT, Scenarist SCC, MacCaption MCC, EBU STL, ASS, TTML/IMSC1/DFXP… |
| `craft-cdr` | Bounded reader for .cdr drawings of versions 1 to 27 and .cmx files: WL records, RIFF index, compressed lists, ZIP packages,… |
| `craft-cfb` | Clean-room Compound File Binary ([MS-CFB], OLE structured storage) reader and writer: the container of legacy Office files,… |
| `craft-cloud-local` | A reference CloudBackend over a local folder, proving the contract needs no specific provider |
| `craft-cloud-ui` | Share dialog, cloud Open and Save pages, account menu and presence bar for Craft apps, on egui |
| `craft-cloud` | What a cloud provider offers the Craft apps: files, sharing, contacts, notifications and mail as contracts, with no vendor and no… |
| `craft-cms` | Pure-Rust ICC v2/v4 colour management: profile parsing and writing, transforms, rendering intents, black point compensation |
| `craft-codepage` | Legacy 8-bit code pages, one table each: the single-byte Windows pages, Mac OS Roman and the DOS (OEM) pages, keyed by Windows… |
| `craft-color` | Colour tags, Y'CbCr matrices, transfer functions and HDR static metadata for compositor and display frames |
| `craft-color-transform` | Color transforms for Craft apps: RGB spaces and Bradford adaptation, white balance by temperature and tint, OkLab and OkLCh,… |
| `craft-color-ui` | Colour for Craft apps: the colour picker, wells, swatch tables, ramps and the hex field. |
| `craft-control-protocol` | Authenticated bounded JSON-lines control protocol |
| `craft-control` | The control channel any app may share: token files, the loopback server, and its requests; no UI toolkit |
| `craft-crs` | Adobe Camera Raw settings (the crs: namespace of an XMP packet or .xmp sidecar): the settings as written, numbers, curve points… |
| `craft-crw` | Clean-room Canon CRW (CIFF) raw decoder: the heap container, the derived entropy coding, sensor levels and as-shot white balance. |
| `craft-csv` | Delimited text (CSV, TSV) and SYLK: encoding detection, delimiter sniffing, a bounded record parser, field quoting, and a SYLK… |
| `craft-dav` | WebDAV multistatus (RFC 4918) documents, with the CalDAV and CardDAV namespaces, read from hostile bytes into a bounded tree. |
| `craft-dds` | DirectDraw Surface (DDS) textures: uncompressed and BC1-BC5 block compression, read and write, without dependencies |
| `craft-deckcraft-format` | The DeckCraft .deckcraft package: identity, manifest envelope, NaN-safe JSON, member names and bounded reads |
| `craft-designcraft-format` | Versioned DesignCraft document JSON codec and legacy migrations over craft-document-bundle |
| `craft-design-lint` | Design-system lint for Craft apps: the clippy.toml template that blocks stock egui widgets and raw colour constructors, and the… |
| `craft-develop-model` | Raw develop settings as data: the non-destructive edit model (white balance, tone, colour, detail, optics, geometry, masks),… |
| `craft-develop` | The raw develop pipeline, CPU path: sensor data from craft-raw (or a decoded linear image) and craft-develop-model settings in,… |
| `craft-dex` | Dalvik DEX reader and bytecode decoder with retained input bounds and partial-report semantics |
| `craft-dialogs` | Native file and message dialogs that never block the event loop: queued requests, shown at the end of the frame, answered on a… |
| `craft-doc-binary` | Reader for the Word 97-2003 binary file format (.doc, [MS-DOC]) into the craft-wordmodel document model, with XOR, RC4 and RC4… |
| `craft-docpath` | Decide whether a file path or file URL stored in a document refers to a local file. |
| `craft-doc` | Read-only access to PhotoCraft, VectorCraft and EffectCraft documents: format detection, version, embedded previews and PDF, and… |
| `craft-document-bundle` | A reusable JSON document bundle envelope over ZIP: metadata, previews, asset entries and legacy inline asset extraction. |
| `craft-docx` | DOCX (OOXML WordprocessingML) reader and writer on the craft-wordmodel document model, with Word XML (Flat OPC) and Word 2003… |
| `craft-dpx` | Clean-room DPX (SMPTE ST 268) and Kodak Cineon reader and writer: header fields, code values at 8, 10, 12 and 16 bits, RGB and… |
| `craft-drawingml` | DrawingML (ECMA-376 part 1, chapter 20) pieces shared by PPTX, DOCX and XLSX: EMU units and shape transforms, colours and colour… |
| `craft-draw` | Vector and shape tools for Craft apps: gradient editing, pen, stroke, shapes, crop, free transform, measure, symmetry and brush… |
| `craft-dwg` | Bounded DWG↔DXF byte bridge with an optional child-process worker |
| `craft-dxf` | Standalone DXF tag reader/writer (ASCII and binary, pre-2007 code pages), from the published DXF reference |
| `craft-ease` | Easing curves, keyed tracks, motion paths and springs for animation: named eases, cubic Bezier and speed/influence eases,… |
| `craft-ecproj-format` | The envelope of EffectCraft .ecproj project files: savedBy, the schema version and its check, and the file object with the… |
| `craft-elf` | ELF program headers and dynamic section entries from hostile bytes, from Craft Anything: 32/64-bit, either byte order, with… |
| `craft-eps` | Encapsulated PostScript files as a container: the binary preview header (read and write), the DSC header comments and bounding… |
| `craft-epub` | EPUB packages: the OCF ZIP container, the package document (manifest, spine, metadata) and the navigation document, written (EPUB… |
| `craft-esign` | What an e-sign service offers the Craft apps: envelopes, recipients and events as contracts, with no vendor and no IO |
| `craft-evm` | Read-only EVM bytecode dispatcher and compiler metadata inspection |
| `craft-ews` | Exchange Web Services SOAP layer without sockets: the request envelope and an escaping element builder, and the answer envelope,… |
| `craft-exr` | OpenEXR for the Craft apps: channel and layer naming, colour channel selection, Cryptomatte, and (feature `decode`) bounded part… |
| `craft-fcproj-format` | FilmCraft project envelope and schema migrations |
| `craft-fig` | Clean-room reader and writer for the .fig container (Figma Design and FigJam local copies): the ZIP archive, the chunked canvas… |
| `craft-figcraft-format` | The native FigCraft document JSON and archive contract. |
| `craft-figma-rest` | Typed model of the Figma REST API file JSON (GET /v1/files/:key): the document tree, paints, effects, text styles, layout and… |
| `craft-file-formats` | Shared bounded file signature and extension resolution for Craft applications |
| `craft-file-import` | Shared format registry and bounded neutral scene import dispatch |
| `craft-flags` | Feature flags shared by the Craft apps and the ArtCraft Launcher: one per-user file, an environment override, off by default |
| `craft-flow` | The flow model every text format maps to: paragraphs with a kind, list membership and formatted spans, tables of cells, pictures,… |
| `craft-font-catalog` | Installed fonts for the Craft apps: discovery on every platform, family, style and PostScript lookup, and loading shared between… |
| `craft-font-manager` | Craft Font Manager as a library: search and filters over the font indexes (Google Fonts, Noto, user-added sources), installed… |
| `craft-font-os-windows` | The Win32 calls craft-font-store needs to make its fonts available to every app of the user on Windows: the HKCU font registry,… |
| `craft-fonts-build` | Embeds the optional craft-fonts faces from an app's build.rs, plus the EmbeddedFace type the generated table uses. |
| `craft-font-store` | The Craft apps' font store: the font indexes (Google Fonts, Noto, sources the user adds), exact font lookup, and verified… |
| `craft-font-subset` | The font subsetter: HarfBuzz closure, CFF and CFF2, variable-font instancing, licence-aware renaming and WOFF2. Native only. |
| `craft-format` | Versioned JSON file formats: the format tag, the registry of versions (hand-written steps, then one folder of changes per… |
| `craft-frame` | Compositor and display VideoFrame (RGBA and planar Y'CbCr) with ColorInfo, distinct from craft-video decoder pictures |
| `craft-gainmap` | HDR gain maps (ISO 21496-1, Adobe hdrgm, Apple): metadata reader and writer, and the arithmetic that measures and applies a gain… |
| `craft-gcode` | Grbl-style G-code writer for laser cutters and plotters: polylines in millimetres to G0/G1 moves, plus Grbl's real-time commands… |
| `craft-geom` | Plane geometry for photo editing: points, rectangles, orientation, crop geometry with straighten and aspect lock, homographies,… |
| `craft-gif` | GIF block reader, bounded frame decoder and animation writer. |
| `craft-gpu-device` | Choosing and opening a wgpu device: an adapter choice the user can set (Auto, high performance, low power, a named adapter,… |
| `craft-gpu-null` | In-memory GpuContext for CI and headless tests |
| `craft-gpu` | Provider-neutral GPU traits, GpuJob envelope, and registry (no vendor IO); with `startup`, eframe's wgpu start-up choices per… |
| `craft-gpu-providers` | Shared GpuProvider implementations (composite, readback, …) — no app deps |
| `craft-gpu-wgpu` | craft-gpu backend using wgpu (WebGPU on wasm32, native APIs on desktop) |
| `craft-gpu-yuv` | RGBA to NV12, P010 and I420 on the GPU with scaling, in BT.601, BT.709 and BT.2020 at limited or full range, as a craft-gpu… |
| `craft-gridcraft-format` | GridCraft's native JSON workbook file: its extensions, reader and pretty writer |
| `craft-gzip` | Streaming gzip writer with stored and compressed segments |
| `craft-har` | Typed HTTP Archive capture reader with explicit input admission |
| `craft-hdr` | Clean-room Radiance HDR (RGBE) picture reader: flat, old and new run-length scan lines, all eight axis orders, to linear float… |
| `craft-heif` | Optional HEIF/HEIC still-image decoder: heic-rs for the container and HEVC, libheif-matching colour conversion, panic-guarded. |
| `craft-host` | The shared services of a Craft app (identity, language, settings sections, commands, jobs), installed once and read by every… |
| `craft-html` | The bottom layer of reading and writing HTML: a tolerant tokenizer, character references, escaping and the charset a page… |
| `craft-http-url` | Bounded HTTP URL parsing and redirect resolution without network access |
| `craft-i18n-build` | Embeds the optional craft-i18n translation catalogs from an app's build.rs as the table craft-i18n reads. |
| `craft-i18n` | Translations for the Craft apps: the embedded craft-i18n catalogs, lookup with fallback, plurals, numbers for a region, language… |
| `craft-ical` | iCalendar (RFC 5545) building blocks: content lines, values, recurrence rules and VTIMEZONE definitions, read and written. |
| `craft-idml` | IDML (InDesign Markup Language) packages: the ZIP container read with bounded part sizes and written, designmap includes, the… |
| `craft-image-codecs` | Bounded, depth- and metadata-preserving codecs for flat raster image formats |
| `craft-imaging` | Raster image editing for Craft apps: warps, adjustments, layer styles, selection tools and masks, the full-window editors, the… |
| `craft-indd` | Shared InDesign document to IDML conversion facade for Craft applications |
| `craft-ipc` | Local-socket control server, client and discovery for Craft apps on one machine: token auth, launch on demand, focus hand-off.… |
| `craft-ipp` | A small IPP client for CUPS (list printers, default printer, print a PDF), pure Rust, no dependencies |
| `craft-java-class` | Java class-file inspection and JVM bytecode decoding with retained bounds and partial reports |
| `craft-jmap` | JMAP (RFC 8620) protocol core without sockets: session, requests of method calls with result references, responses, ids, address… |
| `craft-jpeg` | Clean-room JPEG decoder and 8-bit optimized baseline encoder (ITU-T T.81). |
| `craft-jsonc` | Span-preserving JSON/JSONC object editor with strict mode and caller-controlled input admission |
| `craft-jsonrpc` | Bounded JSON-RPC 2.0 server envelopes without transport or application routing |
| `craft-jxl` | JPEG XL image decoding and encoding with bounded input and allocation tracking. |
| `craft-keymap` | Keyboard bindings for the Craft suite: chords, keymaps, conflicts, overrides and shortcut-set import |
| `craft-kiwi` | Clean-room decoder and encoder for the kiwi binary schema format: a schema of enums, structs and messages, and messages decoded… |
| `craft-kra` | Krita documents (.kra, .krz): the ZIP archive, the maindoc.xml node tree, and the tiled pixel files with their LZF compression,… |
| `craft-latex` | LaTeX documents read and written: the everyday subset (sections, lists, tables, math, formatting, links) to and from the… |
| `craft-layers` | The Layers panel for Craft apps over the app's layer tree: rows, thumbnails, blend and lock rows, the filter bar and the panel… |
| `craft-lottie` | Lottie (Bodymovin) JSON and dotLottie ZIP containers: the lottie-spec 1.0 document model, bounded readers and writers, animated… |
| `craft-macho` | Mach-O header pieces from hostile bytes, from Craft Anything: universal (fat and fat64) slice tables, CPU and load command names,… |
| `craft-markdown` | Markdown read and written: a CommonMark subset with GitHub tables and strikethrough, to and from the craft-flow model and a… |
| `craft-material-graph` | Text material graphs with a CPU reference evaluator and GPU acceleration interfaces |
| `craft-materialx` | MaterialX document parsing and writing |
| `craft-math` | Equations as one tree (the Office Math object model) with its syntaxes: OMML, MathML, LaTeX math and the UnicodeMath linear… |
| `craft-mcmat` | Bounded portable material archive interchange for Craft applications |
| `craft-mcp-server` | MCP server machinery any app may share: JSON-RPC 2.0 over stdio, the MCP lifecycle, tool and resource methods, tool schemas and… |
| `craft-mcp` | Transport-independent MCP server initialization and tool envelopes |
| `craft-media` | Bit-level I/O, clean-room ISO BMFF (MP4), QuickTime (MOV) and Matroska (MKV, WebM) and MXF demuxers and muxers, an MPEG-TS/PS… |
| `craft-media-catalog` | Rebuildable folder catalog for identified Broadcast Wave and OP-Atom media |
| `craft-media-source` | Compositor MediaSource trait and a pluggable open_bytes / open_reader registry |
| `craft-media-testkit` | Oracle-test support (ffmpeg discovery, fixture locations) for the craft-libs media crates. Test support only. |
| `craft-menu` | A Craft app's menus: layouts for macOS, Windows, Linux and the web, shortcuts from craft-keymap, a macOS backend (in… |
| `craft-mesh` | 3D mesh file formats behind one neutral model: STL and Wavefront OBJ/MTL readers and writers, a glTF 2.0 / GLB reader and GLB… |
| `craft-mesh-ops` | Triangle mesh operations: smooth normals, MikkTSpace tangents, welding, UV unwrapping, a UV-space G-buffer, primitives with UVs,… |
| `craft-metadata` | Photo metadata: EXIF, IPTC-IIM, XMP packets (read, write, merge) and GPX track logs, the blocks that carry them in JPEG, PNG,… |
| `craft-metafile` | Windows Metafile (WMF), Enhanced Metafile (EMF) and EMF+ reader into a neutral vector model, and EMF and WMF writers. |
| `craft-midi` | MIDI file formats: Standard MIDI File (SMF 0/1/2) reader and format-1 writer over a neutral note and controller model, bounded on… |
| `craft-mime` | Internet messages and MIME: RFC 5322 headers, RFC 2045-2049 parts, encoded words, RFC 2231 parameters, transfer encodings, mbox… |
| `craft-nightly` | Self-contained nightly profile isolation, launch protocol, and security fence for Craft desktop apps and ArtCraft Launcher. |
| `craft-odf` | OpenDocument packages: the ZIP container with its mimetype and manifest, password protection (AES-256-CBC, PBKDF2) and flat… |
| `craft-ods` | OpenDocument spreadsheets (.ods): the tables of content.xml with typed cell values, displayed text, formulas, repeats and merged… |
| `craft-offcrypto` | Clean-room Office document cryptography ([MS-OFFCRYPTO]): password-encrypted OOXML packages (agile and standard encryption) and… |
| `craft-opc` | Open Packaging Conventions (ECMA-376 Part 2): the ZIP container of DOCX, XLSX and PPTX files, with bounded reads, part names,… |
| `craft-openpgp` | OpenPGP for mail: PGP/MIME and cleartext Digital signatures checked, attached Public keys and Autocrypt headers read, a secret… |
| `craft-ora` | OpenRaster documents (.ora): the ZIP archive and the stack.xml layer tree, read with bounded sizes and written. |
| `craft-pages` | Pages for the Craft document apps: page geometry, page setup, page ranges and numbering; with `ui`, the page view, thumbnails,… |
| `craft-palette` | Bounded, application-independent GIMP and RIFF palette reading |
| `craft-pbr` | Image-based lighting for physically based rendering: equirect environments, a GGX-prefiltered specular chain, SH9 diffuse… |
| `craft-pcap` | Read-only PCAP/PCAPNG and per-frame protocol inspection |
| `craft-pcraft-bundle` | Bounded ZIP and directory storage for .pcraft manifests, previews and content-addressed objects |
| `craft-pcraft-format` | The envelope of PhotoCraft's .pcraft bundle: the manifest with the document as a type parameter, tile references, entry paths,… |
| `craft-pdf` | Shared PDF reading, rendering and optional writing for Craft apps |
| `craft-pdn` | Paint.NET documents (.pdn, PDN3): the header, the .NET binary serialization graph (MS-NRBF, data only), the layer list and the… |
| `craft-penpot` | Clean-room reader and writer for the Penpot 2.x export container (.penpot, penpot/export-files version 1): the ZIP archive, its… |
| `craft-pe` | PE/COFF headers from hostile bytes, from Craft Anything: the DOS stub pointer, COFF header, PE32/PE32+ optional header, data… |
| `craft-pkcs7` | The formats of digital signatures: ASN.1 DER, X.509 certificates and chains, CMS SignedData (PKCS #7), PKCS #12 identity files,… |
| `craft-plate-test` | Print-color test scenes for Craft apps: reference PDFs and PDF structure checks |
| `craft-platform` | Small platform lifecycle services for the Craft suite |
| `craft-plist` | Bounded cross-platform binary and XML Apple property-list reader |
| `craft-plotter` | Cutter and pen-plotter command languages: HP-GL, DMPL and GP-GL (plain and the Silhouette dialect) from a job in millimetres,… |
| `craft-png` | Writer for plain 8-bit PNG images |
| `craft-ppt-binary` | Reader for the PowerPoint 97-2003 binary file format (.ppt, .pot, .pps; [MS-PPT], [MS-ODRAW]), and the start of PowerPoint 95,… |
| `craft-pptx` | PresentationML (ECMA-376 part 1, chapter 19): the model of a .pptx presentation (masters, layouts, slides, shapes, placeholders,… |
| `craft-prc` | PRC 3D model reader and triangle-mesh writer (ISO 14739-1) |
| `craft-prepress` | Prepress for the Craft apps: ink model, per-ink plates rendered from a PDF, coverage, ink limits and composite preview |
| `craft-press-print` | Press-accurate printing for the Craft apps: a PDF page separated into plates, composited into the printer's RGB profile and… |
| `craft-print` | System PDF print spooler for the Craft apps: CUPS and Windows |
| `craft-proof` | Proofing per language for the Craft Apps: spelling, suggestions, grammar checks and hyphenation, a Hunspell .aff/.dic reader, and… |
| `craft-proto` | Mail protocols without sockets: IMAP4rev1 and SMTP clients over any Read + Write stream |
| `craft-psd` | Faithful, lossless reader and writer for Adobe Photoshop PSD and PSB files, and for the Photoshop resource files that share their… |
| `craft-ps` | PostScript and EPS for Craft apps: writing primitives, and an EPS interpreter that paints into PDF |
| `craft-pst` | Outlook personal folders files (.pst, [MS-PST]): a reader over any Read + Seek of the node database, property and table contexts,… |
| `craft-quit` | Quit a Craft app the platform's own way: on macOS through `-[NSApplication terminate:]`. |
| `craft-raster3d` | CPU rasterizer for prepared 3D scenes: clipping, depth-buffered triangles, metallic-roughness shading, shadow maps, box resolve… |
| `craft-raster-codecs` | Small raster image formats, one module each: DDS (with BC1-BC3), DICOM, FITS, IFF/ILBM, PCX, PNM/PAM/PFM and XPM, with bounded… |
| `craft-raw` | Camera raw files, the file-format layer: container parsing, decompression and the sensor data out as a neutral raw image with its… |
| `craft-render-parity` | Compare two renders of the same photo (per-channel error and CIEDE2000) against a stated tolerance: the parity check for the… |
| `craft-review` | Review for Craft apps: comments and threads, annotations, signatures, version history and revisions; presence, voting, chat and… |
| `craft-rtf` | Rich Text Format: a tokenizer, text decoding in the file's code pages, and a reader and writer for a small neutral model… |
| `craft-sbs` | Bounded SBS package/schema XML parsing, sniffing, embedded resource codecs, and envelope writing |
| `craft-scopes` | Video scope math: waveform, parade, histogram and vectorscopes from RGBA8 or NV12 frames, with numeric summaries and trace images |
| `craft-score` | Application-independent MusicXML and printable SVG score writers |
| `craft-scraft-format` | SoundCraft's versioned native session document model and JSON schema |
| `craft-settings` | Shared settings storage for the Craft suite: platform folders, config.toml, atomic saves, recovery and migration |
| `craft-sf2` | SoundFont 2 (.sf2) reader: the sample pool and, for every preset, the key and velocity regions a note sounds, bounded on hostile… |
| `craft-shared-vec` | An ordered, indexed list whose clones share storage: a counted B-tree of shared blocks, so an edit copies only the blocks on its… |
| `craft-sheet` | Spreadsheet vocabulary shared by the spreadsheet format crates: cell positions and A1 text, cell values and error values,… |
| `craft-shx` | Bounded SHP shape-source compiler for SHX shape, big-font and Unicode containers |
| `craft-silhouette-studio` | Bounded, fail-closed reader for Silhouette Studio .studio (v2) and .studio3 (v3) documents: outlines, line colours and page size |
| `craft-sketch` | Clean-room reader for the .sketch container (Sketch 48 and newer): the ZIP archive, meta.json and its version cut, document.json,… |
| `craft-smime` | S/MIME (RFC 8551): Digital signatures checked from CMS (RFC 5652) and X.509 (RFC 5280), no I/O |
| `craft-snappy` | Snappy raw (unframed) compression: decompress within an expected length, compress, and read a stream's declared length. |
| `craft-sniff` | What a file is from its first bytes: a dependency-free signature table naming the format, its media type, extension and family,… |
| `craft-sourcemap` | Bounded Source Map v3 parser, source inventory and generated-position lookup |
| `craft-sqlite` | Bounded wire-format helpers for SQLite database readers. |
| `craft-ssip` | Bounded Speech Dispatcher SSIP wire framing and message-data encoding |
| `craft-stencilcraft-document` | StencilCraft document model, validation, geometry, and native file codec |
| `craft-stencilcraft-format` | Reader and writer for the versioned StencilCraft JSON document format |
| `craft-stream-codecs` | Byte-stream and bi-level image codecs that PDF, PostScript and TIFF share: LZW, ASCII85, ASCIIHex, RunLength, TIFF and PNG… |
| `craft-suite-account` | Shared suite-level account store: who is signed in, kept once for the whole Craft suite, with the token in the operating system's… |
| `craft-svg-paths` | The former name of craft-svg's geometry reader, CSS colour parser and SVG writer: re-exports them |
| `craft-svg` | SVG: sniffing, SVGZ and text encodings, pre-parse limits, a geometry reader (Bézier paths in millimetres), CSS colours and a… |
| `craft-table` | Spreadsheet widgets for Craft apps: the cell grid, outline bands, field lists, conditions, charts, slicers, reference picking,… |
| `craft-tar` | TAR (v7, ustar, GNU long names and base-256 sizes, pax overrides) and cpio (newc, crc, odc) member walkers for hostile input:… |
| `craft-tcraft` | Streaming binary payloads of TextureCraft project archives |
| `craft-testkit` | Source-level platform regression guards, test deadlines, hostile-input helpers, a reentrant test lock and skip-or-fail helpers… |
| `craft-text` | Text processing below the Craft composer: hyphenation with a bundled US English dictionary and patterns, other languages through… |
| `craft-texture` | Bounded linear float image planes and texture sampling |
| `craft-tga` | Clean-room Truevision Targa (TGA) reader and writer: true-colour, grayscale and colour-mapped pictures, any origin, packets that… |
| `craft` | The craft libraries in one dependency: one feature per crate, `ui` for their egui side |
| `craft-theme-editor` | The theme editor's panels: the token browser, token detail, problems list and app size overrides over an explained theme. |
| `craft-theme-store` | The Craft suite's theme files, machine-local theme library and shared suite selection, with a lock/revision protocol for… |
| `craft-theme` | The Craft design system's theme model: colour, scale and token primitives, semantic and component tokens derived from theme seeds… |
| `craft-tiff` | TIFF and BigTIFF IFD reader and writer: every field type, the Exif/GPS/Interop pointer IFDs, maker-note IFDs, strip and tile… |
| `craft-time` | Exact media time, frame rate rational math, and SMPTE timecode for the Craft suite |
| `craft-timeline` | Timelines for Craft apps: exact media time, frame rates, timecode, the playback clock, frame cache and frame server; the ruler,… |
| `craft-tracked` | Tracked<T>: app data whose every write moves a revision, so a reader compares two integers instead of the data |
| `craft-ui-bench` | Release-mode benchmark of the UI library's performance scenarios (spec 22.7) |
| `craft-ui-canvas` | The canvas, its tools and controls, and the full-window dialogs of the craft UI library |
| `craft-ui-contract` | Runtime, style, fonts, primitives, the component contract, layout and the test kit of the craft UI library, on egui |
| `craft-ui-gallery` | Story viewer over craft-ui's registered stories |
| `craft-ui-macros` | Derives and function-like macros of craft-ui: components, props, styles, words, stories and trials |
| `craft-ui-panels` | Sections, dialogs, docking and rails of the craft UI library |
| `craft-ui-patterns` | Ready-made dialogs, presets, preferences and dock patterns of the craft UI library |
| `craft-ui` | Runtime, contract, components, patterns and shell of the craft UI library, on egui |
| `craft-ui-shell` | The app shell and title bar of the craft UI library, and its eframe entry point |
| `craft-ui-test-kit` | Test kits shared by the craft-ui crates' integration binaries. |
| `craft-ui-widgets` | Components of the craft UI library: buttons, choices, fields, lists, menus, pickers, tabs, tables and bars |
| `craft-update` | Release checking, downloading, installing and self-updating for the Craft App Suite and ArtCraft Launcher |
| `craft-usd` | Bounded USD Crate wire primitives, independent of scene and material policy |
| `craft-vcard` | vCard: contacts read from vCard 2.1, 3.0 and 4.0 text (RFC 2426, RFC 6350) and written as vCard 3.0, with labels, groups, legacy… |
| `craft-vectorcraft-format` | The envelope of VectorCraft's .vectorcraft file: its members, version, embedded images and the data after the JSON, with the… |
| `craft-vectordrawable` | Android Vector Drawable writer: a model of paths, groups, clips and gradients, the XML Android Studio formats, and the gradient… |
| `craft-video` | Clean-room pure-Rust video codecs, one feature per codec: DNxHD/DNxHR, VP8, ProRes, H.264, HEVC, VP9, AV1, MPEG-4 Part 2, Sierra… |
| `craft-wasm` | Bounded WebAssembly module/component inspection, validation reports and WAT rendering; never executes code |
| `craft-wayland` | The Wayland surface call that needs `unsafe`, behind a safe API, so no other crate allows `unsafe`. |
| `craft-web-api` | The page command API for Craft web builds: one window.<app> shape over the app's JSON control channel. |
| `craft-web-host` | The host messages between a Craft app's web build and the page that hosts it: one contract and one bridge for every app. |
| `craft-webp` | WebP container (RIFF) reader and writer: canvas, alpha and animation frames from the chunk headers, and the container around an… |
| `craft-win32` | The Win32 window-procedure subclassing and window-handle calls that need `unsafe`, behind a safe API, so no other crate allows… |
| `craft-window` | Decide who draws the window frame (the desktop or the app) so every Craft app gets the same titlebar and borders per desktop,… |
| `craft-wordmodel` | A word-processing document model: stories, paragraphs, runs, tables, sections, styles, numbering, fields, notes, comments,… |
| `craft-xcf` | GIMP XCF images (.xcf, .xcf.gz): the header, properties, parasites, layers with their item paths, channels, and tiled pixels… |
| `craft-xfa` | Namespace-aware source-span XML DOM for XFA adapters; no PDF or layout policy |
| `craft-xfdf` | Bounded XFDF field-value reader and annotation/FDF grammar without PDF or form policy |
| `craft-xfl` | Bounded XFL/FLA package reader and native shape-edge parser. |
| `craft-xls` | Clean-room Excel 97-2003 workbook (.xls, BIFF8) reader: sheets, cell values, formulas as text, cell formats, layout and defined… |
| `craft-xlsx` | Excel workbooks (.xlsx, .xlsm, SpreadsheetML in an OPC package) and binary workbooks (.xlsb): the workbook part, shared strings,… |
| `craft-xml` | Bounded XML for hostile input: an owned element tree, streaming of repeated elements, a pull reader, escaping and a writer. No… |
| `craft-xtask` | Library for the Craft apps' cargo xtask binaries: the gate's step runner, the crate-layer check, the asset attribution check, an… |
| `craft-y4m` | YUV4MPEG2 (.y4m) reader: stream header, colour space layouts, a frame index built without loading the file, and plane access. |
| `craft-zip` | ZIP archives from untrusted files: a preflight of the end records and central directory before anything is indexed, entry reads… |
| `feature-root` | Never built: the dependency set every local build resolves features with (tools/cl selects it beside each command's package) |
| `story-render` | Renders a component's stories to PNG files, offscreen, linking only the crates its features name |
