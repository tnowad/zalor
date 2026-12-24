#!/usr/bin/env bash
# Install the zalor binaries and desktop integration files under PREFIX. Shared by the AppImage
# recipe, the Flatpak manifest, the Arch PKGBUILD and the release tarballs, so they all install
# the same layout:
#   PREFIX/bin/zalor-desktop, PREFIX/bin/zalor (CLI, unless --no-cli)
#   PREFIX/share/man/man1/zalor*.1 and shell completions (CLI)
#   PREFIX/share/applications/io.github.tnowad.Zalor.desktop (and .OpenWith.desktop)
#   PREFIX/share/metainfo/io.github.tnowad.Zalor.metainfo.xml
#   PREFIX/share/krunner/dbusplugins/io.github.tnowad.Zalor.runner.desktop (KDE KRunner)
#   PREFIX/share/gnome-shell/search-providers/io.github.tnowad.Zalor.search-provider.ini
#   PREFIX/share/icons/hicolor/{NxN,scalable}/apps/io.github.tnowad.Zalor.{png,svg}
#   PREFIX/share/man/man1/zalor-desktop.1 and its shell completions
#
# usage: install-files.sh [--no-cli] BIN_DIR PREFIX
#   BIN_DIR  directory holding the built binaries, e.g. target/release
#   PREFIX   e.g. "$pkgdir/usr", AppDir/usr, /app
set -euo pipefail

app_id=io.github.tnowad.Zalor
with_cli=1
if [[ ${1:-} == --no-cli ]]; then
    with_cli=0
    shift
fi
if [[ $# -ne 2 ]]; then
    sed -n '2,16p' "$0" >&2
    exit 2
fi
bin_dir=$1
prefix=$2
pkg=$(cd "$(dirname "$0")/.." && pwd) # packaging/

install -Dm755 "$bin_dir/zalor-desktop" "$prefix/bin/zalor-desktop"
if [[ $with_cli == 1 ]]; then
    install -Dm755 "$bin_dir/zalor" "$prefix/bin/zalor"
    # Man pages and completions written by the CLI's build script.
    if [[ -d "$bin_dir/share" ]]; then
        for page in "$bin_dir"/share/man/man1/zalor*.1; do
            install -Dm644 "$page" "$prefix/share/man/man1/$(basename "$page")"
        done
        completions=$bin_dir/share/completions
        install -Dm644 "$completions/zalor.bash" "$prefix/share/bash-completion/completions/zalor"
        install -Dm644 "$completions/_zalor" "$prefix/share/zsh/site-functions/_zalor"
        install -Dm644 "$completions/zalor.fish" "$prefix/share/fish/vendor_completions.d/zalor.fish"
    fi
fi
install -Dm644 "$pkg/linux/$app_id.desktop" "$prefix/share/applications/$app_id.desktop"
install -Dm644 "$pkg/linux/$app_id.OpenWith.desktop" "$prefix/share/applications/$app_id.OpenWith.desktop"
install -Dm644 "$pkg/linux/$app_id.metainfo.xml" "$prefix/share/metainfo/$app_id.metainfo.xml"
install -Dm644 "$pkg/linux/$app_id.runner.desktop" \
    "$prefix/share/krunner/dbusplugins/$app_id.runner.desktop"
install -Dm644 "$pkg/linux/$app_id.search-provider.ini" \
    "$prefix/share/gnome-shell/search-providers/$app_id.search-provider.ini"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$pkg/icons/png/${size}x${size}.png" \
        "$prefix/share/icons/hicolor/${size}x${size}/apps/$app_id.png"
done
install -Dm644 "$pkg/icons/$app_id.svg" "$prefix/share/icons/hicolor/scalable/apps/$app_id.svg"

install -Dm644 "$pkg/linux/man/zalor-desktop.1" "$prefix/share/man/man1/zalor-desktop.1"
install -Dm644 "$pkg/linux/completions/zalor-desktop.bash" \
    "$prefix/share/bash-completion/completions/zalor-desktop"
install -Dm644 "$pkg/linux/completions/_zalor-desktop" \
    "$prefix/share/zsh/site-functions/_zalor-desktop"
install -Dm644 "$pkg/linux/completions/zalor-desktop.fish" \
    "$prefix/share/fish/vendor_completions.d/zalor-desktop.fish"
