"""Synthetic-only tests. No network, hardware, real owner data or default database."""

import csv
import io
import json
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from datetime import date
from pathlib import Path
from unittest.mock import patch

from owner_reports import (
    PILOT,
    PLATFORMS,
    Invalid,
    admit,
    catalog,
    decode,
    events,
    read_json,
    validate,
)
from quarterly import physical_rows, pilot_runs, quarter_range, registry, summarize
from report import matrix_csv, parser, run

HERE = Path(__file__).resolve().parent
MODELS = catalog()
FIXTURE = read_json(HERE / "fixture.json")
START = date(2024, 1, 1)
END = date(2024, 3, 31)


def sample():
    report = deepcopy(FIXTURE)
    report["app_version"] = "3.4.1"
    report["devices"][0]["backend_version"] = "3.4.1"
    return report


def physical(ref, **changes):
    record = {
        "id": ref,
        "hardware_id": "1E71:2022",
        "kind": "physical",
        "model": "NZXT Control Hub",
        "revision": "A",
        "firmware": "2.1",
        "connection": "usb_hid",
        "usb_interface": 1,
        "platform": "windows",
        "os_version": "11.22631",
        "backend": "native",
        "backend_version": "3.4.1",
        "app_version": "3.4.1",
        "date": "2024-02-01",
        "source": "https://example.org/fixture",
        "steps": ["Synthetic unit test."],
        "results": {"detection": "works"},
    }
    record.update(changes)
    return record


def command(*args):
    return subprocess.run(
        [sys.executable, "-B", str(HERE / "report.py"), *map(str, args)],
        capture_output=True,
        check=False,
    )


