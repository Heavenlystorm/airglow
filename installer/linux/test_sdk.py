"""Offline application test with a loopback-only SDK server and synthetic lights.

Run only via the private CI container with Xvfb. The actual packaged desktop
discovers controllers, writes colors, handles a slot reorder and saves its setup.
"""

import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def verify_isolation():
    check(os.environ.get("CI") == "true" and os.geteuid() != 0, "Use a disposable CI desktop")
    check(not Path("/dev/bus/usb").exists() and not list(Path("/dev").glob("hidraw*")),
          "Refusing to run with real USB access")
    check(not Path("/sys/class/hwmon").exists(), "Do not mount the host sensor tree")
    devices = [line.split(":")[0].strip() for line in Path("/proc/net/dev").read_text().splitlines() if ":" in line]
    check(devices == ["lo"], "Expected an isolated network namespace")
    display = os.environ.get("DISPLAY", "")
    check(re.fullmatch(r":\d+", display) and os.environ.get("XAUTHORITY"), "Use xvfb-run")
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text().strip())
    check(Path(f"/proc/{pid}/comm").read_text().strip() == "Xvfb", "Expected an isolated X server")


def u32(value):
    return struct.pack("<I", value)


def u16(value):
    return struct.pack("<H", value)


def label(text):
    raw = text.encode("utf-8") + b"\0"
    return u16(len(raw)) + raw


def descriptor(name, kind, serial, count):
    # SDK v5. One physical zone with a linear strip or a sparse two-row keyboard.
    info = b"".join(map(label, (name, "Fixture", "Offline", "1", serial, f"USB: {serial}")))
    matrix = b""
    if kind == 5:
        check(count == 7, "Unexpected keyboard fixture size")
        matrix = struct.pack("<10I", 2, 4, 0, 1, 2, 3, 6, 5, 0xFFFFFFFF, 4)
    zone = label("Keys" if matrix else "Edge") + struct.pack("<4I", 2 if matrix else 1, 0, count, count)
    zone += u16(len(matrix)) + matrix + u16(0) + u32(0)
    leds = b"".join(label("LED") + u32(i) for i in range(count))
    body = (u32(kind) + info + u16(0) + u32(0) + u16(1) + zone + u16(count) + leds
            + u16(count) + bytes(4 * count) + u16(0) + u32(1))
    return u32(len(body) + 4) + body


def packet(peer, index, kind, data=b""):
    peer.sendall(struct.pack("<4sIII", b"ORGB", index, kind, len(data)) + data)


def read(peer, size, deadline):
    buf = bytearray()
    while len(buf) < size:
        check(time.monotonic() < deadline, "SDK read timed out")
        peer.settimeout(max(0.1, deadline - time.monotonic()))
        chunk = peer.recv(size - len(buf))
        if not chunk:
            raise EOFError
        buf.extend(chunk)
    return bytes(buf)


def exercise(server, devices, expect_change, hotplug=False):
    deadline = time.monotonic() + 28
    frames = {}
    while time.monotonic() < deadline:
        server.settimeout(max(0.1, deadline - time.monotonic()))
        peer, _ = server.accept()
        with peer:
            enumerated = set()
            empty_reply = False
            interrupted = False
            count_rechecked = False
            try:
                while time.monotonic() < deadline:
                    magic, index, kind, size = struct.unpack("<4sIII", read(peer, 16, deadline))
                    check(magic == b"ORGB" and size < 1048576, "Invalid SDK frame")
                    data = read(peer, size, deadline)
                    check(not empty_reply, "Requested or changed a light after an empty inventory")
                    if interrupted and not count_rechecked:
                        check(kind == 0, "Stale inventory was used after a device change")
                    if kind == 40:
                        check(data == u32(5), "Expected protocol negotiation")
                        packet(peer, 0, kind, u32(6))
                    elif kind == 50:
                        check(data == b"Airglow\0", "Unexpected SDK client")
                    elif kind == 0:
                        if interrupted:
                            count_rechecked = True
                        count = 1 if hotplug and not count_rechecked else len(devices)
                        packet(peer, 0, kind, u32(count))
                        empty_reply = count == 0
                    elif kind == 1:
                        check(data == u32(5), "Unexpected metadata layout")
                        if hotplug and not interrupted:
                            check(index == 0, "Expected the first controller")
                            # A new controller appears while descriptor zero
                            # is in flight. Never use this old strip's routing.
                            packet(peer, 0, 100)
                            packet(peer, 0, kind, descriptor("Old strip", 8, "stale", 8))
                            interrupted = True
                            continue
                        packet(peer, index, kind, descriptor(*devices[index]))
                        enumerated.add(index)
                    elif kind == 1100:
                        check(index in enumerated, "Premature mode change")
                    elif kind in (1050, 1051):
                        check(len(enumerated) == len(devices), "Colors arrived before discovery finished")
                        name, _, serial, count = devices[index]
                        offset = 8 if kind == 1051 else 4
                        if kind == 1051:
                            check(data[4:8] == u32(0), "Unexpected physical zone")
                        check(data[:4] == u32(size) and data[offset:offset+2] == u16(count)
                              and size == offset + 2 + count * 4, f"Incorrect LED count on {serial}")
                        colors = data[offset+2:]
                        if any(colors):
                            frames[serial] = count
                        if len(frames) == len(devices):
                            if hotplug:
                                check(count_rechecked, "The new inventory was never checked")
                                print("Verified hotplug during the first descriptor", flush=True)
                            if expect_change:
                                packet(peer, 0, 100)
                            print("Verified LED frames", dict(sorted(frames.items())), flush=True)
                            return
                    else:
                        raise ValueError(f"Unexpected packet {kind}")
            except (EOFError, ConnectionResetError, BrokenPipeError):
                if empty_reply:
                    print("Verified an empty SDK inventory produces no writes", flush=True)
                    return
                # Dedicated diagnostic probes disconnect after enumeration.
                continue
    raise TimeoutError(f"Missing routed LED frames: {frames}")


def main():
    verify_isolation()
    devices = [("Desk keyboard", 5, "keys7", 7), ("Twin strip", 8, "alpha12", 12),
               ("Twin strip", 8, "beta24", 24)]
    with tempfile.TemporaryDirectory(prefix="airglow-sdk-") as home, socket.socket() as server:
        server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        server.bind(("127.0.0.1", 6742))
        server.listen(8)
        env = dict(HOME=home, XDG_CONFIG_HOME=home, XDG_RUNTIME_DIR=home, XDG_SESSION_TYPE="x11",
                   DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
                   PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", ICED_BACKEND="tiny-skia")
        app = subprocess.Popen([sys.argv[1], "--setup-guide"], env=env, cwd=home)
        try:
            exercise(server, [], False)
            exercise(server, devices, True, hotplug=True)
            exercise(server, devices[::-1], False)
        finally:
            app.terminate()
            try:
                app.wait(8)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()
                raise
        check(app.returncode == 0, f"Unexpected shutdown {app.returncode}")
        root = Path(home) / "airglow"
        check(not (root / "OpenRGB").exists(), "Created a second server profile")
        cfg = json.loads((root / "config.json").read_text())
        zones = [z for z in cfg["zones"] if z["id"].startswith("openrgb:")]
        check(len(zones) == 3 and len({z["id"] for z in zones}) == 3, "Missing or duplicate zones")
        check(all(any(serial in z["id"] for z in zones) for _, _, serial, _ in devices),
              "Missing stable ID")
        print("Desktop empty-to-active discovery, SDK slot reorder, unique zones, shutdown and persistence passed")


if __name__ == "__main__":
    main()
