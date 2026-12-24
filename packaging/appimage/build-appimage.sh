#!/usr/bin/env bash
# Build zalor-<version>-<arch>.AppImage from an already built zalor-desktop.
#
# usage: packaging/appimage/build-appimage.sh [BIN_DIR] [OUT_DIR]
#   BIN_DIR  directory with zalor-desktop (default: target/release)
#   OUT_DIR  where the AppImage goes (default: target/packages)
# env:
#   APPIMAGETOOL  path to appimagetool; downloaded into ~/.cache/zalor-packaging when unset
#                 and not on PATH
#   ARCH          x86_64 or aarch64 (default: uname -m)
#   VERSION       defaults to the workspace version in Cargo.toml
#   UPDATE_INFO   optional AppImage update information, e.g.
#                 "gh-releases-zsync|OWNER|REPO|latest|zalor-*-x86_64.AppImage.zsync"
#
# Only zalor-desktop is bundled. Like other winit/wgpu apps it loads Wayland, X11, xkbcommon,
# Vulkan and GL from the host with dlopen, and links glibc, libdbus-1 (zalo-client's keyring
# backend) and libasound.so.2 (cpal, call audio) dynamically; those are present on every desktop
# system, so no library is bundled. libasound in particular must come from the host: it is on
# the AppImage excludelist (github.com/AppImageCommunity/pkg2appimage, "excludelist") because it
# loads its plugins and config (pulse, pipewire, dmix) from host paths, and a bundled copy that
# does not match them loses audio. The check below fails if the binary starts linking anything
# else, so a new dependency is noticed instead of silently relying on the host.
# Build on an old distribution (CI uses Ubuntu 24.04, glibc 2.39) for wide compatibility.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
bin_dir=$(realpath "${1:-$root/target/release}")
out_dir=${2:-$root/target/packages}
arch=${ARCH:-$(uname -m)}
version=${VERSION:-$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml")}
app_id=io.github.tnowad.Zalor

[[ -x $bin_dir/zalor-desktop ]] || { echo "no zalor-desktop in $bin_dir; build it first" >&2; exit 1; }

tool=${APPIMAGETOOL:-$(command -v appimagetool || true)}
if [[ -z $tool ]]; then
    cache=${XDG_CACHE_HOME:-$HOME/.cache}/zalor-packaging
    tool=$cache/appimagetool-$arch.AppImage
    if [[ ! -x $tool ]]; then
        mkdir -p "$cache"
        echo "downloading appimagetool ($arch)"
        curl -fsSL -o "$tool.part" \
            "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
        chmod +x "$tool.part"
        mv "$tool.part" "$tool"
    fi
fi

# Libraries the binary may link from the host (see above): the glibc family, libgcc_s and
# libasound are on the excludelist; libdbus-1 is not, but every desktop system ships it. The
# desktop stack also links GBM, XCB, PipeWire and the C++ runtime directly; those are standard
# on any desktop and must come from the host (PipeWire and ALSA load plugins from host paths).
host_libs='^(libc|libm|libdl|librt|libpthread|libgcc_s|libstdc\+\+|ld-linux[-a-z0-9_]*|libdbus-1|libasound|libgbm|libxcb|libpipewire-0\.3)\.so(\.[0-9]+)*$'
if command -v readelf >/dev/null; then
    unexpected=$(readelf -d "$bin_dir/zalor-desktop" \
        | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | grep -Ev "$host_libs" || true)
    if [[ -n $unexpected ]]; then
        echo "zalor-desktop links libraries the AppImage does not bundle:" >&2
        echo "$unexpected" >&2
        echo "bundle them into the AppDir or add them to host_libs if they are on the excludelist" >&2
        exit 1
    fi
else
    echo "readelf not found; skipping the linked-library check" >&2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir=$work/zalor.AppDir

"$root/packaging/linux/install-files.sh" --no-cli "$bin_dir" "$appdir/usr"
# appimagetool wants the desktop file and icon at the AppDir root.
cp "$appdir/usr/share/applications/$app_id.desktop" "$appdir/"
cp "$root/packaging/icons/png/256x256.png" "$appdir/$app_id.png"
ln -s "$app_id.png" "$appdir/.DirIcon"
cat >"$appdir/AppRun" <<'APPRUN'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
exec "$here/usr/bin/zalor-desktop" "$@"
APPRUN
chmod 755 "$appdir/AppRun"

mkdir -p "$out_dir"
out=$(realpath "$out_dir")/zalor-$version-$arch.AppImage
args=()
if [[ -n ${UPDATE_INFO:-} ]]; then
    args+=(--updateinformation "$UPDATE_INFO")
fi
# APPIMAGE_EXTRACT_AND_RUN: run appimagetool without FUSE (containers, CI).
ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "${args[@]}" "$appdir" "$out"
echo "$out"
