#!/usr/bin/env bash
# Run a command, up to three times with a growing pause: for packaging steps that download
# something or mount an image, and can fail by chance.
#
# usage: retry.sh COMMAND [ARG...]
set -u

for attempt in 1 2; do
    "$@" && exit 0
    echo "::warning::attempt $attempt of $1 failed"
    sleep $((attempt * 20))
done
exec "$@"
