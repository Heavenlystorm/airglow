"""Replay the reviewed Logitech HID++ 2.0 lighting paths against in-memory devices."""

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
from ownership import release_pins
from source import STABLE, check, load

LOGITECH = "Controllers/LogitechController/"
DRIVER = LOGITECH + "LogitechHIDPP20Controller/"
REGISTRY = ROOT / "hardware/logitech.json"
# The simulated responses exercise the pages under review. They do not predict
# which features any real device or revision will advertise.
MICE = {"C095", "C096", "C09A"}
BRANCHES = {
    ("8071",): {"C095", "C09A"},
    ("8070", "8080"): {"C32B", "C330", "C331", "C335", "C337", "C339", "C33C", "C342"},
    ("8071", "8081"): {"C096", "C347", "C348", "C351", "C352", "C356", "C357", "C358", "C359", "C35B"},
}


def validate_registry(registry):
    header = dict(registry)
    devices = header.pop("devices")
    check(header == {
        "schema": "airglow.logitech.v1", "vendor_id": "046D",
        "detector": "Logitech HID++ 2.0", "openrgb_revision": STABLE,
    }, "Review Logitech registry metadata")
    ids = {row["product_id"] for row in devices}
    check(ids == set.union(*BRANCHES.values()) and len(ids) == len(devices),
          "Unreviewed or duplicate Logitech PID")
    for row in devices:
        check(row["product_id"] in BRANCHES.get(tuple(row["lighting"]), ()),
              "Lighting pages changed, review fixtures before proceeding")
        check(row["model"].startswith("Logitech "), "Unexpected Logitech model")
    native = json.loads((ROOT / "hardware/native.json").read_text(encoding="utf-8"))
    check(not {f"046D:{pid}" for pid in ids}.intersection(r["id"] for r in native),
          "A native device overlaps the OpenRGB-only registry")
    return devices


def detector_gate(source):
    # Compile precisely the eligibility decision reached after Probe(). Skip
    # discovery, real HID handles, global registration and receiver management.
    decisions = re.findall(
        r"if\((caps\.has_zone_effects \|\| caps\.has_perkey)\)\s*\{\s*controller->Initialize\(\);",
        source,
    )
    check(len(decisions) == 1, "The pinned Logitech detector gate has changed")
    return decisions[0]


def stage(files, rows, out):
    upstream = [
        DRIVER + name + suffix for name in ("LogitechHIDPP20Controller", "RGBController_LogitechHIDPP20")
        for suffix in (".h", ".cpp")
    ] + [
        DRIVER + "LogitechHIDPP20IdleSettings.h", LOGITECH + "LogitechProtocolCommon.h",
        "RGBController/RGBControllerInterface.h", "RGBController/RGBControllerKeyNames.h",
        "RGBController/RGBControllerKeyNames.cpp", "KeyboardLayoutManager/KeyboardLayoutManager.h",
        "KeyboardLayoutManager/KeyboardLayoutManager.cpp",
    ]
    for name in upstream:
        (out / Path(name).name).write_bytes(files[name].encode("utf-8"))
    gate = detector_gate(files[LOGITECH + "LogitechControllerDetect.cpp"])
    (out / "gate.inc").write_text(gate + "\n", encoding="ascii")
    for header in ["RGBController.h", "LogManager.h", "hidapi.h", "LogitechHIDPP20ReceiverWatcher.h"]:
        (out / header).write_text("#pragma once\n", encoding="ascii")
    (out / "nlohmann").mkdir()
    (out / "nlohmann/json.hpp").write_text("namespace nlohmann { class json; }\n", encoding="ascii")
    fixtures = []
    for row in rows:
        pid = row["product_id"]
        zone, keys = (row["lighting"] + ["0000"])[:2]
        fixtures.append("{0x%s, 0x%s, 0x%s, %s}," % (pid, zone, keys, str(pid not in MICE).lower()))
    (out / "examples.inc").write_text("\n".join(fixtures), encoding="ascii")


def compile_probe(out, compiler):
    executable = out / ("mock.exe" if os.name == "nt" else "mock")
    if Path(compiler).stem.lower() == "cl":
        flags = ["/nologo", "/std:c++17", "/EHsc", "/utf-8", "/I.", "/Fe:" + str(executable)]
    else:
        flags = ["-std=c++17", "-pthread", "-I.", "-o", str(executable)]
    subprocess.run([compiler, *flags, str(HERE / "runner.cpp")],
                   check=True, timeout=120, cwd=out, stdout=sys.stderr)
    return subprocess.run([str(executable)], check=True, timeout=30, cwd=out,
                          stdout=subprocess.PIPE, encoding="ascii").stdout.splitlines()


def run(args):
    check(os.environ.get("AIRGLOW_NO_HARDWARE") == "1", "Set AIRGLOW_NO_HARDWARE=1")
    compiler = shutil.which(args.compiler)
    check(compiler, f"Missing C++17 compiler: {args.compiler}")
    pins = release_pins()
    files = load(args.data, STABLE)
    rows = validate_registry(json.loads(REGISTRY.read_text(encoding="utf-8")))
    with tempfile.TemporaryDirectory(prefix="airglow-logitech-", dir=args.work_dir) as work:
        out = Path(work).resolve()
        stage(files, rows, out)
        results = compile_probe(out, compiler)
    check(len(results) == len(rows), "Incomplete mock results")
    report = []
    for row, line in zip(rows, results):
        pid, positions, colors, packets, primers = map(int, line.split())
        key = f"{pid:04X}"
        check(key == row["product_id"] and 0 < packets <= colors <= positions
              and primers == (2 if "8081" in row["lighting"] else 0), f"Unexpected mock output {key}")
        report.append({"id": "046D:" + key, "simulated_pages": row["lighting"],
                       "adapter_positions": positions, "color_entries": colors,
                       "color_packets": packets, "ram_only_8071_v4_primers": primers})
    return {
        "revision": pins["linux_source"], "physical_devices": 0, "tests": report,
        "simulated_effect_versions": {"8070": 7, "8071": 4},
        "rejected_before_initialization": {
            "no_lighting_pages": len(rows),
            "empty_lighting_responses": len(rows),
            "8080_without_zones": len(BRANCHES[("8070", "8080")]),
        },
        "additional_controls": [
            "8070_zones_only", "8081_only", "8080_combined_handle", "8081_4522_prep",
            "8081_effect_card_prep", "8071_explicit_shutdown",
            "8071_version_0_no_version_gate", "8071_static_refused_0x05", "8081_mouse_8_positions",
        ],
        "observed_8071_release": {"adapter_destruction": False, "explicit_driver_shutdown": True},
        "power_manager_without_sdk_update": {
            "firmware_timers_60_300": "read_only",
            "firmware_timers_0_0": "set_60_300",
            "idle_then_wake": "software_control_ram_only_primers_and_black_frame",
            "synthetic_8070_with_1d4b_reconnect": "8080_frame",
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="directory with the pinned source archive")
    parser.add_argument("--work-dir", type=Path, help="existing parent for the temporary build")
    parser.add_argument("--compiler", default="cl" if os.name == "nt" else "c++")
    print(json.dumps(run(parser.parse_args()), indent=2))


if __name__ == "__main__":
    main()
