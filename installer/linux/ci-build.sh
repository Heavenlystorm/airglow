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
bash installer/linux/test-layouts.sh
python3 installer/linux/source-bundle.py
(cd dist/linux && sha256sum --check SHA256SUMS)
