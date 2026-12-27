"""Offline Linux trial of the pinned generic HID LampArray detector and RGB adapter."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from keychron.packages import bridge_from_deb
from ownership import release_pins
from source import STABLE, Entry, check, generate, load, scan, verify

LABEL = "HID LampArray Device"
DEB = "925d786e96a835792db693fff9fe44fe01b0bad6a42f9979d2a934523f6563a8"
ELF = "94a64695851ba56c1ccbf349ed6f60fede294629823ef1e7cfbf6ecb9b65e01b"


def package(path):
    """Static evidence only. These offsets are exclusive to the frozen 3.5.0 x86-64 build."""
    verify(path, DEB)
    data = bridge_from_deb(path)
    check(hashlib.sha256(data).hexdigest() == ELF, "Unreviewed Linux bridge")
    check(data.startswith(b"\x7fELF\x02\x01") and b"26RGBController_HIDLampArray\0" in data
          and LABEL.encode() in data, "Missing LampArray RGB adapter")
    # The adapter's literal is insufficient. Verify the distinct registration
    # name and HID arguments in a function listed in this ELF's .init_array.
    start, end = 0x25E350, 0x25E660
    check(struct.pack("<QQ", start, end) in data[0xCFC020:0xCFCEB8], "Missing initializer")
    init = data[start:end]
    constant = init.index(b"\x66\x0f\x6f\x05") + 4
    address = start + constant + 4 + struct.unpack_from("<i", init, constant)[0]
    suffix = init.index(b"\xc7\x40\x10", constant) + 3
    check(data[address:address + 16] + init[suffix:suffix + 4] == LABEL.encode(),
          "Missing registration name")
    # SysV ABI stack arguments in reverse order: bus ANY, enabled, usage, page.
    check(bytes.fromhex("6a ff 6a 01 6a 01 6a 59 e8") in init[suffix:],
          "Unexpected registration arguments")
    return {"package_sha256": DEB, "binary_sha256": ELF, "initializer": True}


def stage(files, out):
    check(not any(row.key == "1532:0574" for row in scan(files)), "Review new specific detector")
    for folder, paths in (
        ("Controllers/HIDLampArrayController/", [
            "HIDLampArrayController.h", "HIDLampArrayController.cpp", "HIDLampArrayControllerDetect.cpp",
            "RGBController_HIDLampArray.h", "RGBController_HIDLampArray.cpp", "hid_util.h"]),
        ("RGBController/", ["RGBControllerInterface.h", "RGBControllerKeyNames.h", "RGBControllerKeyNames.cpp"]),
    ):
        for name in paths:
            (out / name).write_text(files[folder + name], encoding="utf-8")
    # Keep upstream registration, matching and callback signatures. The real
    # detector .cpp provides the registration instead of a generated stub.
    macro = "REGISTER_HID_DETECTOR_PU_ONLY"
    generate(files, [Entry("", LABEL, "", 0, "", macro, "unused", {})], out)
    prefix, found, _ = (out / "registrations.inc").read_text().partition("namespace sample_0")
    check(found and "#define " + macro + "(" in prefix, "Registration scaffold changed")
    (out / "DetectionManager.h").write_text(prefix)
    for name in ("RGBController.h", "StringUtils.h", "hidapi.h"):
        (out / name).write_text("#pragma once\n")
    (out / "nlohmann").mkdir()
    (out / "nlohmann/json.hpp").write_text("namespace nlohmann { class json; }\n")


def run(args):
    check(sys.platform == "linux" and os.environ.get("AIRGLOW_NO_HARDWARE") == "1",
          "Linux only. Set AIRGLOW_NO_HARDWARE=1")
    compiler = shutil.which(args.compiler)
    check(compiler, f"Missing C++17 compiler: {args.compiler}")
    pins = release_pins()
    binary = package(args.linux_deb) if args.linux_deb else None
    files = load(args.data, STABLE)
    with tempfile.TemporaryDirectory(prefix="airglow-lamps-", dir=args.work_dir) as work:
        out = Path(work).resolve()
        stage(files, out)
        exe = out / "fixture"
        subprocess.run([compiler, "-std=c++17", "-I.", str(HERE / "runner.cpp"), "-o", str(exe)],
                       cwd=out, check=True, timeout=100, stdout=sys.stderr)
        output = subprocess.run([str(exe)], cwd=out, check=True, timeout=10,
                                stdout=subprocess.PIPE, encoding="ascii").stdout
    return {"source": pins["linux_source"], "physical_devices": 0, "usb_pair": "1532:0574",
            "detector": LABEL, "fixture": json.loads(output), "linux_release_3_5_0": binary}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="directory with the pinned source archive")
    parser.add_argument("--work-dir", type=Path, help="parent for temporary files")
    parser.add_argument("--compiler", default="c++")
    parser.add_argument("--linux-deb", type=Path, help="optional published 3.5.0 x86-64 package")
    print(json.dumps(run(parser.parse_args()), indent=2))
