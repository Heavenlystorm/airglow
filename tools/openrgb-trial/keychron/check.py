"""Verify the finite Keychron registry using the locked OpenRGB driver and simulated HID."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from keychron import packages
from ownership import release_pins
from source import STABLE, DEFINE, Entry, check, generate, load

KEYCHRON = "Controllers/QMKController/QMKKeychronController/"
QMK = "Controllers/QMKController/"
PREFIX = "QMKKeychronController"
DETECTOR = "Keychron RGB QMK/ZMK Keyboard"
REGISTRY = ROOT / "hardware/keychron.json"

# Test vector lengths from the reviewed Keychron source (docs/USB_KEYCHRON.md).
# OpenRGB asks the keyboard at runtime. These are never a hardware fallback.
VECTORS = {
    "0107": 81, "0111": 66, "0121": 87, "0130": 21, "0163": 109,
    "01D1": 102, "0280": 87, "0311": 82, "0321": 67, "0331": 87,
    "0340": 61, "0351": 98, "0361": 108,
}


def validate_registry(registry):
    header = dict(registry)
    devices = header.pop("devices")
    check(header == {
        "schema": "airglow.keychron.v1", "vendor_id": "3434", "usage_page": "FF60",
        "usage": "0061", "detector": DETECTOR, "openrgb_revision": STABLE,
    }, "Review Keychron registry metadata")
    ids = {row["product_id"] for row in devices}
    check(ids == set(VECTORS) and len(ids) == len(devices), "Unreviewed or duplicate Keychron PID")
    symbols = {row["upstream_id"] for row in devices}
    check(len(symbols) == len(devices), "Repeated upstream identifier")
    for row in devices:
        symbol = row["upstream_id"]
        check(re.fullmatch(r"KEYCHRON_[A-Z0-9_]+_PID", symbol) is not None
              and row["model"].startswith("Keychron ")
              and row["layout_patch"] is (row["product_id"] != "0130"),
              "Invalid Keychron row")
    native = json.loads((ROOT / "hardware/native.json").read_text(encoding="utf-8"))
    check(not {f"3434:{pid}" for pid in ids}.intersection(r["id"] for r in native),
          "A native device overlaps the OpenRGB-only registry")
    return devices


def validate(registry, files):
    rows = validate_registry(registry)
    constants = dict(DEFINE.findall(files[KEYCHRON + PREFIX + "_Devices.h"]))
    for row in rows:
        symbol = row["upstream_id"]
        check(symbol in constants and f"{int(constants[symbol], 0):04X}" == row["product_id"],
              "Wrong Keychron PID symbol")
    return rows


def stage(files, rows, out):
    """Only materialize approved upstream files after the source digest check."""
    upstream = [
        KEYCHRON + PREFIX + suffix for suffix in (
            ".h", ".cpp", "Detect.cpp", "_Devices.cpp", "_Devices.h",
        )
    ] + [
        KEYCHRON + "RGBController_QMKKeychron.h", KEYCHRON + "RGBController_QMKKeychron.cpp",
        QMK + "QMKViaCommands.h", QMK + "QMKCommon.h", QMK + "QMKKeycodes.h",
        "RGBController/RGBControllerInterface.h", "qt/hsv.h", "qt/hsv.cpp",
    ]
    for name in upstream:
        (out / Path(name).name).write_text(files[name], encoding="utf-8")
    # Keep the existing trial's upstream matching and registration fragment.
    # This fixture links the real callback, so omit the trial's aborting callback.
    marker = Entry("", DETECTOR, "", 0, "", "REGISTER_HID_DETECTOR_PU", "unused", {})
    generate(files, [marker], out)
    prefix, found, _ = (out / "registrations.inc").read_text(encoding="utf-8").partition("namespace sample_0")
    check(found and "#define REGISTER_HID_DETECTOR_PU(" in prefix, "Registration scaffold changed")
    (out / "DetectionManager.h").write_text(prefix, encoding="utf-8")
    # Mocks are defined by mocks.hpp before the upstream controller sources.
    for header in ["RGBController.h", "StringUtils.h", "LogManager.h", "hidapi.h"]:
        (out / header).write_text("#pragma once\n", encoding="ascii")
    (out / "nlohmann").mkdir()
    (out / "nlohmann/json.hpp").write_text("namespace nlohmann { class json; }\n", encoding="ascii")
    lines = ["{%s, %d, %s}," % (r["upstream_id"], VECTORS[r["product_id"]],
                                 str(r["layout_patch"]).lower()) for r in rows]
    (out / "examples.inc").write_text("\n".join(lines), encoding="ascii")


def compile_probe(out, compiler):
    executable = out / ("mock.exe" if os.name == "nt" else "mock")
    if Path(compiler).stem.lower() == "cl":
        flags = ["/nologo", "/std:c++17", "/EHsc", "/utf-8", "/I.", "/Fe:" + str(executable)]
    else:
        flags = ["-std=c++17", "-I.", "-o", str(executable)]
    subprocess.run([compiler, *flags, str(HERE / "runner.cpp"), "hsv.cpp"],
                   check=True, timeout=120, cwd=out, stdout=sys.stderr)
    return subprocess.run([str(executable)], check=True, timeout=20, cwd=out,
                          stdout=subprocess.PIPE, encoding="ascii").stdout.splitlines()


def run(args):
    check(os.environ.get("AIRGLOW_NO_HARDWARE") == "1", "Set AIRGLOW_NO_HARDWARE=1")
    compiler = shutil.which(args.compiler)
    check(compiler, f"Missing C++17 compiler: {args.compiler}")
    pins = release_pins()
    files = load(args.data, STABLE)
    rows = validate(json.loads(REGISTRY.read_text(encoding="utf-8")), files)
    with tempfile.TemporaryDirectory(prefix="airglow-keychron-", dir=args.work_dir) as work:
        out = Path(work).resolve()
        stage(files, rows, out)
        results = compile_probe(out, compiler)
    check(len(results) == len(rows), "Incomplete mock results")
    report = []
    for row, line in zip(rows, results):
        pid, length, packets, correction = map(int, line.split())
        key = f"{pid:04X}"
        check(key == row["product_id"] and length == VECTORS[key] and
              packets == (length + 8) // 9 and correction == int(row["layout_patch"]),
              f"Unexpected mock output {key}")
        report.append({"id": "3434:" + key, "simulated_leds": length, "color_packets": packets,
                       "layout_patch": bool(correction)})
    binaries = {}
    if args.windows_zip:
        binaries["windows"] = packages.windows(args.windows_zip, pins["windows_lock_sha256"], DETECTOR)
    if args.linux_deb:
        binaries["linux"] = packages.linux(args.linux_deb, args.linux_sha256, DETECTOR)
    return {"revision": pins["linux_source"], "physical_devices": 0, "tests": report,
            "positive_controls": ["feature_only", "version_only"],
            "rejected": ["via_only", "wrong_reply", "no_reply"], "binaries": binaries}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="directory with the pinned source archive")
    parser.add_argument("--work-dir", type=Path, help="existing parent for the temporary build")
    parser.add_argument("--compiler", default="cl" if os.name == "nt" else "c++")
    parser.add_argument("--windows-zip", type=Path, help="optional locked OpenRGB archive to inspect")
    parser.add_argument("--linux-deb", type=Path, help="optional released Airglow package to inspect")
    parser.add_argument("--linux-sha256", help="published package digest, required with --linux-deb")
    print(json.dumps(run(parser.parse_args()), indent=2))


if __name__ == "__main__":
    main()
