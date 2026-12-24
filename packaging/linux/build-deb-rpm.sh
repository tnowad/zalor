#!/usr/bin/env bash
# Build the Debian (.deb) and RPM (.rpm) packages from an existing release build.
#
# usage: build-deb-rpm.sh [BIN_DIR] [OUT_DIR]
#   BIN_DIR  directory holding zalor-desktop and zalor (default target/release)
#   OUT_DIR  directory for the packages (default target/packages)
#
# Needs cargo-deb and cargo-generate-rpm on PATH, plus dpkg-dev for dpkg-shlibdeps
# (cargo-deb's depends = "$auto"). Neither debhelper nor rpmbuild is used, and no
# root rights are needed. docs/packaging.md has the build prerequisites.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

bin_dir=$(realpath -m "${1:-target/release}")
out_dir=$(realpath -m "${2:-target/packages}")

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
if [[ -z $version ]]; then
    echo "workspace version not found in Cargo.toml" >&2
    exit 1
fi

for bin in zalor-desktop zalor; do
    if [[ ! -x $bin_dir/$bin ]]; then
        echo "missing $bin_dir/$bin" >&2
        echo "build it first: cargo build --release --locked -p zalor -p zalor-cli" >&2
        exit 1
    fi
done

for tool in cargo-deb cargo-generate-rpm dpkg-shlibdeps; do
    if ! command -v "$tool" >/dev/null; then
        case $tool in
            cargo-deb) hint="cargo install --locked cargo-deb@3.8.0" ;;
            cargo-generate-rpm) hint="cargo install --locked cargo-generate-rpm@0.21.1" ;;
            dpkg-shlibdeps) hint="install dpkg-dev (Debian/Ubuntu) or dpkg (Arch)" ;;
        esac
        echo "$tool not found on PATH; $hint" >&2
        exit 1
    fi
done

mkdir -p "$out_dir"

# Both tools resolve target/release/... assets through Cargo's target directory. When BIN_DIR is
# not the workspace target/release, stage the binaries in a temporary target dir so --no-build
# packages the requested files.
stage=
if [[ $bin_dir != "$root/target/release" ]]; then
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' EXIT
    mkdir -p "$stage/release"
    cp "$bin_dir/zalor-desktop" "$bin_dir/zalor" "$stage/release/"
    # The CLI's man pages and completions.
    cp -r "$bin_dir/share" "$stage/release/"
fi

echo "==> .deb (cargo-deb, version $version)"
if [[ -n $stage ]]; then
    CARGO_TARGET_DIR=$stage cargo deb -p zalor --no-build --output "$out_dir"
else
    cargo deb -p zalor --no-build --output "$out_dir"
fi

# An RPM Version field cannot contain "-": the hyphen separates Version from Release. Map a semver
# pre-release separator to "~", which RPM also orders before the final release (0.2.0~rc.1 < 0.2.0).
rpm_version=${version//-/\~}
echo "==> .rpm (cargo-generate-rpm, version $rpm_version)"
if [[ -n $stage ]]; then
    cargo generate-rpm -p apps/zalor --target-dir "$stage" -o "$out_dir" \
        --set-metadata "version = \"$rpm_version\""
else
    cargo generate-rpm -p apps/zalor -o "$out_dir" \
        --set-metadata "version = \"$rpm_version\""
fi

ls -l "$out_dir"
