"""Fast checks for CI. Full detector replay uses check.py and the locked archive."""

import copy
import json
import unittest

from . import check


class RegistryTests(unittest.TestCase):
    def setUp(self):
        self.data = json.loads(check.REGISTRY.read_text(encoding="utf-8"))

    def test_exact_devices_and_corrections(self):
        rows = check.validate_registry(self.data)
        self.assertEqual(len(rows), 13)
        self.assertEqual(sum(r["layout_patch"] for r in rows), 12)
        self.assertEqual(sum(check.VECTORS.values()), 1056)
        # Keychron's ISO encoder PID differs from the upstream constant's name.
        q6 = next(r for r in rows if r["product_id"] == "0163")
        self.assertEqual(q6["model"], "Keychron Q6 ISO knob")
        self.assertEqual(q6["upstream_id"], "KEYCHRON_Q6_ANSI_0163_PID")

    def test_wrong_registration_rejected(self):
        for key, value in [("schema", "other"), ("vendor_id", "FFFF"), ("usage_page", "0001"),
                           ("usage", "0006"), ("detector", "unknown"), ("openrgb_revision", "main")]:
            with self.subTest(field=key), self.assertRaises(ValueError):
                check.validate_registry({**self.data, key: value})

    def test_no_wildcards_extra_variants_or_missing_rows(self):
        for change in ["*", "FFFF", "0106", "0111", "0107 "]:
            data = copy.deepcopy(self.data)
            data["devices"][0]["product_id"] = change
            with self.subTest(change=change), self.assertRaises(ValueError):
                check.validate_registry(data)
        rows = self.data["devices"]
        for changed in [rows[:-1], [*rows, rows[0]]]:
            with self.assertRaises(ValueError):
                check.validate_registry({**self.data, "devices": changed})

    def test_reject_bad_symbols_and_layout_flags(self):
        for key, value in [("upstream_id", "HID_PID_ANY"), ("upstream_id", "0x0107"),
                           ("upstream_id", "KEYCHRON_Q0_PID"), ("layout_patch", False),
                           ("layout_patch", 1)]:
            data = copy.deepcopy(self.data)
            data["devices"][0][key] = value
            with self.subTest(value=value), self.assertRaises(ValueError):
                check.validate_registry(data)

    def test_numeric_id_must_match_the_compiled_source_symbol(self):
        rows = self.data["devices"]
        header = "\n".join(f"#define {r['upstream_id']} 0x{r['product_id']}" for r in rows)
        path = check.KEYCHRON + check.PREFIX + "_Devices.h"
        self.assertEqual(check.validate(self.data, {path: header}), rows)
        with self.assertRaises(ValueError):
            check.validate(self.data, {path: header.replace("0x0107", "0x0106")})
