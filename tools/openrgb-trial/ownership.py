"""Trial-only variant of the Linux mixed-family split. Never edits the shipping patch."""

import hashlib
import json
from pathlib import Path
import re

from source import NZXT, STABLE, check, scan

DETECT = NZXT + "ControllerDetect.cpp"
BEFORE = "2b68109cccbfbac69926d1fee83f24c7b24a9b003a9f4e3ef24a46e3b8bdf7c3"
AFTER = "58a658620d0fe579ea9c6687e0e81a8c65ef71108118c881881c25a04bf21420"
HYBRID = {"1E71:2011", "1E71:2019", "1E71:201F"}
OWNED = {"1E71:2020", "1E71:2022"}
SPLIT = "NZXT RGB & Fan Controller (six-channel)"
KEYBOARDS = {"1B1C:1BB6", "1B1C:1BD3"}
COOLER = "1E71:3014"
HIGHLIGHTS = KEYBOARDS | {COOLER}
HELD = {"0416:C345", "0CF2:A102"}
CATALOG = Path(__file__).resolve().parents[2] / "hardware"
BRIDGE_DIGEST = "3ba538d8967f2656a1ecc44233e204b9882dd92151b8a70cb2c28c7d95f76adb"
WINDOWS_DIGEST = "63291726c6fc84eb479ef2ee752e97e1187f6ce9c49fd27eee40ded588a8172a"
WINDOWS_URL = ("https://github.com/CalcProgrammer1/OpenRGB/releases/download/"
               "release_1.1/OpenRGB_1.1_Windows_64_8e16de2.zip")
HIDAPI = "238df449ecc0a56a70a3c8f4ebf46bb46857af27"


def release_pins(root=CATALOG.parent):
    """Check the packaged references on disk, without acquiring any binary."""
    lock = json.loads((root / "crates/airglow-setup/payload.lock.json").read_text(encoding="utf-8"))
    backend = lock["openrgb"]
    check(lock["schema"] == 1 and backend["version"] == "1.1" and backend["sha256"] == WINDOWS_DIGEST
          and backend["url"] == WINDOWS_URL and backend["size"] == 22019605,
          "Windows pin changed. Review the trial baseline.")
    builder = (root / "installer/linux/build-bridge.sh").read_text(encoding="utf-8")
    guard = (root / "installer/linux/prepare-bridge.py").read_text(encoding="utf-8")
    packager = (root / "installer/linux/build.py").read_text(encoding="utf-8")
    check(f"openrgb={STABLE}" in builder.splitlines() and f"hidapi={HIDAPI}" in builder.splitlines()
          and f'("OpenRGB", "{STABLE}")' in packager and f'("hidapi-hotplug", "{HIDAPI}")' in packager
          and BRIDGE_DIGEST in guard and SPLIT in guard,
          "Linux pin or hybrid patch changed. Review the trial baseline.")
    return {"windows_version": backend["version"], "windows_lock_sha256": backend["sha256"],
            "linux_source": STABLE, "linux_detector_guard": BRIDGE_DIGEST, "linux_hidapi": HIDAPI}


def native_data():
    rows = json.loads((CATALOG / "native.json").read_text(encoding="utf-8"))
    models = json.loads((CATALOG / "profiles.json").read_text(encoding="utf-8"))
    check(models["schema_version"] == 1, "Review catalog schema")
    check({d["id"] for d in rows if not d["rgb"]} == HYBRID, "Review hybrid assignments")
    exclusions = {name for model in models["native_models"] for name in model["detectors"]}
    check(len(exclusions) == 7 and SPLIT not in exclusions, "Review native detector names")
    return {d["id"]: d for d in rows}, exclusions


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def split(files, rows):
    source = files[DETECT]
    check(digest(source) == BEFORE, "Unreviewed candidate detector source")
    lines = source.splitlines(keepends=True)
    found = set()
    for row in rows:
        if row.key not in HYBRID:
            continue
        check(row.path == DETECT and row.macro == "REGISTER_HID_DETECTOR"
              and row.label == "NZXT RGB & Fan Controller"
              and row.callback == "DetectNZXTHue2Controllers" and row.key not in found,
              f"Unexpected candidate hybrid {row.key}")
        line = lines[row.line - 1]
        old = '"' + row.label + '"'
        check(line.count(old) == 1, f"Unexpected hybrid name at {row.location}")
        lines[row.line - 1] = line.replace(old, '"' + SPLIT + '"')
        found.add(row.key)
    check(found == HYBRID, "Incomplete hybrid split")
    files[DETECT] = "".join(lines)
    check(digest(files[DETECT]) == AFTER, "Unexpected trial detector output")
    check(files[DETECT].replace(SPLIT, "NZXT RGB & Fan Controller") == source,
          "The trial edited more than the three detector labels")
    return scan(files)


