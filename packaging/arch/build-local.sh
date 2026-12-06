#!/usr/bin/env bash
# Build an Arch package from the current checkout (uncommitted changes included) with the
# release PKGBUILD: the working tree is packed as the tarball the PKGBUILD would download, so
# makepkg uses it instead of fetching the tag.
#
# usage: packaging/arch/build-local.sh [makepkg options, e.g. -si, --nocheck]
# The package ends up in target/packages/arch/.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
pkgver=$(sed -n 's/^pkgver=//p' "$root/packaging/arch/PKGBUILD")
work=$root/target/packages/arch
mkdir -p "$work"
cp "$root/packaging/arch/PKGBUILD" "$work/"

tar --create --gzip --file "$work/zalor-$pkgver.tar.gz" \
    --exclude=./target --exclude=./.git --exclude=./scratch --exclude='*.zbak' --exclude='*.log' \
    --exclude=./packaging/flatpak/.flatpak-builder --exclude=./packaging/flatpak/build-dir \
    --transform "s,^\.,zalor-$pkgver," \
    -C "$root" .

cd "$work"
makepkg --force --cleanbuild "$@"
