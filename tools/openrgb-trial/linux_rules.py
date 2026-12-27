#!/usr/bin/env python3
"""Check an isolated Qt build's static output with the real installer filter. No rules are installed."""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import runpy

import ownership
from source import STABLE, TRIAL, check, load, scan
from trial import RULES_HASH, sample


# Keep the independent check narrower than upstream's arbitrary custom rules.
EXACT = re.compile(r'SUBSYSTEMS=="usb\|hidraw", ATTRS\{idVendor\}=="([0-9a-f]{4})", '
                   r'ATTRS\{idProduct\}=="([0-9a-f]{4})", TAG\+="uaccess"(?:, TAG\+="[^"]*")?', re.I)
INSTALLER = ownership.CATALOG.parent / "installer/linux/build.py"
SERIAL_CHANGE = {"3402:0400": "HYTE THICC Q60", "3402:0901": "HYTE Nexus Portal NP50"}
HYTE = "Controllers/HYTENexusController/HYTENexusControllerDetect.cpp"


def inventory(raw):
    labels = defaultdict(set)
    exact = []
    skipped = 0
    group = None
    for line in raw.splitlines():
        line = line.strip()
        if line.startswith("#  "):
            group = line[3:].strip()
        if not line or line.startswith("#"):
            continue
        match = EXACT.fullmatch(line)
        if not match:
            skipped += 1
            continue
        pair = ":".join(match.groups()).upper()
        check(group, "Missing compiled detector label")
        labels[pair].add(group)
        exact.append((pair, line))
    return labels, exact, skipped


def filtered(usb_rules, raw, native, expected):
    rules, ids = usb_rules(raw, "\n".join(sorted(native)).lower())
    pairs = ids.upper().splitlines()
    check(pairs == sorted(expected), "Installer and independent literal-ID check disagree")
    # The only permission-bearing output may be two specific matches for each pair.
    body = [line for line in rules.splitlines() if 'TAG+=' in line]
    check(len(body) == 2 * len(pairs), "Unexpected permission count")
    for pos, key in enumerate(pairs):
        vid, pid = key.lower().split(":")
        check(not {vid, pid}.intersection({"0000", "ffff"}), f"Invalid placeholder ID {key}")
        check(body[2 * pos] == f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{vid}", '
              f'ATTRS{{idProduct}}=="{pid}", TAG+="uaccess"'
              and body[2 * pos + 1] == f'SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", '
              f'ATTR{{idVendor}}=="{vid}", ATTR{{idProduct}}=="{pid}", TAG+="uaccess"',
              f"Unexpected permission for {key}")
    check(len(rules.splitlines()) == 4 + len(body) and "RUN+=" not in rules and "KERNEL==" not in rules,
          "Custom upstream rule leaked")
    return set(pairs)


def packaged_ids(baseline, native):
    # Reconstruct the frozen Windows-exported text from a full Qt baseline.
    # A missing baseline or a single changed ID must never shrink the check.
    check(baseline is not None, "A complete baseline capture is required with --drivers-only")
    labels, _, _ = inventory(baseline.read_text(encoding="utf-8"))
    pairs = set(labels) | native
    body = "".join(f"{key.lower()}\r\n" for key in sorted(pairs)).encode("ascii")
    check(hashlib.sha256(body).hexdigest() == RULES_HASH, "Baseline differs from published 3.4.1")
    return pairs


