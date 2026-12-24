#!/usr/bin/env bash
# Check that each built package holds what it should. For CI and for a local build:
#
#   packaging/check-packages.sh [--cli PATH/TO/zalor] PACKAGE...
#
# Takes .deb, .rpm, .pkg.tar.zst, .tar.gz (the Linux tarball and the macOS CLI one), .AppImage
# (which is run to unpack itself: only give it one you built), the Windows portable .zip and
# -setup.exe, and the macOS .dmg (the last two with 7z). With --cli, also checks that the shell
# completions and the man page name every command of that binary. A package whose listing tool
# is not installed is skipped with a warning; one that lacks a file fails the script.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
app_id=io.github.tnowad.Zalor
failed=0
skipped=0

fail() {
    echo "FAIL $*" >&2
    failed=1
}

# need FILE_LIST PACKAGE REGEX...: each REGEX must match a whole line of the list.
need() {
    local list=$1 package=$2 wanted
    shift 2
    for wanted in "$@"; do
        grep -Eqx -- "$wanted" "$list" || fail "$package lacks $wanted"
    done
}

# have TOOL... : one of them is installed.
have() {
    local tool
    for tool in "$@"; do
        command -v "$tool" >/dev/null && return 0
    done
    # The "::warning::" form shows on the run page of GitHub Actions.
    echo "::warning::not checked, none of these is installed: $*" >&2
    skipped=1
    return 1
}

# The files of a Linux package, as regexes below PREFIX ("usr/" or "").
linux_files() {
    local prefix=$1 with_cli=$2 size program
    local share=${prefix}share
    echo "${prefix}bin/zalor-desktop"
    echo "$share/applications/$app_id\.desktop"
    echo "$share/applications/$app_id\.OpenWith\.desktop"
    echo "$share/metainfo/$app_id\.metainfo\.xml"
    echo "$share/krunner/dbusplugins/$app_id\.runner\.desktop"
    echo "$share/gnome-shell/search-providers/$app_id\.search-provider\.ini"
    for size in 16 24 32 48 64 128 256 512; do
        echo "$share/icons/hicolor/${size}x${size}/apps/$app_id\.png"
    done
    echo "$share/icons/hicolor/scalable/apps/$app_id\.svg"
    local programs=(zalor-desktop)
    if [[ $with_cli == 1 ]]; then
        echo "${prefix}bin/zalor"
        programs+=(zalor)
    fi
    for program in "${programs[@]}"; do
        echo "$share/man/man1/$program\.1(\.gz|\.zst)?"
        echo "$share/bash-completion/completions/$program"
        echo "$share/zsh/(site-functions|vendor-completions)/_$program"
        echo "$share/fish/vendor_completions\.d/$program\.fish"
    done
}

check_linux() {
    local list=$1 package=$2 prefix=$3 with_cli=$4 wanted
    mapfile -t wanted < <(linux_files "$prefix" "$with_cli")
    need "$list" "$package" "${wanted[@]}"
}

# Paths as tar writes them, without "./" and without the single folder of a tarball.
plain() { sed -e 's,^\./,,' -e 's,^/,,' -e '/\/$/d'; }

check_commands() {
    local cli=$1 commands command file
    commands=$("$cli" --help | sed -n '/^Commands:/,/^Options:/s/^  \([a-z-]*\) .*/\1/p')
    [[ -n $commands ]] || { fail "$cli --help lists no commands"; return; }
    for command in $commands; do
        for file in zalor.bash _zalor zalor.fish; do
            grep -Eq -- "(^|[ \"'])$command([ \"']|$)" "$root/packaging/linux/completions/$file" ||
                fail "completions/$file lacks the command $command"
        done
        [[ $command == help ]] ||
            grep -Eq -- "^\.(B|BR)[ a-z\\\", ]*(^| )$command( |\"|$)" "$root/packaging/linux/man/zalor.1" ||
            fail "man/zalor.1 lacks the command $command"
    done
}

cli=
if [[ ${1:-} == --cli ]]; then
    cli=$(realpath "$2")
    shift 2
fi
if [[ $# -eq 0 && -z $cli ]]; then
    sed -n '2,10p' "$0" >&2
    exit 2
fi
[[ -z $cli ]] || check_commands "$cli"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for package in "$@"; do
    [[ -f $package ]] || { fail "no such file: $package"; continue; }
    package=$(realpath "$package")
    name=${package##*/}
    list=$work/list
    echo "checking $name"
    case $name in
        *.deb)
            if command -v dpkg-deb >/dev/null; then
                dpkg-deb --fsys-tarfile "$package" | tar -t | plain >"$list"
            else
                data=$(ar t "$package" | grep '^data\.tar')
                ar p "$package" "$data" >"$work/$data"
                tar -tf "$work/$data" | plain >"$list"
            fi
            check_linux "$list" "$name" usr/ 1
            need "$list" "$name" "usr/share/doc/zalor/copyright"
            ;;
        *.rpm)
            have rpm bsdtar || continue
            if command -v rpm >/dev/null; then
                rpm -qpl "$package" | plain >"$list"
            else
                bsdtar -tf "$package" | plain >"$list"
            fi
            check_linux "$list" "$name" usr/ 1
            need "$list" "$name" "usr/share/licenses/zalor/LICENSE"
            ;;
        *.pkg.tar.*)
            [[ $name != *.zst ]] || have zstd || continue
            tar -tf "$package" | plain >"$list"
            check_linux "$list" "$name" usr/ 1
            need "$list" "$name" "usr/share/licenses/zalor/LICENSE"
            ;;
        *-linux-*.tar.gz)
            tar -tzf "$package" | plain | sed 's,^[^/]*/,,' >"$list"
            check_linux "$list" "$name" "" 1
            need "$list" "$name" LICENSE README.md
            ;;
        zalor-cli-*-macos-*.tar.gz)
            tar -tzf "$package" | plain | sed 's,^[^/]*/,,' >"$list"
            need "$list" "$name" zalor LICENSE README.md
            ;;
        *.AppImage)
            (cd "$work" && rm -rf squashfs-root && "$package" --appimage-extract >/dev/null)
            (cd "$work/squashfs-root" && find . ! -type d) | plain >"$list"
            check_linux "$list" "$name" usr/ 0
            need "$list" "$name" AppRun "$app_id\.desktop" "$app_id\.png"
            ;;
        *-windows-*.zip)
            unzip -Z1 "$package" | plain | sed 's,^[^/]*/,,' >"$list"
            need "$list" "$name" 'zalor-desktop\.exe' 'zalor\.exe' LICENSE README.md
            ;;
        *-setup.exe)
            have 7z || continue
            7z l -slt "$package" | sed -n 's/^Path = //p' | tr '\\' / >"$list"
            need "$list" "$name" '.*zalor-desktop\.exe'
            ;;
        *.dmg)
            have 7z || continue
            7z l -slt "$package" | sed -n 's/^Path = //p' >"$list"
            need "$list" "$name" '.*zalor\.app/Contents/MacOS/zalor-desktop' \
                '.*zalor\.app/Contents/Info\.plist'
            ;;
        *)
            fail "do not know how to check $name"
            ;;
    esac
done

if [[ $failed != 0 ]]; then
    exit 1
fi
if [[ $skipped != 0 ]]; then
    echo "the checked packages are complete; some were not checked"
else
    echo "all packages are complete"
fi
