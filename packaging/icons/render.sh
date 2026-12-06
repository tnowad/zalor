#!/usr/bin/env bash
# Render the app icon SVG into every raster format the packages use:
#   png/<N>x<N>.png  hicolor sizes for Linux (AppImage, Flatpak, PKGBUILD, tarballs)
#   zalor.ico        Windows (installer, shortcuts)
#   zalor.icns       macOS (.app bundle, dmg)
# The outputs are committed so that packaging does not need rsvg-convert. Re-run after editing
# the SVG. Needs rsvg-convert (librsvg) and python3.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
svg="$here/io.github.tnowad.Zalor.svg"

command -v rsvg-convert >/dev/null || { echo "rsvg-convert (librsvg) not found" >&2; exit 1; }

mkdir -p "$here/png"
for size in 16 24 32 48 64 128 256 512 1024; do
    rsvg-convert --width "$size" --height "$size" --keep-aspect-ratio \
        "$svg" --output "$here/png/${size}x${size}.png"
done

python3 "$here/pack_icons.py" "$here/png" "$here/zalor.ico" "$here/zalor.icns"
echo "icons written to $here"
