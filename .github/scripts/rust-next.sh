#!/usr/bin/env bash
# Run clippy and rustdoc with the current toolchain (the newest stable in rust-next.yml) and report
# what they say in the job summary. New lints are not a failure: the checks use a pinned version
# (.github/actions/rust), and this tells what moving it will take.
#
# usage: rust-next.sh   (from the workspace root)
set -euo pipefail

summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}
log=$(mktemp)
trap 'rm -f "$log"' EXIT

version=$(rustc --version)
echo "## $version" >>"$summary"

report() {
    local name=$1
    shift
    if CARGO_TERM_COLOR=never "$@" 2>&1 | tee "$log"; then
        echo "- $name: clean" >>"$summary"
        return
    fi
    echo "::warning::$name fails with $version"
    {
        echo "- $name: **fails**"
        echo
        echo '```'
        # Each diagnostic with its place; the whole output is in the log.
        grep -E -A3 '^(error|warning)' "$log" | head -c 60000 || true
        echo '```'
    } >>"$summary"
}

report clippy cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
report rustdoc env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked --keep-going
