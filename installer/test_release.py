#!/usr/bin/env python3
"""Offline checks for the release workflow, including clients installed before Linux support."""

import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("release", Path(__file__).with_name("release.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class PackageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        pe = bytearray(256)
        pe[:2] = b"MZ"
        pe[60:64] = (128).to_bytes(4, "little")
        pe[128:134] = b"PE\0\0\x64\x86"
        pe[150] = 2
        pe[152:154] = b"\x0b\x02"
        for platform in ("windows", "linux"):
            folder = self.root / platform
            folder.mkdir()
            *assets, manifest = release.files_for(platform)
            lines = []
            for name in assets:
                path = folder / name
                data = {".exe": pe, ".deb": b"!<arch>\ndebian-binary", ".rpm": b"\xed\xab\xee\xdb",
                        ".gz": b"\x1f\x8b", ".zip": b"PK\x03\x04"}[path.suffix]
                path.write_bytes(data)
                lines.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")
            (folder / manifest).write_text("".join(lines), encoding="ascii")

    def test_isolated_manifests(self):
        for platform in ("windows", "linux"):
            release.check_packages(platform, self.root / platform)
        (self.root / "linux" / "Airglow.exe").write_bytes(b"MZ")
        with self.assertRaisesRegex(ValueError, "unexpected files"):
            release.check_packages("linux", self.root / "linux")

    def test_no_linux_file_in_windows_updater(self):
        path = self.root / "windows" / "Airglow.exe"
        path.write_bytes(b"\x7fELF" + bytes(512))
        with self.assertRaisesRegex(ValueError, "Invalid executable"):
            release.check_packages("windows", self.root / "windows")

    def test_wrong_digest_aborts(self):
        path = self.root / "windows" / "SHA256SUMS.txt"
        path.write_text(path.read_text().replace("Airglow.exe", "wrong.exe"))
        with self.assertRaisesRegex(ValueError, "manifest"):
            release.check_packages("windows", self.root / "windows")


class PublishTests(unittest.TestCase):
    def simulate(self, version, bad_upload=False):
        drafts = {}
        changes = []
        latest = "v3.3.0"
        packages = {platform: {n: "a" * 64 for n in release.files_for(platform)}
                    for platform in ("windows", "linux")}

        def request(path, method="GET", **data):
            nonlocal latest
            if path == "releases/latest":
                return {"tag_name": latest}
            if method == "POST":
                key = len(drafts) + 1
                self.assertTrue(data["draft"])
                self.assertEqual(data["make_latest"], "false")
                tag = data["tag_name"]
                platform = "linux" if tag.startswith("linux-v") else "windows"
                assets = [{"name": n, "state": "uploaded", "digest": "sha256:" + digest,
                           "browser_download_url": f"https://github.com/{release.REPO}/releases/download/{tag}/{n}"}
                          for n, digest in packages[platform].items()]
                if bad_upload and platform == "windows":
                    assets[0]["digest"] = "sha256:" + "0" * 64
                drafts[f"releases/{key}"] = dict(data, id=key, assets=assets, html_url=tag)
                return drafts[f"releases/{key}"]
            item = drafts[path]
            if method == "PATCH":
                self.assertEqual(len(drafts), 2)
                changes.append((item["tag_name"], data["prerelease"], data["make_latest"]))
                item.update(data)
                if data["make_latest"] == "true":
                    latest = item["tag_name"]
            return item

        with (patch.object(release, "VERSION", version), patch.object(release, "resolve", return_value="abc"),
              patch.object(release, "notes", return_value="notes"), patch.object(release, "api", request),
              patch.object(release.subprocess, "run") as upload):
            if bad_upload:
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    release.publish(packages)
            else:
                release.publish(packages)
            self.assertEqual(upload.call_count, 2)
        return changes, latest

    def test_beta_does_not_change_default_windows_download(self):
        changes, latest = self.simulate("3.4.0-beta.1")
        self.assertEqual(changes, [("linux-v3.4.0-beta.1", True, "false"),
                                   ("v3.4.0-beta.1", True, "false")])
        self.assertEqual(latest, "v3.3.0")

    def test_only_stable_windows_can_own_latest(self):
        changes, latest = self.simulate("3.4.0")
        self.assertEqual(changes, [("linux-v3.4.0", False, "false"), ("v3.4.0", False, "true")])
        self.assertEqual(latest, "v3.4.0")

    def test_incomplete_windows_upload_blocks_both(self):
        self.assertEqual(self.simulate("3.4.0-beta.1", bad_upload=True), ([], "v3.3.0"))


if __name__ == "__main__":
    unittest.main()
