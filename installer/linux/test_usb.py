#!/usr/bin/env python3
"""Check the installed rule file without triggering udev or opening any device."""

import re
import subprocess
import tempfile
from pathlib import Path


def check(ok, message):
    if not ok:
        raise ValueError(message)


def verify(tree):
    ids = (tree / "opt/airglow/usb-ids").read_text().splitlines()
    rules = tree / "usr/lib/udev/rules.d/70-airglow-usb.rules"
    lines = rules.read_text().splitlines()
    check(len(ids) >= 1000 and ids == sorted(set(ids)), "Missing or duplicate product IDs")
    check(len(lines) == 4 + 2 * len(ids), "Expected two access rules per product")
    check(lines[0].startswith("#") and lines[1:3] == [
        'ACTION!="add|change", GOTO="airglow_end"',
        'SUBSYSTEM!="hidraw|usb", GOTO="airglow_end"',
    ] and lines[-1] == 'LABEL="airglow_end"', "Missing USB or event filter")
    for i, pair in enumerate(ids):
        check(re.fullmatch(r"[a-f0-9]{4}:[a-f0-9]{4}", pair), f"Unexpected USB ID {pair!r}")
        vid, pid = pair.split(":")
        check(not {vid, pid}.intersection({"0000", "ffff"}), f"Placeholder ID {pair}")
        check(lines[3 + i * 2] ==
              f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{vid}", ATTRS{{idProduct}}=="{pid}", TAG+="uaccess"',
              f"Invalid HID match for {pair}")
        check(lines[4 + i * 2] ==
              f'SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", ATTR{{idVendor}}=="{vid}", '
              f'ATTR{{idProduct}}=="{pid}", TAG+="uaccess"', f"Invalid USB match for {pair}")
    subprocess.run(["udevadm", "verify", rules], check=True)
    print(f"Verified {len(ids)} USB pairs across {len({x[:4] for x in ids})} vendor IDs")


if __name__ == "__main__":
    # Run on the CI runner where a recent udev parser is available. The Ubuntu
    # 22.04 build container deliberately lacks the host device manager.
    root = Path(__file__).resolve().parents[2]
    package, = (root / "dist/linux").glob("*.deb")
    with tempfile.TemporaryDirectory() as work:
        subprocess.run(["dpkg-deb", "--extract", package, work], check=True)
        verify(Path(work))
