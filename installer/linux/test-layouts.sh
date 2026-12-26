#!/bin/bash
# CI=true bash installer/linux/test-layouts.sh [path/to/airglow-ui] [output-directory]
# Requires xvfb-run, Xvfb, xauth, xdotool, /proc, GNU timeout and the system
# Python 3 with python3-xlib and python3-pil (XCB). No desktop session required.
# Run the already-built Linux binary. Each display gets a disposable user profile.
set -euo pipefail
if [[ ${CI:-} != true || $# -gt 2 ]]; then
    echo "Usage: CI=true bash $0 [airglow-ui] [output-directory]" >&2
    exit 2
fi
umask 077
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
app=${1:-"$root/target/release/airglow-ui"}
out=${2:-"$root/target/layout-smoke"}
[[ -f $app && -x $app ]] || { echo "Missing executable: $app" >&2; exit 2; }
app=$(realpath -- "$app")
export PATH=/usr/bin:/bin
for tool in xvfb-run Xvfb xauth xdotool python3 timeout; do
    command -v "$tool" >/dev/null || { echo "Missing CI tool $tool" >&2; exit 2; }
done
mkdir -p -- "$out"
out=$(realpath -- "$out")
scratch=$(mktemp -d /tmp/airglow-layouts.XXXXXXXX)
trap 'if [[ $scratch == /tmp/airglow-layouts.???????? ]]; then rm -rf -- "$scratch"; fi' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

run_display() {
    local geometry=$1 work="$scratch/$1"
    shift
    mkdir -p "$work"/{home,run,config,cache,data,state,tmp}
    touch "$work/Xauthority"
    # Keep concurrent CI runs separate, including the abstract activation
    # socket which is scoped to the user rather than the scratch profile.
    # Pass a private cookie file explicitly so the driver can check the server PID.
    env -i PATH="$PATH" CI=true LC_ALL=C.UTF-8 HOME="$work/home" TMPDIR="$work/tmp" \
        XDG_CONFIG_HOME="$work/config" XDG_CACHE_HOME="$work/cache" \
        XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/run" \
        DBUS_SESSION_BUS_ADDRESS="unix:path=$work/run/no-bus" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$work/run/no-system" \
        PULSE_SERVER="unix:$work/run/no-audio" AIRGLOW_INSTANCE_TAG="layouts-${scratch##*.}-$geometry" \
        AIRGLOW_NO_HARDWARE=1 AIRGLOW_PREVIEW=1 XDG_SESSION_TYPE=x11 \
        ICED_BACKEND=tiny-skia WINIT_X11_SCALE_FACTOR=1 LIBGL_ALWAYS_SOFTWARE=1 \
        xvfb-run -a -f "$work/Xauthority" -s "-screen 0 ${geometry}x24 -dpi 96 -noreset -nolisten tcp" \
        timeout --kill-after=5s 480s python3 -I -u "$here/test_layouts.py" "$app" "$out" "$geometry" "$@"
}

run_display 1536x960 dual_chamber desk_left desk_right laptop peripherals \
    mid_tower full_tower right_glass inverted micro_atx mini_itx vertical_itx \
    horizontal rackmount open_bench
run_display 768x1120 keyboard
run_display 1024x600 handheld
echo "Layout smoke tests passed. Screenshots saved in $out"
