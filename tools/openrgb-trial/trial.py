#!/usr/bin/env python3
"""Compare frozen OpenRGB static registration and layout tables. No device I/O or networking."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

import ownership as managed
from ownership import BRIDGE_DIGEST, COOLER, HELD, HIGHLIGHTS, HYBRID, KEYBOARDS, OWNED
from source import (DETECTORS, DIGESTS, STABLE, TRIAL, check, generate, load,
                    scan, tables, verify)

HERE = Path(__file__).resolve().parent
SAMPLE_HASH = "1ec192969f410017c8f605e1c8e9b892e51287c48352ff01f848a269d389a026"
RULES_HASH = "d54012b9e0c3d281b7f7f75fb2f2f489d022a321e5cc7217a8515a8f39d83137"
CONTROLS = HELD | {"1B1C:0C0B", "1B1C:0C1A", "0B05:19AF", "1B1C:1BC4",
                   "1E71:2022", "1E71:2007", "1E71:2014", "1E71:3012",
                   "1E71:2011", "1E71:2019", "1E71:201F", "1E71:2020"}


def sample(data):
    sample_path = data / "usb-overlap.csv"
    rules_path = data / "linux-usb-ids.txt"
    verify(sample_path, SAMPLE_HASH)
    verify(rules_path, RULES_HASH)
    with sample_path.open(encoding="utf-8-sig", newline="") as stream:
        rows = list(csv.reader(stream))[1:]
    permissions = set(rules_path.read_text(encoding="ascii").upper().splitlines())
    directory = {key: {"directory_rows": int(count), "categories": category}
                 for key, _, count, category in rows}
    missing = directory.keys() - permissions
    check((len(rows), len(directory), len(permissions), len(missing)) == (840, 840, 1189, 299),
          "Unexpected sample or permission list")
    check(all((key in missing) == (present == "no") for key, present, _, _ in rows),
          "Sample and access lists disagree")
    return directory, missing


def compile_probe(build, revision, compiler):
    additional = revision == TRIAL
    inputs = [str(HERE / "runner.cpp"), "RGBControllerKeyNames.cpp", "CorsairPeripheralV2Devices.cpp"]
    if additional:
        inputs.append("NZXTHue2Devices.cpp")
    if Path(compiler).stem.lower() == "cl":
        exe = build / "probe.exe"
        flags = ["/nologo", "/std:c++17", "/EHsc", "/utf-8", "/I.", "/Fe:probe.exe"]
        if additional:
            flags.append("/DTRIAL_SNAPSHOT=1")
    else:
        exe = build / "probe"
        flags = ["-std=c++17", "-I.", "-o", str(exe)]
        if additional:
            flags.append("-DTRIAL_SNAPSHOT=1")
    subprocess.run([compiler, *flags, *inputs], check=True, cwd=build, timeout=180)
    return subprocess.run([str(exe)], check=True, cwd=build, timeout=20,
                          capture_output=True, encoding="utf-8").stdout.splitlines()


def run_snapshot(data, revision, missing, compiler, build, added=None):
    files = load(data, revision)
    detector = files["Controllers/NZXTHue2Controller/NZXTHue2ControllerDetect.cpp"]
    digest = hashlib.sha256(detector.encode()).hexdigest()
    check((digest == BRIDGE_DIGEST) == (revision == STABLE), "Review the Linux bridge patch guard")
    rows = scan(files)
    pairs = {entry.key for entry in rows}
    # Include the complete two changed detector families, all intersections with
    # the missing sample, held IDs and independent controls from other families.
    tests = missing | CONTROLS
    settings, fragment = None, None
    if added is not None:
        rows = managed.split(files, rows)
        settings = managed.policy(rows, added)
        fragment = managed.cpp_settings(files, settings)
        tests |= added | set(managed.native_data()[0])
    selected = [e for e in rows if e.path in DETECTORS or e.key in tests]
    check(CONTROLS <= {e.key for e in selected}, "Lost a control registration")
    tables(files, build)
    generate(files, selected, build, fragment)
    output = compile_probe(build, revision, compiler)

    # DetectionManager records regular and wrapped registrations in separate vectors.
    expected = iter(sorted(selected, key=lambda e: e.wrapped))
    devices, metadata = [], {}
    for line in output:
        kind, *cells = line.split("\t")
        if kind == "HID":
            wrapped, vid, pid, interface, page, usage, bus, enabled = map(int, cells[:-1])
            row = next(expected)
            key = f"{vid:04X}:{pid:04X}"
            check((key, bool(wrapped), cells[-1]) == (row.key, row.wrapped, row.label),
                  f"Compiled registration differs from source at {row.location}")
            devices.append({"hardware_id": key, "label": row.label, "wrapped": row.wrapped,
                            "eligible": bool(enabled),
                            "interface": interface, "usage_page": page, "usage": usage, "bus": bus,
                            "callback": row.callback, "reference": row.location})
        elif kind == "CORSAIR":
            pid, rows_count, cols, *details = map(int, cells)
            key = f"1B1C:{pid:04X}"
            metadata[key] = {"rows": rows_count, "columns": cols}
            if details:
                metadata[key].update(packet_bytes=details[0], lighting_register=details[1])
        elif kind == "NZXT":
            pid, rgb, fan, size = map(int, cells[:-1])
            metadata[f"1E71:{pid:04X}"] = {"rgb_channels": rgb, "fan_channels": fan,
                                          "packet_bytes": size, "zone": cells[-1]}
        else:
            raise ValueError(f"Unexpected probe output: {kind}")
    check(len(devices) == len(selected), "Missing compiled registration")
    check("1B1C:1BC4" in metadata, "Missing existing Corsair layout")
    if revision == STABLE:
        check(not HIGHLIGHTS.intersection(pairs | metadata.keys()), "Unexpected baseline entry")
    else:
        for key in KEYBOARDS:
            require_filter(devices, key, (1, 0xFF42, -1, -1))
            check(metadata.get(key) == {"rows": 5, "columns": 14, "packet_bytes": 1025,
                                        "lighting_register": 0x5F}, f"Unexpected layout for {key}")
        require_filter(devices, COOLER, (-1, -1, -1, -1))
        check(metadata.get(COOLER) == {"rgb_channels": 1, "fan_channels": 0,
                                       "packet_bytes": 512, "zone": "Fans"}, "Kraken Plus layout changed")
    overlay = {} if settings is None else {
        "trial_nzxt_sha256": managed.digest(files[managed.DETECT]),
        "isolated_settings": settings,
    }
    return pairs, {"commit": revision, "archive_sha256": DIGESTS[revision], **overlay,
                   "nzxt_detector_sha256": digest, "matches_linux_patch_guard": digest == BRIDGE_DIGEST,
                   "explicit_hid_pairs": len(pairs), "compiled_registrations": len(devices),
                   "synthetic_descriptors": 7 * len(devices), "device_tables": metadata,
                   "registrations": devices}


def require_filter(devices, key, expected):
    rows = [d for d in devices if d["hardware_id"] == key]
    check(len(rows) == 1 and signature(rows[0])[3:] == expected, f"Unexpected HID filter for {key}")


def signature(d):
    return tuple(d[k] for k in ("hardware_id", "label", "wrapped", "interface", "usage_page", "usage", "bus"))


def ownership(candidate):
    """Compare advertised layouts without granting a second writer to any native channel."""
    native, _ = managed.native_data()
    review = {}
    for key in sorted(HYBRID | OWNED):
        layout = candidate["device_tables"][key]
        profile = native[key]
        check((profile["rgb"] == 0) == (key in HYBRID) and profile["pwm"] > 0,
              f"Review native ownership for {key}")
        review[key] = {"native_rgb": profile["rgb"], "native_pwm": profile["pwm"],
                       "candidate_rgb": layout["rgb_channels"], "candidate_fans": layout["fan_channels"],
                       "lighting_owner": "openrgb" if key in HYBRID else "native",
                       "fan_owner": "native"}
    return review


def compare(data, out, compiler, *, drivers_only=False):
    pins = managed.release_pins()
    # The complete pilot and the selective build can run from the two
    # published source snapshots, independently of any directory export.
    directory, missing = ({}, set()) if drivers_only else sample(data)
    pairs, builds = {}, {}
    out.mkdir(parents=True, exist_ok=True)
    for label, rev in [("stable", STABLE), ("trial", TRIAL)]:
        with tempfile.TemporaryDirectory(dir=out, prefix=rev[:7] + "-") as work:
            pairs[label], builds[label] = run_snapshot(data, rev, missing, compiler, Path(work))
    stable, candidate = builds["stable"], builds["trial"]
    retained = {signature(d) for d in stable["registrations"]}
    after = {signature(d) for d in candidate["registrations"]}
    check(retained <= after, f"Changed filters or lost existing IDs: {sorted(retained - after)}")
    check(pairs["stable"] <= pairs["trial"], "An enabled HID pair disappeared")
    added = pairs["trial"] - pairs["stable"]
    hits = added & missing
    check(HELD <= pairs["stable"] and HIGHLIGHTS <= added, "Pilot or hold identities changed")
    if not drivers_only:
        check(len(hits) == 12 and HIGHLIGHTS <= hits, "Missing new USB intersections")
        check(directory["0416:C345"]["directory_rows"] == 18, "Held identity population changed")
    with tempfile.TemporaryDirectory(dir=out, prefix="selective-") as work:
        _, selective = run_snapshot(data, TRIAL, missing, compiler, Path(work), added)
    builds["selective"] = selective
    verdict = managed.review(selective, added)
    detail = {}
    for key in sorted(hits | HELD | HIGHLIGHTS):
        evidence = {} if drivers_only else {**directory[key], "packaged_access_rule": key not in missing}
        detail[key] = {**evidence,
                       "disposition": "hold" if key in HELD else "needs physical test",
                       "stable": [d["label"] for d in stable["registrations"] if d["hardware_id"] == key],
                       "trial": [d["label"] for d in candidate["registrations"] if d["hardware_id"] == key]}
    report = {
        "release_references": pins,
        "scope": "Compiled HID registrations and static table data only. No transport or hardware tested.",
        "sample_pairs": None if drivers_only else len(directory),
        "missing_from_packaged_rules": None if drivers_only else len(missing),
        "new_missing_sample_matches": None if drivers_only else len(hits),
        "new_explicit_hid_pairs": sorted(added),
        "unchanged_selected_filter_signatures": len(retained), "review": detail,
        "nzxt_ownership": ownership(candidate), "selective_review": verdict, "builds": builds,
    }
    destination = out / ("openrgb-drivers.json" if drivers_only else "openrgb-trial.json")
    check(managed.release_pins() == pins, "Release references changed during trial")
    destination.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"PASS {len(retained)} retained filter signatures, {len(added)} new explicit HID pairs.")
    if not drivers_only:
        print(f"PASS {len(hits)} / {len(missing)} new sample matches.")
    print("PASS selective detector settings:", ", ".join(verdict["new_eligible_ids"]))
    print(f"Verified the device tables in all three probes. Results: {destination}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="Directory holding the frozen inputs")
    parser.add_argument("--drivers-only", action="store_true",
                        help="Use just the two pinned source archives. Skip the directory comparison.")
    parser.add_argument("--out", type=Path, required=True, help="Separate scratch and report directory")
    args = parser.parse_args()
    compiler = shutil.which("cl.exe") or shutil.which("c++")
    if not compiler:
        parser.error("Use a Visual Studio x64 developer prompt or a C++17 toolchain")
    compare(args.data.resolve(), args.out.resolve(), compiler, drivers_only=args.drivers_only)


if __name__ == "__main__":
    main()