class Validation(unittest.TestCase):
    def test_onboard_zone_only_adds_one_output_on_online_aura_motherboards(self):
        report = sample()
        unit = dict(report["devices"][0], model="ASUS Aura USB", accessible=True,
                    rgb_channels=4, fan_ports=0, results={"detection": "works"})
        report["devices"] = [unit]
        for key in ("0B05:18F3", "0B05:1939", "0B05:19AF", "0B05:1AA6", "0B05:1BED"):
            unit["hardware_id"] = key
            self.assertEqual(validate(report, MODELS), report)
        for changes in ({"accessible": False}, {"hardware_id": "0B05:1867"},
                        {"rgb_channels": 5}, {"fan_ports": 1}):
            with self.assertRaises(Invalid):
                validate({**report, "devices": [{**unit, **changes}]}, MODELS)
        unit.update(rgb_channels=3, accessible=False)
        self.assertEqual(validate(report, MODELS), report)

    def test_exact_x3_rows_never_carry_readings_or_controls(self):
        for backend in ("hwmon", "libre_hardware_monitor"):
            for key in ("1E71:2007", "1E71:2014"):
                unit = {
                    "hardware_id": key,
                    "model": MODELS[1][key]["model"],
                    "backend": backend,
                    "backend_version": None,
                    "results": {"rpm": "failed", "sensors": "works"},
                }
                report = {**sample(), "devices": [unit, {**unit, "results": {"rpm": "works"}}]}
                if backend == "hwmon":
                    with self.assertRaises(Invalid):
                        validate(report, MODELS)
                    report["platform"] = "linux"
                self.assertEqual(len(validate(report, MODELS)["devices"]), 2)
                for bad in [
                    {"hardware_id": "1E71:3008"},
                    {"model": "a private unit"},
                    {"pump_rpm": 1300},
                    {"coolant_c": 31},
                    {"seconds": {}},
                    {"results": {"fan_control": "works"}},
                    {"results": {"live_effects": "works"}},
                ]:
                    with self.assertRaises(Invalid):
                        validate({**report, "devices": [{**unit, **bad}]}, MODELS)

    def test_exact_rust_fixture(self):
        self.assertEqual(validate(FIXTURE, MODELS), FIXTURE)
        self.assertEqual(
            json.loads(command("validate", HERE / "fixture.json").stdout),
            {"valid": True, "devices": 4, "stored": False},
        )

    def test_closed_report_schema(self):
        for key, value in [
            ("preview", True),
            ("preview", 0),
            ("account", "user"),
            ("os_version", "10.0.0.2"),
            ("os_version", "C:/users/secret"),
            ("platform", "windows@home"),
            ("app_version", "3.4.1-token"),
            ("devices", []),
            ("devices", [{}] * 257),
        ]:
            with self.subTest(key=key), self.assertRaises(Invalid):
                validate({**sample(), key: value}, MODELS)

    def test_reject_arbitrary_names_ids_strings_and_untrusted_counts(self):
        for slot, key, value in [
            (0, "serial", "no"),
            (0, "rgb_channels", 3),
            (0, "accessible", 1),
            (0, "model", "NZXT Control Hub /secret"),
            (0, "hardware_id", "1e71:2022"),
            (1, "model", "someone@example.org"),
            (1, "mode", "token=abc"),
            (1, "led_count", 1.0),
            (1, "empty_zones", 2),
            (1, "zone_count", True),
            (1, "sdk_protocol", 2**31),
            (1, "backend_version", "10.0.0.2"),
            (1, "seconds", {"reconnect": True}),
            (1, "seconds", {"wake": -1}),
            (1, "seconds", {"reconnect": 86_401}),
            (1, "seconds", {"detection": 1}),
            (1, "results", {"wake": "requested"}),
            (1, "results", {"secret": "works"}),
            (2, "hardware_id", "1E71:2022"),
            (2, "model", "Alice"),
            (2, "results", {"rpm": 4}),
            (3, "hardware_id", "192.0.2.1"),
            (3, "hardware_id", "10DE:1234:2345"),
            (3, "hardware_id", "1B1C:0C0B#SERIAL"),
            (3, "hardware_id", "FFFF:1234"),
        ]:
            with self.subTest(key=key, value=value), self.assertRaises(Invalid):
                report = sample()
                report["devices"][slot][key] = value
                validate(report, MODELS)

    def test_duplicate_keys_large_inputs_and_context_are_never_echoed(self):
        with self.assertRaises(Invalid):
            decode('{"a": 1, "a": 2}')
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "PERSONAL-FILENAME.json"
            for data in ['{"secret":"PRIVATE"}', "!" * (512 * 1024 + 1), "[" * 10000]:
                target.write_text(data, encoding="utf-8")
                result = command("validate", target)
                self.assertEqual(result.returncode, 2)
                self.assertNotIn(b"PERSONAL", result.stderr)
                self.assertNotIn(b"PRIVATE", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


class Archive(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "review.db"

    def store(self, report, **changes):
        settings = {
            "owner": 789123,
            "build": 1,
            "tested_on": "2024-02-05",
            "rig": True,
            "reviewed": True,
            "consent": True,
            "models": MODELS,
        }
        settings.update(changes)
        return admit(self.path, report, **settings)

    def summary(self):
        return summarize(events(self.path, START, END, MODELS), [], MODELS[1], START, END)

    def test_same_model_twins_survive_import_without_inflating_or_resolving_demand(self):
        report = sample()
        unit = report["devices"][0]
        report["devices"] = [
            {**unit, "results": {"rpm": outcome}} for outcome in ("requested", "works")
        ]
        self.store(report)
        (stored,) = events(self.path, START, END, MODELS)
        self.assertEqual(len(stored[-1]["devices"]), 2)
        summary = self.summary()["owner_reports"]
        self.assertEqual(summary["unverified_owner_function_requests"], 1)
        self.assertEqual(summary["awaiting_owner_result"], 1)
        self.assertEqual(summary["all_requested_functions_work"]["count"], 0)

    def test_no_write_without_consent_review_and_valid_metadata(self):
        for opts in [
            {"owner": 0},
            {"owner": "username"},
            {"reviewed": False},
            {"consent": False},
            {"tested_on": "2024-02-30"},
            {"tested_on": "2999-01-01"},
            {"build": -2},
        ]:
            with self.assertRaises(Invalid):
                self.store(sample(), **opts)
        with self.assertRaises(Invalid):
            self.store(FIXTURE)
        self.assertFalse(self.path.exists())
        self.assertIsNone(
            self.summary()["owner_reports"]["all_requested_functions_work"]["percent"]
        )
        self.assertFalse(self.path.exists())

    def test_dupes_same_owner_across_builds_and_mixed_results(self):
        report = sample()
        self.assertTrue(self.store(report))
        self.assertFalse(self.store(report))
        self.assertFalse(self.store({**report, "devices": list(reversed(report["devices"]))}))
        self.assertTrue(self.store(report, tested_on="2024-02-06"))
        self.assertTrue(self.store(report, tested_on="2024-04-01"))  # Not this quarter.
        report["devices"] = report["devices"][1:2]
        report["devices"][0]["results"] = {"reconnect": "works", "wake": "works"}
        self.assertTrue(self.store(report, build=2))
        summary = self.summary()
        self.assertNotIn("789123", json.dumps(summary))
        owners = summary["owner_reports"]
        self.assertEqual(owners["owners"], 1)
        self.assertEqual(owners["reviewed_reports"], 3)
        self.assertEqual(owners["unverified_owner_function_requests"], 8)
        self.assertEqual(owners["awaiting_owner_result"], 1)
        self.assertEqual(owners["reconnect_failures"], {"count": 1, "sample": 1, "percent": 100.0})
        self.assertEqual(
            owners["all_requested_functions_work"], {"count": 1, "sample": 2, "percent": 50.0}
        )
        self.assertEqual(summary["physical"]["tests_this_quarter"], 0)
        self.assertEqual(summary["outside_pilot"][0]["hardware_id"], "1234:ABCD")
        self.assertEqual(summary["pilot_priority"][0]["requesting_owners"], 1)
        self.assertEqual(summary["pilot_priority"][0]["available_owners"], 1)

    def test_waiting_request_can_be_resolved_only_for_the_same_build_and_function(self):
        report = sample()
        report["devices"] = report["devices"][:1]
        device = report["devices"][0]
        device["results"] = {"rpm": "requested"}
        self.store(report)
        self.store(report, build=2)
        device["results"] = {"sensors": "works"}
        self.store(report)
        self.assertEqual(
            self.summary()["owner_reports"]["all_requested_functions_work"]["count"], 0
        )
        device["results"] = {"rpm": "works"}
        self.store(report)
        self.assertEqual(
            self.summary()["owner_reports"]["all_requested_functions_work"],
            {"count": 1, "sample": 2, "percent": 50.0},
        )
        device["results"] = {"rpm": "failed"}
        self.store(report)
        self.assertEqual(
            self.summary()["owner_reports"]["all_requested_functions_work"]["count"], 0
        )

    def test_timeouts_and_recovery_times_have_separate_owner_samples(self):
        report = sample()
        report["devices"] = report["devices"][1:2]
        device = report["devices"][0]
        for owner, result, duration in [
            (10, "failed", 6),
            (10, "failed", 30),
            (10, "works", 2),
            (20, "works", 0),
            (30, "works", 8),
        ]:
            device["results"] = {"reconnect": result}
            device["seconds"] = {"reconnect": duration}
            self.store(report, owner=owner)
        (row,) = self.summary()["owner_reports"]["rows"]
        self.assertEqual(
            row["timings"]["works"], {"sample": 2, "median_seconds": 4, "longest_seconds": 8}
        )
        self.assertEqual(
            row["timings"]["failed"], {"sample": 1, "median_seconds": 30, "longest_seconds": 30}
        )

    def test_import_command_checks_duplicates_and_separates_platforms(self):
        report = sample()
        source = self.path.with_suffix(".json")
        flags = (
            "--archive",
            self.path,
            "--owner",
            456123,
            "--build",
            1,
            "--tested-on",
            "2024-03-31",
            "--reviewed",
            "--consent",
        )
        for os in ["linux", "windows"]:
            report["platform"] = os
            source.write_text(json.dumps(report), encoding="utf-8")
            self.assertTrue(json.loads(command("import", source, *flags).stdout)["stored"])
            self.assertTrue(json.loads(command("import", source, *flags).stdout)["duplicate"])
        stats = json.loads(
            command("summary", "--archive", self.path, "--quarter", "2024-Q1").stdout
        )
        self.assertEqual(stats["owner_reports"]["owners"], 1)
        self.assertEqual(stats["owner_reports"]["all_requested_functions_work"]["sample"], 2)
        self.assertEqual(stats["owner_reports"]["oldest_days"], 0)
        self.assertFalse(any(row["requesting_owners"] > 1 for row in stats["pilot_priority"]))

    def test_held_identity_never_promoted_by_votes(self):
        report = sample()
        report["devices"] = [dict(report["devices"][3], hardware_id="0416:C345")]
        for n in range(1, 5):
            self.store(report, owner=n)
        stats = self.summary()
        held = [row for row in stats["pilot_priority"] if row["hardware_id"] == "0416:C345"]
        self.assertEqual(held[0]["requesting_owners"], 4)
        self.assertTrue(all(row["group"] == "Hold" for row in stats["pilot_priority"][-4:]))


class Pilot(unittest.TestCase):
    def test_matrix_write_is_an_explicit_utf8_copy_of_stdout(self):
        display = command("matrix")
        self.assertEqual(display.returncode, 0)
        with tempfile.TemporaryDirectory() as folder, patch("report.PILOT", Path(folder)):
            destination = Path(folder) / "pilot-matrix.csv"
            args = parser().parse_args(["matrix", "--write"])
            self.assertEqual(run(args)["cases"], 34)
            self.assertEqual(destination.read_bytes(), display.stdout)

    def test_committed_csv_matches_checklist_and_only_explicit_physical_links_count(self):
        reviews = registry()
        plans = MODELS[1]
        runs = pilot_runs(plans, reviews)
        self.assertEqual(
            matrix_csv(plans, runs), (PILOT / "pilot-matrix.csv").read_text(encoding="utf-8")
        )
        empty = list(csv.DictReader(io.StringIO(matrix_csv(plans, {}))))
        self.assertEqual(len(empty), 34)
        self.assertEqual(
            {(r["Identifier"], r["Test platform"].lower()) for r in empty},
            {(key, platform) for key in plans for platform in PLATFORMS},
        )
        self.assertTrue(all(row["Test state"] == "Unrun" for row in empty))
        mapping = {"schema_version": 1, "test_ids": ["unit"]}
        with self.assertRaises(Invalid):
            pilot_runs(plans, [physical("unit", kind="historical")], mapping)
        with self.assertRaises(Invalid):
            pilot_runs(plans, [physical("unit", model="Different")], mapping)
        with self.assertRaises(Invalid):
            pilot_runs(plans, [physical("unit", hardware_id="0416:C345")], mapping)
        valid = pilot_runs(plans, [physical("unit", firmware="=FORMULA()")], mapping)
        self.assertEqual(len(valid), 1)
        self.assertIn("'=FORMULA()", matrix_csv(plans, valid))

    def test_quarter_boundaries_and_empty_denominators(self):
        self.assertEqual(quarter_range("2024-Q1", date(2024, 2, 29)), (START, date(2024, 2, 29)))
        self.assertEqual(quarter_range("2024-Q1", date(2024, 4, 1)), (START, END))
        with self.assertRaises(Invalid):
            quarter_range("2024-Q2", END)
        data = physical_rows(
            [physical("old", kind="historical", date=None), physical("prior", date="2023-12-31")],
            START,
            END,
        )
        self.assertEqual(data["undated_historical"], 1)
        self.assertEqual(data["physical_through_period_end"]["oldest_days"], 91)
        self.assertIsNone(data["verified_live_lighting"]["percent"])

    def test_matrix_records_exact_day_interface_zero_and_multiple_outcomes(self):
        plans = MODELS[1]
        records = [
            physical(
                "first",
                usb_interface=0,
                results={"reconnect": "failed"},
                limitations=["Timed out."],
            ),
            physical(
                "later",
                usb_interface=2,
                date="2024-02-05",
                results={"reconnect": "works"},
                limitations=[],
            ),
        ]
        runs = pilot_runs(plans, records, {"schema_version": 1, "test_ids": ["first", "later"]})
        rows = csv.DictReader(io.StringIO(matrix_csv(plans, runs)))
        (recorded,) = [r for r in rows if r["Test state"] == "Recorded"]
        self.assertEqual(recorded["Physical test IDs"], "first | later")
        self.assertEqual(recorded["Test date"], "2024-02-01 | 2024-02-05")
        self.assertEqual(recorded["USB interface"], "0 | 2")
        self.assertEqual(recorded["reconnect"], "failed | works")
        self.assertEqual(recorded["Observed limitations"], "Timed out. | none recorded")

    def test_fan_control_requires_same_record_and_conflicts_are_visible(self):
        controls = {"fan_control": "works", "rpm": "works"}
        records = [
            physical("cooling", results=controls, fan_target="shared"),
            physical("second", results={"restore": "works", "live_effects": "works"}),
            physical("issue", results={"live_effects": "failed", "reconnect": "failed"}),
            physical(
                "linux",
                platform="linux",
                results={
                    **controls,
                    "restore": "works",
                    "live_effects": "works",
                    "reconnect": "works",
                },
                fan_target="shared",
            ),
            physical("another", revision="B", results={"live_effects": "partial"}),
        ]
        data = physical_rows(records, START, END)
        self.assertEqual(data["tests_this_quarter"], 5)
        self.assertEqual(data["exact_scopes_this_quarter"], 3)
        self.assertEqual(data["usable_fan_control"], {"count": 1, "sample": 2, "percent": 50.0})
        self.assertEqual(data["verified_live_lighting"], {"count": 1, "sample": 3, "percent": 33.3})
        self.assertEqual(data["reconnect_failures"]["percent"], 50.0)


if __name__ == "__main__":
    unittest.main()
