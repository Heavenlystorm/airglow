#!/bin/bash
# Run in the disposable builder, never on a user's desktop.
set -euo pipefail
[[ $EUID -ne 0 && ${CI:-} = true ]]
cd "$(dirname "$0")/../.."
[[ ! -d /dev/bus/usb ]] || { echo "Run the suite in an isolated builder" >&2; exit 1; }
shellcheck -S warning installer/linux/*.sh
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
bash installer/linux/test-ambient.sh
python3 installer/linux/build.py
# The builder already fetched the pinned bridge. Compare the checked-in
# descriptors and exercise a single synthetic SDK peer in this container.
export AIRGLOW_OPENRGB_SOURCE="${AIRGLOW_VENDOR_DIR:-$PWD/target/linux-vendor}/openrgb-src"
python3 -B crates/airglow-core/src/openrgb/fixtures/generate.py "$AIRGLOW_OPENRGB_SOURCE" --check
AIRGLOW_NO_HARDWARE=1 cargo test --locked --offline -p airglow-core --lib \
    openrgb::zone_protocol::pinned_cpp_server_roundtrip -- --exact --ignored --test-threads=1
bash installer/linux/test-layouts.sh
python3 installer/linux/source-bundle.py
(cd dist/linux && sha256sum --check SHA256SUMS)