def compare(data, candidate, baseline=None, *, drivers_only=False):
    pins = ownership.release_pins()
    native = set(ownership.native_data()[0])
    if drivers_only:
        missing = None
        packaged = packaged_ids(baseline, native)
    else:
        _, missing = sample(data)
        packaged = set((data / "linux-usb-ids.txt").read_text(encoding="ascii").upper().splitlines())
    check(native <= packaged, "Review newly added native devices separately")
    usb_rules = runpy.run_path(str(INSTALLER))["usb_rules"]
    hashes = {}
    raw = candidate.read_text(encoding="utf-8")
    hashes["candidate"] = hashlib.sha256(candidate.read_bytes()).hexdigest()
    labels, exact, skipped = inventory(raw)
    all_pairs = filtered(usb_rules, raw, native, set(labels) | native)
    added = all_pairs - packaged
    lost = packaged - all_pairs
    check(lost == set(SERIAL_CHANGE), f"Review lost or restored identifiers: {sorted(lost)}")
    check(ownership.HIGHLIGHTS <= added, "New target IDs are absent from this build")
    check(ownership.HELD <= packaged, "Held IDs no longer present in the baseline")
    check({key for key, names in labels.items() if ownership.SPLIT in names} == ownership.HYBRID,
          "The compiled hybrid split differs from the trial")
    check(all(labels[key] == {ownership.SPLIT} for key in ownership.HYBRID),
          "A hybrid device appears under another name")
    stable = {entry.key for entry in scan(load(data, STABLE))}
    files = load(data, TRIAL)
    candidate_rows = ownership.split(files, scan(files))
    explicit = {entry.key for entry in candidate_rows} - stable
    check(added == explicit, "Linked additions differ from the explicit HID scan")
    for label in SERIAL_CHANGE.values():
        check(f'REGISTER_USB_SERIAL_DETECTOR("{label}"' in files[HYTE], "Review HYTE serial registration")
    for key in ownership.HIGHLIGHTS | ownership.HELD | ownership.HYBRID | ownership.OWNED:
        check(labels[key] == {row.label for row in candidate_rows if row.key == key},
              f"Unexpected linked label for {key}")

    # A name mask does not filter the compiled access list. Run the exact
    # installer filter again over just the targeted additions, keeping the
    # two known losses visible. Never invent serial or wildcard permissions.
    narrow = packaged | ownership.HIGHLIGHTS
    trial_raw = "\n".join(line for key, line in exact if key in narrow)
    selected = filtered(usb_rules, trial_raw, native, narrow - lost)
    retained = None
    if baseline:
        # Exercise retention using only the actual previous build's exact lines.
        # It cannot establish that the revised serial driver can access a port.
        raw = baseline.read_text(encoding="utf-8")
        previous, originals, _ = inventory(raw)
        current = filtered(usb_rules, raw, native, set(previous) | native)
        check(current == packaged, "Compiled baseline differs from the packaged access list")
        hashes["baseline"] = hashlib.sha256(baseline.read_bytes()).hexdigest()
        check(all(previous[k] == {v} for k, v in SERIAL_CHANGE.items()), "Review prior HYTE access")
        carry = [line for key, line in originals if key in lost]
        check(len(carry) == len(lost), "Missing or duplicate prior exact permissions")
        retained = filtered(usb_rules, "\n".join([trial_raw, *carry]), native, narrow)
        check(retained - packaged == ownership.HIGHLIGHTS, "Non-target addition to the trial")
    check(ownership.release_pins() == pins, "Release references changed during the comparison")
    return {
        "scope": "Static CLI output and in-memory packaging checks only. No device tests or installs.",
        "promotion_blocked": ["HYTE serial path needs review", "NZXT 2022 native channel conflict",
                              "Physical, ownership and recovery tests outstanding"],
        "release_references": pins, "candidate": TRIAL, "input_sha256": hashes,
        "baseline_pairs": len(packaged), "linked_exact_pairs": len(labels),
        "native_only_pairs": sorted(native - set(labels)), "all_pairs": len(all_pairs),
        "unaccepted_upstream_rule_lines": skipped, "added_pairs": sorted(added),
        "removed_pairs": sorted(lost), "serial_review": SERIAL_CHANGE,
        "sample_matches": sorted(missing & added) if missing is not None else None,
        "extra_vs_static_scan": sorted(added - explicit),
        "static_scan_only_changes": sorted(explicit - added),
        "selective_without_retention": len(selected),
        "selective_pairs": len(retained) if retained else None,
        "selective_additions": sorted(selected - packaged),
        "held_under_existing_access": sorted(ownership.HELD & selected),
        "labels": {k: sorted(labels[k]) for k in sorted(added | ownership.HYBRID | ownership.HELD)},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="Frozen trial input directory")
    parser.add_argument("--candidate", type=Path, required=True, help="Previously captured --print-udev-rules text")
    parser.add_argument("--baseline", type=Path, help="Optional text from the full stable Qt build")
    parser.add_argument("--out", type=Path, required=True, help="External directory for the JSON summary")
    parser.add_argument("--drivers-only", action="store_true",
                        help="Use the two source archives and both Qt captures without a directory export.")
    args = parser.parse_args()
    check(not args.out.resolve().is_relative_to(ownership.CATALOG.parent), "Keep results outside the repository")
    report = compare(args.data, args.candidate, args.baseline, drivers_only=args.drivers_only)
    args.out.mkdir(parents=True, exist_ok=True)
    name = "linux-drivers.json" if args.drivers_only else "linux-trial.json"
    (args.out / name).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("Existing:", report["baseline_pairs"], "All:", report["all_pairs"],
          "Selective:", report["selective_pairs"], "Ignored lines:", report["unaccepted_upstream_rule_lines"])
    print("Release blocked. Candidate dropped", ", ".join(report["removed_pairs"]),
          "from the previous access list. No permissions changed.")
