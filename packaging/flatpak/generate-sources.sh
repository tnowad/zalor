#!/usr/bin/env bash
# Write packaging/flatpak/cargo-sources.json from Cargo.lock with flatpak-cargo-generator
# (flatpak/flatpak-builder-tools). Re-run whenever Cargo.lock changes.
#
# env: FLATPAK_BUILDER_TOOLS_REF  flatpak-builder-tools git ref (default: master)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
ref=${FLATPAK_BUILDER_TOOLS_REF:-master}
cache=${XDG_CACHE_HOME:-$HOME/.cache}/zalor-packaging
gen=$cache/flatpak-cargo-generator.py
venv=$cache/flatpak-venv

mkdir -p "$cache"
curl -fsSL --retry 5 --retry-all-errors -o "$gen" \
    "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$ref/cargo/flatpak-cargo-generator.py"
if [[ ! -x $venv/bin/python ]]; then
    python3 -m venv "$venv"
    "$venv/bin/pip" install --quiet --retries 10 aiohttp tomlkit
fi
"$venv/bin/python" "$gen" "$root/Cargo.lock" -o "$here/cargo-sources.json"
echo "wrote $here/cargo-sources.json"
