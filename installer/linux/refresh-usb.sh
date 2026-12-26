#!/bin/sh
# Apply active-session access to supported USB devices already plugged in.
# Do not reload drivers or rescan unrelated devices and buses.
set -eu
[ -d /run/udev ] && command -v udevadm >/dev/null 2>&1 || exit 0
udevadm control --reload-rules >/dev/null 2>&1 || exit 0
ids=/opt/airglow/usb-ids
[ -f "$ids" ] || exit 0
for dev in /sys/bus/usb/devices/*; do
    [ -r "$dev/idVendor" ] && [ -r "$dev/idProduct" ] || continue
    pair=$(cat "$dev/idVendor" "$dev/idProduct" | tr '\n' ':' | cut -d: -f1-2)
    grep -Fqx "$pair" "$ids" || continue
    for node in "$dev" "$dev"/*:*/*/hidraw/hidraw*; do
        [ -e "$node/uevent" ] || continue
        timeout 3s udevadm trigger --action=change --settle "$node" >/dev/null 2>&1 || true
    done
done
exit 0
