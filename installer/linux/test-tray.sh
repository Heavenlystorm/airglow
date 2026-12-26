#!/bin/bash
# CI=true bash installer/linux/test-tray.sh /path/to/packaged/airglow-ui
# Run in an offline Linux builder with /proc, dbus-run-session, Xvfb, xauth,
# python3-dbus, python3-gi, python3-pil and python3-xlib. No desktop or real panel required.
set -euo pipefail
if [[ ${CI:-} != true || $# != 1 || ! -f $1 || ! -x $1 ]]; then
    echo "Usage: CI=true bash $0 /path/to/airglow-ui" >&2
    exit 2
fi
umask 077
export PATH=/usr/bin:/bin
here=$(cd "$(dirname "$0")" && pwd)
app=$(realpath -- "$1")
scratch=$(mktemp -d /tmp/airglow-tray.XXXXXXXX)
trap 'if [[ $scratch == /tmp/airglow-tray.???????? ]]; then rm -rf -- "$scratch"; fi' EXIT
mkdir -p "$scratch"/{home,run,config,cache,data,state,tmp}
touch "$scratch/Xauthority"

# Start both servers ourselves. Do not inherit a desktop display, authentication
# cookie, D-Bus or audio server. --preview would disable tray behavior entirely.
env -i PATH="$PATH" CI=true LC_ALL=C.UTF-8 HOME="$scratch/home" TMPDIR="$scratch/tmp" \
    XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache" \
    XDG_DATA_HOME="$scratch/data" XDG_STATE_HOME="$scratch/state" XDG_RUNTIME_DIR="$scratch/run" \
    DBUS_SYSTEM_BUS_ADDRESS="unix:path=$scratch/run/no-system" PULSE_SERVER="unix:$scratch/run/no-audio" \
    AIRGLOW_NO_HARDWARE=1 AIRGLOW_INSTANCE_TAG="${scratch##*/}" XDG_SESSION_TYPE=x11 \
    ICED_BACKEND=tiny-skia WINIT_X11_SCALE_FACTOR=1 LIBGL_ALWAYS_SOFTWARE=1 \
    xvfb-run -a -f "$scratch/Xauthority" -s "-screen 0 1280x800x24 -dpi 96 -noreset -nolisten tcp" \
    timeout --kill-after=5s 110s dbus-run-session -- python3 -I -u "$here/test_tray.py" "$app"
