#!/bin/bash
# This test deliberately exercises normal startup. Run ONLY as a non-root
# user in a throwaway, offline container with a private Xvfb or Weston display.
set -euo pipefail
trap 'echo "Installed package check failed on line $LINENO: $BASH_COMMAND" >&2' ERR
[[ ${CI:-} = true && $EUID -ne 0 && -n ${HOME:-} ]]
[[ -n ${DISPLAY:-} || -n ${WAYLAND_DISPLAY:-} ]]
pass=${1:-first}
case $pass in
    first) launch_args=() ;;
    repair) launch_args=(--setup-guide) ;;
    *) echo "Expected first or repair" >&2; exit 2 ;;
esac
if compgen -G "/dev/hidraw*" >/dev/null || [[ -d /dev/bus/usb ]] ||
    grep ':' /proc/net/dev | grep -vE '^[[:space:]]*lo:' >/dev/null; then
    echo "Expected no HID, USB or external network access" >&2
    exit 1
fi
cd /opt/airglow
sha256sum --quiet -c SHA256SUMS
format=$(cat package-format)
[[ $format = deb || $format = rpm ]]
test -x /usr/bin/airglow
test "$(airglow --version)" = "Airglow $(cat version)"
notices=/usr/share/licenses/airglow
test -s "$notices/LICENSE"
test -s "$notices/sources.txt"
test -s "$notices/licenses/OFL-1.1.txt"
test -s "$notices/THIRD_PARTY_NOTICES.md"
if [[ $format = deb ]]; then test -s /usr/share/doc/airglow/copyright; fi
# Minimal desktops may exclude optional docs. When installed, verify that
# a normal user can read each guide after both first install and repair.
test -s "$notices/build/public-guides.txt"
if [[ -f /usr/share/doc/airglow/LINUX.md ]]; then
    while IFS= read -r guide; do
        [[ $guide =~ ^[A-Z][A-Z_0-9]*\.md$ ]]
        test -r "/usr/share/doc/airglow/$guide"
        test -s "/usr/share/doc/airglow/$guide"
    done < "$notices/build/public-guides.txt"
fi
test -x /opt/airglow/openrgb/openrgb
test -f /usr/lib/udev/rules.d/70-airglow-usb.rules
test -f /usr/share/applications/io.github.Heavenlystorm.Airglow.desktop
grep -Fxq 'Exec=/usr/bin/airglow' /usr/share/applications/io.github.Heavenlystorm.Airglow.desktop
test -f /usr/share/applications/io.github.Heavenlystorm.Airglow.Preview.desktop
[[ $(wc -l < usb-ids) -ge 1000 ]]
if grep -E 'MODE=|GROUP=|i2c|KERNEL|RUN=|PROGRAM=|/dev/port' /usr/lib/udev/rules.d/70-airglow-usb.rules; then
    echo "Unexpected broad permission or command in USB rules" >&2
    exit 1
