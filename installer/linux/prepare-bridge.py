#!/usr/bin/env python3
"""Separate hybrid NZXT hubs from the fully native group in a private build tree.

The detector name is the only OpenRGB change. Original drivers and protocol
implementations are unchanged. See OpenRGB's included GPL license and sources.
"""

import hashlib
from pathlib import Path
import subprocess
import sys


def main():
    work = Path(sys.argv[1]).resolve()
    revision = sys.argv[2]
    base = work / "openrgb-src"
    tree = work / "openrgb-build-src"
    if not tree.exists():
        subprocess.run(["git", "clone", "--no-hardlinks", "--no-local", "--depth=1",
                        "--branch", "release_1.1", base.as_uri(), tree], check=True)

    def git(*args):
        return subprocess.check_output(["git", "-C", tree, *args], text=True).strip()

    if git("rev-parse", "HEAD") != revision or git("ls-files", "--others", "--exclude-standard"):
        raise ValueError("Unexpected bridge checkout")
    relative = "Controllers/NZXTHue2Controller/NZXTHue2ControllerDetect.cpp"
    if git("diff", "--name-only", "HEAD") not in ("", relative):
        raise ValueError("Unexpected changes in the private OpenRGB build tree")
    src = (base / relative).read_bytes()
    if hashlib.sha256(src).hexdigest() != "3ba538d8967f2656a1ecc44233e204b9882dd92151b8a70cb2c28c7d95f76adb":
        raise ValueError("Review the NZXT controller registrations in this OpenRGB version")
    text = src.decode()
    original = '"NZXT RGB & Fan Controller"'
    replacement = '"NZXT RGB & Fan Controller (six-channel)"'
    for number in (4, 5, 7):   # 0x2011, 0x2019 and 0x201f
        line, = [s for s in text.splitlines() if s.endswith(f"NZXT_RGB_FAN_CONTROLLER{number}_PID);")]
        if original not in line or "DetectNZXTFanController6Channel" not in line:
            raise ValueError("Unexpected hybrid controller definition")
        text = text.replace(line, line.replace(original, replacement))
    target = tree / relative
    if target.read_bytes() == src:
        target.write_bytes(text.encode())
    if target.read_bytes() != text.encode():
        raise ValueError("The bridge build tree contains an unrecognized patch")


if __name__ == "__main__":
    main()
