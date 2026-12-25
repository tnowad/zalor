#!/usr/bin/env bash
# Build zalor-<version>-<arch>.AppImage from an already built zalor-desktop.
#
# usage: packaging/appimage/build-appimage.sh [BIN_DIR] [OUT_DIR]
#   BIN_DIR  directory with zalor-desktop (default: target/release)
#   OUT_DIR  where the AppImage goes (default: target/packages)
# env:
#   APPIMAGETOOL  path to appimagetool; when unset and not on PATH, a pinned one and its runtime
#                 are downloaded into ~/.cache/zalor-packaging and checked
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

# Pinned downloads: appimagetool, and the runtime it puts in front of the AppImage (without
# --runtime-file it fetches the newest one itself). Update versions and checksums together.
appimagetool_version=1.9.1
runtime_version=20251108

# fetch URL SHA256 FILE: download unless FILE is there, and verify it either way.
fetch() {
    if [[ ! -f $3 ]]; then
        echo "downloading ${1##*/}"
        curl -fsSL --retry 5 --retry-all-errors -o "$3.part" "$1"
        mv "$3.part" "$3"
    fi
    if ! echo "$2  $3" | sha256sum --check --status; then
        rm -f "$3"
        echo "wrong checksum, removed: $3" >&2
        exit 1
    fi
    chmod +x "$3"
}

tool=${APPIMAGETOOL:-$(command -v appimagetool || true)}
args=()
if [[ -z $tool ]]; then
    case $arch in
        x86_64)
            tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
            runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
            ;;
        aarch64)
            tool_sha=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
            runtime_sha=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
            ;;
        *)
            echo "no pinned appimagetool for $arch; set APPIMAGETOOL" >&2
            exit 1
            ;;
    esac
    cache=${XDG_CACHE_HOME:-$HOME/.cache}/zalor-packaging
    mkdir -p "$cache"
    tool=$cache/appimagetool-$appimagetool_version-$arch.AppImage
    runtime=$cache/runtime-$runtime_version-$arch
    fetch "https://github.com/AppImage/appimagetool/releases/download/$appimagetool_version/appimagetool-$arch.AppImage" \
        "$tool_sha" "$tool"
    fetch "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-$arch" \
        "$runtime_sha" "$runtime"
    args+=(--runtime-file "$runtime")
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
if [[ -n ${UPDATE_INFO:-} ]]; then
    args+=(--updateinformation "$UPDATE_INFO")
fi
# APPIMAGE_EXTRACT_AND_RUN: run appimagetool without FUSE (containers, CI).
ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "${args[@]}" "$appdir" "$out"
echo "$out"
