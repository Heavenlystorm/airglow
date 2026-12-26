#!/bin/bash
# CI-only integration check. Use a disposable build worker after fetching the locked dependencies.
set -euo pipefail
if [[ $EUID == 0 || ! ${CI:-} =~ ^(true|1)$ ]]; then
    echo "Run the ambient tests as an unprivileged user on a disposable CI worker." >&2
    exit 1
fi
cd "$(dirname "$0")/../.."
umask 077
export LC_ALL=C
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET XAUTHORITY XENVIRONMENT DBUS_SESSION_BUS_ADDRESS
unset PULSE_SOURCE PULSE_SINK PULSE_SERVER PULSE_COOKIE PULSE_CLIENTCONFIG PULSE_RUNTIME_PATH
for command in cargo python3 xvfb-run Xvfb xauth xsetroot pulseaudio pactl paplay timeout; do
    command -v "$command" >/dev/null || { echo "Missing CI tool $command" >&2; exit 1; }
done

# Finish compilation before starting a finite tone. Run only the two named integration tests.
tests=$(cargo test --locked --offline -p airglow-core --lib --no-run \
    --message-format=json-render-diagnostics | python3 -c '
import json, sys
binaries = [m["executable"] for m in map(json.loads, sys.stdin)
            if m.get("reason") == "compiler-artifact" and m.get("executable")
            and m["target"]["name"] == "airglow_core" and m["profile"]["test"]]
if len(binaries) != 1:
    sys.exit("Could not identify the airglow-core test executable")
print(binaries[0])
')
screen_test=inputs::linux_ambient::x11::isolated_solid_display
audio_test=inputs::linux_ambient::pulse::isolated_playback_monitor
available=$("$tests" --ignored --list)
for name in "$screen_test" "$audio_test"; do
    grep -Fx "$name: test" <<< "$available" >/dev/null || { echo "Missing test $name" >&2; exit 1; }
done

runtime=$(mktemp -d /tmp/airglow-ambient.XXXXXXXX)
pulse_pid=
play_pid=
cleanup() {
    local status=$?
    trap - EXIT INT TERM HUP
    for pid in "$play_pid" "$pulse_pid"; do
        if [[ -n $pid ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    if [[ $status != 0 && -f $runtime/pulse.log ]]; then
        cat "$runtime/pulse.log" >&2
    fi
    if [[ $runtime == /tmp/airglow-ambient.???????? ]]; then
        rm -rf -- "$runtime"
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# No inherited display, desktop bus, session cookies, or audio configuration.
export HOME="$runtime/home" TMPDIR="$runtime" XDG_RUNTIME_DIR="$runtime"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_SESSION_TYPE=x11
mkdir -p "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
export PULSE_SERVER="unix:$runtime/native" PULSE_CLIENTCONFIG="$runtime/client.conf"
printf 'autospawn = no\n' > "$PULSE_CLIENTCONFIG"
export AIRGLOW_TEST_X11_RGB=336699
xvfb-run -a -s '-screen 0 1280x720x24 -noreset -nolisten tcp' sh -ec '
    xsetroot -solid "#336699"
    exec timeout -k 2s 10s "$1" --ignored --exact "$2" --nocapture
' sh "$tests" "$screen_test"

python3 - "$runtime/tone.wav" <<'PY'
import math, struct, sys, wave

rate = 48_000
second = b"".join(struct.pack("<h", round(8192 * math.sin(math.tau * 440 * t / rate)))
                  for t in range(rate))
with wave.open(sys.argv[1], "wb") as stream:
    stream.setparams((1, 2, rate, 0, "NONE", "not compressed"))
    for _ in range(15):
        stream.writeframes(second)
PY

# -n suppresses default startup scripts and hardware discovery. Only a private Unix socket
# and one virtual sink (including its playback monitor) may exist on this server.
pulseaudio --daemonize=no --exit-idle-time=-1 --use-pid-file=no --disable-shm=yes \
    --disallow-exit=no -n \
    -L "module-native-protocol-unix socket=$XDG_RUNTIME_DIR/native" \
    -L "module-null-sink sink_name=airglow-null rate=48000" >"$runtime/pulse.log" 2>&1 &
pulse_pid=$!
export AIRGLOW_TEST_PULSE_MONITOR=airglow-null.monitor
ready=false
for _ in {1..100}; do
    kill -0 "$pulse_pid" 2>/dev/null || break
    if [[ -S $runtime/native ]] &&
        sinks=$(pactl --server="$PULSE_SERVER" list short sinks 2>/dev/null | cut -f2) &&
        sources=$(pactl --server="$PULSE_SERVER" list short sources 2>/dev/null | cut -f2) &&
        [[ $sinks == airglow-null && $sources == "$AIRGLOW_TEST_PULSE_MONITOR" ]]; then
        ready=true
        break
    fi
    sleep 0.05
done
if [[ $ready != true ]]; then
    echo "Could not verify the isolated virtual playback server." >&2
    exit 1
fi
paplay --server="$PULSE_SERVER" --device=airglow-null "$runtime/tone.wav" &
play_pid=$!
timeout -k 2s 10s "$tests" --ignored --exact "$audio_test" --nocapture
