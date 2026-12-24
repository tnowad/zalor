#!/usr/bin/env bash
# apt-get install on a GitHub runner, with a time limit per attempt and three attempts: a slow
# mirror once held a job for 29 minutes.
#
# usage: apt-install.sh [--build-deps] [PACKAGE...]
#   --build-deps  also install what a Linux build of the workspace needs
set -euo pipefail

packages=()
if [[ ${1:-} == --build-deps ]]; then
    shift
    # libdbus-1-dev: keyring's sync-secret-service backend (libdbus-sys) in zalo-client.
    # libasound2-dev: cpal (ALSA) for call audio in apps/zalor (zalo-call-media, feature cpal).
    # PipeWire/GBM/DRM/EGL/XCB/Wayland headers and libclang: screen capture (xcap) and the
    # camera bindings; g++ builds OpenH264.
    # winit/smithay load Wayland, X11 and xkbcommon with dlopen, wgpu loads Vulkan/GL at
    # runtime, and ksni and notify-rust talk D-Bus through zbus (pure Rust).
    packages=(pkg-config libdbus-1-dev libasound2-dev libpipewire-0.3-dev libgbm-dev libdrm-dev
        libegl1-mesa-dev libxcb1-dev libwayland-dev libclang-dev g++)
fi
packages+=("$@")

apt=(env DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3
    -o Acquire::http::Timeout=30 -o DPkg::Lock::Timeout=60)
for attempt in 1 2 3; do
    if sudo timeout --kill-after=30 180 "${apt[@]}" update &&
        sudo timeout --kill-after=30 420 "${apt[@]}" install -y --no-install-recommends "${packages[@]}"; then
        exit 0
    fi
    echo "::warning::apt-get attempt $attempt failed"
    # An attempt that timed out may have left dpkg half way.
    sudo dpkg --configure -a || true
    sleep $((attempt * 15))
done
echo "::error::apt-get failed three times"
exit 1
