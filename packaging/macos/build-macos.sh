#!/usr/bin/env bash
# Build the macOS packages on a Mac:
#   OUT_DIR/zalor.app                                  universal (arm64 + x86_64) app bundle
#   OUT_DIR/zalor-<version>-macos-universal.dmg        drag-to-Applications disk image
#   OUT_DIR/zalor-cli-<version>-macos-universal.tar.gz the `zalor` CLI
#
# usage: packaging/macos/build-macos.sh [OUT_DIR]   (default: target/packages/macos)
#
# Needs: rustup targets aarch64-apple-darwin and x86_64-apple-darwin, cargo-packager
# (`cargo install cargo-packager --locked`), Xcode command line tools (lipo, codesign, hdiutil).
#
# Signing (all optional; without them the app is ad-hoc signed, and users have to allow it in
# System Settings > Privacy & Security on first launch):
#   MACOS_SIGNING_IDENTITY  e.g. "Developer ID Application: Name (TEAMID)", already in a keychain
#   APPLE_ID, APPLE_PASSWORD (app-specific password), APPLE_TEAM_ID
#                           notarize and staple the dmg (needs MACOS_SIGNING_IDENTITY)
# SKIP_BUILD=1 reuses binaries already in target/universal-apple-darwin/release.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-$root/target/packages/macos}
mkdir -p "$out"
out=$(cd "$out" && pwd) # cargo-packager needs an absolute path
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml")
universal=$root/target/universal-apple-darwin/release

# retry CMD...: up to five tries with a growing pause, for steps that fail by chance (a busy disk
# image service, Apple's timestamp and notary servers).
retry() {
    local attempt
    for attempt in 1 2 3 4; do
        "$@" && return
        echo "attempt $attempt failed, trying again in $((attempt * 15)) s: $1 ${2:-}" >&2
        sleep $((attempt * 15))
    done
    "$@"
}

cd "$root"
if [[ ${SKIP_BUILD:-0} != 1 ]]; then
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release --locked --target "$target" -p zalor -p zalor-cli
    done
    mkdir -p "$universal"
    for bin in zalor-desktop zalor; do
        lipo -create -output "$universal/$bin" \
            "target/aarch64-apple-darwin/release/$bin" "target/x86_64-apple-darwin/release/$bin"
    done
fi

# .app from [package.metadata.packager] in apps/zalor/Cargo.toml, Info.plist extras from
# packaging/macos/Info.plist.
rm -rf "$out/zalor.app"
cargo packager -p zalor --release --target universal-apple-darwin --formats app --out-dir "$out"
app=$out/zalor.app

if [[ -n ${MACOS_SIGNING_IDENTITY:-} ]]; then
    retry codesign --force --deep --options runtime --timestamp \
        --entitlements "$root/packaging/macos/entitlements.plist" \
        --sign "$MACOS_SIGNING_IDENTITY" "$app"
else
    codesign --force --deep --sign - "$app"
fi
codesign --verify --deep --strict "$app"

# The dmg: the app and a link to /Applications.
dmg=$out/zalor-$version-macos-universal.dmg
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$dmg"
retry hdiutil create -volname "zalor $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"

if [[ -n ${MACOS_SIGNING_IDENTITY:-} ]]; then
    retry codesign --force --timestamp --sign "$MACOS_SIGNING_IDENTITY" "$dmg"
    if [[ -n ${APPLE_ID:-} && -n ${APPLE_PASSWORD:-} && -n ${APPLE_TEAM_ID:-} ]]; then
        retry xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" \
            --team-id "$APPLE_TEAM_ID" --wait
        retry xcrun stapler staple "$dmg"
    fi
fi

# The CLI.
cli_dir=$stage/zalor-cli-$version-macos-universal
mkdir -p "$cli_dir"
cp "$universal/zalor" LICENSE README.md "$cli_dir/"
tar -C "$stage" -czf "$out/zalor-cli-$version-macos-universal.tar.gz" "$(basename "$cli_dir")"

ls -l "$out"