def policy(rows, new_pairs):
    native, excluded = native_data()
    check(HIGHLIGHTS <= new_pairs and not (new_pairs & set(native)), "Unexpected new native overlap")
    # Keep the pre-existing non-native controls eligible. Disable the two holds
    # and all other newly introduced exact HID pairs for this offline comparison.
    disabled = new_pairs.difference(HIGHLIGHTS) | HELD
    extra_names = {row.label for row in rows if row.key in disabled}
    collisions = {row.key for row in rows if row.label in extra_names and row.key not in disabled}
    check(not collisions, f"Exclusions would also affect existing IDs {sorted(collisions)}")
    found = set()
    for row in rows:
        if row.key in native:
            found.add(row.key)
            check((row.label in excluded) == bool(native[row.key]["rgb"]),
                  f"Unexpected native lighting overlap for {row.key}")
        elif row.label in excluded:
            raise ValueError(f"Native name also covers {row.key}")
    check(set(native) - found == {"0B05:1876"}, "Changed native overlap in candidate")
    return {"detectors": {name: False for name in sorted(excluded | extra_names)}}


def cpp_settings(files, settings):
    # The upstream wrapped and regular paths must make the same settings decision.
    impl = files["DetectionManager.cpp"]
    hid = impl[impl.index("void DetectionManager::RunHIDDetector("):]
    fragment = re.compile(r'bool this_device_enabled\s*=\s*true;\s*'
                          r'detection_string = detector->name\.c_str\(\);\s*'
                          r'if\(detector_settings\.contains\("detectors"\).*?\n\s*\}', re.S)
    blocks = fragment.findall(hid)
    check(len(blocks) == 2 and " ".join(blocks[0].split()) == " ".join(blocks[1].split()),
          "Review upstream detector settings evaluation")
    return ['#include <nlohmann/json.hpp>',
            'static bool trial_enabled(BasicHIDBlock* detector) {',
            'static auto detector_settings = nlohmann::json::parse(R"policy('
            + json.dumps(settings, sort_keys=True) + ')policy");',
            'std::string detection_string;', blocks[0], 'return this_device_enabled;', '}']


def review(snapshot, added):
    native, _ = native_data()
    rows = snapshot["registrations"]
    eligible = {row["hardware_id"] for row in rows if row["eligible"]}
    tested = {row["hardware_id"] for row in rows}
    check(added <= tested and eligible & added == HIGHLIGHTS, "Unexpected new eligible device")
    check(not (eligible & HELD), "Held pair escaped the trial exclusions")
    check(eligible & set(native) == HYBRID, "Another detector can own native lighting")
    check(set(native) - tested == {"0B05:1876"}, "Missing native crossover probes")
    check({"1B1C:1BC4", "1E71:2007", "1E71:2014", "1E71:3012", "1B1C:0C0B", "1B1C:0C1A"} <= eligible,
          "Trial suppresses an existing lighting control")
    for row in rows:
        key = row["hardware_id"]
        blocked = key in HELD or key in added - HIGHLIGHTS or (key in native and key not in HYBRID)
        check(row["eligible"] != blocked, f"Wrong settings outcome for {key}")
    return {"new_eligible_ids": sorted(eligible & added), "new_excluded_count": len(added - eligible),
            "held_excluded": sorted(HELD), "hybrid_lighting_only": sorted(eligible & set(native)),
            "native_exclusions_exercised": len((tested - eligible) & set(native)),
            "native_ids_without_explicit_hid_match": sorted(set(native) - tested)}
