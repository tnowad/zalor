#!/bin/sh
# Makes the pictures in docs/screenshots again: the real interface drawn headless on invented
# chats. Needs no window, network or account.
set -eu
cd "$(dirname "$0")/.."
cargo test -p zalor-ui --locked readme_screenshots -- --ignored
du -ch docs/screenshots/*.png | tail -n 1
