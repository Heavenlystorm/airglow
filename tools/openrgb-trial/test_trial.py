"""Small offline regression tests. No OpenRGB sources, compiler or controller required."""

from pathlib import Path
import runpy
import tempfile
from types import SimpleNamespace
import unittest

import linux_rules
import ownership as managed


class TrialTests(unittest.TestCase):
    def test_release_pins(self):
        actual = managed.release_pins()
        self.assertEqual(actual["linux_source"], managed.STABLE)
        self.assertEqual(actual["linux_hidapi"], managed.HIDAPI)
        with tempfile.TemporaryDirectory() as work:
            scratch = Path(work)
            lock = Path("crates/airglow-setup/payload.lock.json")
            builder = Path("installer/linux/build-bridge.sh")
            guard = Path("installer/linux/prepare-bridge.py")
            packager = Path("installer/linux/build.py")
            for path in (lock, builder, guard, packager):
                (scratch / path).parent.mkdir(exist_ok=True, parents=True)
                (scratch / path).write_bytes((managed.CATALOG.parent / path).read_bytes())
            self.assertEqual(managed.release_pins(scratch), actual)
            mutations = [
                (lock, managed.WINDOWS_URL, "https://example.org/" + managed.WINDOWS_URL.split("/", 3)[3]),
                (lock, managed.WINDOWS_DIGEST, "f" * 64),
                (builder, managed.STABLE, "f" * 40),
                (builder, managed.HIDAPI, "f" * 40),
                (guard, managed.SPLIT, "different"),
                (guard, managed.BRIDGE_DIGEST, "f" * 64),
                (packager, managed.STABLE, "f" * 40),
                (packager, managed.HIDAPI, "f" * 40),
            ]
            for name, old, new in mutations:
                with self.subTest(path=name, old=old):
                    path = scratch / name
                    original = path.read_text(encoding="utf-8")
                    path.write_text(original.replace(old, new), encoding="utf-8")
                    with self.assertRaises(ValueError):
                        managed.release_pins(scratch)
                    path.write_text(original, encoding="utf-8")

    def test_native_ownership(self):
        native, _ = managed.native_data()
        self.assertEqual(len(native), 23)
        self.assertEqual((native["1E71:2022"]["rgb"], native["1E71:2022"]["pwm"]), (5, 5))
        with self.assertRaisesRegex(ValueError, "Unreviewed candidate"):
            managed.split({managed.DETECT: "modified"}, [])
        with self.assertRaisesRegex(ValueError, "Unexpected new native"):
            managed.policy([], managed.HIGHLIGHTS | managed.OWNED)
        rows = [SimpleNamespace(label="shared", key=k) for k in ("0416:C345", "1234:5678")]
        with self.assertRaisesRegex(ValueError, "affect existing"):
            managed.policy(rows, managed.HIGHLIGHTS)

    def test_driver_only_review_cannot_accept_a_missing_or_reduced_baseline(self):
        with self.assertRaisesRegex(ValueError, "complete baseline"):
            linux_rules.packaged_ids(None, set())
        with tempfile.TemporaryDirectory() as work:
            baseline = Path(work) / "baseline.txt"
            baseline.write_text('#  Test controller\nSUBSYSTEMS=="usb|hidraw", '
                                'ATTRS{idVendor}=="1234", ATTRS{idProduct}=="0100", '
                                'TAG+="uaccess"\n', encoding="ascii")
            with self.assertRaisesRegex(ValueError, "differs from published"):
                linux_rules.packaged_ids(baseline, set(managed.native_data()[0]))

    def test_permission_filter(self):
        native = set(managed.native_data()[0])
        positive = [f'SUBSYSTEMS=="usb|hidraw", ATTRS{{idVendor}}=="1234", '
                    f'ATTRS{{idProduct}}=="{pid:04x}", TAG+="uaccess"' for pid in range(1, 1002)]
        rejected = [
            'KERNEL=="i2c-[0-99]*", TAG+="uaccess"',
            'KERNEL=="port", TAG+="uaccess"',
            'SUBSYSTEMS=="usb|hidraw", ATTRS{idVendor}=="5678", TAG+="uaccess"',
            positive[0].replace('usb|hidraw', 'serial|hidraw'),
            positive[0].replace('"0001"', '"****"'),
            positive[0].replace('"1234"', '"8888"') + ', RUN+="/bin/false"',
        ]
        raw = "\n".join(["#  Example", *positive, *rejected, positive[0]])
        labels, exact, skipped = linux_rules.inventory(raw)
        self.assertEqual(labels["1234:0001"], {"Example"})
        self.assertEqual(len(labels), 1001)
        self.assertEqual(len(exact), 1002)
        self.assertEqual(skipped, len(rejected))
        usb_rules = runpy.run_path(str(linux_rules.INSTALLER))["usb_rules"]
        pairs = linux_rules.filtered(usb_rules, raw, native, native | set(labels))
        self.assertEqual(len(pairs), 1024)
        self.assertNotIn("8888:0001", pairs)
        with self.assertRaisesRegex(ValueError, "Unexpected OpenRGB device list"):
            linux_rules.filtered(usb_rules, "\n".join(rejected), native, native)


if __name__ == "__main__":
    unittest.main()
