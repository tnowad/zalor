#!/usr/bin/env bash
# In a fresh container: install the package with its declared dependencies only, then start the
# command-line program and look for libraries the desktop program would not find.
set -euo pipefail
case $KIND in
    deb)
        apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends /pkg/*.deb
        ;;
    rpm) dnf install -y --setopt=install_weak_deps=False /pkg/*.rpm ;;
    arch) pacman -Syu --noconfirm && pacman -U --noconfirm /pkg/*.pkg.tar.zst ;;
esac
out=$(zalor --version)
echo "$out"
[[ $out == "zalor $VERSION" ]]
for program in /usr/bin/zalor /usr/bin/zalor-desktop; do
    libs=$(ldd "$program")
    if grep 'not found' <<<"$libs"; then
        echo "$program misses libraries"
        exit 1
    fi
    echo "all libraries found: $program"
done
