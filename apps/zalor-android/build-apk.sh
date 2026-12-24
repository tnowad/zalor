#!/usr/bin/env bash
# Build the debug-signed APK (docs/android-build.md, "Building the APK").
#
# Usage: apps/zalor-android/build-apk.sh [ABI...]     (default: arm64-v8a)
#
# DEMO=1 builds the app on the scripted fake backend instead of the live one.
#
# Needs: ANDROID_HOME (SDK with platforms;android-36, build-tools;36.0.0 and
# ndk;28.2.13676358), a JDK 17 or newer (JAVA_HOME), gradle 9.x (GRADLE or PATH), cargo-ndk and
# the Rust target of each ABI.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}
gradle=${GRADLE:-gradle}
abis=("${@:-arm64-v8a}")

jni=$here/android/app/src/main/jniLibs
rm -rf "$jni"
targets=()
for abi in "${abis[@]}"; do targets+=(-t "$abi"); done
features=()
[[ ${DEMO:-} == 1 ]] && features=(--features demo)
cd "$root"
# --platform is minSdk; libc++_shared.so is for OpenH264's C++.
cargo ndk "${targets[@]}" --platform 26 --link-libcxx-shared -o "$jni" \
    build --locked --release -p zalor-android "${features[@]}"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)
"$gradle" -p "$here/android" --no-daemon -PzalorVersion="$version" clean assembleDebug

apk=$here/android/app/build/outputs/apk/debug/app-debug.apk
echo "APK: $apk"
