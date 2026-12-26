#!/bin/bash
# Developer/CI environment only. The finished desktop package never runs apt.
set -euo pipefail
if [[ $EUID != 0 ]]; then
    echo "Build dependencies require a disposable Ubuntu build image with root access." >&2
    exit 1
fi
export DEBIAN_FRONTEND=noninteractive
apt-get -o Acquire::Retries=3 update
# Refresh the disposable base image against the same source indexes used by
# source-bundle.py. Superseded library revisions may have left jammy-updates.
apt-get -o Acquire::Retries=3 -y --no-install-recommends upgrade
apt-get install -y --no-install-recommends \
    build-essential cmake pkg-config ca-certificates git curl file binutils \
    libudev-dev libusb-1.0-0-dev libmbedtls-dev libi2c-dev libgl-dev \
    qt6-base-dev qt6-base-dev-tools qt6-tools-dev-tools libqt6svg6-dev \
    libqt6core5compat6-dev qmake6 qt6-l10n-tools libopengl0 \
    python3 python3-pil rpm xz-utils desktop-file-utils patchelf xdg-utils xkb-data \
    libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libwayland-cursor0 \
    libwayland-egl1 libx11-dev libxcursor1 libxi6 libxrandr2 libxinerama1 \
    libx11-xcb1 libxcb-render0 libxcb-xfixes0 libxext6 libxfixes3 \
    libgl1 libglx0 libegl1 libdbus-1-3 libfontconfig1 libpulse0 \
    xvfb xauth x11-xserver-utils xfonts-base fonts-dejavu-core dbus-x11 appstream \
    pulseaudio pulseaudio-utils libx11-data xdotool python3-xlib weston shellcheck \
    python3-dbus python3-gi gir1.2-glib-2.0
