#!/usr/bin/env bash
# Build the APK (docs/android-build.md, "Building the APK").
#
# Usage: apps/zalor-android/build-apk.sh [ABI...]     (default: arm64-v8a)
#
# DEMO=1 builds the app on the scripted fake backend instead of the live one.
# RELEASE=1 builds the release variant, unsigned (the release workflow signs it with apksigner);
# the default is the debug variant, signed with the local debug key.
# VERSION_CODE overrides versionCode (default: the commit time of HEAD in minutes since 1970).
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
# What is published is optimised over the whole library: about a quarter smaller, for a build
# three times as long (docs/android-build.md).
if [[ ${RELEASE:-} == 1 ]]; then
    export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
fi
# --platform is minSdk; libc++_shared.so is for OpenH264's C++.
# The odd expansion of features: macOS's bash 3.2 calls an empty array unbound under set -u.
cargo ndk "${targets[@]}" --platform 26 --link-libcxx-shared -o "$jni" \
    build --locked --release -p zalor-android ${features[@]+"${features[@]}"}

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)
code=${VERSION_CODE:-$(($(git -C "$root" log -1 --format=%ct) / 60))}
if [[ ${RELEASE:-} == 1 ]]; then
    task=assembleRelease
    apk=$here/android/app/build/outputs/apk/release/app-release-unsigned.apk
else
    task=assembleDebug
    apk=$here/android/app/build/outputs/apk/debug/app-debug.apk
fi
"$gradle" -p "$here/android" --no-daemon \
    -PzalorVersion="$version" -PzalorVersionCode="$code" clean "$task"

echo "APK: $apk"
