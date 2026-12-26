#!/bin/sh
# The Java that needs no Android (no SDK, no JUnit): compiled and run on the JDK alone.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$here/../android/app/src/main/java/io/github/tnowad/zalor
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
javac="${JAVA_HOME:+$JAVA_HOME/bin/}javac"
java="${JAVA_HOME:+$JAVA_HOME/bin/}java"
"$javac" -d "$out" "$src/A11yTree.java" "$src/MediaClock.java" "$src/DocumentIndex.java" \
    "$here/A11yTreeTest.java" "$here/DocumentIndexTest.java"
"$java" -ea -cp "$out" io.github.tnowad.zalor.A11yTreeTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.DocumentIndexTest
