#!/bin/bash
# Mount only a disposable display and the built files in each clean OS.
# No host display, hardware devices, system bus, downloaded runtime or network.
set -euo pipefail
trap 'echo "Offline install check failed on line $LINENO: $BASH_COMMAND" >&2' ERR
[[ ${CI:-} = true ]]
cd "$(dirname "$0")/../.."
builder=${1:-airglow-builder}
for file in dist/linux/*.{deb,rpm} installer/linux/test-installed.sh; do test -f "$file"; done
(cd dist/linux && sha256sum --check SHA256SUMS)
# Exercise the exact packaged binary against three synthetic controllers
# before checking installation on base images without these test tools.
docker run --rm --network none --tmpfs /sys:ro --env CI=true \
    --volume "$PWD/dist/linux:/packages:ro" "$builder" bash -ec '
        dpkg-deb --extract /packages/*.deb "$HOME/test-sdk"
        timeout --kill-after=5s 84s xvfb-run -a -s "-screen 0 1440x900x24 -noreset -nolisten tcp" \
            python3 -I -u installer/linux/test_sdk.py "$HOME/test-sdk/opt/airglow/airglow-ui"
        bash installer/linux/test-tray.sh "$HOME/test-sdk/opt/airglow/airglow-ui"'
id="airglow-$RANDOM-$$"
server="$id-display"
client="$id-desktop"
run="$id-run"
x11="$id-x11"
cleanup() {
    docker rm --force "$client" "$server" >/dev/null 2>&1 || true
    docker volume rm "$run" "$x11" >/dev/null 2>&1 || true
}
trap cleanup EXIT
docker volume create "$run" >/dev/null
docker volume create "$x11" >/dev/null
shared=(--network none --hostname airglow-ci --volume "$run:/run/private" --volume "$x11:/tmp/.X11-unix")
docker run --rm "${shared[@]}" --user 0:0 "$builder" bash -ec '
    chmod 1777 /tmp/.X11-unix
    chown 65534:65534 /run/private
    chmod 700 /run/private'
user=(--user 65534:65534 --env HOME=/tmp/user --env XDG_RUNTIME_DIR=/run/private)
docker run --detach --name "$server" "${shared[@]}" "${user[@]}" --workdir /tmp \
    "$builder" bash -ec '
        mkdir -p "$HOME"
        export XAUTHORITY=/run/private/auth
        touch "$XAUTHORITY"
        xauth add :91 . "$(mcookie)"
        Xvfb :91 -screen 0 1440x900x24 -noreset -nolisten tcp -auth "$XAUTHORITY" &
        exec weston --backend=headless-backend.so --use-pixman --idle-time=0 \
            --width=1440 --height=900 --socket=wayland-offline'
if ! docker exec "$server" bash -ec '
    for n in {1..100}; do
        if [[ -S /tmp/.X11-unix/X91 && -S /run/private/wayland-offline ]]; then exit 0; fi
        sleep 0.1
    done
    exit 1'; then
    docker logs "$server"
    exit 1
fi

check_package() {
    local image=$1 format=$2
    docker run --detach --name "$client" "${shared[@]}" \
        --volume "$PWD/dist/linux:/packages:ro" \
        --volume "$PWD/installer/linux/test-installed.sh:/test-installed.sh:ro" \
        --tmpfs /sys:ro "$image" sleep infinity
    local common=(docker exec "${user[@]}" --env CI=true --env LC_ALL=C.UTF-8)
    local pass
    # Both desktops must start from a single installation before any repair
    # can recreate missing files or rerun the package's post-install script.
    for pass in first repair; do
        echo "Checking $image ($format, $pass)"
        docker exec "$client" bash -eux -c '
            mkdir -p /tmp/user
            chown 65534:65534 /tmp/user
            if [[ $1 = deb ]]; then
                if [[ $2 = first ]]; then
                    DEBIAN_FRONTEND=noninteractive apt-get -o Dpkg::Use-Pty=0 -y install /packages/*.deb
                else
                    dpkg -i /packages/*.deb
                fi
                dpkg --audit
                dpkg-query -s airglow | grep -Fxq "Status: install ok installed"
            else
                if [[ $2 = first ]]; then
                    dnf5 -y --cacheonly --disable-repo="*" install /packages/*.rpm
                else
                    rpm -Uvh --replacepkgs /packages/*.rpm
                fi
                rpm -V airglow
            fi
            test "$(cat /opt/airglow/package-format)" = "$1"
            (cd /opt/airglow && sha256sum --quiet --check SHA256SUMS)
        ' _ "$format" "$pass"
        timeout 110s "${common[@]}" --env DISPLAY=:91 --env XAUTHORITY=/run/private/auth \
            --env XDG_SESSION_TYPE=x11 "$client" bash /test-installed.sh "$pass"
        timeout 110s "${common[@]}" --env WAYLAND_DISPLAY=wayland-offline \
            --env XDG_SESSION_TYPE=wayland "$client" bash /test-installed.sh "$pass"
    done
    docker exec "$client" bash -eux -c '
        if [[ $1 = deb ]]; then dpkg -r airglow; else rpm -e airglow; fi
        test ! -e /opt/airglow/airglow-ui
        test ! -e /usr/bin/airglow
        test ! -e /usr/lib/udev/rules.d/70-airglow-usb.rules
        test ! -e /usr/share/applications/io.github.Heavenlystorm.Airglow.desktop
        test ! -e /run/airglow-uninstall.ids
        test ! -e /usr/share/doc/airglow
        test ! -e /usr/share/licenses/airglow
        for session in x11 wayland; do
            sha256sum --quiet --check "/tmp/user/airglow-smoke-$session/profile.sha256"
        done' _ "$format"
    docker rm --force "$client" >/dev/null
}
check_package ubuntu:22.04 deb
check_package debian:12-slim deb
check_package fedora:44 rpm
