#!/bin/sh
# The Java that needs no Android (no SDK, no JUnit): compiled and run on the JDK alone.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$here/../android/app/src/main/java/io/github/tnowad/zalor
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
javac="${JAVA_HOME:+$JAVA_HOME/bin/}javac"
java="${JAVA_HOME:+$JAVA_HOME/bin/}java"
"$javac" -d "$out" "$src/A11yTree.java" "$src/MediaClock.java" "$src/VoiceRules.java" \
    "$src/ChatTags.java" "$src/TaskRules.java" "$here/TaskRulesTest.java" "$src/CallRoute.java" "$src/HomeRules.java" "$src/HeadRules.java" "$here/HeadRulesTest.java" "$src/DocumentIndex.java" "$here/DocumentIndexTest.java" "$here/HomeRulesTest.java" "$here/ChatTagsTest.java" \
    "$here/A11yTreeTest.java" "$here/VoiceTest.java" "$here/CallRouteTest.java"
"$java" -ea -cp "$out" io.github.tnowad.zalor.A11yTreeTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.VoiceTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.ChatTagsTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.CallRouteTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.HomeRulesTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.DocumentIndexTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.HeadRulesTest
"$java" -ea -cp "$out" io.github.tnowad.zalor.TaskRulesTest
