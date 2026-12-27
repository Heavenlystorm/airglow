# Linux package build and verification

For end users, see [Install Airglow](../../docs/LINUX.md). These instructions are for maintainers on an x86-64 Linux builder.

## Build from a committed revision

The workflow creates a disposable Ubuntu 22.04 image, uses a pinned Rust toolchain, and builds the app and separate OpenRGB service as an ordinary account. Run from the repository root with Docker, Python 3, `dpkg-deb` and a recent `udevadm` with the `verify` command.

```sh
set -eo pipefail
git archive --format=tar HEAD | docker build -f installer/linux/Containerfile -t airglow-builder -
docker run --name airglow-build --env CI=true --tmpfs /sys:ro airglow-builder
mkdir -p dist/linux target/layout-smoke
docker cp airglow-build:/home/builder/app/dist/linux/. dist/linux
docker cp airglow-build:/home/builder/app/target/layout-smoke/. target/layout-smoke
docker rm airglow-build
python3 -I installer/linux/test_usb.py
CI=true bash installer/linux/ci-smoke.sh
```

Run the installation checks only on a disposable worker. Each base container has its own network namespace with no external interfaces, no real USB devices, no system bus and an isolated display. The source archive is separate from the desktop packages. Keep it alongside published binaries.

## What the scripts check

- `ci-build.sh` runs ShellCheck, Clippy, workspace tests, isolated audio and screen tests and layout interactions for all 17 presets. The layout screenshots are taken from the virtual X server.
- `build-bridge.sh` checks the OpenRGB and hidapi-hotplug tags against pinned commits. `prepare-bridge.py` changes only three detector names in a separate checkout. OpenRGB can still light six-channel devices whose fans Airglow drives directly.
- `build.py` stages the shared libraries with relative search paths. It checks dependency resolution, the application version, exact USB IDs, AppStream metadata and desktop entries. Both installers contain the same runtime and a format marker for update checks.
- `source-bundle.py` verifies matching Ubuntu source versions against signed source indexes and includes the unmodified upstream archives, downstream patch, application sources and build scripts. A stale archive or missing revision fails the build.
- The [public guide list](../public-guides.txt) controls which documentation enters Windows packages, Linux packages and the source archive. The Linux checks compare the Debian guide bytes and RPM filenames and sizes with the checkout before the desktop can discard optional documentation.
- `test_usb.py` checks the package's complete list of USB and HID access rules with the runner's udev parser. It never loads rules, triggers events or touches hardware.
- `ci-smoke.sh` sends the packaged app a simulated keyboard and two same-model controllers, then reverses the slot order. Fresh Ubuntu, Debian and Fedora containers install one local package with APT or DNF. Both X11 and Wayland exercise plain startup, a second launch, shutdown and an existing SDK service. Repair repeats both sessions using the setup guide. Both package formats retain the license tree when the system omits optional documentation. CI must retain user configuration on removal.
- `SHA256SUMS` in `dist/linux` covers both packages and the source bundle. Publish these four files together on the `linux-vVERSION` release. The separate `vVERSION` release carries Windows files and `SHA256SUMS.txt`. Only stable Windows releases can own the repository's Latest link.

## Before promoting a beta

Confirm the setup window on clean Windows and Linux desktops. Check a plugged-in direct USB controller and an SDK controller, including a reconnect, a second identical model if available, and a suspend/resume cycle. Compare observed colors, active channel counts, and independent RPM readings. Keep fan tests supervised and stay within the hardware maker's limits. A simulated inventory cannot establish device safety or thermal performance.
