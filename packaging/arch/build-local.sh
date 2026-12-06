#!/usr/bin/env bash
# Build an Arch package from the current checkout (HEAD, or REF=<tag>; uncommitted changes are
# not included) with the release PKGBUILD: `git archive` makes the tarball the PKGBUILD would
# download, so makepkg uses it instead of fetching the tag.
#
# usage: packaging/arch/build-local.sh [makepkg options, e.g. -si, --nocheck]
# The package ends up in target/packages/arch/.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
pkgver=$(sed -n 's/^pkgver=//p' "$root/packaging/arch/PKGBUILD")
work=$root/target/packages/arch
mkdir -p "$work"
cp "$root/packaging/arch/PKGBUILD" "$work/"

# Pack the committed tree (git archive of REF, default HEAD) as the tarball the PKGBUILD would
# download, so the build works offline from the local repo. Set REF=v$pkgver to build the tag.
git -C "$root" archive --format=tar.gz --prefix="zalor-$pkgver/" \
    --output="$work/zalor-$pkgver.tar.gz" "${REF:-HEAD}"

cd "$work"
makepkg --force --cleanbuild "$@"
