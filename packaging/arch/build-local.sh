#!/usr/bin/env bash
# Build an Arch package from the current checkout (HEAD, or REF=<tag>; uncommitted changes are
# not included) with the release PKGBUILD: `git archive` makes the tarball the PKGBUILD would
# download, so makepkg uses it instead of fetching the tag.
#
# usage: packaging/arch/build-local.sh [makepkg options, e.g. -si, --nocheck]
# The package ends up in target/packages/arch/.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
# Read by the shell: pkgver is computed from _version.
# shellcheck source=packaging/arch/PKGBUILD disable=SC1091,SC2154
{ read -r pkgver && read -r version; } < <(source "$root/packaging/arch/PKGBUILD" && printf '%s\n' "$pkgver" "$_version")
work=$root/target/packages/arch
mkdir -p "$work"
cp "$root/packaging/arch/PKGBUILD" "$work/"

# Pack the committed tree (git archive of REF, default HEAD) as the tarball the PKGBUILD would
# download, so the build works offline from the local repo. Set REF=v$version to build the tag.
git -C "$root" archive --format=tar.gz --prefix="zalor-$version/" \
    --output="$work/zalor-$pkgver.tar.gz" "${REF:-HEAD}"

cd "$work"
makepkg --force --cleanbuild "$@"
