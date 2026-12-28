#!/bin/bash
# Build the private Linux SDK bridge from immutable, verified revisions.
set -euo pipefail
cd "$(dirname "$0")/../.."
scripts="$PWD/installer/linux"
work=$(realpath -m "${AIRGLOW_VENDOR_DIR:-target/linux-vendor}")
jobs=${CARGO_BUILD_JOBS:-4}
openrgb=8e16de27858cf2be6af54a33ce003df74cb9fd3e
hidapi=238df449ecc0a56a70a3c8f4ebf46bb46857af27

checkout() {
    local project=$1 tag=$2 rev=$3 dir="$work/$4" attempt
    if [[ ! -d "$dir/.git" ]]; then
        # A temporary upstream error can otherwise discard an entire build.
        # Never clear or reuse a partial checkout to retry a failed clone.
        for attempt in 1 2 3; do
            if git -c advice.detachedHead=false clone --depth=1 --branch "$tag" \
                "https://codeberg.org/OpenRGB/$project.git" "$dir"; then
                break
            fi
            if [[ -e "$dir" || -L "$dir" || $attempt = 3 ]]; then return 1; fi
            echo "Retrying $project download after attempt $attempt" >&2
            sleep "$((attempt * 5))"
        done
    fi
    if [[ $(git -C "$dir" rev-parse HEAD) != "$rev" ]] ||
        ! git -C "$dir" diff --quiet HEAD -- ||
        [[ -n $(git -C "$dir" ls-files --others --exclude-standard) ]]; then
        echo "Unexpected source revision or modified checkout for $project" >&2
        exit 1
    fi
}

mkdir -p "$work/rgb-out"
checkout hidapi-hotplug hidapi-hotplug-0.15.0 "$hidapi" hidapi-src
checkout OpenRGB release_1.1 "$openrgb" openrgb-src
cd "$work"
cmake -S hidapi-src -B hidapi-build -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$work/bridge" -DHIDAPI_BUILD_HIDTEST=OFF
cmake --build hidapi-build --parallel "$jobs"
cmake --install hidapi-build
export PKG_CONFIG_PATH="$work/bridge/lib/pkgconfig:$work/bridge/lib/x86_64-linux-gnu/pkgconfig"
pkg-config --exists hidapi-hotplug-hidraw
python3 "$scripts/prepare-bridge.py" "$work" "$openrgb"
cd rgb-out
qmake6 ../openrgb-build-src/OpenRGB.pro CONFIG+=release PREFIX=/usr
make -j"$jobs"
LD_LIBRARY_PATH="$work/bridge/lib" ./openrgb --version