fi
for p in 2011 2019 201f 2022; do grep -qx "1e71:$p" usb-ids; done
native=$(airglow --print-native-usb-ids)
test -n "$native"
while read -r pair; do grep -Fxq "$pair" usb-ids; done <<< "$native"
# Minimal Fedora has sha256sum but no diffutils. Read both sides from
# stdin to compare every byte (including trailing newlines) across distros.
hidraw_hash=$(airglow --print-hidraw-ids | LC_ALL=C sort | sha256sum)
test "$hidraw_hash" = "$(sha256sum < hidraw-only-ids)"
review_hash=$(airglow --print-usb-review | sha256sum)
test "$review_hash" = "$(sha256sum < usb-review.json)"
for file in optional-usb/70-airglow-*.rules; do
    test -f "$file"
    pair=${file#optional-usb/70-airglow-}
    pair=${pair%.rules}
    ! grep -Fxq "${pair/-/:}" usb-ids || exit 1
    airglow --usb-setup "${pair/-/:}" | grep -F "/opt/airglow/$file" >/dev/null
done
if airglow --usb-setup '0000:ffff'; then exit 1; fi
while read -r pair; do grep -Fxq "$pair" usb-ids; done < hidraw-only-ids

cd "$HOME"
export XDG_SESSION_TYPE=${XDG_SESSION_TYPE:-x11}
[[ $XDG_SESSION_TYPE == x11 || $XDG_SESSION_TYPE == wayland ]]
# The container and its non-root home are disposable. Use a separate profile
# for each display, then reopen that same profile after a same-version repair.
scratch="$HOME/airglow-smoke-$XDG_SESSION_TYPE"
if [[ $pass == first ]]; then
    mkdir -m 700 "$scratch"
else
    [[ -d $scratch && ! -L $scratch ]]
    sha256sum --quiet --check "$scratch/profile.sha256"
fi
export HOME="$scratch"
export XDG_CONFIG_HOME="$HOME/config" XDG_CACHE_HOME="$HOME/cache" XDG_DATA_HOME="$HOME/data"
unset AIRGLOW_NO_HARDWARE AIRGLOW_PREVIEW AIRGLOW_INSTANCE_TAG
app=""
other=""
cleanup() {
    if [[ -n $app ]]; then kill -TERM "$app" 2>/dev/null || true; fi
    if [[ -n $other ]]; then kill -TERM "$other" 2>/dev/null || true; fi
}
trap cleanup EXIT
trap 'echo "Smoke test failed at line $LINENO, files in $scratch" >&2; tail -n 16 "$scratch"/*.log >&2 || true' ERR
cfg="$XDG_CONFIG_HOME/airglow"
external="$XDG_CONFIG_HOME/OpenRGB/OpenRGB.json"
if [[ $pass == first ]]; then
    mkdir -p "$XDG_CONFIG_HOME/OpenRGB"
    printf '%s\n' '{"unmanaged":"keep me"}' > "$external"
    test ! -e "$cfg/config.json"
    test ! -e "$cfg/ipc.token"
    test ! -e "$cfg/OpenRGB"
else
    # A previous warning must not satisfy this run's later fallback check.
    if [[ -f $cfg/airglow-crash.log ]]; then
        mv "$cfg/airglow-crash.log" "$scratch/first-run.log"
    fi
fi
fingerprint=$(sha256sum "$external")
listening() { grep -Eq '0100007F:1A56 .* 0A ' /proc/net/tcp; }
stopped() { ! listening; }
# No devices means a successful enumeration can close before our next poll.
# Include TIME_WAIT on the client and exclude tuples from previous launches.
clients() {
    local client server state
    while read -r _ client server state _; do
        if [[ $server = 0100007F:1A56 && ( $state = 01 || $state = 06 ) ]]; then
            echo "$client"
        fi
    done < /proc/net/tcp
}
connected() {
    local client
    while read -r client; do
        if [[ -n $client ]] && ! grep -Fxq "$client" <<< "$prior"; then return 0; fi
    done <<< "$(clients)"
    return 1
}
wait_for() {
    for _ in {1..200}; do if "$@"; then return 0; fi; sleep 0.1; done
    echo "Timed out waiting for $*" >&2
    return 1
}
finish_app() {
    kill -TERM "$app"
    wait "$app"
    app=""
    # There is no tray host in this disposable desktop, so background
    # activation must fall back to a visible window. Reject all other logs.
    if [[ -s "$cfg/airglow-crash.log" ]] &&
        grep -vE '^\[unix=[0-9]+\] \[WARN\] System tray icon was not visible in shell during --background startup; opening window instead$' "$cfg/airglow-crash.log"; then
        echo "Unexpected application log on exit" >&2
        return 1
    fi
    test "$fingerprint" = "$(sha256sum "$external")"
}

# Launch exactly as the desktop entry does on a clean install. Exercise the
# explicit setup guide with the preserved profile on repair.
test -z "$(grep -E '0100007F:1A56 .* 0A ' /proc/net/tcp || true)"
prior=$(clients)
/usr/bin/airglow "${launch_args[@]}" > "$HOME/normal.log" 2>&1 &
app=$!
wait_for listening
wait_for connected
test -s "$cfg/OpenRGB/OpenRGB.json"
grep -q '"NZXT RGB & Fan Controller": false' "$cfg/OpenRGB/OpenRGB.json"
grep -q '"NZXT RGB & Fan Controller (six-channel)": true' "$cfg/OpenRGB/OpenRGB.json"
test -z "$(grep -E '00000000:1A56 .* 0A ' /proc/net/tcp || true)"
timeout 5s airglow > "$HOME/second.log" 2>&1
kill -0 "$app"
finish_app
test -s "$cfg/config.json"
wait_for stopped
test -z "$(find "$cfg" -type f -perm /077 -print -quit)"

# The preview launches in its own empty home without a bridge, API listener
# or normal profile. Keep the normal profile for the external-owner check.
preview=$(mktemp -d "$scratch/preview.XXXXXXXX")
HOME="$preview" XDG_CONFIG_HOME="$preview/config" XDG_CACHE_HOME="$preview/cache" \
    XDG_DATA_HOME="$preview/data" AIRGLOW_DEV_SNAPSHOT="$preview/preview.bmp" \
    AIRGLOW_DEV_SNAPSHOT_DELAY_MS=1800 timeout 25s airglow --preview --arrange > "$scratch/preview.log" 2>&1
test "$(stat -c %s "$preview/preview.bmp")" -gt 100000
test ! -e "$preview/config/airglow/config.json"
test ! -e "$preview/config/airglow/ipc.token"
test ! -e "$preview/config/airglow/OpenRGB"
if listening; then exit 1; fi
echo "Preview, private SDK, secondary launch and shutdown passed"

# A pre-existing server belongs to its owner. No rewriting its settings or
# terminating it after the dashboard closes.
mkdir -p "$HOME/independent/OpenRGB"
XDG_CONFIG_HOME="$HOME/independent" /opt/airglow/openrgb/openrgb --server \
    --server-host 127.0.0.1 --server-port 6742 --nodetect --noautoconnect \
    --config "$HOME/independent/OpenRGB" > "$HOME/other.log" 2>&1 &
other=$!
wait_for listening
before=$(sha256sum "$cfg/OpenRGB/OpenRGB.json")
prior=$(clients)
airglow --background > "$HOME/background.log" 2>&1 &
app=$!
wait_for connected
wait_for grep -qs 'opening window instead' "$cfg/airglow-crash.log"
finish_app
kill -0 "$other"
listening
test "$before" = "$(sha256sum "$cfg/OpenRGB/OpenRGB.json")"
kill -TERM "$other"
wait "$other" || true
other=""
# Pick a harmless, non-default preference in the app's own JSON. Verify
# byte-for-byte preservation before relaunch and semantic preservation after it.
preference='"minimize_to_tray_on_close": false'
if [[ $pass == first ]]; then
    settings=$(<"$cfg/config.json")
    default='"minimize_to_tray_on_close": true'
    [[ $settings == *"$default"* ]]
    printf '%s\n' "${settings/"$default"/"$preference"}" > "$cfg/config.json"
fi
grep -Fq "$preference" "$cfg/config.json"
sha256sum "$cfg/config.json" "$cfg/OpenRGB/OpenRGB.json" "$external" > "$scratch/profile.sha256"
echo "External server ownership passed on $format / $XDG_SESSION_TYPE"
