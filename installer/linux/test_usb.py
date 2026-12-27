#!/usr/bin/env python3
"""Test the USB packager and validate a built .deb without applying any rules.

Use --host-only for the offline tests. They need no package, udev or hardware.
"""

import argparse
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("linux_builder", Path(__file__).with_name("build.py"))
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)

# The CI host receives a .deb without the builder's upstream checkout. Freeze
# the 1,189 legacy pairs from 3.4.1 (OpenRGB 8e16de2 and hardware/native.json).
# On a reviewed pin/native change, independently filter --print-udev-rules for
# exact VID:PID pairs and union with the native IDs. Review the diff, then hash
# the sorted unique lowercase pairs as ASCII, one LF per pair (including last).
LEGACY_SHA256 = "66918a9f40b656e6781fe5245e3c7f6fd1f3f872304a96821913c9483e7c742a"


def id_digest(pairs):
    return hashlib.sha256("".join(pair + "\n" for pair in sorted(pairs)).encode("ascii")).hexdigest()


def check(ok, message):
    if not ok:
        raise ValueError(message)


def check_hid(lines, pair, interface=None, optional=False):
    a, b = pair.split(":")
    prefix = 'ACTION=="add|change", ' if optional else ""
    num = f'ATTRS{{bInterfaceNumber}}=="{interface:02x}", ' if interface is not None else ""
    check(lines == [
        prefix + f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{a}", ATTRS{{idProduct}}=="{b}", '
        f'ENV{{.AIRGLOW_HID}}="{pair}"',
        prefix + f'SUBSYSTEM=="hidraw", ENV{{.AIRGLOW_HID}}=="{pair}", ATTRS{{bInterfaceClass}}=="03", '
        f'ATTRS{{bInterfaceProtocol}}=="00", {num}TAG+="uaccess"',
    ], f"Unexpected HID-only rule for {pair}")


def inspect_rules(tree, legacy_digest):
    opt = tree / "opt/airglow"
    ids = (opt / "usb-ids").read_text(encoding="ascii").splitlines()
    rules = tree / "usr/lib/udev/rules.d/70-airglow-usb.rules"
    check(rules.is_file() and not rules.is_symlink(), "Invalid active rule file")
    lines = rules.read_text(encoding="ascii").splitlines()
    check(len(ids) >= 1000 and ids == sorted(set(ids)), "Missing or duplicate product IDs")
    extra = (opt / "hidraw-only-ids").read_text(encoding="ascii").splitlines()
    check(extra and extra == sorted(set(extra)) and set(extra) <= set(ids), "Invalid HID-only IDs")
    direct, optional = builder.usb_review((opt / "usb-review.json").read_text(encoding="utf-8"))
    check(sorted(direct) == extra and optional and optional.isdisjoint(ids), "Inconsistent USB access")
    check(id_digest(set(ids) - set(extra)) == legacy_digest,
          "Legacy USB permissions changed. Review the backend pin and native ID diff before updating LEGACY_SHA256.")
    check(len(lines) == 4 + 2 * len(ids), "Unexpected number of access rules")
    check(lines[0].startswith("#") and not lines[0].endswith("\\") and lines[1:3] == [
        'ACTION!="add|change", GOTO="airglow_end"',
        'SUBSYSTEM!="hidraw|usb", GOTO="airglow_end"',
    ] and lines[-1] == 'LABEL="airglow_end"', "Missing USB or event filter")
    cursor = 3
    for pair in ids:
        check(re.fullmatch(r"[a-f0-9]{4}:[a-f0-9]{4}", pair), f"Unexpected USB ID {pair!r}")
        vid, pid = pair.split(":")
        check(not {vid, pid}.intersection({"0000", "ffff"}), f"Placeholder ID {pair}")
        if pair in direct:
            check_hid(lines[cursor:cursor + 2], pair, direct[pair])
            cursor += 2
            continue
        check(lines[cursor] ==
              f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{vid}", ATTRS{{idProduct}}=="{pid}", TAG+="uaccess"',
              f"Invalid HID match for {pair}")
        cursor += 1
        check(lines[cursor] ==
              f'SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", ATTR{{idVendor}}=="{vid}", '
              f'ATTR{{idProduct}}=="{pid}", TAG+="uaccess"', f"Invalid USB match for {pair}")
        cursor += 1
    check(cursor == len(lines) - 1, "Extra permission entries")
    templates = opt / "optional-usb"
    paths = []
    for pair in sorted(optional):
        path = templates / ("70-airglow-" + pair.replace(":", "-") + ".rules")
        check(path.is_file() and not path.is_symlink(), f"Missing template for {pair}")
        body = path.read_text(encoding="ascii").splitlines()
        check(body and body[0].startswith("# ") and body[0].endswith("--usb-setup " + pair + "."),
              f"Missing opt-in instructions for {pair}")
        check_hid(body[1:], pair, optional=True)
        paths.append(path)
    check(set(paths) == set(templates.iterdir()), "Unexpected interfaces in templates")
    active = {path for base in ("etc", "run", "lib", "usr/lib", "usr/local/lib")
              for path in (tree / base / "udev/rules.d").glob("*.rules")}
    check(active == {rules}, "Unexpected active rule file")
    return ids, rules, paths


