#!/bin/sh
# Apply active-session access to supported USB devices already plugged in.
# Do not reload drivers or rescan unrelated devices and buses.
set -eu
[ -d /run/udev ] && command -v udevadm >/dev/null 2>&1 || exit 0
udevadm control --reload-rules >/dev/null 2>&1 || exit 0
ids=/opt/airglow/usb-ids
[ -f "$ids" ] || exit 0

refresh_node() {
    [ -e "$1/uevent" ] || return 0
    timeout 3s udevadm trigger --action=change --settle "$1" >/dev/null 2>&1 || true
}

for dev in /sys/bus/usb/devices/*; do
    IFS= read -r vendor 2>/dev/null < "$dev/idVendor" || continue
    IFS= read -r product 2>/dev/null < "$dev/idProduct" || continue
    pair=$vendor:$product
    grep -Fqx -e "$pair" "$ids" || continue

    # build.py embeds the reviewed interface scopes in both package hooks.
    # An unrendered template must never trigger a device.
    scope=legacy
    case "$pair" in
        *) continue ;; # @HID_SCOPES@
    esac

    if [ "$scope" = legacy ]; then
        refresh_node "$dev"
    fi
    for interface in "$dev"/*:*; do
        if [ "$scope" != legacy ]; then
            IFS= read -r class 2>/dev/null < "$interface/bInterfaceClass" || continue
            IFS= read -r protocol 2>/dev/null < "$interface/bInterfaceProtocol" || continue
            [ "$class" = 03 ] && [ "$protocol" = 00 ] || continue
            if [ "$scope" != any ]; then
                IFS= read -r number 2>/dev/null < "$interface/bInterfaceNumber" || continue
                [ "$number" = "$scope" ] || continue
            fi
        fi
        for node in "$interface"/*/hidraw/hidraw*; do
            refresh_node "$node"
        done
    done
done
exit 0
