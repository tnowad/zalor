# Packaging and releases

How the desktop app (`apps/zalor`, binary `zalor-desktop`) and the CLI (`apps/zalor-cli`,
binary `zalor`) are packaged, and how to build each package locally. The release workflow
(`.github/workflows/release.yml`) runs the same steps.

| Package | Contents | Recipe |
|---|---|---|
| AppImage (x86_64, aarch64) | desktop app | `packaging/appimage/build-appimage.sh` |
| Linux tarball (x86_64, aarch64) | both binaries, desktop file, metainfo, icons | `packaging/linux/install-files.sh` |
| Flatpak | desktop app | `packaging/flatpak/io.github.tnowad.Zalor.yml` |
| Arch package | both binaries | `packaging/arch/PKGBUILD` |
| Debian/Ubuntu `.deb` (x86_64, aarch64) | both binaries, desktop file, metainfo, icons | `packaging/linux/build-deb-rpm.sh` (cargo-deb) |
| Fedora/RHEL `.rpm` (x86_64, aarch64) | same | `packaging/linux/build-deb-rpm.sh` (cargo-generate-rpm) |
| Windows installer (NSIS, x86_64) | desktop app | cargo-packager, `[package.metadata.packager]` in `apps/zalor/Cargo.toml` |
| Windows zip (x86_64) | both binaries | release workflow |
| macOS `.app` and `.dmg` (universal) | desktop app | `packaging/macos/build-macos.sh` (cargo-packager for the `.app`) |
| macOS CLI tarball (universal) | CLI | `packaging/macos/build-macos.sh` |

## App identity

- **App id: `io.github.tnowad.Zalor`.** Used as the desktop file and metainfo name, the icon
  name, the Flatpak id and the macOS `CFBundleIdentifier`. It follows the reverse-DNS rule
  Flathub uses for GitHub-hosted apps (`io.github.<owner>.<App>`) and matches the repository at
  `github.com/tnowad/zalor` (the URL in the metainfo, the PKGBUILD and `apps/zalor/Cargo.toml`).
  If the repository ever moves to another owner, Flathub will require the id to change to
  `io.github.<owner>.Zalor` (rename the files in `packaging/linux/`, the icon names and the
  `identifier`). The settings directory uses the same prefix
  (`ProjectDirs::from("io.github", "tnowad", "zalor")`).
- **Window class.** The app sets its Wayland app_id / X11 `WM_CLASS` to `io.github.tnowad.Zalor`
  (`apps/zalor/src/main.rs`, `LaunchOptions::app_id`) and its notifications carry the same
  `desktop-entry` hint (`notify::DESKTOP_ENTRY` in `apps/zalor/src/notify/`). Both match the
  desktop file name exactly, so taskbar icon, notification icon and window grouping work
  (Flatpak included) without a `StartupWMClass` key. If the app id ever changes, change
  `DESKTOP_ENTRY` together with the files in `packaging/linux/`.
- **Icon.** `packaging/icons/io.github.tnowad.Zalor.svg` is original artwork (an indigo-to-teal
  rounded square, a white "Z" and an amber dot). It deliberately does not use Zalo's logo, colours
  or wordmark; keep it that way, since zalor is not affiliated with Zalo or VNG.

### Icons

The SVG is the source. `packaging/icons/render.sh` renders everything else and the results are
committed, so packaging needs no image tools:

```sh
packaging/icons/render.sh   # needs rsvg-convert (librsvg) and python3
```

It writes `png/{16,24,32,48,64,128,256,512,1024}x*.png`, `zalor.ico` (Windows, PNG entries) and
`zalor.icns` (macOS); `pack_icons.py` builds the last two with the Python standard library.

## Prerequisites

Every package starts from a release build:

```sh
cargo build --release --locked -p zalor -p zalor-cli
```

On Linux this needs `pkg-config`, the D-Bus headers (`libdbus-1-dev` on Debian/Ubuntu, `dbus`
on Arch) for the keyring backend and the ALSA headers (`libasound2-dev` / `alsa-lib`) for call
audio (cpal, via `zalo-call-media`). The default features also pull the screen-share/screenshot
and camera stacks, so a from-scratch build additionally needs the PipeWire, GBM, DRM, EGL, XCB
and Wayland headers, `libclang` and a C++ compiler:

