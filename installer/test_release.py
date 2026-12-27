#!/usr/bin/env python3
"""Offline checks for the release workflow, including clients installed before Linux support."""

import hashlib
import importlib.util
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("release", Path(__file__).with_name("release.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class GuideTests(unittest.TestCase):
    def test_guide_sizes_are_checked_on_both_rpm_header_formats(self):
        bundle = runpy.run_path(str(Path(__file__).parent / "linux/source-bundle.py"))
        verify = bundle["verify_package_guides"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("docs", "installer", "deb/usr/share/doc/airglow"):
                (root / name).mkdir(parents=True)
            (root / "installer/public-guides.txt").write_bytes(b"GUIDE.md\n")
            deb = root / "deb/usr/share/doc/airglow"
            (root / "docs/GUIDE.md").write_bytes(b"Hello")
            (root / "LICENSE").write_bytes(b"MIT")
            (deb / "GUIDE.md").write_bytes(b"Hello")
            (deb / "copyright").write_bytes(b"MIT")
            rpm = root / "example.rpm"

            def listing(long_only, size):
                # Old RPM headers expose a synthesized LONGFILESIZES tag. New
                # headers can have no FILESIZES array at all.
                def output(tool, mode, option, fmt, package):
                    self.assertEqual((tool, mode, option, package), ("rpm", "-qp", "--qf", rpm))
                    field = size if not long_only or "%{LONGFILESIZES}" in fmt else "(none)"
                    return (f"/usr/share/doc/airglow/GUIDE.md\t{field}\n"
                            "/usr/share/doc/airglow/copyright\t3")
                return output

            for long_only in (False, True):
                verify(root, root / "deb", rpm, listing(long_only, 5))
                with self.assertRaises(ValueError):
                    verify(root, root / "deb", rpm, listing(long_only, 6))
            (deb / "GUIDE.md").write_bytes(b"World")
            with self.assertRaises(ValueError):
                verify(root, root / "deb", rpm, listing(True, 5))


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
    def simulate(self, version, bad_upload=False, windows_beta=None):
        drafts = {}
        changes = []
        latest = "v3.3.0"
        expected = ("windows",) if version == windows_beta else ("linux", "windows")
        with patch.object(release, "VERSION", version):
            packages = {platform: {n: "a" * 64 for n in release.files_for(platform)}
                        for platform in expected}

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
                self.assertIn(platform, expected, f"Unexpected draft for {tag}")
                assets = [{"name": n, "state": "uploaded", "digest": "sha256:" + digest,
                           "browser_download_url": f"https://github.com/{release.REPO}/releases/download/{tag}/{n}"}
                          for n, digest in packages[platform].items()]
                if bad_upload and platform == "windows":
                    assets[0]["digest"] = "sha256:" + "0" * 64
                drafts[f"releases/{key}"] = dict(data, id=key, assets=assets, html_url=tag)
                return drafts[f"releases/{key}"]
            item = drafts[path]
            if method == "PATCH":
                self.assertEqual(len(drafts), len(expected))
                changes.append((item["tag_name"], data["prerelease"], data["make_latest"]))
                item.update(data)
                if data["make_latest"] == "true":
                    latest = item["tag_name"]
            return item

        with (patch.object(release, "VERSION", version), patch.object(release, "resolve", return_value="abc"),
              patch.object(release, "WINDOWS_ONLY_BETA", windows_beta),
              patch.object(release, "notes", return_value="notes"), patch.object(release, "api", request),
              patch.object(release.subprocess, "run") as upload):
            if bad_upload:
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    release.publish(packages)
            else:
                release.publish(packages)
            self.assertEqual(upload.call_count, len(expected))
        return changes, latest

    def test_windows_only_beta_does_not_publish_linux_or_move_latest(self):
        changes, latest = self.simulate("3.4.0-beta.2", windows_beta="3.4.0-beta.2")
        self.assertEqual(changes, [("v3.4.0-beta.2", True, "false")])
        self.assertEqual(latest, "v3.3.0")

    def test_incomplete_windows_only_beta_stays_in_draft(self):
        self.assertEqual(self.simulate("3.4.0-beta.2", bad_upload=True, windows_beta="3.4.0-beta.2"),
                         ([], "v3.3.0"))

    def test_previous_windows_hotfix_cannot_skip_next_linux_release(self):
        changes, _ = self.simulate("3.4.0-beta.3", windows_beta="3.4.0-beta.2")
        self.assertEqual([row[0] for row in changes], ["linux-v3.4.0-beta.3", "v3.4.0-beta.3"])

    def test_stable_cannot_opt_out_of_paired_release(self):
        with self.assertRaisesRegex(ValueError, "beta"):
            self.simulate("3.4.0", windows_beta="3.4.0")

    def test_windows_only_resolves_just_the_windows_tag_and_notes(self):
        version = "3.4.0-beta.2"
        with (patch.object(release, "VERSION", version),
              patch.object(release, "WINDOWS_ONLY_BETA", version),
              patch.dict(release.os.environ, GITHUB_REPOSITORY=release.REPO, RELEASE_TAG="v" + version),
              patch.object(release.subprocess, "check_output", return_value="abc\n"),
              patch.object(release, "notes", return_value="notes") as notes,
              patch.object(release, "api", return_value={"sha": "abc"}) as api):
            self.assertEqual(release.resolve(), "abc")
            api.assert_called_once_with("commits/v3.4.0-beta.2")
            notes.assert_called_once_with("windows")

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
