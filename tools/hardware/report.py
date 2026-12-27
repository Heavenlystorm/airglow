#!/usr/bin/env python3
"""Offline review CLI for Windows and Linux hardware reports. Python 3.10+."""

from __future__ import annotations

import argparse
import csv
import io
import json
import sqlite3
import sys
from pathlib import Path

from owner_reports import (
    ARCHIVE,
    FEATURES,
    PILOT,
    PLATFORMS,
    Invalid,
    admit,
    catalog,
    events,
    read_json,
    review_day,
    validate,
)
from quarterly import pilot_runs, quarter_range, registry, summarize


def matrix_csv(scenarios, runs):
    """Generate a 2-platform checklist. Owner reports cannot change its state."""

    def field(value):
        if isinstance(value, list):
            return " ".join(value) or "none recorded"
        return "unknown" if value is None else str(value)

    buffer = io.StringIO(newline="")
    writer = csv.writer(buffer, lineterminator="\n")
    writer.writerow(
        [
            "Group",
            "Test platform",
            "Device or family",
            "Identifier",
            "Path to check",
            "Reason and limits",
            "Specific checks",
            "Reference link",
            "Test state",
            "Physical test IDs",
            "Test date",
            "Tested model",
            "Model revision",
            "Firmware",
            "Connection",
            "USB interface",
            "OS build",
            "Airglow version",
            "Tested backend",
            "Backend version",
            *FEATURES,
            "Measured zones",
            "Fan target",
            "Test steps",
            "Observed limitations",
            "Result evidence link",
        ]
    )
    for key, scenario in scenarios.items():
        for platform in PLATFORMS:
            tested = runs.get((key, platform), [])

            def fields(name, rows=tested):
                return " | ".join(field(t.get(name)) for t in rows)

            row = [
                scenario["group"],
                platform.title(),
                scenario["model"],
                key,
                scenario["route"],
                scenario["limits"],
                scenario["checks"],
                scenario["reference"],
                "Recorded" if tested else "Unrun",
                fields("id"),
                fields("date"),
                fields("model"),
                fields("revision"),
                fields("firmware"),
                fields("connection"),
                fields("usb_interface"),
                fields("os_version"),
                fields("app_version"),
                fields("backend"),
                fields("backend_version"),
            ]
            row.extend(
                " | ".join(t["results"].get(feature, "untested") for t in tested)
                for feature in FEATURES
            )
            row.extend(
                [
                    fields("zones_tested"),
                    fields("fan_target"),
                    fields("steps"),
                    fields("limitations"),
                    fields("source"),
                ]
            )
            # Quotes protect field boundaries. Prevent spreadsheet formula evaluation too.
            writer.writerow(
                "'" + v if v.lstrip().startswith(("=", "+", "-", "@")) else v for v in row
            )
    return buffer.getvalue()


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    check = commands.add_parser("validate", help="Check JSON locally without storing it")
    add = commands.add_parser("import", help="Archive one reviewed owner report locally")
    for command in check, add:
        command.add_argument("file", type=Path)
    add.add_argument(
        "--owner", required=True, type=int, help="Local owner number, never a username"
    )
    add.add_argument("--build", required=True, type=int, help="Local build number for this owner")
    add.add_argument("--tested-on", required=True, help="Owner's test day in YYYY-MM-DD format")
    add.add_argument("--rig-available", action="store_true", help="Owner offered a follow-up test")
    add.add_argument(
        "--consent", action="store_true", required=True, help="Owner opted into review"
    )
    add.add_argument(
        "--reviewed", action="store_true", required=True, help="Manual privacy review complete"
    )
    matrix = commands.add_parser("matrix", help="Print the pilot checklist as UTF-8 CSV")
    matrix.add_argument(
        "--write",
        action="store_true",
        help="Regenerate hardware/pilot/pilot-matrix.csv in the repository",
    )
    stats = commands.add_parser("summary", help="Write separate physical and owner metrics as JSON")
    stats.add_argument(
        "--quarter", help="Calendar quarter such as 2026-Q4. Defaults to this quarter."
    )
    for command in add, stats:
        command.add_argument(
            "--archive",
            type=Path,
            default=ARCHIVE,
            help="Local SQLite file. Defaults to target/hardware-review/reports.sqlite3.",
        )
    return cli


def run(args):
    models = catalog()
    _, scenarios = models
    if args.command == "validate":
        report = validate(read_json(args.file), models)
        return {"valid": True, "devices": len(report["devices"]), "stored": False}
    if args.command == "import":
        created = admit(
            args.archive,
            read_json(args.file),
            owner=args.owner,
            build=args.build,
            tested_on=args.tested_on,
            rig=args.rig_available,
            reviewed=args.reviewed,
            consent=args.consent,
            models=models,
        )
        return {"stored": created, "duplicate": not created, "verified": False}
    tests = registry()
    runs = pilot_runs(scenarios, tests)
    if args.command == "matrix":
        csv_text = matrix_csv(scenarios, runs)
        if args.write:
            (PILOT / "pilot-matrix.csv").write_bytes(csv_text.encode("utf-8"))
            return {
                "written": "hardware/pilot/pilot-matrix.csv",
                "cases": len(scenarios) * len(PLATFORMS),
            }
        return csv_text
    start, end = quarter_range(args.quarter, review_day())
    return summarize(events(args.archive, start, end, models), tests, scenarios, start, end)


def main():
    try:
        answer = run(parser().parse_args())
        if not isinstance(answer, str):
            answer = json.dumps(answer, indent=2, ensure_ascii=False) + "\n"
        sys.stdout.buffer.write(answer.encode("utf-8"))
    except Invalid as exc:
        print(f"Review stopped. {exc}", file=sys.stderr)
        return 2
    except (OSError, sqlite3.Error):
        print("Could not read the file or open the local review archive.", file=sys.stderr)
        return 2
    except (KeyError, TypeError, AttributeError):
        print("Unexpected catalog or report structure. Run the catalog checks.", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