```sh
sudo apt-get install pkg-config libdbus-1-dev libasound2-dev \
    libpipewire-0.3-dev libgbm-dev libdrm-dev libegl1-mesa-dev \
    libxcb1-dev libwayland-dev libclang-dev g++   # Debian, Ubuntu
sudo pacman -S --needed pkgconf clang gcc dbus alsa-lib libpipewire libgbm libdrm \
    mesa libxcb wayland                            # Arch (nasm optional)
```

Video calls add a C++ compiler (OpenH264 is compiled from source by `openh264-sys2`; `nasm`
is used for its assembly when present, otherwise the plain C++ paths are built) and, on Linux,
`libclang` (bindgen for the V4L2 bindings of the nokhwa camera crate; the screenshot tool already
needs it). The binary then also links `libstdc++`. H.264 is covered by patents: Cisco's
royalty-free licence applies only to the OpenH264 binaries Cisco distributes, not to this source
build. Distributors in countries where that matters can switch `openh264` to its `libloading`
feature and load Cisco's `libopenh264` at runtime instead.

`zalor-desktop` is expected to link the glibc family, libgcc, libdbus-1 and libasound (the CLI
does not need ALSA); winit and wgpu load Wayland, X11, xkbcommon, Vulkan and GL with `dlopen` at
runtime. ALSA reaches PipeWire or PulseAudio through the host's ALSA plugins (`pipewire-alsa` or
`pulseaudio-alsa` on Arch, preinstalled on most desktop distributions).

> **Dependency list and AppImage allowlist may be stale.** The sentence above predates the
> `screen-share`/screenshot stack (`xcap`) being a default feature. `xcap`'s Linux dependencies
> (PipeWire, Wayland, XCB) are unconditional even though it is built with
> `default-features = false`, so `readelf -d target/release/zalor-desktop` is expected to show
> direct `NEEDED` entries such as `libpipewire-0.3.so.0`, `libwayland-client.so.0`,
> `libxcb.so.1` and (from OpenH264) `libstdc++.so.6`; the graphics stack may add
> `libspa-0.2.so.0`, `libgbm.so.1`, `libdrm.so.2` and `libEGL.so.1`. If it does,
> `packaging/appimage/build-appimage.sh`'s `host_libs` allowlist rejects the build (bundle the
> libraries or extend the allowlist), and the `.deb`/`.rpm` `$auto` dependencies will correctly
> include them. This was not verified here because a release build needs the headers above:
> check `readelf -d` on a real build before publishing.

## Linux

### Shared layout

`packaging/linux/install-files.sh [--no-cli] BIN_DIR PREFIX` installs the binaries, the desktop
file, the metainfo and the hicolor icons under `PREFIX`. The AppImage, Flatpak, PKGBUILD and the
release tarball all use it. It also installs the man pages and shell completions: the desktop
app's from `packaging/linux`, the CLI's from `BIN_DIR/share`, where `apps/zalor-cli/build.rs`
writes them. The .deb and .rpm list the same files in `apps/zalor/Cargo.toml`.

`packaging/check-packages.sh PACKAGE...` checks that built packages hold what they should.

Removing a package leaves the user's settings and data (`~/.config/zalor`, `~/.local/share/zalor`).
A "Start zalor when I log in" entry stays too, and is skipped once the program is gone
(`TryExec`, `ConditionFileIsExecutable`).

```sh
packaging/linux/install-files.sh target/release ~/.local   # a quick per-user install
```

Validate the metadata (the `packaging lint` job in `ci.yml` runs the same):

```sh
desktop-file-validate packaging/linux/io.github.tnowad.Zalor.desktop packaging/linux/io.github.tnowad.Zalor.OpenWith.desktop
appstreamcli validate --no-net --explain packaging/linux/io.github.tnowad.Zalor.metainfo.xml
```

### AppImage

```sh
packaging/appimage/build-appimage.sh                  # -> target/packages/zalor-<ver>-<arch>.AppImage
packaging/appimage/build-appimage.sh BIN_DIR OUT_DIR  # explicit paths
```