def verify(tree):
    ids, rules, paths = inspect_rules(tree, LEGACY_SHA256)
    subprocess.run(["udevadm", "verify", rules, *paths], check=True)
    print(f"Verified {len(ids)} USB pairs across {len({x[:4] for x in ids})} vendor IDs")


# Independent Linux receipt examples. The interface and path are part of the
# grant. E.g. the Rival mouse must never match its other vendor interface.
DIRECT = [
    ("03F0:028E", "battery-query", 2, 0), ("03F0:048E", "battery-query", 2, 0),
    ("0C70:F00E", "passive-telemetry", None, 0), ("0C70:F010", "passive-telemetry", None, 0),
    ("0C70:F012", "passive-telemetry", None, 0), ("3904:F001", "passive-telemetry", None, 0),
    ("0CF2:A106", "fixed-color", 1, 4), ("1E71:201D", "fixed-color", 0, 4),
    ("1038:1870", "volatile-zones", 3, 3),
    ("041E:3247", "profile-light-switch", 4, 0),
    ("258A:2024", "battery-query", 2, 0), ("264A:2329", "status-query", 0, 0),
    *((f"1E71:{pid}", "status-query", 1, 0) for pid in ("3008", "300C", "300E", "3014")),
    *((f"264A:{pid}", "direct-color", 0, 5) for pid in ("232C", "232D", "232E", "233A")),
]
NO_GRANT = [
    ("0416:7395", "lianli-fan-snapshot", 1, 0),
    ("0C70:F00F", "identity-only", None, 0), ("1532:0F3C", "hwmon", 0, 0),
    ("0B05:1988", "hwmon", None, 0), ("1532:0083", "openrazer-battery", None, 0),
    ("1532:0096", "openrazer-scroll-color", None, 1), ("1532:02B0", "openrazer-static", None, 1),
    ("1E7D:2D5F", "eruption-battery-broadcast", None, 0), ("1B1C:0A51", "headset-sysfs", None, 0),
]


def catalog(name):
    return json.loads((ROOT / "hardware" / (name + ".json")).read_text(encoding="utf-8"))


def probe_rows():
    for name in ("keychron", "logitech"):
        registry = catalog(name)
        for device in registry["devices"]:
            requirement = ("Requires a positive Keychron RGB firmware handshake and a nonempty LED layout."
                           if name == "keychron" else device["note"])
            yield dict(id=registry["vendor_id"] + ":" + device["product_id"], model=device["model"],
                       path="openrgb-feature-probe", detector=registry["detector"], requirement=requirement,
                       hidraw=False, linux_access="optional-per-product")


def upstream(pair):
    vid, pid = pair.split(":")
    return (f'SUBSYSTEMS=="usb|hidraw", ATTRS{{idVendor}}=="{vid}", '
            f'ATTRS{{idProduct}}=="{pid}", TAG+="uaccess"')


