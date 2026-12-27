"""Offline metadata and test-extraction checks. See check.py for C++ replay."""

import copy
import json
import unittest
from unittest.mock import patch

from . import check


class LogitechTests(unittest.TestCase):
    def setUp(self):
        self.data = json.loads(check.REGISTRY.read_text(encoding="utf-8"))

    def test_exact_device_groups_and_revision(self):
        rows = check.validate_registry(self.data)
        self.assertEqual(len(rows), 20)
        self.assertEqual(sum(r["product_id"] in check.MICE for r in rows), 3)
        self.assertEqual(sum("8081" in r["lighting"] for r in rows), 10)
        self.assertEqual(sum("8080" in r["lighting"] for r in rows), 8)
        for key, value in [("schema", "other"), ("vendor_id", "FFFF"),
                           ("detector", "unknown"), ("openrgb_revision", "main")]:
            with self.subTest(field=key), self.assertRaises(ValueError):
                check.validate_registry({**self.data, key: value})

    def test_no_wildcards_duplicates_or_silent_protocol_substitutions(self):
        for key, value in [("product_id", "*"), ("product_id", "C096"),
                           ("product_id", "C095 "), ("product_id", "FFFF"),
                           ("lighting", ["8080"]), ("lighting", ["8071", "8081"])]:
            data = copy.deepcopy(self.data)
            row = next(r for r in data["devices"] if r["product_id"] == "C095")
            row[key] = value
            with self.subTest(value=value), self.assertRaises(ValueError):
                check.validate_registry(data)
        rows = self.data["devices"]
        for changed in [rows[:-1], [*rows, rows[0]]]:
            with self.assertRaises(ValueError):
                check.validate_registry({**self.data, "devices": changed})

    def test_gate_requires_exact_pinned_predicate_and_initialize_call(self):
        gate = "caps.has_zone_effects || caps.has_perkey"
        code = f"if({gate})\n    {{\n        controller->Initialize();"
        self.assertEqual(check.detector_gate(code), gate)
        for fragment in ["", code + code, code.replace("Initialize", "Probe"),
                         code.replace(gate, gate + " || caps.has_perkey_8080")]:
            with self.subTest(fragment=fragment), self.assertRaises(ValueError):
                check.detector_gate(fragment)

    def test_replay_requires_offline_opt_in_before_opening_archive(self):
        with patch.dict(check.os.environ, {"AIRGLOW_NO_HARDWARE": "0"}):
            with self.assertRaisesRegex(ValueError, "AIRGLOW_NO_HARDWARE"):
                check.run(None)