The script uses `appimagetool` from `PATH` or `$APPIMAGETOOL`, otherwise it downloads a
pinned `appimagetool` and AppImage runtime into `~/.cache/zalor-packaging/` and checks their
SHA-256 (the versions and checksums are in the script). It bundles only `zalor-desktop` (the host
provides glibc, libdbus, libasound and the graphics stack), so build on an old distribution for
wide compatibility; CI uses Ubuntu 24.04 (glibc 2.39). `libasound.so.2` is deliberately not
bundled: it is on the AppImage
[excludelist](https://github.com/AppImageCommunity/pkg2appimage/blob/master/excludelist), since it
loads its plugins and configuration from the host and a bundled copy that does not match them
loses audio. The script reads the binary's `NEEDED` entries with `readelf` and fails if it links
anything beyond glibc, libgcc_s, libdbus-1 and libasound, so a new dependency gets bundled (or
consciously excluded) instead of silently relying on the host. Set `UPDATE_INFO` to embed update information
for AppImageUpdate, e.g. `gh-releases-zsync|OWNER|REPO|latest|zalor-*-x86_64.AppImage.zsync`.

### Flatpak

```sh
packaging/flatpak/generate-sources.sh   # writes cargo-sources.json from Cargo.lock (not committed)
cd packaging/flatpak
flatpak install --user flathub org.freedesktop.Platform//26.08 org.freedesktop.Sdk//26.08 \
    org.freedesktop.Sdk.Extension.rust-stable//26.08 \
    org.freedesktop.Sdk.Extension.llvm22//26.08
flatpak-builder --user --install --force-clean build-dir io.github.tnowad.Zalor.yml
flatpak run io.github.tnowad.Zalor
# A single-file bundle:
flatpak-builder --repo=repo --force-clean build-dir io.github.tnowad.Zalor.yml
flatpak build-bundle repo zalor.flatpak io.github.tnowad.Zalor
```

The LLVM extension is there for `libclang`, which `bindgen` needs for `libspa-sys` and
`pipewire-sys` (screen sharing) and the SDK lacks. Its version follows the runtime: change it
together with `runtime-version`. CI installs both extensions from the manifest
(`--install-deps-from=flathub`).

The build is offline: `generate-sources.sh` runs `flatpak-cargo-generator.py` from
flatpak-builder-tools (in a venv under `~/.cache/zalor-packaging/`) to vendor every crate and the
storytold egui/winit git checkouts. Re-run it whenever `Cargo.lock` changes.

Sandbox permissions (`finish-args`), each with what needs it:

| Permission | Needed for |
| --- | --- |
| `--share=network` | Zalo's servers, calls, what messages carry |
| `--share=ipc` | drawing through X11 |
| `--socket=wayland` | the window |
| `--socket=fallback-x11` | the window without Wayland |
| `--device=dri` | the GPU |
| `--socket=pulseaudio` | call audio, voice messages, microphone |
| `--filesystem=xdg-download` | "Save to Downloads" |
| `--talk-name=org.freedesktop.Notifications` | notifications with buttons and reply |
| `--talk-name=org.kde.StatusNotifierWatcher` | tray |
| `--own-name=org.kde.StatusNotifierItem-2-1` | tray |
| `--talk-name=org.freedesktop.ScreenSaver` | "Lock zalor with the screen" |
| `--talk-name=org.gnome.ScreenSaver` | the same under GNOME |
| `--talk-name=org.mpris.MediaPlayer2.*` | pausing other players during calls |
| `--talk-name=org.freedesktop.secrets` | the keyring with the sign-in and keys |
| `--env=TESSDATA_PREFIX=/app/share/tessdata` | where the bundled Tesseract looks for its languages |

zalor's settings, session, history and cache are in `~/.var/app/io.github.tnowad.Zalor`, which
needs no permission, so changing permissions does not move or lose them. The home folder is not
shared: files to send, export folders and backups are picked in the file chooser portal. Screen
sharing, screenshots, opening files, global shortcuts and start at login go through portals.

`--filesystem=xdg-download` is the one folder shared. Later, "Save to Downloads" could open the
file chooser portal's save dialog instead, and the permission could go. Not built.

What the features that need something from outside do in the Flatpak. None of the rows marked
"untried" has been run in a built Flatpak; docs/live-checks.md has the steps.

| Feature | In the Flatpak |
| --- | --- |
| Tray and close to tray | works where the desktop has a tray (untried); where not, Settings says that closing quits |
| Start at login | the Background portal (untried); a refusal is said in Settings |
| Global shortcuts | the GlobalShortcuts portal; Settings says where the desktop has none |
| Screen sharing | the ScreenCast portal (untried); a failure is shown in the call |
| Screenshots | the Screenshot portal (untried) |
| Opening files and links | the OpenURI portal (untried); "Show in folder" opens the folder |
| Printing | zalor has no printing |
| Updates | Flatpak updates the app; the update notice only names the new version and opens its page |
| Desktop search | GNOME (untried); KRunner does not see the app's file, and Settings says GNOME only |
| Lock with the screen | the screen saver on the session bus (untried); Settings says where there is none |
| Camera | the Camera portal with PipeWire, asked when the camera is switched on; never tried with a real camera. A refusal or a missing portal is said in the call. No `--device=all` |
| Reconnect after sleep, save before shutdown | not available (logind); zalor notices the wake by its clock |
| Network changes | the NetworkMonitor portal |
| Files dropped on the window | only from folders the app can see |

Call audio: cpal uses ALSA, and the Freedesktop runtime's alsa-lib routes the `default` device to
PulseAudio (on PipeWire hosts, `pipewire-pulse`), so `--socket=pulseaudio` is all ALSA needs;
`--device=all` (raw `/dev/snd`) is not required. The same socket grants microphone access:
Flatpak has no separate microphone permission yet, so the app can record whenever the socket is
granted, and users can revoke it with `flatpak override --user --nosocket=pulseaudio
io.github.tnowad.Zalor` (or Flatseal), which disables calls. Flathub reviewers expect the socket
to be justified by a feature, which voice calls are. Lint with
`flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest io.github.tnowad.Zalor.yml`.

### Arch Linux

`packaging/arch/PKGBUILD` builds the `v$_version` tag tarball from GitHub and installs both
binaries. `_version` is the version in `Cargo.toml`; `pkgver` is the same without the `-`. To build the current commit (`git archive HEAD`, offline; `REF=v0.1.0` for a tag) instead:

```sh
packaging/arch/build-local.sh            # -> target/packages/arch/zalor-<ver>-1-<arch>.pkg.tar.zst
packaging/arch/build-local.sh -si        # build and install
packaging/arch/build-local.sh --nocheck  # skip cargo test
namcap target/packages/arch/zalor-*.pkg.tar.zst
```

It packs `git archive` output as the tarball the PKGBUILD expects, so makepkg skips the download.
For a release: bump `_version`, tag, then `updpkgsums` to replace `SKIP` with the tarball hash.
The same file works for the AUR once the repository URL is real.

### Debian (.deb) and Fedora/RHEL (.rpm)

Both packages come from `packaging/linux/build-deb-rpm.sh`, which wraps two Cargo subcommands:
[cargo-deb](https://github.com/kornelski/cargo-deb) 3.8.0 and
[cargo-generate-rpm](https://github.com/cat-in-136/cargo-generate-rpm) 0.21.1. They need no
debhelper, rpmbuild or root rights, and read their metadata from `[package.metadata.deb]` and
`[package.metadata.generate-rpm]` in `apps/zalor/Cargo.toml`.

Prerequisites: the release build above, `dpkg-dev` (for `dpkg-shlibdeps`, which cargo-deb runs
for `depends = "$auto"`) and the two tools:

```sh
sudo apt-get install dpkg-dev
cargo install --locked cargo-deb@3.8.0 cargo-generate-rpm@0.21.1
```

Build:

```sh
cargo build --release --locked -p zalor -p zalor-cli
packaging/linux/build-deb-rpm.sh                  # -> target/packages/
packaging/linux/build-deb-rpm.sh target/release dist
```

The script checks both binaries, refuses to run without the tools, and writes
`zalor_<version>-1_<arch>.deb` and `zalor-<version>-1.<arch>.rpm`. `BIN_DIR` may point at another
directory: the binaries are staged so `--no-build` packages them. Inspect and install:

```sh
dpkg-deb --info dist/*.deb && dpkg-deb --contents dist/*.deb
sudo apt install ./dist/*.deb
rpm -qip dist/*.rpm && rpm -qlp dist/*.rpm
sudo dnf install ./dist/*.rpm
```

Runtime dependencies are derived from the binaries: cargo-deb uses `dpkg-shlibdeps` (the build
host must have the shared libraries installed, or `$auto` fails), and cargo-generate-rpm uses
`find-requires` when present, otherwise `ldd`. `hicolor-icon-theme` is a hard dependency; a
desktop portal, a keyring, an ALSA plugin, the Vulkan loader and drivers are recommendations. The
desktop file and metainfo are installed without a `postinst`, so `desktop-file-utils` and the
AppStream cache pick them up on the next refresh.

A semver pre-release cannot be used verbatim in an RPM `Version` (the `-` separates version and
release), so the wrapper maps `0.2.0-rc.1` to the RPM version `0.2.0~rc.1`, which sorts before
`0.2.0`. The `.deb` keeps the cargo version.

**glibc baseline.** The release binaries, and therefore both packages, are built on Ubuntu 24.04
with glibc 2.39, so the floor is Debian 13+, Ubuntu 24.04+, Fedora 40+ and equivalents. Do not
build the packages on a newer distribution unless you intend to raise that floor. Both packages
are architecture-specific (`amd64`/`arm64`, `x86_64`/`aarch64`), not `noarch`.

## Windows

The NSIS installer comes from [cargo-packager](https://github.com/crabnebula-dev/cargo-packager)
with the config in `[package.metadata.packager]` (`apps/zalor/Cargo.toml`). On Windows:

```powershell
cargo install cargo-packager --locked
cargo build --release --locked -p zalor -p zalor-cli
cargo packager -p zalor --release --formats nsis --out-dir "$PWD\target\packages\windows"
```

cargo-packager downloads NSIS itself. The installer is per-user (no administrator rights) and
uses `zalor.ico`. It registers the `zalo:` scheme and a "Send to > zalor" entry; the uninstaller
removes both and the start-at-login value. Pass an absolute `--out-dir`: cargo-packager changes into `apps/zalor/` before
packaging. `--formats wix` gives an `.msi` instead (needs the WiX toolset).

`apps/zalor/build.rs` embeds `packaging/icons/zalor.ico` and a version resource into
`zalor-desktop.exe` with the `winresource` crate, so Explorer, the taskbar and the Start menu
shortcut show the app icon. It needs the Windows resource compiler (`rc.exe` from the Windows SDK,
present with the MSVC build tools); if it fails the build only prints a warning and the exe falls
back to the default icon. Re-run `render.sh` and rebuild after changing the icon.

## macOS

On a Mac with both Rust targets and the Xcode command line tools:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo install cargo-packager --locked
packaging/macos/build-macos.sh   # -> target/packages/macos/
```

The script builds both architectures, merges them with `lipo` into
`target/universal-apple-darwin/release/`, makes `zalor.app` with cargo-packager, signs it, builds
`zalor-<ver>-macos-universal.dmg` with `hdiutil` (the app plus an `/Applications` link) and
archives the universal CLI. cargo-packager generates the bundle keys of `Info.plist`
(identifier, version, `LSMinimumSystemVersion` 11.0, category `social-networking`, icon) and
merges `packaging/macos/Info.plist` on top (Retina, dark mode, localizations,
`LSMultipleInstancesProhibited`, `NSMicrophoneUsageDescription`, copyright).

Voice calls open the microphone through CoreAudio. macOS asks the user once, showing
`NSMicrophoneUsageDescription`; without that key the system kills the app on first mic access.
A Developer ID build also needs the `com.apple.security.device.audio-input` entitlement
(`packaging/macos/entitlements.plist`) because of the hardened runtime. Users can revoke access
in System Settings > Privacy & Security > Microphone.

Without a signing identity the app is ad-hoc signed: it runs, but users must approve it once in
System Settings > Privacy & Security, or run `xattr -dr com.apple.quarantine /Applications/zalor.app`.

## Rust version

The CI checks and the release builds use the version named in `.github/actions/rust/action.yml`;
change it there, in a commit of its own. The "Newest Rust" workflow (`rust-next.yml`, weekly or
by hand) runs clippy and rustdoc with the newest stable and reports without failing. Not pinned
there: `msrv` follows `rust-version` in `Cargo.toml`, the Flatpak build takes the SDK extension's
Rust, the Arch package takes Arch's, and a local build takes whatever `rustup` has as default.

## Releasing

1. Bump `version` in `[workspace.package]` (root `Cargo.toml`), `_version` in the PKGBUILD and add
   a `<release>` to the metainfo.
   Change the version lines of the root `README.md` too: the paragraphs that start "New since
   the nightly" and "Also new since that nightly" (drop what the release now has), "this table
   follows ...", the Android and Flatpak rows, and what has not been tried with real Zalo.
2. Push that commit to `main`. Besides CI, `release.yml` then compiles the commit (every push to
   `main` whose version has no tag yet does). No signing secret is given to such a run, and it
   makes no package except Arch and Flatpak, which compile inside their own tools.
3. Tag it and push the tag: `git tag v0.2.0 && git push origin v0.2.0`. Do this whenever
   convenient; there is no need to wait for either run.
4. `release.yml` checks the tag against the workspace version, waits for `main`'s run of the
   commit, then packages and signs what that run compiled (and compiles what it did not):
   - Linux x86_64 (`ubuntu-24.04`) and aarch64 (`ubuntu-24.04-arm`): AppImage, tarball, `.deb`
     and `.rpm`;
   - Flatpak bundle (x86_64; allowed to fail without blocking the release);
   - Arch package (x86_64, in an `archlinux:base-devel` container, with `_version` set to the
     workspace version; allowed to fail like Flatpak);
   - macOS universal (`macos-15`): dmg and CLI tarball;
   - Windows x86_64: NSIS installer and zip;
   Then it waits until CI has passed **every** job on the commit (a run of `main`, or one started
   by hand with "full" ticked) and creates a **draft** release with all files and `SHA256SUMS`. The notes are the version's
   section of `CHANGELOG.md` (`## <version>`), or GitHub's generated notes without one.
   Versions with a `-` suffix (`0.2.0-rc.1`) are marked as pre-releases. Re-running the
   workflow while the release is still a draft re-uploads the files; once published, the run fails
   and leaves them alone.
5. Review the draft and publish it. If CI failed for a reason that a re-run cures, re-run it,
   then re-run the failed release job.

If a package job fails after compiling (a disk image that would not mount, a download), use
"Re-run failed jobs": the Linux, macOS and Windows jobs keep what they compiled on the run for
two weeks, and the second attempt only packages it. Downloads and the macOS disk image are
already tried several times within one attempt.

A manual run (Actions > Release > Run workflow) builds everything and keeps the files as run
artifacts without creating a release. Package builds save no build cache unless `save_cache` is
ticked: GitHub keeps 10 GB per repository, which CI's caches need.

Verify a download: `sha256sum --check --ignore-missing SHA256SUMS`. A pre-release's `.deb` and
`.rpm` carry `~` in their package version but `.` in their file name, which is what GitHub would
serve anyway.

## Signing and store submission (not set up)

These need accounts and certificates that belong to the maintainer:

- **macOS:** a Developer ID Application certificate. Add repository secrets
  `MACOS_CERTIFICATE` (base64 `.p12`), `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGNING_IDENTITY`;
  the workflow then signs with the hardened runtime (`packaging/macos/entitlements.plist`,
which allows microphone input for calls). Adding
  `APPLE_ID`, `APPLE_PASSWORD` (app-specific password) and `APPLE_TEAM_ID` also notarizes and
  staples the dmg.
- **Android:** a release keystore in the `ANDROID_*` secrets; without it the release has no APK
  ([android-build.md](android-build.md), "Release APKs").
- **Windows:** an Authenticode certificate (or Azure Trusted Signing). cargo-packager can sign
  with `[package.metadata.packager.windows]` (`certificate-thumbprint`, or `sign-command`); add
  it with the certificate. Unsigned installers trigger SmartScreen warnings.
- **Flathub:** fork `flathub/flathub`, submit the manifest with the `zalor` source switched to a
  `git` source (tag and commit) and `cargo-sources.json` committed next to it, and add
  screenshots to the metainfo (Flathub requires them). The app id must match a GitHub account or
  organization the maintainer controls (see "App identity").
- **AUR:** push `PKGBUILD` and `.SRCINFO` (`makepkg --printsrcinfo > .SRCINFO`) to
  `aur.archlinux.org/zalor.git` with an AUR account.