class UsbProfiles(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Exercise the real lower bound, case folding, duplicate detectors, and
        # a native product that is also listed by the backend.
        bridge = [f"ABCD:{number:04X}" for number in range(1000, 0, -1)]
        cls.raw = "\n".join(map(upstream, bridge + [bridge[0].lower(), "0B05:1867"])) + "\n"
        native = [row["id"].lower() for row in catalog("native")]
        cls.native = "\n".join(native) + "\n"
        cls.legacy = set(native) | {pair.lower() for pair in bridge}
        cls.hid = {pair.lower(): interface for pair, _, interface, _ in DIRECT}
        cls.hidraw = "\n".join(reversed(cls.hid)) + "\n"
        cls.probes = list(probe_rows())

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.tree = Path(temp.name)
        self.opt = self.tree / "opt/airglow"
        self.rows = {r["id"]: r.copy() for r in self.probes}
        for product, path, interface, ports in DIRECT + NO_GRANT:
            charge = path in ("battery-query", "openrazer-battery", "eruption-battery-broadcast")
            self.rows[product] = dict(id=product, model=f"Fixture {product}", path=path,
                                      interface=interface, ports=ports, hidraw=product.lower() in self.hid,
                                      local_lhm=False, charge=charge)
        self.review = dict(schema="airglow.usb-review.v1", platform="linux", app_version=builder.VERSION,
                           physical_tests_inferred=False, devices=list(self.rows.values()))

    def stage(self, tree=None, **overrides):
        args = dict(raw=self.raw, native=self.native, hidraw=self.hidraw, review=json.dumps(self.review))
        args.update(overrides)
        with patch("subprocess.Popen", side_effect=AssertionError("USB rule generation invoked a process")):
            return builder.install_usb_rules(self.tree if tree is None else tree, **args)

    def rejected(self, **inputs):
        # Isolate cases so a rejected input that left files behind cannot mask
        # a failure (or create a false failure) for a subsequent receipt.
        with tempfile.TemporaryDirectory(dir=self.tree) as folder:
            target = Path(folder)
            with self.assertRaises(ValueError):
                self.stage(tree=target, **inputs)
            self.assertEqual(list(target.iterdir()), [], "Partial permissions left behind on failure")

    def test_refresh_hooks_in_both_formats(self):
        def fake_packager(tool, *args):
            self.assertIn(tool, ("dpkg-deb", "rpmbuild"))
            if tool == "rpmbuild":
                dest = self.tree / "rpmbuild/RPMS"
                dest.mkdir()
                (dest / "dummy.rpm").touch()

        stage = self.tree / "stage"
        with patch.object(builder, "set_format"), patch.object(builder, "output", return_value="1"), \
                patch.object(builder, "run", side_effect=fake_packager):
            builder.build_rpm(stage, self.tree)
            builder.build_deb(stage, self.tree)
        install = (stage / "DEBIAN/postinst").read_text()
        remove = install.replace("/opt/airglow/usb-ids", "/run/airglow-uninstall.ids")
        self.assertNotEqual(install, remove)
        self.assertTrue((stage / "DEBIAN/postrm").read_text().endswith(remove))
        spec = (self.tree / "rpmbuild/airglow.spec").read_text()
        self.assertIn("%post\n" + install.replace("%", "%%") + "\n%preun", spec)
        self.assertIn(remove.replace("%", "%%") + "\n%files", spec)
        self.assertEqual(install, builder.refresh_script())
        self.assertNotIn("@HID_SCOPES@", install)
        self.assertEqual(re.findall(r"^ +([^ ]+)\) scope=(\w+) ;;$", install, re.M),
                         [(pair, "any" if num is None else f"{num:02x}")
                          for pair, num in sorted(self.hid.items())])

    def test_invalid_refresh_scope(self):
        for pair, number in (("0123:*", 1), ("0000:1234", 3), ("1038:1870", -1),
                             ("1038:1870", 256), ("1038:1870", True)):
            with self.subTest(pair=pair, number=number), \
                    patch.dict(builder.HID_GRANTS, {pair: ("volatile-zones", number, 3)}):
                with self.assertRaises(ValueError):
                    builder.refresh_script()
        with patch.object(builder, "HERE", self.tree):
            template = self.tree / "refresh-usb.sh"
            for content in ("", "        *) continue ;; # @HID_SCOPES@\n" * 2):
                template.write_text(content)
                with self.assertRaises(ValueError):
                    builder.refresh_script()

    def test_scoped_install_and_removal_events(self):
        sh = shutil.which("sh")
        if os.name == "nt" and not sh:
            self.skipTest("POSIX shell unavailable on Windows")
        self.assertIsNotNone(sh)
        # Windows filenames cannot contain colons. Use an equivalent separator
        # in the mock interface names and the corresponding shell glob only.
        sep = "@" if os.name == "nt" else ":"
        (self.tree / "fake-udev").mkdir()

        def device(index, pair):
            dev = self.tree / f"devices/1-{index}"
            dev.mkdir(parents=True)
            vid, pid = pair.split(":")
            (dev / "idVendor").write_bytes((vid + "\n").encode())
            (dev / "idProduct").write_bytes((pid + "\n").encode())
            (dev / "uevent").touch()
            return dev

        def node(dev, index, number, cls="03", protocol="00", event=True):
            iface = dev / f"{dev.name}{sep}1.{index}"
            target = iface / f"hid/hidraw/hidraw{index}"
            target.mkdir(parents=True)
            if event:
                (target / "uevent").touch()
            for name, value in (("Number", number), ("Class", cls), ("Protocol", protocol)):
                if value is not None:
                    (iface / ("bInterface" + name)).write_bytes((value + "\n").encode())
            return target

        legacy = device(1, "abcd:0001")
        fixed = device(2, "1038:1870")
        any_hid = device(3, "0c70:f00e")
        zero = device(4, "1e71:201d")
        expected = [legacy, node(legacy, 0, None, None, None), node(legacy, 1, "01", protocol="01"),
                    node(fixed, 3, "03"), node(any_hid, 0, "00"), node(any_hid, 1, "01"),
                    node(zero, 0, "00")]
        node(fixed, 1, "01")
        node(fixed, 2, None)
        node(fixed, 4, "03", protocol="01")
        node(any_hid, 2, "02", cls="ff")
        node(any_hid, 3, "03", protocol=None)
        node(any_hid, 4, "04", protocol="02")
        node(any_hid, 5, "05", event=False)
        node(any_hid, 6, "06", cls=None)
        node(zero, 1, "01")
        # A reviewed scope alone is insufficient without an active ID receipt.
        node(device(5, "03f0:048e"), 2, "02")
        for i, pair in enumerate([self.probes[0]["id"], self.probes[-1]["id"], "0C70:F00F"], 6):
            node(device(i, pair.lower()), 0, "00")

        # Never run udevadm. No program lookup, no host sysfs, no package
        # commands. Only shell builtins are available in this fixture.
        mocks = r"""
PATH=''
fake_udevadm() {
    [ "$*" = "control --reload-rules" ] || exit 91
    printf 'reload\n' >> events
}
fake_timeout() {
    [ "$#" = 6 ] && [ "$1 $2 $3 $4 $5" = "3s fake_udevadm trigger --action=change --settle" ] || exit 92
    printf '%s\n' "$6" >> events
}
grep() {
    [ "$1 $2" = "-Fqx -e" ] || exit 93
    while IFS= read -r candidate; do
        [ "$candidate" = "$3" ] && return 0
    done < "$4"
    return 1
}
"""
        install = builder.refresh_script()
        remove = install.replace("/opt/airglow/usb-ids", "/run/airglow-uninstall.ids")
        for script, receipt in ((install, "installed"), (remove, "removed")):
            with self.subTest(receipt=receipt):
                (self.tree / "events").write_bytes(b"")
                (self.tree / "installed").write_bytes(b"")
                (self.tree / receipt).write_bytes(b"abcd:0001\n1038:1870\n0c70:f00e\n1e71:201d\n")
                for src, dst in (("/sys/bus/usb/devices/", "devices/"), ("/run/udev", "fake-udev"),
                                 ("/opt/airglow/usb-ids", "installed"), ("/run/airglow-uninstall.ids", "removed"),
                                 ("/dev/null", "null"), ("udevadm", "fake_udevadm"),
                                 ("timeout", "fake_timeout"), ('"$dev"/*:*', f'"$dev"/*{sep}*')):
                    script = script.replace(src, dst)
                self.assertNotRegex(script, r"/(sys|run|opt|dev)/")
                env = {"SystemRoot": os.environ["SystemRoot"]} if os.name == "nt" else {}
                result = subprocess.run([sh, "-s"], cwd=self.tree, input=(mocks + script).encode(),
                                        env=env, capture_output=True, timeout=10)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((self.tree / "events").read_text().splitlines(),
                                 ["reload"] + [p.relative_to(self.tree).as_posix() for p in expected])

    def test_exact_default_grants_and_inert_templates(self):
        # Extra upstream tags are stripped. No wildcard, command, port or
        # serial-device rule may pass through the literal-pair filter.
        noise = [
            upstream("ABCD:0001") + ', TAG+="upstream"',
            upstream("AAAA:0001") + ', MODE="0666"',
            upstream("AAAA:0002") + ', RUN+="/bin/false"',
            upstream("AAAA:0003").replace('SUBSYSTEMS', 'SUBSYSTEM'),
            upstream("AAAA:00**"), upstream("AAAA:0004") + " # trailing text",
            'KERNEL=="i2c-*", TAG+="uaccess"', 'KERNEL=="port", MODE="0666"',
            'SUBSYSTEM=="tty", TAG+="uaccess"', 'SUBSYSTEM=="hidraw", TAG+="uaccess"',
        ]
        ids = self.stage(raw=self.raw + "\n".join(noise))
        expected = sorted(self.legacy | set(self.hid))
        self.assertEqual(ids.splitlines(), expected)
        self.assertEqual((self.opt / "hidraw-only-ids").read_text().splitlines(), sorted(self.hid))
        self.assertEqual(json.loads((self.opt / "usb-review.json").read_text(encoding="utf-8")), self.review)
        pairs, rules, templates = inspect_rules(self.tree, id_digest(self.legacy))
        self.assertEqual(pairs, expected)
        self.assertEqual(len(self.hid), 20)
        self.assertEqual([sum(r["id"].startswith(vid) for r in self.probes)
                          for vid in ("3434:", "046D:")], [13, 20])
        self.assertEqual({p.name for p in templates},
                         {"70-airglow-" + r["id"].lower().replace(":", "-") + ".rules" for r in self.probes})
        self.assertEqual(set(self.tree.rglob("*.rules")), {rules, *templates})
        lines = rules.read_text().splitlines()
        for pair, interface in self.hid.items():
            pos = 3 + 2 * pairs.index(pair)
            check_hid(lines[pos:pos + 2], pair, interface)
        self.assertFalse(any(pair.lower() in pairs for pair, *_ in NO_GRANT))

    def test_wrong_receipt_identity_or_shape(self):
        for changes in ({"schema": "airglow.usb-review.v2"}, {"platform": "windows"},
                        {"app_version": "wrong"}, {"physical_tests_inferred": True},
                        {"physical_tests_inferred": 0}, {"devices": None}, {"devices": []},
                        {"devices": [{}]}, {"devices": [None]}, {"extra_permission": True}):
            with self.subTest(changes=changes):
                self.rejected(review=json.dumps(self.review | changes))
        for malformed in ("", "[]", "null", "{}"):
            with self.subTest(malformed=malformed):
                self.rejected(review=malformed)

    def test_duplicate_fields_cannot_be_hidden_by_the_json_parser(self):
        receipt = json.dumps(self.review, separators=(",", ":"))
        for field in ('"platform":"linux"', '"id":"3434:0107"', '"hidraw":false'):
            with self.subTest(field=field):
                self.assertIn(field, receipt)
                self.rejected(review=receipt.replace(field, field + "," + field, 1))

    def test_bad_products_or_interface_claims(self):
        for pair, changes in (
            ("0416:7395", {"hidraw": True}), ("041E:3247", {"interface": 3}),
            ("1038:1870", {"interface": 2}), ("1038:1870", {"interface": None}),
            ("0CF2:A106", {"interface": True}), ("264A:232C", {"interface": False}),
            ("1E71:3008", {"interface": "1"}), ("1E71:3008", {"interface": 4}),
            ("0C70:F00E", {"interface": 0}), ("0C70:F00E", {"hidraw": 1}),
            ("0C70:F00E", {"ports": False}), ("0C70:F00E", {"model": "   "}),
            ("1E71:3014", {"charge": 0}), ("1038:1870", {"local_lhm": 1}),
            ("1E71:201D", {"ports": 5}), ("1532:0096", {"ports": True}),
            ("1532:0F3C", {"interface": None}), ("0C70:F00F", {"interface": 0}),
            ("264A:232C", {"path": "fixed-color"}), ("264A:232C", {"linux_access": "optional-per-product"}),
            ("0C70:F00F", {"path": "unknown"}), ("0C70:F00F", {"hidraw": 0}),
            ("0C70:F00F", {"id": "0C70:FFFF"}), ("0C70:F00F", {"id": "0000:1000"}),
            ("0C70:F00F", {"id": "0c70:f00f"}), ("0C70:F00F", {"id": "0C70:*"}),
            ("0C70:F00F", {"id": None}), ("0C70:F00F", {"id": "0C70:F00E"}),
        ):
            with self.subTest(product=pair, changes=changes), patch.dict(self.rows[pair], changes):
                self.rejected()

    def test_probes_require_the_reviewed_product_and_metadata(self):
        for pair in ("3434:0107", "046D:C095"):
            for changes in ({"id": pair[:5] + "FFFF"}, {"id": pair[:5] + "BEEF"},
                            {"id": "AAAA:0010"}, {"id": "../raw"}, {"hidraw": True},
                            {"path": "identity-only"}, {"linux_access": "installed"},
                            {"detector": "unknown"}, {"model": "other"}, {"requirement": ""},
                            {"interface": 1}):
                with self.subTest(pair=pair, changes=changes), patch.dict(self.rows[pair], changes):
                    self.rejected()
            rows = self.review["devices"]
            for changed in ([row for row in rows if row["id"] != pair], rows + [self.rows[pair]]):
                with self.subTest(pair=pair, count=len(changed)):
                    self.rejected(review=json.dumps(self.review | {"devices": changed}))

    def test_a_registry_for_another_backend_cannot_silently_grant_access(self):
        for name in ("keychron", "logitech"):
            for fields in ({"openrgb_revision": "0" * 40}, {"vendor_id": "DEAD"},
                           {"detector": "wrong"}, {"devices": []}):
                def changed_registry(family):
                    registry = catalog(family)
                    return registry | fields if family == name else registry

                with self.subTest(name=name, fields=fields):
                    with patch.object(builder, "catalog", changed_registry):
                        self.rejected()

    def test_an_extra_product_cannot_authorize_itself(self):
        rows = self.review["devices"]
        for pair in ("ABCD:BEEF", "0C70:F00F", "1532:0F3C"):
            other = [r for r in rows if r["id"] != pair]
            other.append(self.rows["0C70:F00E"] | {"id": pair})
            with self.subTest(pair=pair):
                self.rejected(review=json.dumps(self.review | {"devices": other}),
                              hidraw=self.hidraw + pair.lower() + "\n")
        # A matching omission in both outputs must fail just like an addition.
        self.rejected(review=json.dumps(self.review | {"devices": [r for r in rows if r["id"] != "1E71:3008"]}),
                      hidraw=self.hidraw.replace("1e71:3008\n", ""))

    def test_catalog_drift_duplicates_and_overlaps(self):
        for field, invalid in (
            ("native", ("", self.native + "abcd:beef\n", self.native + "0b05:1867\n",
                        self.native.replace("0b05:1867\n", ""), self.native.upper())),
            ("hidraw", ("", self.hidraw + "1038:1870\n", self.hidraw.upper(), self.hidraw + "aaaa:0001\n",
                        self.hidraw.replace("1038:1870\n", ""), self.hidraw + "abcd:0001\n",
                        self.hidraw + "0b05:1867\n", self.hidraw + "3434:0107\n")),
            ("raw", ("", self.raw + upstream("1038:1870"), self.raw + upstream("3434:0107"),
                     self.raw + upstream("046D:C095"))),
        ):
            for index, value in enumerate(invalid):
                with self.subTest(field=field, case=index):
                    self.rejected(**{field: value})

    def test_literal_placeholder_ids_are_invalid_even_in_the_low_level_filter(self):
        for bad in ("0000:abcd", "abcd:0000", "ffff:abcd", "abcd:ffff"):
            for raw, native in ((self.raw + upstream(bad), self.native), (self.raw, self.native + bad)):
                with self.subTest(bad=bad, origin="native" if raw == self.raw else "upstream"):
                    with self.assertRaises(ValueError):
                        builder.usb_rules(raw, native)

    def test_hid_filter_requires_the_exact_reviewed_interfaces(self):
        for ids, interfaces in (
            (self.hidraw, None), (None, self.hid),
            (self.hidraw, self.hid | {"1038:1870": 2}),
            (self.hidraw, self.hid | {"0cf2:a106": True}),
            (self.hidraw + "abcd:beef\n", self.hid | {"abcd:beef": 0}),
        ):
            with self.subTest(ids_missing=ids is None, interfaces=interfaces):
                with self.assertRaises(ValueError):
                    builder.usb_rules(self.raw, self.native, ids, interfaces)

    def test_injected_permissions_in_the_staged_tree(self):
        self.stage()
        digest = id_digest(self.legacy)
        _, rules, templates = inspect_rules(self.tree, digest)
        for path, before, after in (
            (rules, 'ATTRS{bInterfaceNumber}=="03", ', ""),
            (rules, 'ATTRS{bInterfaceProtocol}=="00"', 'ATTRS{bInterfaceProtocol}=="*"'),
            (rules, 'TAG+="uaccess"', 'MODE="0666"'),
            (templates[0], 'ACTION=="add|change", ', ""),
            (templates[0], 'TAG+="uaccess"', 'TAG+="uaccess", RUN+="/bin/false"'),
            (templates[0], 'ATTRS{bInterfaceClass}=="03", ', ""),
            (templates[0], 'ENV{.AIRGLOW_HID}=="', 'ENV{.AIRGLOW_HID}!="'),
        ):
            with self.subTest(path=path.name, change=before):
                original = path.read_text()
                self.assertIn(before, original)
                path.write_text(original.replace(before, after, 1))
                with self.assertRaises(ValueError):
                    inspect_rules(self.tree, digest)
                path.write_text(original)
        for folder in (templates[0].parent, rules.parent, self.tree / "etc/udev/rules.d"):
            with self.subTest(extra=folder):
                folder.mkdir(parents=True, exist_ok=True)
                extra = folder / "70-another.rules"
                extra.write_bytes(templates[0].read_bytes())
                with self.assertRaises(ValueError):
                    inspect_rules(self.tree, digest)
                extra.unlink()
        templates[0].write_bytes(templates[1].read_bytes())
        with self.assertRaises(ValueError):
            inspect_rules(self.tree, digest)

    def test_correlated_legacy_id_and_rule_changes(self):
        # A same-size replacement evades count checks. The generated rules
        # and both manifests are internally consistent.
        self.stage(raw=self.raw.replace(upstream("ABCD:0002"), upstream("AAAA:BE01")))
        with self.assertRaisesRegex(ValueError, "Legacy USB permissions changed"):
            inspect_rules(self.tree, id_digest(self.legacy))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host-only", action="store_true", help="skip package extraction and udevadm")
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(UsbProfiles)
    if not unittest.TextTestRunner().run(suite).wasSuccessful():
        raise SystemExit(1)
    if args.host_only:
        raise SystemExit(0)

    # CI runs the real parser after the host-only regressions.
    package, = (ROOT / "dist/linux").glob("*.deb")
    with tempfile.TemporaryDirectory() as work:
        subprocess.run(["dpkg-deb", "--extract", package, work], check=True)
        verify(Path(work))
